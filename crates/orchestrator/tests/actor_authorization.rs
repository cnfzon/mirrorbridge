//! What a command needs at the moment in which the backend is called (ADR-0002, point 6).
//!
//! The reducer decides, and then time passes before the actor calls `execute`: the thread can
//! be paused, and a port can be slow. So the actor checks again, and most of all whether the
//! evidence is still recent (CR-15). Every test here goes through the real actor, reducer,
//! dispatch and executor down to the mock. The pause is injected in virtual time.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    Clock, CommandEnvelope, CommandIdentity, Contact, ControlCommand, CoordinateMode, Delivery,
    ErrorKind, Phase, StreamEligibility,
};
use mirrorbridge_control::mock::{Fault, TraceStep};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, Effect, Event, EvidenceSupport, OrientationRecords,
    PipelineHealth, Refusal, StreamEvent, UiEvent, UserEvent, TAP_TTL_US, TEXT_TTL_US,
};
use rig::{Method, Point, Rig, Shared};
use support::{
    button, dpi, key, motion, scroll, tap, ALL_VERIFIED, BOTH, CENTER, E1, E1_ON_REQUEST, E2, MS,
    NO_EVIDENCE, SESSION, VERSIONS,
};

const GESTURE: u64 = 7;

trait Kind {
    fn ttl(&self) -> u64;
    fn is_press(&self) -> bool;
}

impl Kind for ControlCommand {
    fn ttl(&self) -> u64 {
        match self {
            Self::Text { .. } | Self::ClipboardRead | Self::ClipboardWrite { .. } => TEXT_TTL_US,
            _ => TAP_TTL_US,
        }
    }

    /// Something stays pressed after it.
    fn is_press(&self) -> bool {
        matches!(
            self,
            Self::PointerButton { pressed: true, .. }
                | Self::Key { pressed: true, .. }
                | Self::Touch { .. }
        )
    }
}

/// The steps of a finger.
fn touch(phase: Phase) -> ControlCommand {
    let contact = Contact {
        id: 0,
        point: CENTER,
        phase,
        offset_ms: 0,
    };
    ControlCommand::Touch {
        gesture_id: GESTURE,
        contact,
    }
}

/// Every command that starts a new effect, with the gesture that it needs.
fn new_effects() -> Vec<(Option<u64>, ControlCommand)> {
    let step = |phase, offset_ms| Contact {
        id: 0,
        point: CENTER,
        phase,
        offset_ms,
    };
    vec![
        (None, tap()),
        (Some(GESTURE), button(true)),
        (None, key(true)),
        (
            None,
            ControlCommand::Text {
                text: "synthetic".into(),
            },
        ),
        (
            Some(GESTURE),
            ControlCommand::Swipe {
                from: CENTER,
                to: CENTER,
                duration_ms: 20,
            },
        ),
        (
            Some(GESTURE),
            ControlCommand::LongPress {
                at: CENTER,
                duration_ms: 20,
            },
        ),
        (
            Some(GESTURE),
            ControlCommand::MultiTouch {
                contacts: vec![step(Phase::Down, 0), step(Phase::Up, 20)],
            },
        ),
        (Some(GESTURE), touch(Phase::Down)),
        (None, scroll(Some(CENTER))),
        (None, ControlCommand::ClipboardRead),
        (
            None,
            ControlCommand::ClipboardWrite {
                text: "synthetic".into(),
            },
        ),
    ]
}

