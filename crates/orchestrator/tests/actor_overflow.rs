//! A full inbox never leaves anything pressed and never loses a stop (R1; ADR-0003, G3).
//!
//! In every test the actor is held up while the window sends more than the inbox takes.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{Contact, ControlCommand, CoordinateMode, Delivery, ErrorKind, Phase};
use mirrorbridge_control::mock::{Fault, TraceStep};
use mirrorbridge_orchestrator::{ClosingCause, Event, Refusal, UserEvent, MAX_QUEUED};
use rig::{Mark, Method, Rig};
use support::{button, key, motion, scroll, tap, CENTER, MS, SESSION};

const LEFT_SHIFT: u16 = 0xE1;

fn shift(pressed: bool) -> ControlCommand {
    ControlCommand::Key {
        usage_id: LEFT_SHIFT,
        pressed,
    }
}

fn touch(phase: Phase) -> ControlCommand {
    ControlCommand::Touch {
        gesture_id: 7,
        contact: Contact {
            id: 0,
            point: CENTER,
            phase,
            offset_ms: 0,
        },
    }
}

/// The window sends until the inbox is full. The actor is not polled.
fn fill(rig: &mut Rig) -> Vec<u64> {
    let ids: Vec<u64> = (0..MAX_QUEUED)
        .map(|_| rig.submit(None, scroll(Some(CENTER))).expect("room"))
        .collect();
    let next = rig.submit(None, scroll(Some(CENTER)));
    assert_eq!(next, Err(Refusal::QueueFull));
    ids
}

/// After the overflow: one cleanup, nothing pressed, nothing old is sent, input opens.
fn check_released(rig: &mut Rig, fillers: &[u64], start: u64) {
    rig.run(50 * MS);
    assert_eq!(rig.phone().pressed(), 0, "{}", rig.story());
    let cleanups = rig.cleanups(start);
    assert_eq!(cleanups.len(), 1, "one request, tried once: {cleanups:?}");
    for id in fillers {
        assert!(rig.refusal(*id).is_some(), "the old input is refused");
    }
    assert_eq!(rig.executions(), 0);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    let next = rig.begin(None, scroll(None));
    rig.run(50 * MS);
    assert_eq!(rig.delivery(next), Some(Delivery::BackendAcknowledged));
    rig.check();
    rig.check_replay();
}

#[test]
fn a_refused_end_releases_whatever_is_pressed() {
    let cancel = ControlCommand::CancelGesture { gesture_id: 7 };
    let cases = [
        ("button", Some(7), button(true), Some(7), button(false)),
        ("key", None, key(true), None, key(false)),
        ("modifier", None, shift(true), None, shift(false)),
        (
            "finger",
            Some(7),
            touch(Phase::Down),
            Some(7),
            touch(Phase::Up),
        ),
        (
            "lifted by the system",
            Some(7),
            touch(Phase::Down),
            Some(7),
            touch(Phase::Cancel),
        ),
        ("cancelled", Some(7), button(true), Some(7), cancel),
        ("last movement", Some(7), button(true), Some(7), motion()),
        (
            "last movement of a finger",
            Some(7),
            touch(Phase::Down),
            Some(7),
            touch(Phase::Move),
        ),
        ("next modifier", None, key(true), None, shift(true)),
    ];
    for (name, down_gesture, down, up_gesture, up) in cases {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        let first = rig.begin(down_gesture, down);
        rig.run(20 * MS);
        assert_eq!(
            rig.delivery(first),
            Some(Delivery::BackendAcknowledged),
            "{name}"
        );
        assert_eq!(rig.phone().pressed(), 1, "{name}");
        rig.clear();
        let start = rig.now();
        let fillers = fill(&mut rig);
        assert_eq!(
            rig.submit(up_gesture, up),
            Err(Refusal::QueueFull),
            "{name}"
        );
        check_released(&mut rig, &fillers, start);
        assert_eq!(rig.outbox.counters().released, 1, "{name}");
    }
}

/// Without what a refused movement would have done, the click hits something else.
#[test]
fn a_click_after_a_lost_movement_is_not_sent() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    rig.run(MS);
    rig.clear();
    let start = rig.now();
    let mut fillers: Vec<u64> = (0..MAX_QUEUED - 1)
        .map(|_| rig.submit(None, key(true)).expect("room"))
        .collect();
    let aimed = rig.submit(Some(7), button(true)).expect("the last place");
    assert_eq!(rig.submit(None, motion()), Err(Refusal::QueueFull));
    fillers.push(aimed);
    check_released(&mut rig, &fillers, start);
}

#[test]
fn several_lost_ends_need_one_release() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    for (gesture, down) in [
        (None, key(true)),
        (None, shift(true)),
        (Some(7), button(true)),
    ] {
        rig.begin(gesture, down);
        rig.run(20 * MS);
    }
    assert_eq!(rig.phone().pressed(), 3);
    rig.clear();
    let start = rig.now();
    let fillers = fill(&mut rig);
    for (gesture, up) in [
        (None, key(false)),
        (None, shift(false)),
        (Some(7), button(false)),
    ] {
        assert_eq!(rig.submit(gesture, up), Err(Refusal::QueueFull));
    }
    check_released(&mut rig, &fillers, start);
}

/// The press still waits in the inbox when its end is refused. It is never sent.
#[test]
fn a_press_that_was_never_sent_does_not_begin_after_its_lost_end() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.run(MS);
    rig.clear();
    let start = rig.now();
    let press = rig.submit(Some(7), button(true)).expect("room");
    let mut fillers = vec![press];
    while let Ok(id) = rig.submit(None, scroll(Some(CENTER))) {
        fillers.push(id);
    }
    assert_eq!(rig.submit(Some(7), button(false)), Err(Refusal::QueueFull));
    check_released(&mut rig, &fillers, start);
    let steps = rig.steps();
    let ran = steps.iter().filter(|s| **s == TraceStep::RemoteExecuted);
    assert_eq!(ran.count(), 1, "only the scroll at the end");
}

