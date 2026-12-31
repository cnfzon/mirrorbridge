//! KI-18 and KI-38, as they were found in the version before step S6. Every test here failed
//! there. They use nothing that is new since then, so the same file runs on both versions.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CommandIdentity, CoordinateMode, Delivery, ErrorKind,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::{
    CommandScript, MockHandle, MockScript, Outcome, RemoteBehavior, TraceStep,
};
use mirrorbridge_orchestrator::{ClosingCause, ControlEvent, Event, UserEvent};
use rig::Rig;
use support::{button, capabilities, key, other_target, second_target, target, Sim, MS, SESSION};

/// The user holds a button on a phone whose backend cannot release it any more, and chooses
/// another backend.
fn leave_a_pressed_button() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    sim.user(UserEvent::SelectControl(other_target()));
    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Err(ErrorKind::Timeout));
    sim
}

#[test]
fn ki_18_another_backend_cannot_release_what_the_first_one_pressed() {
    let mut sim = leave_a_pressed_button();
    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    sim.confirm();
    sim.run(1_000 * MS);
    assert!(sim.has(ClosingCause::ReleasePending));
    assert!(!sim.is_open());
}

#[test]
fn ki_18_a_new_session_does_not_forget_what_is_pressed() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    sim.user(UserEvent::Stop);
    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Err(ErrorKind::Timeout));
    sim.auto.release = true;
    sim.session = SESSION + 1;
    sim.start(Some(second_target()));
    sim.go_live();
    sim.confirm();
    sim.run(1_000 * MS);
    assert!(sim.has(ClosingCause::ReleasePending));
    assert!(!sim.is_open());
}

fn steps(phone: &MockHandle) -> Vec<(u64, TraceStep)> {
    let trace = phone.trace();
    trace
        .iter()
        .map(|entry| (entry.at_us, entry.step))
        .collect()
}

/// The real actor and two mock phones. The first one shows that the button is still down.
#[test]
fn ki_18_input_stays_closed_while_the_first_phone_holds_a_button() {
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.cleanups.push_back(Outcome::Succeed); // The first connection.
        script
            .cleanups
            .push_back(Outcome::Fail(ErrorKind::Transient));
    });
    rig.stage().scripts.push_back(MockScript {
        capabilities: capabilities(CoordinateMode::Relative),
        ..MockScript::default()
    });
    let first = rig.phone();
    rig.begin(Some(1), button(true));
    rig.run(50 * MS);
    assert_eq!(first.pressed(), 1);
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(1_000 * MS);
    rig.confirm();
    rig.frame();
    rig.run(1_000 * MS);
    println!("closed by: {:?}", rig.state().closing_causes());
    println!("first phone:  {:?}", steps(&first));
    println!("second phone: {:?}", steps(&rig.phone()));
    println!("input: {:?}", rig.stage().gates);
    assert_eq!(first.pressed(), 1, "nobody has released it");
    assert!(!rig.is_open(), "a new command could be sent");
}

/// The first release has ended before the backend reports the end of the operation.
#[test]
fn ki_38_a_release_follows_the_end_of_the_operation() {
    for needs_user in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let sequence = sim.dispatch(None, key(true));
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            error: needs_user.then(|| ErrorKind::PermissionDenied.into()),
            longest_us: None,
        });
        let (epoch, id, attempt) = sim.release();
        assert!(!sim.state.is_closed_by(ClosingCause::ReleasePending));
        sim.clear();
        sim.wait(100 * MS);
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        let ended = BackendEventKind::OperationEnded {
            command_sequence: sequence,
        };
        sender.send(ended, sim.now);
        sim.observe(receiver.read());
        assert_eq!(sim.releases(), 1, "needs the user: {needs_user}");
        assert_eq!(sim.release(), (epoch, id, attempt + 1));
    }
}

/// The key goes down on the phone after the first release. Only a later one lets go of it.
#[test]
fn ki_38_nothing_stays_pressed_after_the_end_of_the_operation() {
    let command = CommandIdentity {
        session_id: SESSION,
        control_epoch: 1,
        sequence: 1,
    };
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        let late = CommandScript {
            remote: RemoteBehavior::ExecuteAfterUs(1_700 * MS),
            ..CommandScript::default()
        };
        script.commands.insert(command, late);
    });
    let id = rig.begin(None, key(true));
    assert_eq!(rig.identity(id), Some(command));
    rig.run(1_900 * MS);
    println!("phone: {:?}", steps(&rig.phone()));
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    assert!(rig.state().doubt().is_none_or(|doubt| doubt.end_reported()));
    assert_eq!(rig.phone().pressed(), 0);
}

/// Both together: whatever the session, one phone is never taken for another.
#[test]
fn ki_18_the_same_kind_of_backend_is_not_the_same_phone() {
    for device in [None, other_target().device] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.perform(Some(1), button(true));
        sim.auto.release = false;
        let next = mirrorbridge_orchestrator::ControlTarget { device, ..target() };
        sim.user(UserEvent::SelectControl(next));
        let (epoch, id, attempt) = sim.release();
        sim.finish_cleanup(epoch, id, attempt, Err(ErrorKind::Timeout));
        let (epoch, id, attempt) = sim.release();
        sim.finish_cleanup(epoch, id, attempt, Ok(()));
        sim.send(Event::Tick);
        assert!(sim.has(ClosingCause::ReleasePending), "{device:?}");
    }
}
