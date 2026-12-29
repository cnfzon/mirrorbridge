//! The probe schedule, its deadlines and its limits (P1B-3, step S1). Everything runs
//! in virtual time. Each number of the contract is tested one microsecond before, at
//! and after it.

#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use mirrorbridge_contracts::{
    ControlState, CoordinateMode, InputGate, SessionLifecycle, StreamEligibility,
};
use mirrorbridge_orchestrator::{
    next_deadline, reduce, ClosingCause, Effect, Event, EvidenceSupport, EvidenceView, PartState,
    PipelineFault, PipelineHealth, PipelineReport, RecoveryTarget, StreamEvent, Subsystem,
    TestCounter, TransportEvidence, UiEvent, UserEvent, LIVENESS_TIMEOUT_US, MAX_EFFECTS,
    PIPELINE_WAIT_US, PROBE_INTERVAL_US, SLOW_PROBE_US, STREAM_RECONNECT_US,
};
use stream_model::{Fate, Model, CONNECT, SEND};
use support::{dpi, motion, target, Sim, BOTH, E1, E1_ON_REQUEST, E2, MS, NO_EVIDENCE};

const NEVER: Fate = Fate::Lost;

fn open(support: EvidenceSupport) -> Model {
    let mut model = Model::open(Sim::new(CoordinateMode::Relative), support);
    model.clear();
    model
}

fn view(sim: &Sim) -> EvidenceView {
    sim.state.evidence_view().expect("an iPhone is connected")
}

fn transport(sim: &Sim) -> TransportEvidence {
    let conditions = sim.state.stream_conditions();
    conditions.expect("an iPhone is connected").transport
}

fn requests(sim: &Sim) -> Vec<(u64, u64)> {
    let probe = |(at, effect): &(u64, Effect)| match effect {
        Effect::SendProbe { probe_id, .. } => Some((*at, *probe_id)),
        _ => None,
    };
    sim.log.iter().filter_map(probe).collect()
}

/// A session by hand: input is open, and a probe was sent and answered at `sim.now`.
/// Nothing sends the next probe by itself.
fn by_hand(support: EvidenceSupport) -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = support;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    for _ in 0..3 {
        serve(&mut sim, 0);
        sim.wait(PROBE_INTERVAL_US);
    }
    serve(&mut sim, 0);
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.clear();
    sim
}

fn sent(sim: &mut Sim, probe_id: u64, sent_us: u64) {
    sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
}

fn answered(sim: &mut Sim, probe_id: u64) {
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
}

/// Sends the requested probe now, and answers it after `latency`.
fn serve(sim: &mut Sim, latency: u64) -> u64 {
    let id = view(sim).requested_probe.expect("a probe was requested");
    let now = sim.now;
    sent(sim, id, now);
    sim.wait(latency);
    answered(sim, id);
    id
}

fn wait_until(sim: &mut Sim, at_us: u64) {
    sim.wait(at_us - sim.now);
}

// --- The schedule --------------------------------------------------------------

#[test]
fn the_first_probe_is_requested_when_the_iphone_connects() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E1_ON_REQUEST;
    sim.start(Some(target()));
    sim.wait(5_000 * MS);
    assert_eq!(requests(&sim), [], "nobody is there to answer");
    sim.connect_sender(None);
    let first = requests(&sim);
    assert_eq!(first, [(sim.now, 1)]);
    assert!(matches!(
        sim.log.last(),
        Some((_, Effect::SendProbe { session_id, stream_epoch, .. }))
            if (*session_id, *stream_epoch) == (sim.session, sim.stream_epoch())
    ));
}

#[test]
fn a_request_is_no_evidence_and_no_sending() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let start = sim.now;
    wait_until(&mut sim, start + PROBE_INTERVAL_US);
    let [(_, id)] = requests(&sim)[..] else {
        panic!("one request")
    };
    let before = view(&sim);
    assert_eq!(before.requested_probe, Some(id));
    assert_eq!(before.evidence_us, start);
    assert_eq!(before.remembered_probes, 0);

    // An answer without the report about the sending proves nothing.
    let state = sim.state.clone();
    answered(&mut sim, id);
    assert!(sim.state.same_core(&state));

    // It leaves 100 ms later. All its times count from there.
    let left = start + PROBE_INTERVAL_US + 100 * MS;
    wait_until(&mut sim, left);
    sent(&mut sim, id, left);
    assert_eq!(
        view(&sim).evidence_us,
        start,
        "sending proves nothing either"
    );
    wait_until(&mut sim, left + SLOW_PROBE_US - 1);
    assert!(sim.is_open());
    answered(&mut sim, id);
    assert_eq!(view(&sim).evidence_us, left);
    assert_eq!(transport(&sim), TransportEvidence::Alive);
    wait_until(&mut sim, left + PROBE_INTERVAL_US - 1);
    assert_eq!(requests(&sim).len(), 1);
    sim.wait(1);
    assert_eq!(requests(&sim)[1], (left + PROBE_INTERVAL_US, id + 1));
}

/// Nobody carries out the request. After 250 ms that is as bad as a slow answer.
#[test]
fn a_request_that_nobody_carries_out_closes_input() {
    for support in [E1_ON_REQUEST, BOTH] {
        let mut sim = by_hand(support);
        let start = sim.now;
        let slow_at = start + PROBE_INTERVAL_US + SLOW_PROBE_US;
        while sim.now < slow_at - 1 {
            // Everything else works: the picture moves, and messages arrive.
            sim.frame();
            let received_us = sim.now;
            sim.stream(StreamEvent::PeriodicMessage { received_us });
            let step = (50 * MS).min(slow_at - 1 - sim.now);
            sim.wait(step);
        }
        assert!(sim.is_open());
        assert_eq!(next_deadline(&sim.state), Some(slow_at));
        sim.wait(1);
        assert_eq!(transport(&sim), TransportEvidence::Slow);
        assert_eq!(sim.gate(), InputGate::StreamStale);
        // It leaves at last, and its answer is fast. That is the first of two proofs.
        serve(&mut sim, MS);
        assert_eq!(transport(&sim), TransportEvidence::Alive);
        assert!(!sim.is_open());
        sim.wait(PROBE_INTERVAL_US);
        serve(&mut sim, MS);
        assert!(sim.is_open(), "{:?}", sim.causes());
    }
}

/// A stalled executor gets one request, not one every 500 ms.
#[test]
fn an_unserved_request_is_not_repeated() {
    let mut model = open(BOTH); // E2 keeps the stream alive.
    model.sends_probes = false;
    model.run(60_000 * MS);
    assert_eq!(requests(&model.sim).len(), 1);
    assert_eq!(model.sim.state.stream_reconnect(), None);

    // Without E2, it is missing evidence, and the stream is rebuilt.
    let mut model = open(E1_ON_REQUEST);
    let evidence = model.evidence_us();
    model.sends_probes = false;
    model.run_until(evidence + STREAM_RECONNECT_US);
    assert_eq!(requests(&model.sim).len(), 1);
    assert_eq!(model.stream_starts(), [evidence + STREAM_RECONNECT_US]);
}

