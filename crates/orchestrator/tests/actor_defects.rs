//! Backends and ports that break their contract, and connections that go wrong. The actor
//! reports a defect, never sends a command twice and never calls the backend twice at once.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{CommandIdentity, CoordinateMode, Delivery, ErrorKind};
use mirrorbridge_control::mock::{CommandScript, Fault, Outcome};
use mirrorbridge_orchestrator::{ClosingCause, Report, State, Subsystem, UserEvent};
use rig::{Mark, Method, Point, Rig, Stuck};
use support::{button, other_target, tap, MS, SESSION};

fn first_command(change: CommandScript) -> Rig {
    Rig::active(CoordinateMode::Both, |script| {
        let identity = CommandIdentity {
            session_id: SESSION,
            control_epoch: 1,
            sequence: 1,
        };
        script.commands.insert(identity, change);
    })
}

/// Only the backend can say `NotSent` after `execute` was called (KI-14).
#[test]
fn rt_04_03_the_word_of_the_backend_counts_as_a_proof() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    // The link ends after the actor called the backend, and before any output.
    rig.stage().hook = Some(Box::new(|point, shared| {
        if matches!(point, Point::Called(Method::Execute(_))) {
            let phone = shared.lock().expect("no panic").phones[0].clone();
            phone.inject(Fault::Disconnect);
        }
    }));
    let id = rig.begin(None, tap());
    rig.run(100 * MS);
    assert_eq!(rig.phone().counters().remote_executions, 0);
    assert_eq!(rig.delivery(id), Some(Delivery::NotSent));
    assert!(rig.state().doubt().is_none());
    rig.check();
    rig.check_replay();
}

/// The backend has not written a byte when its future is dropped. The actor cannot know
/// that, so the command is `Unknown` and nobody sends it again.
#[test]
fn rt_04_03_a_dropped_future_is_unknown_even_before_any_output() {
    let mut rig = first_command(CommandScript {
        dispatch_delay_us: 400 * MS,
        ..CommandScript::default()
    });
    let id = rig.begin(None, tap());
    rig.run(10 * MS);
    rig.fault(Fault::DeviceLocked);
    rig.run(3_000 * MS);
    assert_eq!(rig.phone().counters().remote_executions, 0);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    assert_eq!(
        rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)
            .len(),
        1
    );
    assert!(rig.state().doubt().is_some());
    rig.check();
    rig.check_replay();
}

#[test]
fn an_answer_for_another_command_is_a_defect() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().wrong_ack = true;
    let id = rig.begin(Some(7), button(true));
    rig.run(100 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    assert_eq!(rig.reports(Report::InternalDefect), 1);
    assert!(!rig.is_open());
    rig.check();
}

#[test]
fn a_backend_that_cannot_be_created_is_a_failed_attempt() {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    rig.stage().no_backend = Some(ErrorKind::UnsupportedOperation);
    rig.start();
    rig.go_live();
    rig.run(5_000 * MS);
    assert_eq!(rig.calls(Method::Connect), 0);
    assert!(rig.has(ClosingCause::ControlUnavailable));
    rig.user(UserEvent::Stop);
    rig.run(10 * MS);
    assert!(!rig.is_live(), "there is nothing to wait for");
    rig.check();
    rig.check_replay();
}

/// The attempt takes too long. The next one starts on a clean link.
#[test]
fn a_connection_attempt_has_a_limit_and_is_cleared_up() {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    rig.stage().stuck = Stuck {
        connect: true,
        ..Stuck::default()
    };
    rig.start();
    rig.go_live();
    let start = rig.times(|m| m == Method::Connect, Mark::Called)[0];
    rig.run(6_000 * MS);
    let given_up = rig.times(|m| m == Method::Connect, Mark::Dropped);
    assert_eq!(given_up, [start + 5_000 * MS]);
    rig.stage().stuck = Stuck::default();
    let attempt = rig.state().needed_attempt(Subsystem::Control);
    rig.send(mirrorbridge_orchestrator::Event::AttemptDue {
        session_id: SESSION,
        subsystem: Subsystem::Control,
        attempt_id: attempt.expect("the state asks for one"),
    });
    rig.run(100 * MS);
    let order: Vec<_> = rig
        .stage()
        .calls
        .iter()
        .map(|(_, m, mark)| (*m, *mark))
        .collect();
    let cleared = order
        .iter()
        .position(|c| *c == (Method::Disconnect, Mark::Returned));
    let again = order
        .iter()
        .rposition(|c| *c == (Method::Connect, Mark::Called));
    assert!(
        cleared.expect("a disconnect") < again.expect("a connect"),
        "{order:?}"
    );
    rig.check();
    rig.check_replay();
}

