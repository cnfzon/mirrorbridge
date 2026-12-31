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
    PipelineHealth, Refusal, StreamEvent, UiEvent, UserEvent, MOVE_TTL_US, TAP_TTL_US, TEXT_TTL_US,
};
use rig::{Mark, Method, Point, Rig, Shared};
use support::{
    area, button, capabilities, dpi, key, motion, other_target, scroll, tap, ALL_VERIFIED, BOTH,
    CENTER, E1, E1_ON_REQUEST, E2, MS, NO_EVIDENCE, SESSION, VERSIONS,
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

// --- CR-55: the backend is asked how long a command can act ---------------------------------
//
// Path C needs that answer (ADR-0013), so the actor asks right before it starts a command. The
// answer comes from code of the backend, and that code can take time. Whatever happens while it
// runs has to count as if it had happened before the last look.

type During = Box<dyn FnMut(&Shared) + Send>;

/// Happens once, while the backend is asked about the next command.
fn during_the_question(rig: &Rig, mut happens: impl FnMut(&Shared) + Send + 'static) {
    let mut is_over = false;
    rig.stage().on_question = Some(Box::new(move |_, shared| {
        if !std::mem::replace(&mut is_over, true) {
            happens(shared);
        }
    }));
}

/// The answer takes this long.
fn takes(rig: &Rig, time: u64) {
    let clock = rig.clock.clone();
    during_the_question(rig, move |_| clock.advance_by(time));
}

fn tell(shared: &Shared, event: Event) {
    let outbox = shared.lock().expect("no panic").outbox.clone();
    outbox.expect("a sender").send(event).expect("room");
}

fn breaks(shared: &Shared, fault: Fault) {
    let phone = shared.lock().expect("no panic").phones.last().cloned();
    phone.expect("a backend").inject(fault);
}

fn by_the_user(event: UserEvent) -> During {
    Box::new(move |shared| {
        let session_id = SESSION;
        tell(shared, Event::User { session_id, event });
    })
}

fn by_the_window(event: UiEvent) -> During {
    Box::new(move |shared| {
        let session_id = SESSION;
        tell(shared, Event::Ui { session_id, event });
    })
}

fn by_the_stream(event: StreamEvent) -> During {
    Box::new(move |shared| {
        let event = Event::Stream {
            session_id: SESSION,
            stream_epoch: 1,
            event,
        };
        tell(shared, event);
    })
}

fn by_the_phone(fault: Fault) -> During {
    Box::new(move |shared| breaks(shared, fault.clone()))
}

/// Nothing of the command reached the phone, nobody is in doubt, and nobody sends it later.
fn assert_never_sent(rig: &mut Rig, id: u64, name: &str) {
    assert_eq!(rig.executions(), 0, "{name}");
    assert_eq!(rig.delivery(id), Some(Delivery::NotSent), "{name}");
    assert_eq!(rig.state().doubt(), None, "{name}");
    rig.stage().probe_latency = Some(10 * MS);
    if rig.is_live() {
        rig.user(UserEvent::Reauthorized);
    }
    for _ in 0..30 {
        rig.run(100 * MS);
        if rig.is_live() {
            rig.confirm_if_connected();
            rig.frame();
        }
    }
    rig.settle();
    assert_eq!(rig.executions(), 0, "{name}: nobody sends it again");
    assert!(!rig.steps().contains(&TraceStep::RemoteExecuted), "{name}");
    rig.check();
    rig.check_replay();
}

/// The counterexample of the external review. The probe was sent at 0, the tap was created at
/// 240 ms and decided at 249 ms, and the actor asks at 249,999 us.
#[test]
fn cr_55_the_evidence_is_recent_after_the_question() {
    let mut wrong = Vec::new();
    for (gesture_id, command) in new_effects() {
        for extra in [0, 1, 2, 1_000] {
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            takes(&rig, extra);
            let times = [sent + 240 * MS, sent + 249 * MS, sent + 249_999];
            let fate = send(&mut rig, (gesture_id, command.clone()), times);
            let name = command.name();
            assert!(fate.dispatched.is_some(), "{name}: {:?}", rig.outcome(1));
            let is_sent = rig.steps().contains(&TraceStep::RemoteExecuted);
            let found = (fate.delivery, rig.withheld(1), is_sent);
            let expected = if extra == 0 {
                (Some(Delivery::BackendAcknowledged), None, true)
            } else {
                let reason = Refusal::NoRecentEvidence;
                (Some(Delivery::NotSent), Some(reason), false)
            };
            if found != expected || fate.executed_us.is_some() != (extra == 0) {
                wrong.push((name, extra, fate.executed_us.map(|at| at - sent), found));
            }
            assert_eq!(rig.stage().questions, 1, "{name}");
            assert_eq!(rig.state().doubt(), None, "{name}");
            // A press that was not sent counts as pressed until a release says otherwise.
            let releases = usize::from(extra > 0 && command.is_press());
            if expected == found {
                assert_eq!(rig.calls(Method::Release), releases, "{name}");
            }
            rig.run(3_000 * MS);
            assert!(rig.executions() <= 1, "{name}: nobody sends it again");
            rig.check();
            rig.check_replay();
        }
    }
    assert!(wrong.is_empty(), "{} of 44: {wrong:#?}", wrong.len());
}

/// The same for the deadline of the command itself, also if it needs no evidence.
#[test]
fn cr_55_the_deadline_is_checked_after_the_question() {
    let short = new_effects();
    let mut cases: Vec<_> = short
        .into_iter()
        .filter(|(_, command)| command.ttl() == TAP_TTL_US)
        .map(|command| (command, TAP_TTL_US))
        .collect();
    cases.push(((None, motion()), MOVE_TTL_US));
    let mut wrong = Vec::new();
    for ((gesture_id, command), ttl) in cases {
        for extra in [0, 1, 2, 1_000, 10_000 * MS] {
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            takes(&rig, extra);
            let created = sent + 20 * MS;
            let times = [created, created + 10 * MS, created + ttl - 1];
            let fate = send(&mut rig, (gesture_id, command.clone()), times);
            let name = command.name();
            assert!(fate.dispatched.is_some(), "{name}: {:?}", rig.outcome(1));
            let expected = if extra == 0 {
                (Some(Delivery::BackendAcknowledged), None)
            } else {
                let reason = Refusal::Rejected(ErrorKind::Timeout);
                (Some(Delivery::NotSent), Some(reason))
            };
            let found = (fate.delivery, rig.withheld(1));
            if found != expected || fate.executed_us.is_some() != (extra == 0) {
                wrong.push((name, extra, found));
            }
            assert_eq!(rig.state().doubt(), None, "{name}");
        }
    }
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
}

/// The end of a press that comes too late is not sent, and the release takes its place.
#[test]
fn cr_55_an_end_that_expires_during_the_question_is_released() {
    for (press, end) in [(None, key(true)), (Some(GESTURE), button(true))]
        .into_iter()
        .zip([(None, key(false)), (Some(GESTURE), button(false))])
    {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        rig.begin(press.0, press.1);
        rig.run(5 * MS);
        takes(&rig, 1);
        let created = sent + 20 * MS;
        let times = [created, created + 10 * MS, created + TAP_TTL_US - 1];
        let fate = send(&mut rig, end, times);
        assert_eq!(fate.delivery, Some(Delivery::NotSent));
        assert_eq!(rig.withheld(2), Some(Refusal::Rejected(ErrorKind::Timeout)));
        assert_eq!((rig.executions(), rig.calls(Method::Release)), (1, 1));
        assert_eq!(rig.phone().pressed(), 0);
        rig.check();
        rig.check_replay();
    }
}

/// Which epoch is another one in the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moves {
    Nothing,
    Session,
    Stream,
    Control,
    Geometry,
}