#[test]
fn a_report_that_does_not_fit_the_request_changes_nothing() {
    let mut sim = by_hand(E1_ON_REQUEST);
    sim.wait(PROBE_INTERVAL_US);
    let id = view(&sim).requested_probe.expect("requested");
    let requested = sim.now;
    sim.wait(10 * MS);
    let now = sim.now;
    for (probe_id, sent_us) in [
        (id - 1, now),       // An older probe
        (id + 1, now),       // Never requested
        (id, now + 1),       // The future
        (id, u64::MAX),      // Far in the future
        (id, requested - 1), // Before the request
    ] {
        let before = sim.state.clone();
        sent(&mut sim, probe_id, sent_us);
        assert!(sim.state.same_core(&before), "{probe_id} at {sent_us}");
        assert_eq!(sim.state.counters().ignored, before.counters().ignored + 1);
    }
    sent(&mut sim, id, requested);
    let once = sim.state.clone();
    sent(&mut sim, id, now);
    assert!(sim.state.same_core(&once), "a second report");
}

// --- Capabilities ----------------------------------------------------------------

#[test]
fn only_a_receiver_that_takes_requests_gets_them() {
    let odd = EvidenceSupport {
        probe_answers: false,
        periodic_messages: false,
        probes_on_request: true,
    };
    for (support, asks) in [
        (E1_ON_REQUEST, true),
        (BOTH, true),
        (E1, false),
        (E2, false),
        (NO_EVIDENCE, false),
        (odd, false),
    ] {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.support = support;
        sim.start(Some(target()));
        sim.connect_sender(None);
        sim.wait(900 * MS);
        assert_eq!(!requests(&sim).is_empty(), asks, "{support:?}");
        assert_eq!(view(&sim).evidence_us, 1_000_000, "no false evidence");
        // Nothing arrived, so a declared mechanism is missing evidence and not a
        // missing ability.
        assert_eq!(transport(&sim), TransportEvidence::Unknown);
        sim.wait(100 * MS);
        let declared = support.probe_answers || support.periodic_messages;
        let expected = if declared {
            TransportEvidence::Dead
        } else {
            TransportEvidence::Unknown
        };
        assert_eq!(transport(&sim), expected, "{support:?}");
        sim.wait(1_000 * MS);
        assert_eq!(sim.reconnects(Subsystem::Stream), declared);
        assert!(!sim.is_open());
    }
}

/// Undeclared mechanisms are no evidence, whatever arrives.
#[test]
fn an_undeclared_mechanism_is_ignored() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let before = sim.state.clone();
    sim.wait(1);
    let received_us = sim.now;
    sim.stream(StreamEvent::PeriodicMessage { received_us });
    assert_eq!(view(&sim), before.evidence_view().expect("connected"));
}

/// E2 proves the connection, but never the freshness for a command (D4).
#[test]
fn periodic_messages_are_no_recent_evidence_for_a_command() {
    let mut model = open(E2);
    for _ in 0..100 {
        model.run(20 * MS);
        assert!(model.sim.is_open());
        assert!(!model.sim.state.has_recent_evidence(model.now));
    }

    // With both, only the probe counts, and only for 250 ms after its sending.
    let mut sim = by_hand(BOTH);
    let start = sim.now;
    wait_until(&mut sim, start + 240 * MS);
    let received_us = sim.now;
    sim.stream(StreamEvent::PeriodicMessage { received_us });
    assert_eq!(view(&sim).evidence_us, start + 240 * MS);
    let recent = |after| sim.state.has_recent_evidence(start + after);
    assert!(recent(SLOW_PROBE_US - 1));
    assert!(!recent(SLOW_PROBE_US));
    assert!(!recent(SLOW_PROBE_US + 1));
}

#[test]
fn a_fresh_and_valid_frame_is_recent_evidence() {
    let mut sim = by_hand(E1_ON_REQUEST);
    sim.wait(400 * MS);
    assert!(!sim.state.has_recent_evidence(sim.now));
    let mut frame = sim.next_frame();
    frame.received_us -= 100 * MS;
    let received = frame.received_us;
    sim.present_frame(frame);
    assert!(sim.state.has_recent_evidence(received + 250 * MS - 1));
    assert!(!sim.state.has_recent_evidence(received + 250 * MS));
    sim.stream(StreamEvent::FramesMissing);
    assert!(!sim.state.has_recent_evidence(sim.now), "damaged");
}

#[test]
fn e1_and_e2_can_disagree() {
    // Probes are lost, messages arrive: Slow closes input, and nothing reconnects.
    let mut model = open(BOTH);
    model.latency = u64::from(u32::MAX) * MS;
    model.run(10_000 * MS);
    assert_eq!(model.conditions().transport, TransportEvidence::Slow);
    assert_eq!(model.sim.gate(), InputGate::StreamStale);
    assert_eq!(model.sim.state.stream_reconnect(), None);

    // Messages stop, probes are answered: the connection is proven.
    let mut model = open(BOTH);
    model.messages = false;
    model.run(10_000 * MS);
    assert_eq!(model.conditions().transport, TransportEvidence::Alive);
    assert!(model.sim.is_open());
}

#[test]
fn a_declared_mechanism_that_never_works_ends_in_one_reconnect() {
    for support in [E1_ON_REQUEST, E2] {
        let mut model = Model::new(Sim::new(CoordinateMode::Relative), support);
        model.latency = u64::from(u32::MAX) * MS;
        model.messages = false;
        model.sim.start(Some(target()));
        model.settle();
        let connected = model.now + CONNECT;
        model.run_until(connected + 3_000 * MS);
        // The first frame is evidence of its own (E3), 4 ms after the connection.
        let evidence = connected + stream_model::TRANSIT;
        assert_eq!(model.stream_starts(), [evidence + STREAM_RECONNECT_US]);
        assert!(model.changes.iter().all(|c| c.gate != InputGate::Open));
    }
}

/// E2 stops after it had worked.
#[test]
fn periodic_messages_that_stop_close_input_after_exactly_one_second() {
    let mut model = open(E2);
    while model.evidence_us() != model.now {
        model.run(MS);
    }
    let last = model.now;
    model.messages = false;
    for (after, dead, needed) in [
        (LIVENESS_TIMEOUT_US - 1, false, false),
        (LIVENESS_TIMEOUT_US, true, false),
        (LIVENESS_TIMEOUT_US + 1, true, false),
        (STREAM_RECONNECT_US - 1, true, false),
    ] {
        model.run_until(last + after);
        let is_dead = model.conditions().transport == TransportEvidence::Dead;
        assert_eq!((is_dead, !model.sim.is_open()), (dead, dead), "{after}");
        assert_eq!(model.sim.reconnects(Subsystem::Stream), needed);
    }
    model.run(1);
    assert!(model.sim.reconnects(Subsystem::Stream));
}

// --- Round trips -------------------------------------------------------------------