#[test]
fn a_command_that_presses_nothing_is_only_refused() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(Some(7), button(true));
    rig.run(20 * MS);
    let start = rig.now();
    fill(&mut rig);
    assert_eq!(rig.submit(None, tap()), Err(Refusal::QueueFull));
    rig.run(MS);
    assert_eq!(rig.cleanups(start), [], "the gesture goes on");
    assert_eq!(rig.phone().pressed(), 1);
    assert_eq!(rig.outbox.counters().released, 0);
}

/// Nobody else can let go of the button any more, so the release does not wait for the press
/// (ADR-0015). The phone may have seen it, so its result is unknown.
#[test]
fn an_overflow_while_the_press_is_running() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().is_manual = true;
    let press = rig.begin(Some(7), button(true));
    rig.clear();
    let start = rig.now();
    fill(&mut rig);
    assert_eq!(rig.submit(Some(7), button(false)), Err(Refusal::QueueFull));
    rig.run(100 * MS);
    let end = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Dropped);
    assert_eq!(end, [start], "no grace time");
    let releases = rig.times(|m| m == Method::Release, Mark::Called);
    assert_eq!(releases[0], end[0]);
    assert_eq!(releases.len(), 2, "one more after the end of the press");
    let marks: Vec<_> = rig.stage().calls.iter().map(|(.., mark)| *mark).collect();
    let order = [Mark::Dropped, Mark::Called, Mark::Returned];
    assert_eq!(marks[..3], order, "never at the same time");
    assert_eq!(rig.delivery(press), Some(Delivery::Unknown));
    assert_eq!(rig.phone().pressed(), 0);
    rig.check();
    rig.check_replay();
}

#[test]
fn a_lock_during_an_overflow_joins_the_same_release() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(None, key(true));
    rig.run(20 * MS);
    rig.clear();
    let start = rig.now();
    fill(&mut rig);
    rig.fault(Fault::DeviceLocked);
    assert_eq!(rig.submit(None, key(false)), Err(Refusal::QueueFull));
    rig.run(50 * MS);
    let cleanups = rig.cleanups(start);
    assert!(
        cleanups.iter().all(|(id, _)| *id == cleanups[0].0),
        "{cleanups:?}"
    );
    assert_eq!(cleanups.len(), 1);
    assert!(rig.has(ClosingCause::DeviceLocked));
    assert_eq!(rig.phone().pressed(), 0);
    rig.check();
    rig.check_replay();
}

/// A stop has its own place, and it wins over everything that waits.
#[test]
fn a_stop_after_an_overflow_ends_the_session_in_the_next_turn() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(None, key(true));
    rig.run(20 * MS);
    rig.clear();
    let start = rig.now();
    let fillers = fill(&mut rig);
    assert_eq!(rig.submit(None, key(false)), Err(Refusal::QueueFull));
    rig.user(UserEvent::Stop);
    rig.run(50 * MS);
    let (end, _) = rig.stage().ends[0];
    assert!(end - start < 10 * MS);
    assert_eq!(rig.phone().pressed(), 0);
    assert!(fillers.iter().all(|id| rig.refusal(*id).is_some()));
    rig.check();
    rig.check_replay();
}

/// An end that belongs to an old session releases nothing in the new one.
#[test]
fn a_lost_end_of_an_old_session_does_not_reach_the_next_one() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(None, key(true));
    rig.run(20 * MS);
    let mut old = rig.envelope(None, key(false));
    rig.user(UserEvent::Stop);
    rig.run(100 * MS);
    rig.session = SESSION + 1;
    rig.input_id = 0;
    rig.open();
    rig.begin(None, key(true));
    rig.run(20 * MS);
    let start = rig.now();
    fill(&mut rig);
    old.created_us = start;
    let counters = rig.outbox.counters();
    let event = Event::Command {
        stream_epoch: 1,
        input_id: 1_000,
        envelope: Box::new(old),
    };
    // It is refused for its session, before it could need room.
    let stale = Refusal::Rejected(ErrorKind::StaleSession);
    assert_eq!(rig.outbox.send(event), Err(stale));
    assert_eq!(rig.outbox.counters().stale, counters.stale + 1);
    assert_eq!(rig.outbox.counters().refused, counters.refused);
    rig.run(MS);
    assert_eq!(rig.cleanups(start), []);
    assert_eq!(rig.phone().pressed(), 1, "the key of the new session");
    assert_eq!(rig.outbox.counters().released, 0);
}

/// The overflow goes on for a minute. Memory, time and the number of releases stay small.
#[test]
fn an_overflow_without_an_end_stays_bounded() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let start = rig.now();
    let polls = rig.polls;
    for step in 0..6_000_u64 {
        for _ in 0..200 {
            let _ = rig.submit(Some(step), motion());
            let _ = rig.submit(None, key(step % 2 == 0));
        }
        rig.run(10 * MS);
    }
    rig.run(1_000 * MS);
    assert_eq!(rig.phone().pressed(), 0, "{}", rig.story());
    let releases = rig.cleanups(start).len();
    assert!(releases <= 6_001, "{releases} for 6,000 overflows");
    assert!(releases > 100);
    let polls = (rig.polls - polls) / 6_000;
    assert!(polls < 100, "{polls} polls for each overflow");
    rig.check();
}
