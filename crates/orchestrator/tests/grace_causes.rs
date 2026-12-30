//! Which cause leaves a running command how much time. ADR-0004, point 3, lists eight causes.
//! The maintainer ruled about the others on 2026-12-27, see ADR-0015: only what is known to
//! be harmless for the command gives it time.
//!
//! 0 ms means that the actor stops to wait. It cancels nothing on the phone, so the result is
//! `Unknown` unless the command had finished, and the release still runs. Virtual time and a
//! mock, so nothing here is evidence about a phone.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlCommand, ControlState, CoordinateMode, Delivery, NormalizedPoint,
    Phase,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, Effect, Event, SameDeviceProof, StreamEvent,
    Subsystem, TestCounter, UiEvent, UserEvent, GRACE_US,
};
use rig::{Mark, Method, Rig, Stuck};
use support::{button, dpi, key, motion, other_target, scroll, tap, Sim, CENTER, MS};

const GESTURE: u64 = 7;
const OWN_LIMIT: u64 = 6_500 * MS;

/// Input is open, and nothing runs.
fn idle() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.wait(1);
    sim.clear();
    sim
}

/// A gesture of 5 s runs.
fn gesture() -> Sim {
    let mut sim = idle();
    let press = ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 5_000,
    };
    let id = sim.submit(Some(GESTURE), press);
    assert!(sim.was_dispatched(id));
    sim.wait(10 * MS);
    sim.clear();
    sim
}

/// The times after `start` at which the actor was told to stop waiting.
fn drops(sim: &Sim, start: u64) -> Vec<u64> {
    let drops = sim.log.iter().filter_map(|(at, effect)| {
        let is_drop = matches!(effect, Effect::DropCommand(_));
        is_drop.then(|| at - start)
    });
    drops.collect()
}

fn select(sim: &mut Sim) {
    sim.user(UserEvent::SelectControl(other_target()));
}

fn new_sender(sim: &mut Sim, proof: Option<SameDeviceProof>) {
    sim.stream(StreamEvent::TransportClosed);
    sim.attempt(Subsystem::Stream);
    sim.connect_sender(proof);
}

fn lose_input(sim: &mut Sim) {
    let session_id = sim.session;
    sim.send(Event::InputLost { session_id });
}

/// The backend sent something that nobody received, and nobody can say what. Every call makes
/// a channel of its own, so the numbers have to be higher than those of an earlier one.
fn lose_events(sim: &mut Sim) {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.report_lost(5);
    sim.observe(receiver.read());
}

fn change_geometry(sim: &mut Sim) {
    sim.ui(UiEvent::DpiChanged(dpi(144)));
}