/// Constant latency that begins suddenly. No old answer stops the schedule, and no
/// closed input opens.
#[test]
fn round_trips_of_each_length() {
    use TransportEvidence::{Dead, Slow};
    struct Row {
        latency: u64,
        states: &'static [TransportEvidence],
        reconnect: bool,
    }
    let rows = [
        Row {
            latency: 300,
            states: &[Slow],
            reconnect: false,
        },
        // Evidence is 1,000 ms old for a moment, before the next answer.
        Row {
            latency: 500,
            states: &[Slow, Dead],
            reconnect: false,
        },
        Row {
            latency: 800,
            states: &[Slow, Dead],
            reconnect: false,
        },
        // Every answer is older than the timeout when it arrives.
        Row {
            latency: 1_200,
            states: &[Dead],
            reconnect: false,
        },
        Row {
            latency: 1_450,
            states: &[Dead],
            reconnect: false,
        },
        // The next answer comes at the deadline or after it.
        Row {
            latency: 1_600,
            states: &[Dead],
            reconnect: true,
        },
        Row {
            latency: u64::from(u32::MAX),
            states: &[Dead],
            reconnect: true,
        },
    ];
    for row in rows {
        let mut model = open(E1_ON_REQUEST);
        while model.probes.last().is_none_or(|p| p.answered_us.is_none()) {
            model.run(MS);
        }
        let last = model.probes.last().and_then(|p| p.sent_us).expect("sent");
        model.clear();
        model.latency = row.latency * MS;
        // From the first closure on; the first answers are still on their way.
        model.run_until(last + PROBE_INTERVAL_US + SEND + SLOW_PROBE_US);
        assert_eq!(model.sim.gate(), InputGate::StreamStale, "{}", row.latency);
        let settled = last + PROBE_INTERVAL_US + row.latency.min(1_700) * MS + 2 * SEND;
        let mut seen = Vec::new();
        while model.now < last + 20_000 * MS {
            model.run(MS);
            assert!(!model.sim.is_open());
            if model.sim.reconnects(Subsystem::Stream) {
                break;
            }
            let view = view(&model.sim);
            assert!(view.waiting_probes + usize::from(view.requested_probe.is_some()) <= 1);
            assert!(view.remembered_probes <= 4);
            let transport = model.conditions().transport;
            if model.now > settled && !seen.contains(&transport) {
                seen.push(transport);
            }
        }
        let starts = model.stream_starts();
        assert_eq!(!starts.is_empty(), row.reconnect, "{}", row.latency);
        if row.reconnect {
            assert_eq!(starts, [last + STREAM_RECONNECT_US]);
            assert_eq!(model.probes.len(), 3, "the schedule went on");
        } else {
            assert_eq!(seen.len(), row.states.len(), "{}: {seen:?}", row.latency);
            assert!(row.states.iter().all(|s| seen.contains(s)), "{seen:?}");
            let sent = model.probes.iter().filter_map(|p| p.sent_us);
            let sent: Vec<u64> = sent.collect();
            assert!(sent.len() >= 38, "one probe every 501 ms");
            assert!(sent
                .windows(2)
                .all(|w| w[1] - w[0] == PROBE_INTERVAL_US + SEND));
        }
    }
}

/// The boundaries of every limit that a probe or its missing answer has.
#[test]
fn every_limit_applies_at_exactly_its_time() {
    // The answer: fast below 250 ms.
    for (latency, open) in [(249_999, true), (250_000, false), (250_001, false)] {
        let mut sim = by_hand(E1_ON_REQUEST);
        sim.wait(PROBE_INTERVAL_US);
        serve(&mut sim, latency);
        assert_eq!(sim.is_open(), open, "{latency}");
        let expected = if open {
            TransportEvidence::Alive
        } else {
            TransportEvidence::Slow
        };
        assert_eq!(transport(&sim), expected, "{latency}");
    }

    // The next request, from the sending of the last probe.
    let base = by_hand(E1_ON_REQUEST);
    let start = base.now;
    for (after, count) in [(499_999, 0), (500_000, 1), (500_001, 1)] {
        let mut sim = base.clone();
        wait_until(&mut sim, start + after);
        assert_eq!(requests(&sim).len(), count, "{after}");
    }

    // Dead after 1,000 ms, and a reconnect after 2,000 ms, without any answer.
    for (after, dead, needed) in [
        (999_999, false, false),
        (1_000_000, true, false),
        (1_000_001, true, false),
        (1_999_999, true, false),
        (2_000_000, true, true),
        (2_000_001, true, true),
    ] {
        let mut sim = base.clone();
        wait_until(&mut sim, start + after);
        let is_needed = sim.reconnects(Subsystem::Stream);
        assert_eq!(is_needed, needed, "{after}");
        if !needed {
            let is_dead = transport(&sim) == TransportEvidence::Dead;
            assert_eq!(is_dead, dead, "{after}");
        }
        assert!(!sim.is_open(), "{after}");
    }

    // Nobody carried out the request, so input closed 250 ms after it already.
    for (after, open) in [(749_999, true), (750_000, false), (750_001, false)] {
        let mut sim = base.clone();
        wait_until(&mut sim, start + after);
        assert_eq!(sim.is_open(), open, "{after}");
    }

    // The same limits if the caller comes only then, and not at each deadline.
    for after in [999_999, 1_000_000, 1_999_999, 2_000_000, 2_000_001] {
        let (mut punctual, mut late) = (base.clone(), base.clone());
        wait_until(&mut punctual, start + after);
        late.now = start + after;
        late.send(Event::Tick);
        // The heartbeat is no limit of a probe, and it counts from its real start.
        let seen = |sim: &Sim| (sim.state.evidence_view(), sim.state.stream_conditions());
        assert_eq!(seen(&punctual), seen(&late), "{after}");
        assert_eq!(punctual.view(), late.view(), "{after}");
        assert_eq!(punctual.causes(), late.causes(), "{after}");
        // A start happens when somebody looks, and not before.
        let starts = |sim: &Sim| sim.receiver_starts().len();
        assert_eq!(starts(&punctual), starts(&late), "{after}");
    }
}

/// ADR-0011, rule C5, with a receiver that takes requests.
#[test]
fn the_reference_case_of_adr_0011() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let start = sim.now;
    wait_until(&mut sim, start + 500 * MS);
    let probe = view(&sim).requested_probe.expect("probe A");
    sent(&mut sim, probe, start + 500 * MS);
    wait_until(&mut sim, start + 750 * MS);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    wait_until(&mut sim, start + 1_000 * MS);
    assert_eq!(transport(&sim), TransportEvidence::Dead);
    let next = view(&sim).requested_probe;
    assert_eq!(next, Some(probe + 1), "the schedule does not wait for A");
    wait_until(&mut sim, start + 1_200 * MS);
    answered(&mut sim, probe);

    assert_eq!(view(&sim).evidence_us, start + 500 * MS);
    assert_eq!(transport(&sim), TransportEvidence::Slow);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    assert_eq!(view(&sim).fast_probes, Some(0));
    assert!(!sim.state.has_recent_evidence(sim.now));
    wait_until(&mut sim, start + 2_500 * MS - 1);
    assert_eq!(sim.state.stream_reconnect(), None);
    sim.wait(1);
    assert!(sim.reconnects(Subsystem::Stream));
}

// --- Answers ---------------------------------------------------------------------