/// Input is open, the screen is still, and the newest evidence has the time `rig.now()`: a
/// probe that was sent now and answered after `latency`, a periodic message, or a frame.
fn quiet(support: EvidenceSupport, latency: u64) -> (Rig, u64) {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    rig.support = support;
    rig.stage().probe_latency = Some(10 * MS);
    rig.send(Event::VersionsChanged(Some(VERSIONS)));
    let records = OrientationRecords::for_test(VERSIONS, ALL_VERIFIED);
    rig.send(Event::RecordsChanged(Some(records)));
    rig.start();
    rig.go_live();
    let mut probe = 1_000_000;
    for _ in 0..12 {
        prove(&mut rig, &mut probe, 10 * MS);
        rig.run(90 * MS);
    }
    rig.confirm();
    prove(&mut rig, &mut probe, 10 * MS);
    rig.run(90 * MS);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    rig.clear();
    // The picture gets old, if anything else proves that the phone is there.
    let mut sent = rig.now();
    if support.probe_answers && support.probes_on_request {
        rig.stage().probe_latency = Some(latency);
        while !is_probed(&rig) {
            rig.run(MS);
        }
        sent = rig.now();
    } else {
        if support != NO_EVIDENCE {
            for _ in 0..4 {
                rig.run(90 * MS);
                sent = rig.now();
                prove(&mut rig, &mut probe, latency);
            }
        } else {
            rig.frame();
        }
        rig.settle();
    }
    rig.stage().probe_latency = None;
    rig.run_until(sent + latency);
    rig.clear();
    (rig, sent)
}

/// What a receiver delivers that nobody has to ask.
fn prove(rig: &mut Rig, probe_id: &mut u64, latency: u64) {
    if rig.support.periodic_messages {
        let received_us = rig.now();
        rig.stream(StreamEvent::PeriodicMessage { received_us });
    } else if rig.support == E1 {
        *probe_id += 1;
        let (probe_id, sent_us) = (*probe_id, rig.now());
        rig.stream(StreamEvent::ProbeSent { probe_id, sent_us });
        rig.run(latency);
        rig.stream(StreamEvent::ProbeAnswered { probe_id });
    } else if rig.support == NO_EVIDENCE {
        rig.frame();
    }
    rig.settle();
}

fn is_probed(rig: &Rig) -> bool {
    let is_probe = |(_, effect): &(u64, Effect)| matches!(effect, Effect::SendProbe { .. });
    rig.stage().performed.iter().any(is_probe)
}

/// After the reducer dispatched a command, and before anything else happens, the time is
/// `until`.
fn pause_after_dispatch(rig: &Rig, until: u64) {
    let clock = rig.clock.clone();
    rig.stage().hook = Some(Box::new(move |point, shared: &Shared| {
        let is_dispatched = {
            let stage = shared.lock().expect("no panic");
            let mut results = stage.state.results().iter();
            results.any(|result| matches!(result.outcome, CommandOutcome::Dispatched(_)))
        };
        if point == Point::Transitioned && is_dispatched {
            clock.advance_to(until);
        }
    }));
}

/// What became of one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fate {
    dispatched: Option<CommandIdentity>,
    executed_us: Option<u64>,
    delivery: Option<Delivery>,
}

/// The window created the command at `created`, the reducer dispatches it at `decided`, and
/// the actor is then paused until `resumed`.
fn send(
    rig: &mut Rig,
    (gesture_id, command): (Option<u64>, ControlCommand),
    [created, decided, resumed]: [u64; 3],
) -> Fate {
    rig.run_until(created);
    let input = rig.submit(gesture_id, command);
    rig.clock.advance_to(decided);
    pause_after_dispatch(rig, resumed);
    rig.settle();
    rig.stage().hook = None;
    let id = input.expect("there is room");
    let is_execute = |method| matches!(method, rig::Method::Execute(_));
    let fate = Fate {
        dispatched: rig.identity(id),
        executed_us: rig.times(is_execute, rig::Mark::Called).last().copied(),
        delivery: None,
    };
    rig.run(100 * MS);
    Fate {
        delivery: rig.delivery(id),
        ..fate
    }
}

