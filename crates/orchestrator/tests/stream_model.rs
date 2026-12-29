//! The contracts of ADR-0002 that need a stream over time (P1B-3, step S1). An iPhone,
//! a network and a PC in virtual time, which is no evidence for real timing.

#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use mirrorbridge_contracts::{
    ControlState, CoordinateMode, DisplayAvailability, InputGate, StreamEligibility, StreamState,
};
use mirrorbridge_orchestrator::{
    ClosingCause, Effect, Event, EvidenceSupport, PipelineFault, PipelineHealth, StreamEvent,
    Subsystem, TransportEvidence,
};
use stream_model::{Fate, Model, DECODE, PRESENT, SEND, TRANSIT};
use support::{motion, Sim, BOTH, E1_ON_REQUEST, E2, MS, NO_EVIDENCE};

fn open(support: EvidenceSupport) -> Model {
    let mut model = Model::open(Sim::new(CoordinateMode::Relative), support);
    model.clear();
    model
}

/// Nothing happened to the control connection.
fn assert_control_untouched(model: &Model, epoch: u64) {
    assert_eq!(model.sim.view().control.state, ControlState::Ready);
    assert_eq!(model.sim.control_epoch(), epoch);
    assert_eq!(model.sim.connects(), 0);
    let disconnects = |e: &Effect| matches!(e, Effect::Disconnect { .. });
    assert_eq!(model.sim.count(disconnects), 0);
    assert_eq!(model.sim.state.needed_attempt(Subsystem::Control), None);
}

/// Runs until the last probe was sent at least this long ago.
fn after_the_last_probe(model: &mut Model, age: u64) -> u64 {
    let known = model.probes.len();
    while model.probes.len() == known || model.probes.last().is_some_and(|p| p.sent_us.is_none()) {
        model.run(MS);
    }
    let sent = model.probes.last().and_then(|p| p.sent_us).expect("sent");
    model.run_until(sent + age);
    sent
}

#[test]
fn rt_02_01_a_static_picture_with_answered_probes_stays_live() {
    for support in [E1_ON_REQUEST, BOTH, E2] {
        let mut model = open(support);
        let epoch = model.sim.stream_epoch();
        let shown = model.frames.len();
        let start = model.now;
        for _ in 0..1_000 {
            model.run(10 * MS);
            let view = model.sim.view();
            assert_eq!(view.control.stream_eligibility, StreamEligibility::Full);
            assert_eq!(view.presentation.stream, StreamState::Live);
            assert_eq!(view.presentation.display, DisplayAvailability::Showing);
            assert!(model.sim.is_open(), "{:?}", model.sim.causes());
        }
        assert_eq!(model.now - start, 10_000 * MS);
        assert_eq!(model.frames.len(), shown, "a static picture sends no frame");
        assert!(!model.conditions().fresh, "and is not fresh");
        assert_eq!(model.sim.stream_epoch(), epoch);
        assert_eq!(model.sim.state.stream_reconnect(), None);
        if support.probe_answers {
            // One probe every 500 ms and the millisecond until it leaves.
            assert_eq!(model.probes.len(), 20);
            assert!(model.probes[..19].iter().all(|p| p.answered_us.is_some()));
        } else {
            assert!(model.probes.is_empty());
        }
        let checks = |e: &Effect| matches!(e, Effect::ReadState { .. });
        assert_eq!(model.sim.count(checks), 10, "a heartbeat every second");
        let others = |e: &Effect| !matches!(e, Effect::SendProbe { .. } | Effect::ReadState { .. });
        assert_eq!(model.sim.count(others), 0, "nothing but these");
    }
}