/// Two fast answers must follow each other. A lost one between them starts again.
#[test]
fn a_lost_probe_between_two_fast_ones_starts_the_count_again() {
    let mut sim = by_hand(E1_ON_REQUEST);
    sim.pipeline(PipelineHealth::Impaired);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    sim.wait(PROBE_INTERVAL_US);
    serve(&mut sim, MS);
    assert_eq!(view(&sim).fast_probes, Some(1));
    sim.wait(PROBE_INTERVAL_US);
    let lost = view(&sim).requested_probe.expect("requested");
    let now = sim.now;
    sent(&mut sim, lost, now);
    sim.wait(PROBE_INTERVAL_US);
    serve(&mut sim, MS);
    assert_eq!(view(&sim).fast_probes, Some(1));
    assert!(!sim.is_open());
    sim.wait(PROBE_INTERVAL_US);
    serve(&mut sim, MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// A message has no ID. The same arrival twice, or an older one, is no second proof.
#[test]
fn a_message_that_arrives_twice_counts_once() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E2;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.wait(LIVENESS_TIMEOUT_US);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    let closed = sim.now;
    sim.wait(10);
    for received_us in [closed + 5, closed + 5, closed + 4, closed + 5] {
        sim.stream(StreamEvent::PeriodicMessage { received_us });
        assert!(!sim.is_open());
    }
    let received_us = closed + 6;
    sim.stream(StreamEvent::PeriodicMessage { received_us });
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// Two messages must follow each other too. A second of silence starts again.
#[test]
fn silence_between_two_messages_starts_the_count_again() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E2;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.wait(LIVENESS_TIMEOUT_US);
    let message = |sim: &mut Sim| {
        sim.wait(MS);
        let received_us = sim.now;
        sim.stream(StreamEvent::PeriodicMessage { received_us });
    };
    message(&mut sim);
    assert_eq!(transport(&sim), TransportEvidence::Alive);
    sim.wait(LIVENESS_TIMEOUT_US);
    assert_eq!(transport(&sim), TransportEvidence::Dead);
    message(&mut sim);
    assert!(!sim.is_open());
    message(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

#[test]
fn answers_out_of_order_twice_and_in_a_burst() {
    let mut model = open(E1_ON_REQUEST);
    while model.probes.last().is_none_or(|p| p.answered_us.is_none()) {
        model.run(MS);
    }
    let start = model.probes.last().and_then(|p| p.sent_us).expect("sent");
    model.clear();
    // 1,400, 900 and 400 ms: all three arrive together, the newest first.
    model.fates = [
        Fate::AnsweredTwice(1_403 * MS, 1_404 * MS),
        Fate::AnsweredTwice(901 * MS, 902 * MS),
        Fate::AnsweredTwice(399 * MS, 400 * MS),
        Fate::AnsweredTwice(20 * MS, 30 * MS),
        Fate::AnsweredTwice(20 * MS, 30 * MS),
    ]
    .into();
    let third = start + 3 * (PROBE_INTERVAL_US + SEND);
    let mut evidence = start;
    while model.now < third + 450 * MS {
        model.run(MS);
        let now = view(&model.sim).evidence_us;
        assert!(now >= evidence, "the evidence never gets older");
        evidence = now;
        assert_eq!(
            view(&model.sim).fast_probes,
            (!model.sim.is_open()).then_some(0)
        );
    }
    assert_eq!(evidence, third, "the newest probe that was answered");
    assert_eq!(view(&model.sim).remembered_probes, 0, "older ones are over");
    // The next two are fast. Their second deliveries do not count.
    model.run_until(third + PROBE_INTERVAL_US + SEND + 100 * MS);
    assert_eq!(view(&model.sim).fast_probes, Some(1));
    assert!(!model.sim.is_open());
    model.run(500 * MS);
    assert!(model.sim.is_open());
}

/// The event loop hangs. What it reads later counts from when it happened.
#[test]
fn a_late_event_loop_makes_no_evidence_younger() {
    // The probe was sent 100 ms before the loop stopped, and answered after 40 ms.
    let mut sim = by_hand(E1_ON_REQUEST);
    let start = sim.now;
    wait_until(&mut sim, start + PROBE_INTERVAL_US);
    let id = view(&sim).requested_probe.expect("requested");
    sim.now = start + 1_400 * MS;
    sent(&mut sim, id, start + 501 * MS);
    answered(&mut sim, id);
    assert_eq!(view(&sim).evidence_us, start + 501 * MS);
    assert!(!sim.is_open());
    assert_eq!(view(&sim).fast_probes, Some(0), "sent before the closure");
    assert!(!sim.state.has_recent_evidence(sim.now));
    let needed = start + 2_501 * MS;
    wait_until(&mut sim, needed - 1);
    assert_eq!(sim.state.stream_reconnect(), None);
    sim.wait(1);
    assert!(sim.reconnects(Subsystem::Stream));

    // The same with a periodic message.
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E2;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    assert!(sim.is_open());
    let start = sim.now;
    sim.now = start + 1_300 * MS;
    for received_us in [start + 10 * MS, start + 400 * MS] {
        sim.stream(StreamEvent::PeriodicMessage { received_us });
    }
    assert_eq!(view(&sim).evidence_us, start + 400 * MS);
    assert!(!sim.is_open(), "both arrived before the closure");
    let ignored = sim.state.counters().ignored;
    let received_us = sim.now + 1;
    sim.stream(StreamEvent::PeriodicMessage { received_us });
    assert_eq!(sim.state.counters().ignored, ignored + 1, "the future");
    // One message from after the closure is not enough. Two are.
    let received_us = sim.now;
    sim.stream(StreamEvent::PeriodicMessage { received_us });
    assert!(!sim.is_open());
    sim.wait(MS);
    let received_us = sim.now;
    sim.stream(StreamEvent::PeriodicMessage { received_us });
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// The report about the sending arrives after the closure, and the probe left before it.
#[test]
fn a_probe_that_left_before_the_closure_never_counts_whenever_it_is_reported() {
    for (left_after, counts) in [(-1_i64, 0), (0, 1), (1, 1)] {
        let mut sim = by_hand(E1_ON_REQUEST);
        sim.wait(PROBE_INTERVAL_US + 10 * MS);
        let id = view(&sim).requested_probe.expect("requested");
        sim.pipeline(PipelineHealth::Impaired);
        let closed = sim.now;
        sim.wait(5 * MS);
        sent(&mut sim, id, closed.saturating_add_signed(left_after));
        answered(&mut sim, id);
        assert_eq!(view(&sim).fast_probes, Some(counts), "{left_after} us");
    }
}

// --- Closures ---------------------------------------------------------------------

/// Every reason for a closure, one to three times in a row, with a probe on its way
/// during each of them.
#[test]
fn a_probe_from_an_earlier_closure_never_counts_whatever_closed_input() {
    type Close = fn(&mut Model);
    let closures: [(&str, Close); 4] = [
        ("Slow", |model| {
            model.fates = [Fate::Answered(251 * MS)].into();
            while model.sim.is_open() {
                model.run(MS);
            }
        }),
        ("Dead", |model| {
            model.sends_probes = false;
            while transport(&model.sim) != TransportEvidence::Dead {
                model.run(MS);
            }
            model.sends_probes = true;
            // The request that nobody served leaves now.
            let id = view(&model.sim).requested_probe.expect("requested");
            let now = model.now;
            sent(&mut model.sim, id, now);
            model.settle();
        }),
        ("damaged frame", |model| {
            model.lose_frames();
            model.send_frame();
        }),
        ("pipeline", |model| {
            model.sim.pipeline(PipelineHealth::Impaired);
            model.settle();
            model.send_frame();
        }),
    ];
    for (name, close) in closures {
        let mut model = open(E1_ON_REQUEST);
        for round in 0..3 {
            close(&mut model);
            let closed = model.now;
            assert!(!model.sim.is_open(), "{name}, {round}");
            assert_eq!(view(&model.sim).fast_probes, Some(0), "{name}, {round}");
            while !model.sim.is_open() {
                model.run(MS);
                assert!(
                    model.now < closed + 3_000 * MS,
                    "{name}: {:?}",
                    model.sim.causes()
                );
            }
            let opened = model.now;
            let fast = model.probes.iter().filter(|p| {
                p.sent_us.is_some_and(|sent| {
                    sent >= closed
                        && p.answered_us
                            .is_some_and(|at| at <= opened && at < sent + SLOW_PROBE_US)
                })
            });
            assert!(fast.count() >= 2, "{name}, {round}");
            // The next closure follows at once.
        }
        assert_eq!(model.sim.state.automatic_starts(Subsystem::Stream), 0);
    }
}

#[test]
fn a_probe_that_is_answered_during_a_geometry_barrier_opens_only_the_stream() {
    let mut model = open(E1_ON_REQUEST);
    model.sim.auto.present = false;
    model.sim.ui(UiEvent::DpiChanged(dpi(144)));
    model.run(10_000 * MS);
    assert!(
        model
            .probes
            .iter()
            .filter(|p| p.answered_us.is_some())
            .count()
            >= 19
    );
    assert_eq!(
        model.sim.causes().iter().collect::<Vec<_>>(),
        [ClosingCause::GeometryPending]
    );
    // Showing the frame again completes the barrier and proves nothing about the stream.
    let before = view(&model.sim);
    let request = model.sim.presentation();
    model.sim.acknowledge(&request);
    assert_eq!(view(&model.sim), before);
    assert!(model.sim.is_open());
}

// --- Pipeline ----------------------------------------------------------------------

fn healthy() -> PipelineReport {
    PipelineReport {
        decoder: PartState::Working,
        renderer: PartState::Working,
        ..PipelineReport::default()
    }
}

fn report(sim: &mut Sim, report: PipelineReport) {
    sim.stream(StreamEvent::PipelineReported(report));
}

type Fill = fn(u64) -> PipelineReport;
const WAITS: [(Fill, PipelineFault); 3] = [
    (
        |at| PipelineReport {
            partial_since_us: Some(at),
            ..healthy()
        },
        PipelineFault::PartialFrame,
    ),
    (
        |at| PipelineReport {
            undecoded_since_us: Some(at),
            ..healthy()
        },
        PipelineFault::DecoderBacklog,
    ),
    (
        |at| PipelineReport {
            unpresented_since_us: Some(at),
            ..healthy()
        },
        PipelineFault::RendererStalled,
    ),
];

/// An item that waits is a fault after exactly 250 ms, although nothing is reported at
/// that time. Its time counts from when it began to wait, not from the report.
#[test]
fn an_item_waits_in_the_pipeline_for_at_most_250_ms() {
    for (fill, fault) in WAITS {
        for reported_after in [0, 100 * MS, 249 * MS] {
            let mut sim = by_hand(E1_ON_REQUEST);
            let since = sim.now;
            sim.wait(reported_after);
            report(&mut sim, fill(since));
            wait_until(&mut sim, since + PIPELINE_WAIT_US - 1);
            assert!(sim.is_open(), "{fault:?}");
            assert_eq!(sim.state.pipeline_fault(), None);
            assert_eq!(next_deadline(&sim.state), Some(since + PIPELINE_WAIT_US));
            sim.wait(1);
            assert_eq!(sim.gate(), InputGate::StreamStale, "{fault:?}");
            assert_eq!(sim.state.pipeline_fault(), Some(fault));
        }
        // Progress: the item is another one.
        let mut sim = by_hand(E1_ON_REQUEST);
        for _ in 0..4 {
            sim.wait(100 * MS);
            let now = sim.now;
            report(&mut sim, fill(now));
        }
        assert!(sim.is_open(), "{fault:?}");
        // The future says nothing, so the pipeline is unknown.
        let later = sim.now + 1;
        report(&mut sim, fill(later));
        assert_eq!(sim.gate(), InputGate::StreamStale);
        let conditions = sim.state.stream_conditions().expect("connected");
        assert_eq!(conditions.pipeline, PipelineHealth::Unknown);
    }
}

/// Each part of a report alone. The parts decide what is rebuilt.
#[test]
fn a_report_gives_its_health_and_its_fault() {
    use PartState::{Failed, Unknown, Working};
    let parts = |decoder, renderer| PipelineReport {
        decoder,
        renderer,
        ..PipelineReport::default()
    };
    let limit = PipelineReport {
        queue_over_limit: true,
        ..healthy()
    };
    for (given, health, fault) in [
        (parts(Working, Working), PipelineHealth::Healthy, None),
        (parts(Unknown, Working), PipelineHealth::Unknown, None),
        (parts(Working, Unknown), PipelineHealth::Unknown, None),
        (
            parts(Failed, Unknown),
            PipelineHealth::Impaired,
            Some(PipelineFault::DecoderFailed),
        ),
        (
            parts(Working, Failed),
            PipelineHealth::Impaired,
            Some(PipelineFault::RendererFailed),
        ),
        (
            limit,
            PipelineHealth::Impaired,
            Some(PipelineFault::DecoderBacklog),
        ),
    ] {
        let mut sim = by_hand(E1_ON_REQUEST);
        report(&mut sim, given);
        let conditions = sim.state.stream_conditions().expect("connected");
        assert_eq!(conditions.pipeline, health, "{given:?}");
        assert_eq!(sim.state.pipeline_fault(), fault, "{given:?}");
        assert_eq!(sim.is_open(), health == PipelineHealth::Healthy);
    }
    for (fault, target) in [
        (PipelineFault::DecoderFailed, RecoveryTarget::Decoder),
        (PipelineFault::DecoderBacklog, RecoveryTarget::Decoder),
        (PipelineFault::RendererFailed, RecoveryTarget::Renderer),
        (PipelineFault::RendererStalled, RecoveryTarget::Renderer),
        (PipelineFault::PartialFrame, RecoveryTarget::Stream),
        (PipelineFault::MissingFrames, RecoveryTarget::Stream),
        (PipelineFault::Unspecified, RecoveryTarget::Stream),
    ] {
        assert_eq!(fault.target(), target);
    }
}

/// Keeps the iPhone answering while the pipeline stays as it is.
fn answer_probes(sim: &mut Sim, until: u64) {
    while sim.now < until {
        if view(sim).requested_probe.is_some() {
            serve(sim, 0);
        }
        let next = next_deadline(&sim.state).unwrap_or(until).min(until);
        wait_until(sim, next);
    }
}

/// A part is rebuilt once. If the next part is broken too, it follows 2,000 ms later,
/// and at last the stream.
#[test]
fn a_recovery_is_requested_once_for_each_part() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let start = sim.now;
    report(
        &mut sim,
        PipelineReport {
            decoder: PartState::Failed,
            renderer: PartState::Failed,
            partial_since_us: Some(start),
            ..PipelineReport::default()
        },
    );
    let found = |sim: &Sim| -> Vec<(u64, RecoveryTarget)> {
        let part = |(at, effect): &(u64, Effect)| match effect {
            Effect::RebuildDecoder { .. } => Some((at - start, RecoveryTarget::Decoder)),
            Effect::RebuildRenderer { .. } => Some((at - start, RecoveryTarget::Renderer)),
            _ => None,
        };
        let mut found: Vec<_> = sim.log.iter().filter_map(part).collect();
        let starts = sim.receiver_starts();
        found.extend(starts.iter().map(|at| (at - start, RecoveryTarget::Stream)));
        found
    };
    let expected = [
        (2_000 * MS, RecoveryTarget::Decoder),
        (4_000 * MS, RecoveryTarget::Renderer),
        (6_000 * MS, RecoveryTarget::Stream),
    ];
    for (count, (at, _)) in expected.iter().enumerate() {
        answer_probes(&mut sim, start + at - 1);
        assert_eq!(found(&sim), expected[..count]);
        sim.wait(1);
        assert_eq!(found(&sim), expected[..=count]);
    }
    sim.wait(60_000 * MS);
    assert_eq!(found(&sim), expected, "nothing is asked twice");
}

fn rebuilt(sim: &Sim) -> Vec<u64> {
    let part = |e: &Effect| {
        matches!(
            e,
            Effect::RebuildDecoder { .. } | Effect::RebuildRenderer { .. }
        )
    };
    let log = sim.log.iter().filter(|(_, e)| part(e));
    log.map(|(at, _)| *at).collect()
}

/// The rebuild does not help, and nothing else is wrong. The stream is the last way out.
#[test]
fn a_part_that_stays_broken_after_its_rebuild_needs_a_new_stream() {
    let failed = PartState::Failed;
    for (decoder, renderer) in [(failed, PartState::Working), (PartState::Working, failed)] {
        let mut sim = by_hand(E1_ON_REQUEST);
        let start = sim.now;
        let broken = PipelineReport {
            decoder,
            renderer,
            ..PipelineReport::default()
        };
        report(&mut sim, broken);
        answer_probes(&mut sim, start + 4_000 * MS - 1);
        assert_eq!(rebuilt(&sim), [start + 2_000 * MS]);
        assert_eq!(sim.state.stream_reconnect(), None);
        sim.wait(1);
        assert_eq!(sim.receiver_starts(), [start + 4_000 * MS]);
        sim.wait(60_000 * MS);
        assert_eq!(rebuilt(&sim).len(), 1);
        assert_eq!(sim.receiver_starts().len(), 1);
    }
}

/// A part that works only for a moment after each rebuild gets no endless rebuilds. A
/// part that worked for 30 s gets a new one.
#[test]
fn a_part_that_fails_again_and_again_needs_a_new_stream() {
    let failed = PipelineReport {
        renderer: PartState::Failed,
        ..healthy()
    };
    for (good_for, again) in [(MS, false), (30_000 * MS - 1, false), (30_000 * MS, true)] {
        let mut sim = by_hand(E1_ON_REQUEST);
        report(&mut sim, failed);
        let first = sim.now + 2_000 * MS;
        answer_probes(&mut sim, first);
        assert_eq!(rebuilt(&sim), [first]);
        report(&mut sim, healthy());
        answer_probes(&mut sim, first + good_for);
        assert_eq!(sim.state.stream_reconnect(), None);
        report(&mut sim, failed);
        let second = sim.now + 2_000 * MS;
        answer_probes(&mut sim, second);
        assert_eq!(rebuilt(&sim).len(), 1 + usize::from(again), "{good_for}");
        assert_eq!(sim.reconnects(Subsystem::Stream), !again);
    }
}

/// The picture is good again in the same moment in which its reconnect is due, or while
/// something holds it back. So it is not needed.
#[test]
fn a_recovered_picture_cancels_the_reconnect() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let start = sim.now;
    sim.stream(StreamEvent::FramesMissing);
    answer_probes(&mut sim, start + STREAM_RECONNECT_US - 1);
    let epoch = sim.stream_epoch();
    sim.now = start + STREAM_RECONNECT_US;
    sim.frame();
    assert_eq!(sim.state.stream_reconnect(), None);
    assert_eq!(
        (sim.stream_epoch(), sim.receiver_starts().len()),
        (epoch, 0)
    );
    let until = sim.now + 1_500 * MS;
    answer_probes(&mut sim, until);
    assert!(sim.is_open(), "{:?}", sim.causes());

    // The next breakage counts from its own beginning.
    sim.stream(StreamEvent::FramesMissing);
    let again = sim.now;
    answer_probes(&mut sim, again + STREAM_RECONNECT_US - 1);
    assert_eq!(sim.state.stream_reconnect(), None);
    sim.wait(1);
    assert_eq!(sim.receiver_starts(), [again + STREAM_RECONNECT_US]);

    // A later attempt has a longer delay than the 2,000 ms, so it can be seen waiting.
    let mut sim = by_hand(E1_ON_REQUEST);
    for _ in 0..3 {
        sim.stream(StreamEvent::TransportClosed);
        sim.reconnect_stream(None);
    }
    let start = sim.now;
    sim.stream(StreamEvent::FramesMissing);
    answer_probes(&mut sim, start + STREAM_RECONNECT_US);
    let needed = sim
        .state
        .stream_reconnect()
        .expect("attempt 4 waits for 3.2 s or more");
    assert_eq!((needed.failed_us, needed.requested_us), (start, sim.now));
    let epoch = sim.stream_epoch();
    let status = |sim: &Sim| sim.state.retry_status(Subsystem::Stream);
    let planned = status(&sim).expect("a session");
    sim.frame();
    assert_eq!(sim.state.stream_reconnect(), None);
    let after = status(&sim).expect("a session");
    // An attempt that never started costs nothing.
    assert_eq!(after.used_attempts, planned.used_attempts);
    assert_eq!(after.automatic_starts, planned.automatic_starts);
    assert!(after.next_start_us.is_none() && planned.next_start_us.is_some());
    sim.send(Event::AttemptDue {
        session_id: sim.session,
        subsystem: Subsystem::Stream,
        attempt_id: needed.attempt_id,
    });
    let until = sim.now + 10_000 * MS;
    answer_probes(&mut sim, until);
    assert_eq!(sim.stream_epoch(), epoch, "the old attempt is void");
}

/// A connection that dies while a reconnect is needed for the picture does not ask for
/// a second one. A dead connection rebuilds no decoder.
#[test]
fn a_dead_connection_and_a_broken_picture_need_one_reconnect() {
    let mut sim = by_hand(E1_ON_REQUEST);
    for _ in 0..4 {
        sim.stream(StreamEvent::TransportClosed);
        sim.reconnect_stream(None);
    }
    sim.clear();
    let start = sim.now;
    sim.stream(StreamEvent::FramesMissing);
    answer_probes(&mut sim, start + STREAM_RECONNECT_US);
    let needed = sim.state.stream_reconnect().expect("needed");
    sim.wait(4_000 * MS);
    assert_eq!(
        sim.state.stream_reconnect(),
        Some(needed),
        "it stays the same one"
    );
    sim.attempt(Subsystem::Stream);
    assert_eq!(sim.count(|e| matches!(e, Effect::StartReceiver { .. })), 1);
    assert_eq!(sim.state.stream_reconnect(), None);

    // The decoder is broken for 2,000 ms while the transport is `Dead`, and before the
    // stream itself needs a reconnect.
    let mut sim = by_hand(E1_ON_REQUEST);
    let failed = PipelineReport {
        decoder: PartState::Failed,
        ..healthy()
    };
    report(&mut sim, failed);
    sim.wait(PROBE_INTERVAL_US);
    let start = sim.now;
    serve(&mut sim, 0);
    sim.wait(10_000 * MS);
    assert_eq!(rebuilt(&sim), [], "row 1 comes before row 3");
    assert_eq!(sim.receiver_starts(), [start + STREAM_RECONNECT_US]);
}

/// The pipeline must be healthy for 250 ms, also after a fault that only time showed.
#[test]
fn a_fault_that_time_showed_restarts_the_healthy_time() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let since = sim.now;
    report(
        &mut sim,
        PipelineReport {
            undecoded_since_us: Some(since),
            ..healthy()
        },
    );
    answer_probes(&mut sim, since + 990 * MS);
    assert!(!sim.is_open());
    answer_probes(&mut sim, since + 1_001 * MS);
    assert_eq!(view(&sim).fast_probes, Some(2));
    report(&mut sim, healthy());
    let repaired = sim.now;
    sim.frame();
    wait_until(&mut sim, repaired + 250 * MS - 1);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    sim.wait(1);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

#[test]
fn healthy_frames_with_slow_probes_keep_input_closed() {
    let mut model = open(E1_ON_REQUEST);
    model.frame_interval = Some(16 * MS);
    model.latency = 400 * MS;
    model.run(3_000 * MS);
    assert!(model.conditions().fresh);
    assert_eq!(model.conditions().pipeline, PipelineHealth::Healthy);
    assert_eq!(model.conditions().transport, TransportEvidence::Slow);
    assert_eq!(model.sim.gate(), InputGate::StreamStale);
    assert_eq!(model.sim.state.stream_reconnect(), None);
}

/// No frame for a long time is no fault while the iPhone answers.
#[test]
fn a_picture_without_changes_is_no_fault() {
    for (support, seconds) in [
        (E1_ON_REQUEST, 10),
        (E1_ON_REQUEST, 60),
        (E2, 60),
        (BOTH, 60),
    ] {
        let mut model = open(support);
        let frames = model.frames.len();
        for _ in 0..seconds * 10 {
            model.run(100 * MS);
            assert!(model.sim.is_open());
        }
        assert_eq!(model.frames.len(), frames);
        assert_eq!(model.sim.state.stream_reconnect(), None);
    }
}

// --- Epochs and the end ------------------------------------------------------------

#[test]
fn probes_of_several_epochs_never_mix() {
    let mut model = open(E1_ON_REQUEST);
    let mut ids = Vec::new();
    for round in 0..5 {
        model.fates = [NEVER; 8].into();
        let epoch = model.sim.stream_epoch();
        while model.sim.stream_epoch() == epoch {
            model.run(MS);
        }
        let unanswered = model.probes.iter().filter(|p| p.epoch == epoch);
        let old: Vec<u64> = unanswered.map(|p| p.id).collect();
        assert!(old.len() >= 3, "round {round}");
        model.fates.clear();
        model.run(CONNECT + 300 * MS);
        let current = view(&model.sim);
        for id in &old {
            // With the old epoch, and by mistake with the new one.
            for stream_epoch in [epoch, model.sim.stream_epoch()] {
                let core = model.sim.state.clone();
                for event in [
                    StreamEvent::ProbeAnswered { probe_id: *id },
                    StreamEvent::ProbeSent {
                        probe_id: *id,
                        sent_us: model.now,
                    },
                ] {
                    model.sim.send(Event::Stream {
                        session_id: model.sim.session,
                        stream_epoch,
                        event,
                    });
                }
                assert!(model.sim.state.same_core(&core), "{id}");
            }
        }
        assert_eq!(view(&model.sim), current);
        ids.extend(old);
        model.run(1_500 * MS);
        assert!(
            model.sim.is_open(),
            "round {round}: {:?}",
            model.sim.causes()
        );
    }
    let all: Vec<u64> = model.probes.iter().map(|p| p.id).collect();
    assert!(all.windows(2).all(|w| w[0] < w[1]), "no ID twice");
    assert!(ids.iter().all(|id| all.contains(id)));
}

#[test]
fn a_reconnect_invalidates_the_open_request() {
    let mut model = open(E1_ON_REQUEST);
    model.sends_probes = false;
    model.run(501 * MS);
    let open_request = view(&model.sim).requested_probe.expect("open");
    model.close();
    assert_eq!(model.sim.state.evidence_view(), None);
    model.connected = true;
    model.run(2 * CONNECT);
    let new = view(&model.sim).requested_probe.expect("a new one");
    assert_ne!(new, open_request);
    let before = model.sim.state.clone();
    let now = model.now;
    sent(&mut model.sim, open_request, now);
    assert!(model.sim.state.same_core(&before));
}

#[test]
fn a_stopped_session_requests_nothing_and_ignores_answers() {
    // Before the next probe, while one is requested, and while one is on its way.
    for (wait, sends) in [(100, true), (500, true), (500, false), (510, true)] {
        let mut model = open(E1_ON_REQUEST);
        while model.probes.last().is_none_or(|p| p.answered_us.is_none()) {
            model.run(MS);
        }
        model.run_until(model.probes.last().and_then(|p| p.sent_us).expect("sent"));
        model.sends_probes = sends;
        model.run(wait * MS);
        model.sim.auto.stop_receiver = false;
        model.sim.auto.disconnect = false;
        model.sim.auto.release = false;
        model.sim.user(UserEvent::Stop);
        model.clear();
        model.sends_probes = true;
        let last = model.evidence_us();
        let mut deadlines = Vec::new();
        let mut world = model.sim.clone();
        while let Some(at) = next_deadline(&world.state).filter(|at| *at < model.now + 1_999 * MS) {
            deadlines.push(at);
            world.now = at;
            world.step(Event::Tick);
        }
        let wakes_for_a_probe = wait < 500 && deadlines.contains(&(last + PROBE_INTERVAL_US));
        model.run(1_999 * MS);
        assert_eq!(model.sim.view().lifecycle, SessionLifecycle::Stopping);
        assert!(!wakes_for_a_probe, "the timer of the probe is gone");
        assert_eq!(requests(&model.sim), [], "while it stops");
        assert_eq!(model.sim.state.stream_reconnect(), None);
        model.run(60_000 * MS);
        assert_eq!(model.sim.view().lifecycle, SessionLifecycle::Stopped);
        assert_eq!(requests(&model.sim), [], "afterwards");
        assert_eq!(next_deadline(&model.sim.state), None, "no timer is left");
        assert!(!model.sim.is_open());
    }
}

/// A stop that arrives late: the probe that was due before it is not requested any more,
/// because the receiver stops in the same transition. (Until P1B-3 S2 the request came
/// before the stop, so an executor would have sent it through a receiver that stops.)
#[test]
fn a_late_stop_has_no_probe_after_it() {
    let sim = by_hand(E1_ON_REQUEST);
    let stop = Event::User {
        session_id: sim.session,
        event: UserEvent::Stop,
    };
    let result = reduce(&sim.state, stop, sim.now + 700 * MS);
    let count = |find: fn(&Effect) -> bool| result.effects.iter().filter(|e| find(e)).count();
    assert_eq!(count(|e| matches!(e, Effect::StopReceiver { .. })), 1);
    assert_eq!(count(|e| matches!(e, Effect::SendProbe { .. })), 0);
}

// --- Time -------------------------------------------------------------------------

/// The loop wakes up after a long time. It gets one request and not one for each
/// interval, and the result is the same as with a punctual loop. After 2,000 ms the
/// stream needs a reconnect, so it gets none (CR-14).
#[test]
fn a_long_jump_requests_one_probe() {
    for support in [E1_ON_REQUEST, BOTH] {
        let sim = by_hand(support);
        for (jump, requests) in [
            (600 * MS, 1),
            (1_900 * MS, 1),
            (60_000 * MS, 0),
            (86_400_000 * MS, 0),
            (u64::MAX - sim.now, 0),
        ] {
            let late = reduce(&sim.state, Event::Tick, sim.now + jump);
            let probes = |e: &&Effect| matches!(e, Effect::SendProbe { .. });
            assert_eq!(late.effects.iter().filter(probes).count(), requests);
            assert_eq!(late.next.evidence_view().is_some(), requests == 1, "{jump}");
            assert!(late.effects.len() <= MAX_EFFECTS);
            let receivers = |e: &&Effect| matches!(e, Effect::StartReceiver { .. });
            let starts = late.effects.iter().filter(receivers).count();
            assert_eq!(starts, 1 - requests, "one, however long it was");
            assert_eq!(late.next.automatic_starts(Subsystem::Stream), starts as u64);
            let mut punctual = sim.clone();
            let mut wakes = 0;
            while let Some(at) = next_deadline(&punctual.state).filter(|at| *at <= sim.now + jump) {
                punctual.now = at;
                punctual.step(Event::Tick);
                wakes += 1;
                assert!(wakes < 100, "the deadlines end");
            }
            punctual.now = sim.now + jump;
            punctual.step(Event::Tick);
            if starts == 0 {
                assert_eq!(late.next, punctual.state, "{jump}");
            } else {
                // The punctual one started long ago, and waits for the user by now.
                assert_eq!(punctual.receiver_starts(), [sim.now + STREAM_RECONNECT_US]);
            }
        }
    }
}

/// A stall while the world goes on. The burst of old answers opens nothing.
#[test]
fn a_stalled_loop_reads_a_burst_and_stays_closed() {
    for stall in [260, 700, 1_300] {
        let mut model = open(E1_ON_REQUEST);
        while model.probes.last().is_none_or(|p| p.answered_us.is_some()) {
            model.run(MS);
        }
        model.stall(stall * MS);
        let probes = |e: &Effect| matches!(e, Effect::SendProbe { .. });
        let before = model.sim.count(probes);
        model.settle();
        assert_eq!(model.sim.count(probes), before, "nothing is caught up");
        let view = view(&model.sim);
        assert!(view.evidence_us <= model.now);
        assert!(!model.sim.is_open(), "{stall}");
        model.run(2_500 * MS);
        assert!(model.sim.is_open(), "{stall}: {:?}", model.sim.causes());
    }

    // A loop that stood still for longer finds only evidence that is 2,000 ms old. Its
    // deadlines come before the events that wait.
    let mut model = open(E1_ON_REQUEST);
    while model.probes.last().is_none_or(|p| p.answered_us.is_some()) {
        model.run(MS);
    }
    model.stall(1_900 * MS);
    model.settle();
    assert!(model.sim.reconnects(Subsystem::Stream));
    assert_eq!(model.sim.state.evidence_view(), None);
}

#[test]
fn repeated_ticks_do_nothing() {
    let mut sim = by_hand(E1_ON_REQUEST);
    for step in 0..60 {
        sim.wait(50 * MS + step);
        let once = sim.state.clone();
        for _ in 0..5 {
            assert_eq!(sim.step(Event::Tick), []);
            assert_eq!(sim.state, once);
        }
        assert!(next_deadline(&sim.state).is_none_or(|at| at > sim.now));
    }
}

/// Four deadlines at one moment: the next probe, the slow probe, the settled geometry
/// and the waiting frame.
#[test]
fn several_deadlines_at_the_same_moment_give_one_result() {
    let mut sim = by_hand(E1_ON_REQUEST);
    let start = sim.now;
    wait_until(&mut sim, start + 500 * MS);
    let id = view(&sim).requested_probe.expect("requested");
    sent(&mut sim, id, start + 500 * MS);
    wait_until(&mut sim, start + 700 * MS);
    sim.clear();
    let waiting = PipelineReport {
        undecoded_since_us: Some(start + 500 * MS),
        ..healthy()
    };
    report(&mut sim, waiting);
    sim.ui(UiEvent::DpiChanged(dpi(144))); // Settles after 50 ms.
    let released = sim.releases();
    let at = start + 750 * MS;
    wait_until(&mut sim, at - 1);
    assert!(!sim.has(ClosingCause::StreamStale));
    assert_eq!(next_deadline(&sim.state), Some(at));
    sim.wait(1);
    assert!(sim.has(ClosingCause::StreamStale));
    assert!(sim.has(ClosingCause::GeometryPending));
    assert_eq!(
        sim.state.pipeline_fault(),
        Some(PipelineFault::DecoderBacklog)
    );
    assert_eq!(sim.releases(), released, "input was closed already");
    assert!(next_deadline(&sim.state).is_some_and(|next| next > at));
}

#[test]
fn the_end_of_the_clock_extends_nothing() {
    for before_the_end in [0, 1, 250 * MS, 999 * MS] {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.support = E1_ON_REQUEST;
        sim.now = u64::MAX - 3_000 * MS - before_the_end;
        sim.verify(support::ALL_VERIFIED);
        sim.start(Some(target()));
        sim.connect_sender(None);
        sim.pipeline(PipelineHealth::Healthy);
        sim.frame();
        for _ in 0..5 {
            serve(&mut sim, 0);
            sim.wait(PROBE_INTERVAL_US);
        }
        sim.confirm();
        assert!(sim.is_open());
        sim.clear();
        // The last probes leave where their limits do not fit into the clock.
        let requested = |sim: &Sim| sim.state.evidence_view().and_then(|v| v.requested_probe);
        while let Some(id) = requested(&sim) {
            let now = sim.now;
            sent(&mut sim, id, now);
            let step = PROBE_INTERVAL_US.min(u64::MAX - sim.now);
            sim.wait(step);
        }
        assert!(requests(&sim).len() <= 3, "{:?}", requests(&sim));
        sim.wait(u64::MAX - sim.now);
        assert_eq!(sim.now, u64::MAX);
        assert_eq!(next_deadline(&sim.state), None);
        assert!(!sim.is_open(), "unanswered probes at the end of the clock");
        assert!(!sim.state.has_recent_evidence(u64::MAX));
        let once = sim.state.clone();
        sim.step(Event::Tick);
        assert_eq!(sim.state, once);
    }
}

/// A limit that lies after the end of the clock applies at its end. The evidence is
/// only 100 ms old there, but nobody could ever see it time out.
#[test]
fn the_last_moment_of_the_clock_accepts_no_evidence() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E1_ON_REQUEST;
    sim.now = u64::MAX - 100 * MS - 2 * PROBE_INTERVAL_US;
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    serve(&mut sim, 0);
    sim.wait(PROBE_INTERVAL_US);
    serve(&mut sim, 0);
    sim.wait(PROBE_INTERVAL_US);
    serve(&mut sim, 0);
    sim.frame();
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.wait(100 * MS - 1);
    assert!(sim.is_open());
    assert!(sim.state.has_recent_evidence(sim.now));
    assert_eq!(next_deadline(&sim.state), Some(u64::MAX));
    assert!(!sim.state.has_recent_evidence(u64::MAX));

    // Each of the two alone: without the frame, and without the probe.
    let mut only_probe = sim.clone();
    only_probe.stream(StreamEvent::FramesMissing);
    assert!(only_probe.state.has_recent_evidence(only_probe.now));
    assert!(!only_probe.state.has_recent_evidence(u64::MAX));

    sim.wait(1);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    assert_eq!(next_deadline(&sim.state), None);
}

#[test]
fn the_probe_counter_ends_without_reuse() {
    for remaining in 0..3 {
        let mut model = open(E1_ON_REQUEST);
        model.sim.state = model
            .sim
            .state
            .clone()
            .with_remaining(TestCounter::ProbeId, remaining);
        model.run(20_000 * MS);
        let ids: Vec<u64> = requests(&model.sim).iter().map(|(_, id)| *id).collect();
        assert_eq!(ids.len() as u64, remaining);
        assert!(ids
            .iter()
            .rev()
            .copied()
            .eq((0..remaining).map(|n| u64::MAX - n)));
        assert!(!model.sim.is_open());
        assert_eq!(model.sim.view().control.state, ControlState::Failed);
        let refused = model.sim.accepts(None, motion());
        assert!(refused.is_err());
        let eligibility = model.sim.view().control.stream_eligibility;
        assert_eq!(eligibility, StreamEligibility::Closed);
    }
}