/// The scene of the maintainer: a probe is sent at 0 and answered at 10 ms. A tap of 240 ms
/// passes the reducer at 249 ms, and the actor comes to call the backend at 251 ms.
#[test]
fn cr_15_a_tap_does_not_start_with_evidence_that_expired_after_its_dispatch() {
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    let times = [240, 249, 251].map(|ms| sent + ms * MS);
    let fate = send(&mut rig, (None, tap()), times);
    assert!(fate.dispatched.is_some(), "the reducer dispatched it");
    let state = rig.state();
    let conditions = state.stream_conditions().expect("a stream");
    let now = sent + 251 * MS;
    assert!(now < times[0] + 200 * MS, "its deadline is not over");
    assert_eq!(conditions.assess().eligibility, StreamEligibility::Full);
    assert!(!rig.has(ClosingCause::StreamStale));
    let received = rig.steps().contains(&TraceStep::RemoteExecuted);
    assert_eq!(
        (fate.executed_us, fate.delivery, received),
        (None, Some(Delivery::NotSent), false),
        "ADR-0002, D4: {fate:?}"
    );
    assert_eq!(rig.withheld(1), Some(Refusal::NoRecentEvidence));
    assert!(rig.is_open(), "nothing was pressed, so nothing is released");
    rig.stage().probe_latency = Some(10 * MS);
    rig.run(3_000 * MS);
    assert_eq!((rig.executions(), rig.calls(Method::Release)), (0, 0));
    rig.check();
    rig.check_replay();
}

/// Every command that starts something new, at every age of the evidence around the limit.
#[test]
fn cr_15_no_new_effect_starts_with_evidence_of_250_ms_or_more() {
    let ages = [
        249_999, 250_000, 250_001, 251_000, 300_000, 499_000, 500_000,
    ];
    let mut late = Vec::new();
    for (gesture_id, command) in new_effects() {
        for age in ages {
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            let times = [sent + 240 * MS, sent + 249 * MS, sent + age];
            let fate = send(&mut rig, (gesture_id, command.clone()), times);
            let name = command.name();
            assert!(fate.dispatched.is_some(), "{name}: {:?}", rig.outcome(1));
            let is_recent = age < 250_000;
            let expected = if is_recent {
                Delivery::BackendAcknowledged
            } else {
                Delivery::NotSent
            };
            if (fate.executed_us.is_some(), fate.delivery) != (is_recent, Some(expected)) {
                late.push((name, age, fate.executed_us.is_some(), fate.delivery));
            }
            if !is_recent {
                // Later, the deadline of a short command is over too. It is asked first.
                let is_over = age >= 440_000 && command.ttl() == TAP_TTL_US;
                let reason = if is_over {
                    Refusal::Rejected(ErrorKind::Timeout)
                } else {
                    Refusal::NoRecentEvidence
                };
                assert_eq!(rig.withheld(1), Some(reason), "{name} at {age}");
            }
            // A press that was not sent counts as pressed until a release says otherwise.
            let releases = usize::from(!is_recent && command.is_press());
            assert_eq!(rig.calls(Method::Release), releases, "{name} at {age}");
            rig.run(3_000 * MS);
            rig.check();
            rig.check_replay();
            assert!(rig.executions() <= 1, "nobody sends it again");
        }
    }
    assert!(
        late.is_empty(),
        "{} of 77 were wrong: {late:#?}",
        late.len()
    );
}

/// What belongs to an effect that has already started, or has none, needs no recent evidence.
/// D1 to D3 still hold for it.
#[test]
fn cr_15_movements_and_ends_do_not_wait_for_evidence() {
    let drag = (Some(GESTURE), button(true));
    let finger = (Some(GESTURE), touch(Phase::Down));
    let cancel = ControlCommand::CancelGesture {
        gesture_id: GESTURE,
    };
    let cases = [
        (None, (None, motion())),
        (Some(drag.clone()), (Some(GESTURE), motion())),
        (Some(drag.clone()), (Some(GESTURE), button(false))),
        (Some(drag), (Some(GESTURE), cancel.clone())),
        (Some(finger.clone()), (Some(GESTURE), touch(Phase::Move))),
        (Some(finger.clone()), (Some(GESTURE), touch(Phase::Up))),
        (Some(finger), (Some(GESTURE), cancel)),
        (Some((None, key(true))), (None, key(false))),
    ];
    for (press, command) in cases {
        for (decided, resumed) in [(249, 251), (300, 340), (440, 470)] {
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            if let Some((gesture_id, press)) = press.clone() {
                let id = rig.begin(gesture_id, press);
                rig.run(5 * MS);
                assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
            }
            let name = command.1.name();
            let times = [decided - 5, decided, resumed].map(|ms| sent + ms * MS);
            let fate = send(&mut rig, command.clone(), times);
            assert_eq!(
                (fate.executed_us, fate.delivery),
                (Some(times[2]), Some(Delivery::BackendAcknowledged)),
                "{name} at {resumed} ms"
            );
            rig.check();
            rig.check_replay();
        }
    }
}