/// Closing in time, and one reconnect that starts exactly 2,000 ms after the newest evidence.
/// Nobody answers it, so after 5,000 ms more the receiver waits for the user (ADR-0027).
#[test]
fn rt_02_02_a_cut_connection_closes_in_time_and_needs_one_reconnect() {
    for (support, budget) in [
        (E1_ON_REQUEST, 850 * MS),
        (BOTH, 850 * MS),
        (E2, 1_100 * MS),
    ] {
        // The cut comes at any time between two probes. An ideal loop wakes up at each
        // deadline. A loop that wakes up only every 100 ms also asks for the probe up to
        // 100 ms later, and ADR-0002, point 8 adds such a delay to the budget.
        for offset in (0..500).step_by(7) {
            for wakes_every in [None, Some(100 * MS)] {
                let mut model = open(support);
                let control = model.sim.control_epoch();
                model.run(offset * MS);
                model.cut();
                let cut = model.now;
                model.clear();
                model.wakes_every = wakes_every;
                // Nothing that the iPhone sent arrives later than that.
                model.run_until((cut / (100 * MS) + 10) * 100 * MS);
                let evidence = model.evidence_us();
                model.run_until((cut / (100 * MS) + 40) * 100 * MS);

                let closed = model.closed_after(cut).expect("closed");
                let ideal = wakes_every.is_none();
                let budget = if ideal { budget } else { budget + 100 * MS };
                assert!(
                    closed - cut <= budget,
                    "{support:?}: {} us after the cut at {offset} ms",
                    closed - cut
                );
                let starts = model.stream_starts();
                assert_eq!(starts.len(), 1, "{support:?} {offset}");
                // A slow loop looks later, and the first look at 2,000 ms starts it.
                let late = if ideal { 0 } else { 100 * MS };
                let after = starts[0] - evidence;
                assert!((2_000 * MS..=2_000 * MS + late).contains(&after), "{after}");
                assert!(evidence <= cut, "the newest evidence is from before");
                assert!(cut - evidence <= 620 * MS + SEND, "{}", cut - evidence);

                // Later nothing starts a second time.
                model.run(20_000 * MS);
                assert_eq!(model.stream_starts(), starts);
                assert_eq!(
                    model.sim.view().presentation.stream,
                    StreamState::Discovering
                );
                assert_control_untouched(&model, control);
            }
        }
    }
}

/// The delay before the first attempt (ADR-0006, 400 to 600 ms) counts from the
/// failure, so it has passed when the reconnect is needed. Were it added to the 2,000 ms
/// instead, the start would come too late.
#[test]
fn rt_02_02_the_first_delay_does_not_move_the_start() {
    // The seeds give delays between 400 and 600 ms.
    for seed in 0..50 {
        for support in [E1_ON_REQUEST, E2] {
            let mut sim = Sim::new(CoordinateMode::Relative);
            sim.retry_seed = seed;
            let mut model = Model::open(sim, support);
            model.run(33 * MS);
            model.cut();
            let evidence = model.evidence_us();
            model.clear();
            model.run(30_000 * MS);
            assert_eq!(model.stream_starts(), [evidence + 2_000 * MS]);
            assert_eq!(model.sim.state.automatic_starts(Subsystem::Stream), 1);
        }
    }
}

#[test]
fn rt_02_03_a_decoder_without_progress_closes_input_although_probes_are_answered() {
    for wakes_every in [None, Some(100 * MS)] {
        let mut model = open(E1_ON_REQUEST);
        let control = model.sim.control_epoch();
        model.decoder_stuck = true;
        model.send_frame();
        let received = model.now + TRANSIT;
        model.wakes_every = wakes_every;
        model.run_until(received + 250 * MS - 1);
        assert!(model.sim.is_open(), "249.999 ms");
        model.run(100 * MS);
        let closed = model.closed_after(received).expect("closed");
        let evaluation = wakes_every.unwrap_or(0);
        assert!((received + 250 * MS..=received + 250 * MS + evaluation).contains(&closed));

        let conditions = model.conditions();
        assert_eq!(conditions.transport, TransportEvidence::Alive);
        assert_eq!(conditions.pipeline, PipelineHealth::Impaired);
        let fault = model.sim.state.pipeline_fault();
        assert_eq!(fault, Some(PipelineFault::DecoderBacklog));
        model.run(1_500 * MS);
        assert_eq!(model.sim.gate(), InputGate::StreamStale);
        let answered = model.probes.iter().filter(|p| p.answered_us.is_some());
        assert!(answered.count() >= 2, "the iPhone still answers");
        assert_control_untouched(&model, control);
    }
}