type Make = fn() -> During;

/// Everything that ends the authorization of a command.
const CAUSES: [(&str, Moves, Make); 16] = [
    ("a stop", Moves::Session, || by_the_user(UserEvent::Stop)),
    ("a lock", Moves::Nothing, || {
        by_the_phone(Fault::DeviceLocked)
    }),
    ("a lock and an unlock", Moves::Nothing, || {
        Box::new(|shared| {
            breaks(shared, Fault::DeviceLocked);
            breaks(shared, Fault::DeviceUnlocked);
        })
    }),
    ("no authorization", Moves::Control, || {
        by_the_phone(Fault::AuthenticationExpired)
    }),
    ("an authorization that comes back", Moves::Control, || {
        Box::new(|shared| {
            breaks(shared, Fault::AuthenticationExpired);
            breaks(shared, Fault::Reauthorized);
        })
    }),
    ("no link", Moves::Control, || {
        by_the_phone(Fault::Disconnect)
    }),
    ("another backend", Moves::Control, || {
        by_the_user(UserEvent::SelectControl(other_target()))
    }),
    ("other abilities", Moves::Nothing, || {
        let new = Box::new(capabilities(CoordinateMode::Both));
        by_the_phone(Fault::CapabilitiesChanged(new))
    }),
    ("another geometry of the phone", Moves::Geometry, || {
        by_the_phone(Fault::GeometryChanged(None))
    }),
    ("another geometry of the picture", Moves::Geometry, || {
        by_the_stream(StreamEvent::GeometryRevised { revision: 2 })
    }),
    ("another scale of the window", Moves::Geometry, || {
        by_the_window(UiEvent::DpiChanged(dpi(144)))
    }),
    ("another size of the window", Moves::Geometry, || {
        by_the_window(UiEvent::AreaChanged(Some(area(700.0, 900.0))))
    }),
    ("no stream", Moves::Stream, || {
        by_the_stream(StreamEvent::TransportClosed)
    }),
    ("no picture", Moves::Nothing, || {
        by_the_stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired))
    }),
    ("a lost input", Moves::Nothing, || {
        Box::new(|shared| {
            let session_id = SESSION;
            tell(shared, Event::InputLost { session_id });
        })
    }),
    ("lost reports of the phone", Moves::Nothing, || {
        by_the_phone(Fault::EventsLost(1))
    }),
];