/// `release_all` waits for nothing, whatever the reason for it is.
#[test]
fn cr_15_a_release_never_waits_for_evidence() {
    for cause in 0..4 {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        rig.begin(None, key(true));
        rig.run_until(sent + 400 * MS);
        assert!(rig.is_open() && !rig.state().has_recent_evidence(rig.now()));
        match cause {
            0 => rig.user(UserEvent::Stop),
            1 => rig.fault(Fault::DeviceLocked),
            2 => rig.fault(Fault::GeometryChanged(None)),
            _ => rig.ui(UiEvent::DpiChanged(dpi(144))),
        }
        rig.settle();
        let releases = rig.times(|m| m == Method::Release, rig::Mark::Called);
        assert_eq!(releases, [sent + 400 * MS], "cause {cause}");
        rig.check();
    }
}

/// Which evidence counts depends on what the receiver declared (ADR-0002, points 4 and 6).
/// `last` is the time of the last evidence. The dispatch is at 249 ms.
#[test]
fn cr_15_every_kind_of_receiver_has_its_own_limit() {
    // The first age at which a tap is refused, and the reason.
    let stale = Refusal::NoRecentEvidence;
    let closed = Refusal::StreamUnsafe;
    let expired = Refusal::Rejected(ErrorKind::Timeout);
    let cases = [
        // It can be asked, so the 250 ms count, and a message is no answer.
        ("E1 on request", E1_ON_REQUEST, 250_000, stale),
        ("E1 and E2", BOTH, 250_000, stale),
        // It cannot be asked. The transport is `Alive`, and the picture may be old.
        ("E1 with its own schedule", E1, 440_000, expired),
        ("E2", E2, 440_000, expired),
        // Nothing proves the transport (`Limited`), so the picture has to be fresh.
        ("neither", NO_EVIDENCE, 250_000, closed),
    ];
    for (name, support, limit, reason) in cases {
        for age in [
            249_999, 250_000, 250_001, 300_000, 439_999, 440_000, 499_000,
        ] {
            let (mut rig, last) = quiet(support, 10 * MS);
            let times = [last + 240 * MS, last + 249 * MS, last + age];
            let fate = send(&mut rig, (None, tap()), times);
            assert!(fate.dispatched.is_some(), "{name}: {:?}", rig.outcome(1));
            assert_eq!(fate.executed_us.is_some(), age < limit, "{name} at {age}");
            let expected = (age >= limit).then_some(reason);
            // After its own deadline, that is the reason.
            let expected = expected.map(|r| if age >= 440_000 { expired } else { r });
            assert_eq!(rig.withheld(1), expected, "{name} at {age}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// A frame or an answer is enough, and each of them has its own age.
#[test]
fn cr_15_a_fresh_frame_and_a_fresh_probe_replace_each_other() {
    // The probe is old, and a frame came at 200 ms.
    for (resumed, is_sent) in [(311, true), (449, true), (450, false)] {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        rig.run_until(sent + 200 * MS);
        rig.frame();
        rig.settle();
        let times = [300, 310, resumed].map(|ms| sent + ms * MS);
        let fate = send(&mut rig, (None, tap()), times);
        assert_eq!(fate.executed_us.is_some(), is_sent, "{resumed}");
        let reason = (!is_sent).then_some(Refusal::NoRecentEvidence);
        assert_eq!(rig.withheld(1), reason);
    }
    // To the microsecond, like the probe.
    for (age, is_sent) in [(249_999, true), (250_000, false)] {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        rig.run_until(sent + 200 * MS);
        rig.frame();
        rig.settle();
        let created = sent + 300 * MS;
        let times = [created, created + 10 * MS, sent + 200 * MS + age];
        let fate = send(&mut rig, (None, tap()), times);
        assert_eq!(fate.executed_us.is_some(), is_sent, "{age}");
    }
    // The frame that opened input is old, and the probe is not.
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    let conditions = rig.state().stream_conditions().expect("a stream");
    assert!(!conditions.fresh);
    let times = [20, 30, 40].map(|ms| sent + ms * MS);
    let fate = send(&mut rig, (None, tap()), times);
    assert!(fate.executed_us.is_some());
}

/// What is no answer proves nothing: a probe that was only sent, a message, and a picture
/// that the window shows again.
#[test]
fn cr_15_only_an_answer_or_a_new_frame_is_recent_evidence() {
    for kind in 0..4 {
        let (mut rig, sent) = quiet(BOTH, 10 * MS);
        // The next probe leaves at 230 ms, and nobody answers it.
        rig.run_until(sent + 245 * MS);
        let received_us = rig.now();
        match kind {
            0 => rig.stream(StreamEvent::PeriodicMessage { received_us }),
            1 => {
                rig.stream(StreamEvent::ProbeSent {
                    probe_id: 900,
                    sent_us: received_us,
                });
            }
            2 => rig.ui(UiEvent::DpiChanged(dpi(96))),
            _ => {
                let mut again = rig.next_frame();
                again.frame_id -= 1;
                rig.stream(StreamEvent::FramePresented(again));
            }
        }
        rig.settle();
        assert!(rig.is_open(), "{kind}: {:?}", rig.state().closing_causes());
        let times = [246, 249, 251].map(|ms| sent + ms * MS);
        let fate = send(&mut rig, (None, tap()), times);
        assert!(fate.dispatched.is_some());
        assert_eq!(
            (fate.executed_us, fate.delivery),
            (None, Some(Delivery::NotSent)),
            "{kind}"
        );
        assert_eq!(rig.withheld(1), Some(Refusal::NoRecentEvidence), "{kind}");
        rig.check();
    }
}

/// An answer that belongs to another stream or to the time before input closed opens nothing
/// and authorizes nothing.
#[test]
fn cr_15_an_old_answer_authorizes_nothing() {
    // The epoch is over.
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    rig.run_until(sent + 245 * MS);
    let stale = rig.state().counters().stale;
    let refused = rig.outbox.counters().stale;
    let answer = |probe_id| Event::Stream {
        session_id: SESSION,
        stream_epoch: 0,
        event: StreamEvent::ProbeAnswered { probe_id },
    };
    rig.send(answer(1));
    rig.settle();
    let counted = rig.state().counters().stale + rig.outbox.counters().stale;
    assert_eq!(counted, stale + refused + 1);
    let times = [246, 249, 251].map(|ms| sent + ms * MS);
    assert_eq!(send(&mut rig, (None, tap()), times).executed_us, None);

    // The probe was sent before input closed. Its late answer does not open the stream again.
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    rig.run_until(sent + 510 * MS); // The next probe is on its way, and nobody answers.
    let sent_probes = |rig: &Rig| {
        let stage = rig.stage();
        let ids = stage
            .performed
            .iter()
            .filter_map(|(_, effect)| match effect {
                Effect::SendProbe { probe_id, .. } => Some(*probe_id),
                _ => None,
            });
        ids.collect::<Vec<_>>()
    };
    let old = *sent_probes(&rig).last().expect("a probe");
    rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired));
    rig.settle();
    assert!(!rig.is_open());
    rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
    rig.run(5 * MS);
    rig.stream(StreamEvent::ProbeAnswered { probe_id: old });
    rig.frame();
    // Everything else that opens the stream again is there, except for the second of two
    // answers to probes that were sent after the closure.
    rig.stage().probe_latency = Some(10 * MS);
    let answered = |rig: &Rig| {
        let ids = sent_probes(rig);
        ids.iter().filter(|id| **id > old).count()
    };
    while answered(&rig) < 1 {
        rig.run(MS);
    }
    rig.run(400 * MS);
    assert_eq!(answered(&rig), 1);
    assert!(rig.has(ClosingCause::StreamStale));
    let id = rig.submit(None, tap()).expect("room");
    rig.settle();
    assert!(matches!(rig.refusal(id), Some(Refusal::GateClosed(_))));
    assert_eq!(rig.executions(), 0);
    while answered(&rig) < 2 {
        rig.run(MS);
    }
    rig.run(20 * MS);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    rig.check();
}

/// Another program may run whenever the actor returns to its driver. So nothing of the
/// authorization may be older than the last return: the pause comes first, then the look, and
/// the call follows in the same poll.
#[test]
fn cr_15_no_pause_lies_between_the_last_look_and_the_call() {
    let mut late = Vec::new();
    let mut started = 0;
    // The turn in which the tap arrives decides how many turns are left in its poll.
    for turn_of_tap in 0..16_usize {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().probe_latency = None;
        rig.frame();
        rig.run(20 * MS);
        rig.clear();
        let proof = rig.now() - 20 * MS;
        let clock = rig.clock.clone();
        let mut turns = 0;
        let news = Event::Ui {
            session_id: SESSION,
            event: UiEvent::DpiChanged(dpi(96)), // It has this number already.
        };
        rig.stage().hook = Some(Box::new(move |point, shared: &Shared| {
            if point != Point::Transitioned {
                return;
            }
            let (outbox, geometry_epoch) = {
                let stage = shared.lock().expect("no panic");
                (stage.outbox.clone(), stage.state.geometry_epoch())
            };
            let outbox = outbox.expect("a sender");
            if turns < turn_of_tap {
                outbox.send(news.clone()).expect("room");
            } else if turns == turn_of_tap {
                let envelope = CommandEnvelope {
                    session_id: SESSION,
                    control_epoch: 1,
                    geometry_epoch: geometry_epoch.expect("a session"),
                    capability_revision: 1,
                    sequence: 0,
                    gesture_id: None,
                    created_us: clock.now_us(),
                    deadline_us: u64::MAX,
                    command: tap(),
                };
                let tap = Event::Command {
                    stream_epoch: 1,
                    input_id: 1,
                    envelope: Box::new(envelope),
                };
                outbox.send(tap).expect("room");
            }
            turns += 1;
        }));
        rig.ui(UiEvent::DpiChanged(dpi(96)));
        while rig.take_wakes() > 0 {
            rig.poll_once();
            rig.clock.advance_by(300 * MS);
        }
        rig.run(10 * MS);
        let is_execute = |method| matches!(method, rig::Method::Execute(_));
        for at in rig.times(is_execute, rig::Mark::Called) {
            started += 1;
            if at - proof >= 250 * MS {
                late.push((turn_of_tap, at - proof));
            }
        }
    }
    assert!(late.is_empty(), "with evidence of this age: {late:?}");
    assert!(started > 5, "{started}");
}

/// The numbers and the gate are checked in the same place as the evidence. Whatever changes
/// after the dispatch is an event, and the actor takes it first.
#[test]
fn the_last_look_also_sees_the_deadline() {
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    let times = [20, 30, 219].map(|ms| sent + ms * MS);
    assert!(send(&mut rig, (None, tap()), times).executed_us.is_some());
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    let times = [20, 30, 220].map(|ms| sent + ms * MS);
    assert_eq!(send(&mut rig, (None, tap()), times).executed_us, None);
    assert_eq!(rig.withheld(1), Some(Refusal::Rejected(ErrorKind::Timeout)));
}
