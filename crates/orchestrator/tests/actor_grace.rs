//! RT-04-06 (in part), RT-04-07 and RT-04-23 through the actor: how a running command
//! ends, and that the release waits for it. Virtual time and a mock, so no evidence about
//! a phone.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    CommandIdentity, ControlCommand, CoordinateMode, Delivery, RecoveryReason,
};
use mirrorbridge_control::mock::{Answer, CommandScript, Fault, TraceStep};
use mirrorbridge_orchestrator::{ClosingCause, ControlEvent, Event, Report, UiEvent, UserEvent};
use rig::{Mark, Method, Rig, Stuck};
use support::{button, dpi, tap, CENTER, MS, SESSION};

fn is_execute(method: Method) -> bool {
    matches!(method, Method::Execute(_))
}

/// Input is open and a gesture of 5 s has run for 100 ms.
fn gesture() -> (Rig, u64) {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let press = ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 5_000,
    };
    let id = rig.begin(Some(7), press);
    rig.run(100 * MS);
    assert_eq!((rig.executions(), rig.delivery(id)), (1, None));
    rig.clear();
    (rig, id)
}

/// The command was given up at `at`, and one release followed it.
fn ended_at(rig: &Rig, id: u64, at: u64) {
    assert_eq!(rig.times(is_execute, Mark::Dropped), [at]);
    assert_eq!(rig.times(|m| m == Method::Release, Mark::Called), [at]);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    rig.check();
    rig.check_replay();
}

#[test]
fn rt_04_07_a_lock_ends_a_running_command_at_once() {
    let (mut rig, id) = gesture();
    let start = rig.now();
    rig.fault(Fault::DeviceLocked);
    rig.run(3_000 * MS);
    ended_at(&rig, id, start);
    assert!(rig.has(ClosingCause::DeviceLocked));
}

#[test]
fn rt_04_07_a_geometry_change_leaves_a_running_command_500_ms() {
    let (mut rig, id) = gesture();
    let start = rig.now();
    rig.fault(Fault::GeometryChanged(None));
    rig.run(3_000 * MS);
    ended_at(&rig, id, start + 500 * MS);
}

/// It ends in time, so it keeps its result, and nobody has to doubt anything.
#[test]
fn rt_04_07_a_command_may_end_within_its_grace_time() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let press = ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 300,
    };
    let id = rig.begin(Some(7), press);
    rig.clear();
    rig.fault(Fault::GeometryChanged(None));
    rig.run(1_000 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert_eq!(rig.times(is_execute, Mark::Dropped), []);
    let end = rig.times(is_execute, Mark::Returned);
    assert_eq!(rig.times(|m| m == Method::Release, Mark::Called), end);
    rig.frame();
    rig.run(1_000 * MS);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    rig.check();
    rig.check_replay();
}

#[test]
fn rt_04_23_a_lock_100_ms_after_a_geometry_change_ends_the_grace_time() {
    let (mut rig, id) = gesture();
    let start = rig.now();
    rig.fault(Fault::GeometryChanged(None));
    rig.run(100 * MS);
    assert_eq!(rig.times(is_execute, Mark::Dropped), []);
    rig.fault(Fault::DeviceLocked);
    rig.run(3_000 * MS);
    ended_at(&rig, id, start + 100 * MS);
}

#[test]
fn rt_04_23_a_stop_499_ms_after_a_geometry_change_ends_the_grace_time() {
    let (mut rig, id) = gesture();
    let start = rig.now();
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(499 * MS);
    rig.user(UserEvent::Stop);
    rig.run(3_000 * MS);
    ended_at(&rig, id, start + 499 * MS);
    assert!(!rig.is_live());
}

/// Every new change of the geometry is one more reason, and none of them extends the time.
#[test]
fn many_geometry_changes_do_not_extend_the_grace_time() {
    let (mut rig, id) = gesture();
    let start = rig.now();
    for step in 0..60 {
        rig.ui(UiEvent::DpiChanged(dpi(if step % 2 == 0 {
            144
        } else {
            96
        })));
        rig.run(10 * MS);
    }
    rig.run(2_000 * MS);
    ended_at(&rig, id, start + 500 * MS);
}

/// RT-04-06 up to the release: the doubt keeps input closed, and nothing sends the command again.
/// The recovery after it is in `actor_recovery.rs`, under the same contract.
#[test]
fn rt_04_06_a_timeout_closes_discards_drops_records_and_releases_in_this_order() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().stuck = Stuck {
        execute: true,
        ..Stuck::default()
    };
    let running = rig.begin(Some(7), button(true));
    let start = rig.times(is_execute, Mark::Called)[0];
    rig.run(1_490 * MS);
    let waiting = rig.give(None, tap());
    assert_eq!(rig.outcome(waiting), None);
    rig.clear();
    rig.run_until(start + 1_500 * MS - 1);
    assert_eq!((rig.executions(), rig.is_open()), (0, true));
    assert_eq!(rig.times(is_execute, Mark::Dropped), []);
    rig.run(1);
    let limit = start + 1_500 * MS;
    assert_eq!(rig.stage().gates, [(limit, false)], "1. the gate closes");
    assert!(rig.refusal(waiting).is_some(), "2. the queue is emptied");
    let mut order: Vec<_> = rig.stage().calls.clone();
    order.retain(|(_, method, _)| is_execute(*method) || *method == Method::Release);
    let marks: Vec<_> = order.iter().map(|(at, _, mark)| (*at, *mark)).collect();
    assert_eq!(
        marks,
        [(limit, Mark::Dropped), (limit, Mark::Called)],
        "3. the future is dropped, and 5. the release follows"
    );
    assert_eq!(rig.delivery(running), Some(Delivery::Unknown), "4.");
    rig.run(10_000 * MS);
    let batches = rig.stage().batches.clone();
    let mut events = batches.iter().flat_map(|(_, events)| events);
    let is_answer = |event: &Event| {
        let Event::Control { event, .. } = event else {
            return false;
        };
        matches!(event, ControlEvent::CleanupFinished { cleanup_id: 2, .. })
    };
    assert!(events.any(is_answer));
    assert!(
        rig.state().doubt().is_some(),
        "6. no recovery without evidence"
    );
    let view = rig.state().snapshot().expect("a session");
    let recovery = view.control.recovery;
    assert_eq!(recovery, Some(RecoveryReason::UnknownOperation));
    assert!(!rig.is_open());
    assert_eq!(
        (rig.executions(), rig.reports(Report::UnknownResult)),
        (0, 1)
    );
    rig.check();
    rig.check_replay();
}

/// The mock keeps its own limit of the same length. Both are ready in the same moment, and
/// the word of the backend comes first. The phone did it, so both say `Unknown`.
#[test]
fn a_backend_that_ends_at_the_limit_reports_for_itself() {
    let identity = CommandIdentity {
        session_id: SESSION,
        control_epoch: 1,
        sequence: 1,
    };
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        let lost = CommandScript {
            answer: Answer::Lost,
            ..CommandScript::default()
        };
        script.commands.insert(identity, lost);
    });
    rig.clear();
    let id = rig.begin(None, tap());
    let start = rig.times(is_execute, Mark::Called)[0];
    rig.run(4_000 * MS);
    assert_eq!(rig.times(is_execute, Mark::Returned), [start + 1_500 * MS]);
    assert_eq!(rig.times(is_execute, Mark::Dropped), []);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    let steps = rig.steps();
    let ran = steps.iter().filter(|s| **s == TraceStep::RemoteExecuted);
    assert_eq!(ran.count(), 1, "RT-04-02: exactly once");
    rig.check();
}