/// The backend object stays, and the next connection of it has a new epoch.
#[test]
fn a_lost_link_is_followed_by_a_new_one() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(Some(7), button(true));
    rig.run(20 * MS);
    rig.clear();
    rig.fault(Fault::Disconnect);
    rig.run(1_000 * MS);
    assert_eq!(
        rig.calls(Method::Release),
        0,
        "nobody is there to release it"
    );
    assert!(
        rig.has(ClosingCause::ReleasePending),
        "and nobody forgets it"
    );
    let attempt = rig.state().needed_attempt(Subsystem::Control);
    rig.send(mirrorbridge_orchestrator::Event::AttemptDue {
        session_id: SESSION,
        subsystem: Subsystem::Control,
        attempt_id: attempt.expect("the state asks for one"),
    });
    rig.run(1_000 * MS);
    rig.frame();
    rig.run(1_000 * MS);
    assert_eq!(rig.state().control_epoch(), Some(2));
    assert_eq!(rig.calls(Method::Release), 1, "before anything else");
    assert_eq!(rig.phone().pressed(), 0);
    assert!(!rig.has(ClosingCause::ReleasePending));
    assert_eq!(rig.stage().phones.len(), 1);
    rig.check();
    rig.check_replay();
}

/// The old backend cleans up and closes before the other one connects.
#[test]
fn another_backend_waits_for_the_end_of_the_first_one() {
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        script.cleanups = [Outcome::Succeed, Outcome::SucceedAfterUs(200 * MS)].into();
        script.disconnects = [Outcome::SucceedAfterUs(100 * MS)].into();
    });
    rig.begin(Some(7), button(true));
    rig.run(20 * MS);
    rig.clear();
    let start = rig.now();
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(400 * MS);
    let connect = rig.times(|m| m == Method::Connect, Mark::Called);
    assert_eq!(connect.len(), 1);
    assert!(connect[0] >= start + 300 * MS, "{}", connect[0] - start);
    assert_eq!(rig.stage().phones.len(), 2);
    assert_eq!(rig.stage().phones[0].pressed(), 0);
    rig.check();
    rig.check_replay();
}

/// A backend that did not even close its link is not used again.
#[test]
fn a_backend_that_does_not_close_is_replaced() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().stuck.disconnect = true;
    rig.user(UserEvent::Stop);
    rig.run(2_000 * MS);
    rig.stage().stuck = Stuck::default();
    rig.session += 1;
    rig.input_id = 0;
    rig.open();
    assert_eq!(rig.stage().phones.len(), 2);
    let id = rig.begin(None, tap());
    rig.run(20 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    rig.check();
}

#[test]
fn a_second_actor_goes_on_from_the_state_of_the_first_one() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let epochs = |state: &State| (state.stream_epoch(), state.control_epoch());
    let old = epochs(&rig.state());
    let (unused, _inbox) = mirrorbridge_orchestrator::inbox();
    drop(std::mem::replace(&mut rig.outbox, unused));
    rig.stage().outbox = None;
    rig.run(3_000 * MS);
    let state = rig.ended.take().expect("the actor returned");
    let mut next = Rig::resume(state, rig.now(), CoordinateMode::Both, |_| {});
    next.session = SESSION + 1;
    next.open();
    let new = epochs(&next.state());
    assert!(new > old, "{new:?} after {old:?}: no number is used twice");
}

/// The clipboard goes to its own port, and never into the state or a description.
#[test]
fn a_clipboard_answer_reaches_only_its_port() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let write = mirrorbridge_contracts::ControlCommand::ClipboardWrite {
        text: "synthetic".into(),
    };
    rig.begin(None, write);
    rig.run(20 * MS);
    rig.begin(None, mirrorbridge_contracts::ControlCommand::ClipboardRead);
    rig.run(20 * MS);
    assert_eq!(rig.stage().clipboard.len(), 1);
    assert!(!format!("{:?}", rig.state()).contains("synthetic"));
    assert!(!rig.story().contains("synthetic"));
}