#[test]
fn cr_55_news_during_the_question_come_first() {
    let epochs = |rig: &Rig| {
        let state = rig.state();
        let own = [state.stream_epoch(), state.control_epoch()];
        own.map(|epoch| epoch.expect("a session"))
    };
    let mut wrong = Vec::new();
    for (cause, moves, make) in CAUSES {
        // With and without a position, and nothing that stays pressed.
        for command in [tap(), scroll(Some(CENTER)), key(true)] {
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            let geometry = rig.state().geometry_epoch().expect("a session");
            during_the_question(&rig, make());
            let name = format!("{cause}, {}", command.name());
            let times = [20, 21, 22].map(|ms| sent + ms * MS);
            let fate = send(&mut rig, (None, command), times);
            assert!(fate.dispatched.is_some(), "{name}: {:?}", rig.outcome(1));
            assert_eq!(rig.stage().questions, 1, "{name}");
            if fate.executed_us.is_some() || fate.delivery != Some(Delivery::NotSent) {
                wrong.push((name, fate.delivery));
                continue;
            }
            // The numbers of the command are those of the past then.
            let is_live = rig.is_live();
            assert_never_sent(&mut rig, 1, &name);
            match moves {
                Moves::Nothing => assert!(is_live, "{name}"),
                Moves::Session => assert!(!is_live, "{name}"),
                Moves::Stream => assert_eq!(epochs(&rig), [2, 1], "{name}"),
                Moves::Control => assert_eq!(epochs(&rig), [1, 2], "{name}"),
                Moves::Geometry => {
                    let now = rig.state().geometry_epoch().expect("a session");
                    assert!(now > geometry, "{name}");
                    assert_eq!(epochs(&rig), [1, 1], "{name}");
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of 48: {wrong:#?}", wrong.len());
}

/// Whatever was there before the question comes before it, too: nobody asks, and no release waits
/// for an answer that nobody needs.
#[test]
fn cr_55_nobody_asks_while_there_is_news() {
    const LONG: u64 = 700 * MS;
    for (cause, _, make) in CAUSES {
        for command in [tap(), scroll(Some(CENTER)), key(true)] {
            let name = format!("{cause}, {}", command.name());
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            rig.run_until(sent + 20 * MS);
            rig.submit(None, command).expect("room");
            takes(&rig, LONG);
            let (mut happens, mut is_over) = (make(), false);
            rig.stage().hook = Some(Box::new(move |point, shared| {
                // The turn that decides to send it.
                if point == Point::Transitioned && !std::mem::replace(&mut is_over, true) {
                    let is_sent = shared.lock().expect("no panic").dispatches.len() == 1;
                    assert!(is_sent, "the first turn sends it");
                    happens(shared);
                }
            }));
            rig.settle();
            rig.stage().hook = None;
            assert_eq!(rig.stage().questions, 0, "{name}");
            assert_eq!(rig.now(), sent + 20 * MS, "{name}: no time was lost");
            assert_never_sent(&mut rig, 1, &name);
        }
    }
}

/// A key is down, and the next command is about to start. The stop does not wait for the answer
/// about that command, so the key comes up at once.
#[test]
fn cr_55_a_stop_releases_before_anybody_is_asked() {
    let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
    rig.begin(None, key(true));
    rig.run_until(sent + 30 * MS);
    assert_eq!((rig.phone().pressed(), rig.stage().questions), (1, 1));
    rig.submit(None, tap()).expect("room");
    takes(&rig, 700 * MS);
    let mut stop = Some(by_the_user(UserEvent::Stop));
    rig.stage().hook = Some(Box::new(move |point, shared| {
        if point == Point::Transitioned {
            if let Some(mut stop) = stop.take() {
                stop(shared);
            }
        }
    }));
    rig.settle();
    rig.stage().hook = None;
    rig.run(3_000 * MS);
    assert_eq!((rig.executions(), rig.stage().questions), (1, 1));
    let releases = rig.times(|method| matches!(method, Method::Release), Mark::Called);
    assert_eq!(releases, [sent + 30 * MS]);
    assert_eq!(rig.phone().pressed(), 0);
    assert_eq!(rig.delivery(2), Some(Delivery::NotSent));
    rig.check();
    rig.check_replay();
}

/// The thread sleeps after the decision, and the command comes too late. Nobody asks about it, and
/// what is pressed is released at once.
#[test]
fn cr_55_nobody_asks_about_a_command_that_comes_too_late() {
    const LONG: u64 = 100 * MS;
    // The deadline of the end of a press, and the evidence for something new.
    let cases = [
        (key(false), 100 * MS, Refusal::Rejected(ErrorKind::Timeout)),
        (key(true), 240 * MS, Refusal::NoRecentEvidence),
    ];
    for (command, decided, reason) in cases {
        for late in [0, 1, 1_000] {
            let name = format!("{}, {late}", command.name());
            let is_end = !command.is_press();
            let limit = if is_end {
                decided + TAP_TTL_US
            } else {
                250 * MS
            };
            let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
            if is_end {
                rig.begin(None, key(true));
            }
            let (id, before) = (1 + u64::from(is_end), usize::from(is_end));
            rig.run_until(sent + decided);
            let clock = rig.clock.clone();
            let until = sent + limit + late - 1;
            rig.submit(None, command.clone()).expect("room");
            takes(&rig, LONG);
            let mut sleeps = Some(until);
            rig.stage().hook = Some(Box::new(move |point, _| {
                if point == Point::Transitioned {
                    if let Some(until) = sleeps.take() {
                        clock.advance_to(until);
                    }
                }
            }));
            rig.settle();
            rig.stage().hook = None;
            assert_eq!(
                rig.executions(),
                before,
                "{name}: the question took too long"
            );
            let asked = usize::from(late == 0);
            assert_eq!(rig.stage().questions, before + asked, "{name}");
            assert_eq!(rig.delivery(id), Some(Delivery::NotSent), "{name}");
            assert_eq!(rig.withheld(id), Some(reason), "{name}");
            rig.run(100 * MS);
            let releases = rig.times(|method| matches!(method, Method::Release), Mark::Called);
            let wait = if late == 0 { LONG } else { 0 };
            assert_eq!(releases, [until + wait], "{name}");
            assert_eq!(rig.phone().pressed(), 0, "{name}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// Whatever is new is not only bad news. The command starts with the evidence that came while
/// the backend was asked, and nobody asks a second time.
#[test]
fn cr_55_new_evidence_during_the_question_counts_too() {
    for has_frame in [true, false] {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        let (clock, mut frame) = (rig.clock.clone(), rig.next_frame());
        during_the_question(&rig, move |shared| {
            clock.advance_by(2);
            if has_frame {
                frame.received_us = clock.now_us();
                let event = StreamEvent::FramePresented(frame);
                by_the_stream(event)(shared);
            }
        });
        let times = [sent + 240 * MS, sent + 249 * MS, sent + 249_999];
        let fate = send(&mut rig, (None, tap()), times);
        let expected = has_frame.then_some(sent + 250_001);
        assert_eq!(fate.executed_us, expected);
        let reason = (!has_frame).then_some(Refusal::NoRecentEvidence);
        assert_eq!(rig.withheld(1), reason);
        assert_eq!(rig.stage().questions, 1);
        rig.check();
        rig.check_replay();
    }
}

/// News that never stop end the command after the same number of looks as without a question.
#[test]
fn cr_55_a_question_is_no_way_around_the_limit_of_looks() {
    // The turn after which only the question brings news. Without one, nobody is ever asked.
    let turns = [None, Some(0), Some(3)].map(|quiet_turn| {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        // It has this number already, so nothing closes.
        let mut again = by_the_window(UiEvent::DpiChanged(dpi(96)));
        let mut more = by_the_window(UiEvent::DpiChanged(dpi(96)));
        if quiet_turn.is_some() {
            during_the_question(&rig, move |shared| again(shared));
        }
        rig.run_until(sent + 20 * MS);
        rig.submit(None, tap()).expect("room");
        let turns = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count = std::sync::Arc::clone(&turns);
        rig.stage().hook = Some(Box::new(move |point, shared| {
            if point != Point::Transitioned || !shared.lock().expect("no panic").withheld.is_empty()
            {
                return;
            }
            let before = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if before < 100 && Some(before) != quiet_turn {
                more(shared);
            }
        }));
        rig.settle();
        rig.stage().hook = None;
        rig.run(100 * MS);
        assert_eq!(rig.withheld(1), Some(Refusal::Unsettled));
        assert_eq!(rig.executions(), 0);
        assert_eq!(rig.stage().questions, usize::from(quiet_turn.is_some()));
        assert_eq!(rig.delivery(1), Some(Delivery::NotSent));
        rig.check();
        rig.check_replay();
        turns.load(std::sync::atomic::Ordering::Relaxed)
    });
    assert_eq!(turns, [turns[0]; 3]);
}

/// After the last look, the next code outside the actor is the call itself.
#[test]
fn cr_55_nothing_runs_between_the_last_look_and_the_call() {
    for (gesture_id, command) in new_effects() {
        let (mut rig, sent) = quiet(E1_ON_REQUEST, 10 * MS);
        let points = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&points);
        rig.run_until(sent + 20 * MS);
        rig.stage().hook = Some(Box::new(move |point, shared| {
            let getters = shared.lock().expect("no panic").getters;
            log.lock().expect("no panic").push((point, getters));
        }));
        let name = command.name();
        rig.submit(gesture_id, command).expect("room");
        rig.run(50 * MS);
        rig.stage().hook = None;
        let points = points.lock().expect("no panic");
        let (points, getters): (Vec<_>, Vec<_>) = points.iter().copied().unzip();
        let is_start = |point: &Point| matches!(point, Point::Called(Method::Execute(_)));
        let start = points.iter().position(is_start).expect("a start");
        assert_eq!(points[start - 1], Point::Clock, "{name}: {points:?}");
        assert_eq!(getters[start - 1], getters[start], "{name}: asked for more");
        let asked = points.iter().filter(|point| **point == Point::Asked);
        assert_eq!(asked.count(), 1, "{name}: {points:?}");
        let question = points.iter().position(|point| *point == Point::Asked);
        assert!(question.is_some_and(|at| at < start), "{name}: {points:?}");
    }
}