/// One of the five faults of RT-02-04.
struct Case {
    name: &'static str,
    cause: fn(&mut Model),
    /// From the cause to the closing.
    closes_after: u64,
    fault: PipelineFault,
    recovery: Recovery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recovery {
    Decoder,
    Renderer,
    Stream,
}

#[test]
fn rt_02_04_each_fault_of_the_pipeline_rebuilds_the_right_part() {
    let cases = [
        Case {
            name: "partly received frame",
            cause: |model| {
                model.send_frame();
                model.run(TRANSIT / 2);
                // The rest of the frame never comes, but the iPhone still answers.
                model.lose_the_rest();
            },
            closes_after: 250 * MS,
            fault: PipelineFault::PartialFrame,
            recovery: Recovery::Stream,
        },
        Case {
            name: "decoder backlog",
            cause: |model| {
                model.decoder_stuck = true;
                model.send_frame();
            },
            closes_after: TRANSIT + 250 * MS,
            fault: PipelineFault::DecoderBacklog,
            recovery: Recovery::Decoder,
        },
        Case {
            name: "decoder failure",
            cause: Model::fail_decoder,
            closes_after: 0,
            fault: PipelineFault::DecoderFailed,
            recovery: Recovery::Decoder,
        },
        Case {
            name: "renderer stalled",
            cause: |model| {
                model.renderer_stuck = true;
                model.send_frame();
            },
            closes_after: TRANSIT + DECODE + 250 * MS,
            fault: PipelineFault::RendererStalled,
            recovery: Recovery::Renderer,
        },
        Case {
            name: "sequence gap",
            cause: Model::lose_frames,
            closes_after: 0,
            fault: PipelineFault::MissingFrames,
            recovery: Recovery::Stream,
        },
    ];
    for case in cases {
        let name = case.name;
        let mut model = open(E1_ON_REQUEST);
        let (control, stream) = (model.sim.control_epoch(), model.sim.stream_epoch());
        let start = model.now;
        (case.cause)(&mut model);
        let closes = start + case.closes_after;
        if case.closes_after > 0 {
            model.run_until(closes - 1);
            assert!(model.sim.is_open(), "{name}: 1 us before");
        }
        model.run_until(closes);
        let view = model.sim.view();
        assert_eq!(model.sim.gate(), InputGate::StreamStale, "{name}");
        assert_eq!(view.control.stream_eligibility, StreamEligibility::Closed);
        assert_eq!(view.presentation.stream, StreamState::Stalled, "{name}");
        assert_eq!(view.presentation.display, DisplayAvailability::ShowingOld);
        assert_eq!(model.sim.state.pipeline_fault(), Some(case.fault), "{name}");
        assert_eq!(model.conditions().transport, TransportEvidence::Alive);

        // The recovery starts 2,000 ms later, and only for the right part.
        let recoveries = |model: &Model| {
            let mut found = Vec::new();
            for (_, effect) in &model.sim.log {
                match effect {
                    Effect::RebuildDecoder { .. } => found.push(Recovery::Decoder),
                    Effect::RebuildRenderer { .. } => found.push(Recovery::Renderer),
                    _ => {}
                }
            }
            if model.sim.reconnects(Subsystem::Stream) {
                found.push(Recovery::Stream);
            }
            found
        };
        model.run_until(closes + 2_000 * MS - 1);
        assert_eq!(recoveries(&model), [], "{name}: 1 us before");
        model.run(1);
        assert_eq!(recoveries(&model), [case.recovery], "{name}");
        if case.recovery != Recovery::Stream {
            assert_eq!(model.conditions().transport, TransportEvidence::Alive);
        }
        assert_control_untouched(&model, control);

        // The recovery works, and nothing else was rebuilt.
        if case.recovery == Recovery::Stream {
            assert_eq!(model.stream_starts(), [closes + 2_000 * MS], "{name}");
            assert_eq!(model.sim.state.automatic_starts(Subsystem::Stream), 1);
        }
        model.run(200 * MS);
        model.send_frame();
        model.run(1_500 * MS);
        assert!(model.sim.is_open(), "{name}: {:?}", model.sim.causes());
        let rebuilt = model.sim.stream_epoch() != stream;
        assert_eq!(rebuilt, case.recovery == Recovery::Stream, "{name}");
        let parts = |e: &Effect| {
            matches!(
                e,
                Effect::RebuildDecoder { .. } | Effect::RebuildRenderer { .. }
            )
        };
        let expected = usize::from(case.recovery != Recovery::Stream);
        assert_eq!(model.sim.count(parts), expected, "{name}: once");
        assert_control_untouched(&model, control);
    }
}

/// Three answers that must not open the gate or keep it open. ADR-0011, option 1.
#[test]
fn rt_02_06_an_answer_from_before_the_closure_from_an_old_epoch_or_too_late_opens_nothing() {
    // From before the closure: fast, but the pipeline failed after it was sent.
    let mut model = open(E1_ON_REQUEST);
    model.latency = 100 * MS;
    after_the_last_probe(&mut model, 50 * MS);
    model.sim.pipeline(PipelineHealth::Impaired);
    model.sim.pipeline(PipelineHealth::Healthy);
    model.send_frame();
    let closed = model.now;
    let crossing = model.probes.last().expect("on its way").id;
    model.run(400 * MS);
    let answered = |model: &Model, id| {
        let probe = model.probes.iter().find(|p| p.id == id);
        probe.and_then(|p| p.answered_us)
    };
    assert!(answered(&model, crossing).is_some_and(|at| at > closed));
    let fast = |model: &Model| model.sim.state.evidence_view().expect("live").fast_probes;
    assert_eq!(fast(&model), Some(0), "no step towards the reopening");
    assert_eq!(model.sim.gate(), InputGate::StreamStale);
    model.run(1_200 * MS);
    let opened = model.opened_after(closed).expect("open again");
    let after = model
        .probes
        .iter()
        .filter(|p| p.sent_us.is_some_and(|at| at > closed));
    let second = after.filter_map(|p| p.answered_us).nth(1);
    assert_eq!(Some(opened), second, "with the second answer after it");

    // Later than 1,000 ms: it neither opens input nor keeps it open.
    for latency in [1_000 * MS, 1_001 * MS, 1_400 * MS] {
        let mut model = open(E1_ON_REQUEST);
        after_the_last_probe(&mut model, 100 * MS);
        model.fates = [Fate::Answered(latency)].into();
        model.latency = u64::from(u32::MAX) * MS; // The later ones never.
        let sent = after_the_last_probe(&mut model, 250 * MS - 1);
        assert!(model.sim.is_open());
        model.run(1);
        assert_eq!(model.sim.gate(), InputGate::StreamStale, "250 ms");
        model.run_until(sent + latency);
        assert_eq!(model.evidence_us(), sent, "it counts from its sending");
        assert_eq!(model.conditions().transport, TransportEvidence::Dead);
        assert_eq!(fast(&model), Some(0));
        assert!(!model.sim.state.has_recent_evidence(model.now));
        model.run_until(sent + 2_000 * MS - 1);
        assert_eq!(model.sim.state.stream_reconnect(), None, "{latency}");
        model.run(1);
        assert!(model.sim.reconnects(Subsystem::Stream));
        assert_eq!(model.opened_after(sent), None);
    }

    // From an old epoch: the answer arrives after the reconnect, while input is closed.
    let mut model = open(E1_ON_REQUEST);
    after_the_last_probe(&mut model, 100 * MS);
    model.fates = [Fate::Answered(170 * MS)].into();
    let sent = after_the_last_probe(&mut model, 10 * MS);
    let old = *model.probes.last().expect("on its way");
    model.sim.stream(StreamEvent::TransportClosed);
    model.settle();
    model.run_until(sent + 170 * MS - 1);
    assert_ne!(model.sim.stream_epoch(), old.epoch);
    assert_eq!(fast(&model), Some(1), "one answer of the new epoch");
    let (before, stale) = (model.sim.state.clone(), model.sim.state.counters().stale);
    model.sim.send(Event::Stream {
        session_id: model.sim.session,
        stream_epoch: old.epoch,
        event: StreamEvent::ProbeAnswered { probe_id: old.id },
    });
    assert!(model.sim.state.same_core(&before), "nothing changed");
    assert_eq!(model.sim.state.counters().stale, stale + 1);
}

#[test]
fn rt_02_08_a_static_screen_without_any_evidence_stays_closed_without_a_reconnect() {
    let mut model = open(NO_EVIDENCE);
    model.frame_interval = None;
    model.run(260 * MS + TRANSIT + DECODE + PRESENT);
    let epoch = model.sim.stream_epoch();
    let attempts = model.sim.state.automatic_starts(Subsystem::Stream);
    model.clear();
    for _ in 0..600 {
        model.run(100 * MS);
        let view = model.sim.view();
        assert_eq!(view.control.stream_eligibility, StreamEligibility::Closed);
        assert_eq!(view.presentation.stream, StreamState::Stalled);
        assert_eq!(view.presentation.display, DisplayAvailability::ShowingOld);
        // The reason: nothing proves the connection, and the picture is old.
        assert_eq!(view.control.gate, InputGate::StreamStale);
        assert_eq!(
            model.sim.causes().iter().collect::<Vec<_>>(),
            [ClosingCause::StreamStale]
        );
        let conditions = model.conditions();
        assert_eq!(conditions.transport, TransportEvidence::Unknown);
        assert!(!conditions.provides_evidence && !conditions.fresh);
        assert_eq!(conditions.pipeline, PipelineHealth::Healthy);
        assert_eq!(model.sim.state.pipeline_fault(), None, "nothing is broken");
        assert_eq!(model.sim.state.stream_reconnect(), None);
    }
    let others = |e: &Effect| !matches!(e, Effect::ReadState { .. });
    assert_eq!(model.sim.count(others), 0, "{:?}", model.sim.log);
    assert_eq!(model.sim.stream_epoch(), epoch);
    assert_eq!(
        model.sim.state.automatic_starts(Subsystem::Stream),
        attempts
    );
}

#[test]
fn rt_02_10_missing_frames_need_a_new_complete_frame_and_not_only_answers() {
    let mut model = open(E1_ON_REQUEST);
    // An interruption loses frames and answers for 600 ms.
    model.cut();
    model.run(600 * MS);
    model.connected = true;
    model.lose_frames();
    let back = model.now;
    model.run(1_900 * MS);
    let answered = model.probes.iter().filter(|p| p.answered_us > Some(back));
    assert!(answered.count() >= 3);
    assert_eq!(model.conditions().transport, TransportEvidence::Alive);
    assert_eq!(model.conditions().frame_valid, Some(false));
    assert_eq!(model.sim.gate(), InputGate::StreamStale);

    // A frame that needs the missing ones is not valid either.
    let mut dependent = model.sim.next_frame();
    dependent.random_access = false;
    model.sim.present_frame(dependent);
    assert_eq!(model.sim.gate(), InputGate::StreamStale);

    model.send_frame();
    let presented = model.now + TRANSIT + DECODE + PRESENT;
    model.run_until(presented - 1);
    assert_eq!(model.sim.gate(), InputGate::StreamStale, "not shown yet");
    model.run(1);
    assert!(model.sim.is_open(), "{:?}", model.sim.causes());
}

#[test]
fn rt_02_11_three_seconds_of_latency_close_input_without_a_reconnect() {
    let mut model = open(E1_ON_REQUEST);
    model.frame_interval = Some(100 * MS); // All frames are complete.
    model.run(200 * MS);
    let epoch = model.sim.stream_epoch();
    let first = after_the_last_probe(&mut model, 100 * MS);
    model.latency = 300 * MS;
    let slow_from = first + 500 * MS + SEND + 250 * MS;
    model.run_until(slow_from - 1);
    assert!(model.sim.is_open());
    model.run(1);
    let end = slow_from - 250 * MS + 3_000 * MS;
    while model.now < end {
        assert_eq!(model.conditions().transport, TransportEvidence::Slow);
        assert_eq!(model.sim.gate(), InputGate::StreamStale);
        assert_eq!(model.sim.state.stream_reconnect(), None);
        model.run(10 * MS);
    }
    model.latency = 20 * MS;
    let restored = model.now;
    model.run(2_000 * MS);
    let opened = model.opened_after(restored).expect("open again");
    let fast = model
        .probes
        .iter()
        .filter(|p| p.sent_us > Some(restored) && p.answered_us.is_some());
    let second = fast.filter_map(|p| p.answered_us).nth(1);
    assert_eq!(Some(opened), second, "with the second fast answer");
    assert_eq!(model.sim.stream_epoch(), epoch);
    assert_eq!(model.stream_starts(), []);
}

/// The reducer's part: when input opens after the connection was dead, and that a new
/// command is then admitted. `mock_backend.rs` performs the tap.
#[test]
fn rt_02_22_after_a_dead_connection_input_opens_with_the_second_answer() {
    let mut model = open(E1_ON_REQUEST);
    after_the_last_probe(&mut model, 100 * MS);
    let evidence = model.evidence_us();
    model.cut();
    model.run_until(evidence + 1_000 * MS);
    assert_eq!(model.conditions().transport, TransportEvidence::Dead);
    let before = model.sim.envelope(None, motion());
    model.connected = true;
    let restored = model.now;
    let answers = |model: &Model| -> Vec<u64> {
        let after = model.probes.iter().filter(|p| p.sent_us > Some(restored));
        after.filter_map(|p| p.answered_us).collect()
    };
    while answers(&model).is_empty() {
        model.run(MS);
    }
    assert_eq!(model.conditions().transport, TransportEvidence::Alive);
    assert_eq!(model.sim.gate(), InputGate::StreamStale, "one answer");
    while answers(&model).len() < 2 {
        assert_eq!(model.sim.gate(), InputGate::StreamStale);
        model.run(MS);
    }
    assert!(model.sim.is_open(), "{:?}", model.sim.causes());
    assert!(model.sim.state.has_recent_evidence(model.now));
    assert!(model.sim.admit(&before).is_err(), "created before");
    assert_eq!(model.sim.accepts(None, motion()), Ok(()));
    assert_eq!(model.sim.state.automatic_starts(Subsystem::Stream), 0);
}

/// This documents a limit. The stream of an iPhone whose encoder stopped is the same as
/// a static picture, so nothing here can notice it. Only test M4 can show what a real
/// iPhone does `[VERIFY_ON_DEVICE]`.
#[test]
fn rt_02_23_a_stopped_encoder_looks_like_a_static_picture() {
    let play = |change: fn(&mut Model)| {
        let mut model = open(E1_ON_REQUEST);
        model.frame_interval = Some(50 * MS);
        model.run(500 * MS);
        change(&mut model);
        model.run(TRANSIT + DECODE + PRESENT);
        model.clear();
        model.run(10_000 * MS);
        model
    };
    let static_picture = play(|model| model.frame_interval = None);
    let stopped = play(|model| model.encoder_stopped = true);
    assert!(
        stopped.frame_interval.is_some(),
        "the picture still changes"
    );
    assert_eq!(static_picture.sim.state, stopped.sim.state);
    assert_eq!(static_picture.sim.log, stopped.sim.log);
    let view = stopped.sim.view();
    assert_eq!(view.control.stream_eligibility, StreamEligibility::Full);
    assert_eq!(view.presentation.stream, StreamState::Live);
    assert!(stopped.sim.is_open(), "the known limit");
    assert_eq!(stopped.sim.state.pipeline_fault(), None);
    assert_eq!(stopped.sim.state.stream_reconnect(), None);
}