type Cause = (&'static str, fn(&mut Sim));

/// What can hide something worse, and what makes the command meaningless.
fn at_once() -> Vec<Cause> {
    vec![
        ("another target", select),
        ("a phone that may be another one", |sim| {
            new_sender(sim, None);
        }),
        ("input lost", lose_input),
        ("events lost", lose_events),
    ]
}

/// What is known to leave the command alone.
fn with_time() -> Vec<Cause> {
    vec![
        ("the window", change_geometry),
        ("the same phone again", |sim| {
            new_sender(sim, Some(SameDeviceProof::for_test()));
        }),
        // Read late, but complete. So nothing worse is hidden in it.
        ("an old event", |sim| {
            let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
            sender.send(BackendEventKind::GeometryChanged, sim.now);
            sim.run(1_000 * MS);
            assert!(sim.is_open());
            sim.observe(receiver.read());
        }),
    ]
}

#[test]
fn a_cause_that_can_hide_something_worse_leaves_no_time() {
    for (name, happen) in at_once() {
        let mut sim = gesture();
        let start = sim.now;
        happen(&mut sim);
        assert!(!sim.is_open(), "{name} closes input at once");
        assert_eq!(drops(&sim, start), [0], "{name}");
        sim.wait(1_000 * MS);
        assert_eq!(drops(&sim, start), [0], "{name}: once");
    }
}

#[test]
fn a_harmless_cause_leaves_500_ms_and_no_more() {
    for (name, happen) in with_time() {
        let mut sim = gesture();
        happen(&mut sim);
        let start = sim.now;
        assert!(!sim.is_open(), "{name} closes input at once");
        sim.wait(GRACE_US - 1);
        assert_eq!(drops(&sim, start), [], "{name}");
        sim.wait(1);
        assert_eq!(drops(&sim, start), [GRACE_US], "{name}");
    }
}

/// Whatever comes first, the shortest time counts, and it counts from its own cause.
#[test]
fn a_new_cause_shortens_the_time_and_never_extends_it() {
    for (first, begin) in with_time() {
        for (second, happen) in at_once() {
            if second == "a phone that may be another one" && first == "the same phone again" {
                continue; // One stream cannot close twice without a new attempt.
            }
            let mut sim = gesture();
            begin(&mut sim);
            let start = sim.now;
            sim.wait(123 * MS);
            happen(&mut sim);
            sim.wait(1_000 * MS);
            assert_eq!(drops(&sim, start), [123 * MS], "{first}, then {second}");
        }
        let mut sim = gesture();
        begin(&mut sim);
        let start = sim.now;
        for _ in 0..4 {
            sim.wait(100 * MS);
            let scale = if sim.now % (200 * MS) < 100 * MS {
                96
            } else {
                120
            };
            sim.ui(UiEvent::DpiChanged(dpi(scale)));
        }
        sim.wait(1_000 * MS);
        assert_eq!(drops(&sim, start), [GRACE_US], "{first}, then more of them");
    }
}

/// No cause takes the result away from a command that has finished in the same turn.
#[test]
fn a_command_that_finished_keeps_its_result() {
    for (name, happen) in at_once().into_iter().chain(with_time()) {
        let mut sim = gesture();
        let old = sim.state.clone();
        sim.keep_history = 64;
        happen(&mut sim);
        let events = std::mem::take(&mut sim.history);
        let finished = Event::Control {
            session_id: sim.session,
            control_epoch: 1,
            event: ControlEvent::CommandFinished {
                sequence: sim.sequence,
                delivery: Delivery::BackendAcknowledged,
                error: None,
                longest_us: None,
            },
        };
        let batch = events.into_iter().chain([finished]);
        let end = reduce_batch(&old, batch, sim.now);
        assert!(end.next.doubt().is_none(), "{name}");
        let is_drop = |e: &Effect| matches!(e, Effect::DropCommand(_));
        assert!(!end.effects.iter().any(is_drop), "{name}");
    }
}

/// A command runs that hangs. What was pressed before it decides, and what it presses.
#[test]
fn lost_input_is_urgent_if_something_can_be_pressed() {
    let nothing: fn(&mut Sim) = |_| {};
    let hold_button: fn(&mut Sim) = |sim| sim.perform(Some(GESTURE), button(true));
    let hold_key: fn(&mut Sim) = |sim| sim.perform(None, key(true));
    let press_and_let_go: fn(&mut Sim) = |sim| {
        sim.perform(None, key(true));
        sim.perform(None, key(false));
        sim.perform(Some(GESTURE), button(true));
        sim.perform(Some(GESTURE), button(false));
    };
    let text = || ControlCommand::Text { text: "a".into() };
    let touch = |phase| ControlCommand::Touch {
        gesture_id: GESTURE,
        contact: mirrorbridge_contracts::Contact {
            id: 0,
            point: CENTER,
            phase,
            offset_ms: 0,
        },
    };
    let drag = Some(GESTURE);
    let cases = [
        // Nothing is pressed, and the command presses nothing that stays.
        ("tap", nothing, None, tap(), false),
        ("movement", nothing, None, motion(), false),
        ("scroll", nothing, None, scroll(Some(CENTER)), false),
        ("text", nothing, None, text(), false),
        ("tap after everything", press_and_let_go, None, tap(), false),
        // The command itself touches.
        ("press", nothing, drag, button(true), true),
        ("key", nothing, None, key(true), true),
        ("finger", nothing, drag, touch(Phase::Down), true),
        (
            "swipe",
            nothing,
            drag,
            ControlCommand::Swipe {
                from: CENTER,
                to: NormalizedPoint { x: 0.9, y: 0.9 },
                duration_ms: 20,
            },
            true,
        ),
        // Something was pressed before, or is about to be let go.
        ("tap with a button", hold_button, None, tap(), true),
        ("tap with a key", hold_key, None, tap(), true),
        ("text with a key", hold_key, None, text(), true),
        ("drag", hold_button, drag, motion(), true),
        ("end of the drag", hold_button, drag, button(false), true),
        ("end of the key", hold_key, None, key(false), true),
        (
            "cancellation",
            hold_button,
            drag,
            ControlCommand::CancelGesture {
                gesture_id: GESTURE,
            },
            true,
        ),
    ];
    for (name, before, gesture_id, command, is_urgent) in cases {
        let mut sim = idle();
        before(&mut sim);
        sim.wait(50 * MS);
        sim.frame();
        sim.wait(1);
        sim.clear();
        let id = sim.submit(gesture_id, command);
        assert!(sim.was_dispatched(id), "{name}: {:?}", sim.outcome(id));
        let start = sim.now;
        lose_input(&mut sim);
        assert!(!sim.is_open(), "{name}");
        assert_eq!(sim.releases(), 1, "{name}: whatever it was, one release");
        lose_input(&mut sim);
        sim.wait(1_000 * MS);
        let time = if is_urgent { 0 } else { GRACE_US };
        assert_eq!(drops(&sim, start), [time], "{name}");
        assert_eq!(sim.releases(), 1, "{name}");
    }
}

/// The numbers that tell old from new are at their end. Nothing may go on with them, so
/// control fails, and the command ends with it.
#[test]
fn a_counter_that_ends_leaves_no_time() {
    // The latest moment after the change at which the next number is needed.
    let cases = [
        (TestCounter::GeometryEpoch, 0),
        (TestCounter::CleanupId, 0),
        (TestCounter::RequestId, 100 * MS),
    ];
    for (counter, within) in cases {
        let mut sim = gesture();
        sim.state = sim.state.clone().with_remaining(counter, 0);
        let start = sim.now;
        change_geometry(&mut sim);
        sim.wait(1);
        sim.frame(); // The next layout needs one.
        while sim.view().control.state != ControlState::Failed {
            assert!(sim.now <= start + within, "{counter:?}");
            sim.wait(MS);
        }
        let dropped = drops(&sim, start);
        assert_eq!(dropped.len(), 1, "{counter:?}");
        assert!(dropped[0] <= within, "{counter:?}: {dropped:?}");
        assert!(!sim.is_open(), "{counter:?}");
    }
}

/// Every limit is a clock of its own (ruling F4). The grace time changes none of the others.
#[test]
fn the_grace_time_is_not_the_other_limits() {
    // The limit of the command. Less of it is left than the grace time.
    let mut sim = gesture();
    let start = sim.now - 10 * MS;
    sim.run(OWN_LIMIT - 310 * MS);
    change_geometry(&mut sim);
    sim.wait(2_000 * MS);
    assert_eq!(drops(&sim, start), [OWN_LIMIT]);

    // The deadline of what waits: the closure ends it, and not the end of the grace time.
    let mut sim = gesture();
    let waiting = sim.submit(None, tap());
    let start = sim.now;
    change_geometry(&mut sim);
    assert!(sim.outcome(waiting).is_some(), "at once");
    sim.wait(1_000 * MS);
    assert_eq!(drops(&sim, start), [GRACE_US]);

    // The deadline of a stop: it counts from the stop, whatever ran before.
    let mut sim = gesture();
    sim.auto.disconnect = false;
    change_geometry(&mut sim);
    sim.wait(400 * MS);
    let start = sim.now;
    sim.user(UserEvent::Stop);
    assert_eq!(drops(&sim, start), [0]);
    sim.wait(2_000 * MS);
    let mut ends = sim.log.iter();
    let end = ends.find(|(_, effect)| matches!(effect, Effect::Disconnect { .. }));
    let end = end.map(|(at, _)| at - start);
    assert_eq!(end, Some(1_000 * MS), "the release has its own second");
    let view = sim.state.snapshot().expect("the last session");
    assert_eq!(
        view.lifecycle,
        mirrorbridge_contracts::SessionLifecycle::Stopped
    );
}

// --- Through the actor --------------------------------------------------------------

fn is_execute(method: Method) -> bool {
    matches!(method, Method::Execute(_))
}

/// The release does not wait for a command that got no time, and it is not skipped. Nobody
/// knows what the phone did, so the result stays unknown and nothing is sent any more.
#[test]
fn no_time_means_unknown_and_a_release() {
    type Case = (&'static str, bool, fn(&mut Rig));
    let causes: [Case; 3] = [
        ("events lost", true, |rig| rig.fault(Fault::EventsLost(1))),
        ("input lost", true, |rig| {
            let session_id = rig.session;
            rig.send(Event::InputLost { session_id });
        }),
        ("another target", false, |rig| {
            rig.user(UserEvent::SelectControl(other_target()));
        }),
    ];
    for (name, stays, happen) in causes {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().stuck = Stuck {
            execute: true,
            ..Stuck::default()
        };
        let id = rig.begin(Some(GESTURE), button(true));
        rig.run(20 * MS);
        rig.clear();
        let start = rig.now();
        happen(&mut rig);
        rig.run(3_000 * MS);
        assert_eq!(rig.times(is_execute, Mark::Dropped), [start], "{name}");
        assert_eq!(rig.delivery(id), Some(Delivery::Unknown), "{name}");
        let releases = rig.times(|m| m == Method::Release, Mark::Called);
        assert_eq!(releases[0], start, "{name}: at once");
        // The next backend begins with a release of its own.
        assert_eq!(releases.len(), if stays { 1 } else { 2 }, "{name}");
        assert_eq!(rig.executions(), 0, "{name}: nothing is sent again");
        assert!(rig.state().doubt().is_some(), "{name}");
        if name == "events lost" {
            // RT-04-26: the state is read again, and still after the command.
            let reads = rig.times(|m| m == Method::Health, Mark::Called);
            assert!(reads.first().is_some_and(|at| *at > start), "{reads:?}");
        }
        assert!(!rig.is_open(), "{name}");
        assert_eq!(rig.has(ClosingCause::TargetUnconfirmed), !stays, "{name}");
        rig.check();
        rig.check_replay();
    }
}

/// The other way round: a lost movement while nothing is pressed is no reason to doubt a
/// command that ends within its time.
#[test]
fn a_command_may_end_after_harmless_lost_input() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().is_manual = true;
    let id = rig.begin(None, tap());
    rig.clear();
    let start = rig.now();
    let session_id = rig.session;
    rig.send(Event::InputLost { session_id });
    rig.run(499 * MS);
    assert!(!rig.is_open());
    assert_eq!(rig.calls(Method::Release), 0, "it waits for the command");
    rig::finish(&rig.shared);
    rig.run(1_000 * MS);
    let end = rig.times(is_execute, Mark::Returned);
    assert_eq!(end, [start + 499 * MS]);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert_eq!(rig.times(|m| m == Method::Release, Mark::Called), end);
    rig.frame();
    rig.run(1_000 * MS);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    rig.check();
    rig.check_replay();
}
