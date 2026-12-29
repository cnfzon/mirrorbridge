//! CR-18: what a health check found must not get lost because the metrics after it fail, hang
//! or are interrupted. The numbers are the cases of Master Task 007.4.
//!
//! These tests use nothing that step S4 added, so they also run with the code of step S3. The
//! record of the step says which of them failed there.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{ControlState, CoordinateMode, ErrorKind, HealthReport};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{ClosingCause, Subsystem, UserEvent};
use rig::{Mark, Method, Rig};
use support::{other_target, MS};

const MODES: [CoordinateMode; 2] = [CoordinateMode::Absolute, CoordinateMode::Both];

fn is_locked(_: u64, report: &mut HealthReport) {
    report.device_locked = Some(true);
}

fn cannot_tell(_: u64, report: &mut HealthReport) {
    report.device_locked = None;
}

fn is_unauthorized(_: u64, report: &mut HealthReport) {
    report.authenticated = false;
}

fn is_disconnected(_: u64, report: &mut HealthReport) {
    report.connected = false;
}

/// How the second part of a check goes wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Metrics {
    Fail,
    Hang,
}

fn prepare(rig: &Rig, metrics: Metrics) {
    let mut stage = rig.stage();
    match metrics {
        Metrics::Fail => stage.metrics_fail = Some(Err(ErrorKind::Transient)),
        Metrics::Hang => stage.stuck.metrics = true,
    }
}

/// Events were lost, and the check that follows brings this report. Its metrics run.
fn check(mode: CoordinateMode, change: rig::Change, metrics: Metrics) -> Rig {
    let mut rig = Rig::active(mode, |_| {});
    rig.run(200 * MS); // The heartbeat of the opening is over.
    rig.clear();
    prepare(&rig, metrics);
    rig.stage().reports.push_back(change);
    rig.fault(Fault::EventsLost(1));
    while rig.calls(Method::Health) == 0 || rig.stage().reports.len() == 1 {
        rig.run(MS);
    }
    rig
}

fn works_again(rig: &Rig) {
    let mut stage = rig.stage();
    stage.metrics_fail = None;
    stage.stuck.metrics = false;
}

/// Time for a check, a barrier and a confirmation. Every later report can tell nothing.
fn wait_and_confirm(rig: &mut Rig) {
    for _ in 0..4 {
        rig.run(1_000 * MS);
        rig.confirm();
        rig.frame();
    }
    rig.run(500 * MS);
}

#[test]
fn cases_1_and_2_a_lock_counts_although_the_metrics_fail_or_hang() {
    for mode in MODES {
        for metrics in [Metrics::Fail, Metrics::Hang] {
            let mut rig = check(mode, is_locked, metrics);
            let context = format!("{mode:?} {metrics:?}");
            rig.run(5 * MS);
            assert!(rig.has(ClosingCause::DeviceLocked), "{context}: at once");
            rig.run(1_600 * MS);
            assert!(rig.has(ClosingCause::DeviceLocked), "{context}");
            assert!(!rig.is_open(), "{context}");
            assert_eq!(
                rig.state().needed_attempt(Subsystem::Control),
                None,
                "{context}: the connection is fine"
            );
            rig.check();
            rig.check_replay();
        }
    }
}

#[test]
fn case_4_a_lost_authorization_counts_although_the_metrics_fail_or_hang() {
    for mode in MODES {
        for metrics in [Metrics::Fail, Metrics::Hang] {
            let mut rig = check(mode, is_unauthorized, metrics);
            let context = format!("{mode:?} {metrics:?}");
            rig.run(5 * MS);
            assert!(rig.has(ClosingCause::AuthorizationRequired), "{context}");
            rig.run(1_600 * MS);
            let control = rig.state().snapshot().expect("a session").control;
            assert_eq!(control.state, ControlState::Unauthorized, "{context}");
            let attempt = rig.state().needed_attempt(Subsystem::Control);
            assert_eq!(attempt, None, "{context}: only the user can go on");
            rig.check();
            rig.check_replay();
        }
    }
}

#[test]
fn case_5_a_dead_link_counts_before_the_metrics_have_an_answer() {
    for mode in MODES {
        let mut rig = check(mode, is_disconnected, Metrics::Hang);
        rig.run(5 * MS);
        let attempt = rig.state().needed_attempt(Subsystem::Control);
        assert!(attempt.is_some(), "{mode:?}: not after 1,500 ms");
        rig.check();
        rig.check_replay();
    }
}

#[test]
fn case_6_a_failure_of_the_metrics_alone_is_no_failure_of_the_connection() {
    for mode in MODES {
        for metrics in [Metrics::Fail, Metrics::Hang] {
            let mut rig = check(mode, |_, _| {}, metrics);
            rig.run(1_600 * MS);
            let context = format!("{mode:?} {metrics:?}");
            let attempt = rig.state().needed_attempt(Subsystem::Control);
            assert_eq!(attempt, None, "{context}: no reconnect");
            assert_eq!(rig.calls(Method::Disconnect), 0, "{context}");
            assert!(rig.has(ClosingCause::GeometryPending) || mode == CoordinateMode::Both);
            works_again(&rig);
            wait_and_confirm(&mut rig);
            assert!(
                rig.is_open(),
                "{context}: {:?}",
                rig.state().closing_causes()
            );
            rig.check();
            rig.check_replay();
        }
    }
}

/// The phone was locked when the user left it. The next target cannot tell anything about a
/// lock, and nobody ever reported an unlock.
#[test]
fn case_8_the_next_target_does_not_hide_a_lock_that_only_the_check_has_seen() {
    for metrics in [Metrics::Fail, Metrics::Hang] {
        for after_ms in [0, 1, 5, 1_000] {
            let mut rig = check(CoordinateMode::Both, is_locked, metrics);
            rig.run(after_ms * MS);
            rig.stage().hides_lock = true;
            works_again(&rig);
            rig.user(UserEvent::SelectControl(other_target()));
            wait_and_confirm(&mut rig);
            assert!(
                !rig.is_open() && rig.has(ClosingCause::DeviceLocked),
                "{metrics:?} after {after_ms} ms: {:?}",
                rig.state().closing_causes()
            );
            rig.check();
            rig.check_replay();
        }
    }
}

#[test]
fn case_9_a_stop_during_the_metrics_ends_the_session_in_time() {
    for change in [is_locked, is_unauthorized, is_disconnected] {
        let mut rig = check(CoordinateMode::Both, change, Metrics::Hang);
        rig.user(UserEvent::Stop);
        let start = rig.now();
        while rig.is_live() {
            rig.run(MS);
            assert!(rig.now() - start <= 2_000 * MS);
        }
        rig.run(3_000 * MS);
        assert_eq!(rig.calls(Method::Health), 1, "nothing follows");
        rig.check();
        rig.check_replay();
    }
}

/// The second gap makes the check useless. The check after it cannot tell.
#[test]
fn case_10_a_gap_during_the_metrics_does_not_hide_a_lock() {
    for metrics in [Metrics::Fail, Metrics::Hang] {
        let mut rig = check(CoordinateMode::Both, is_locked, metrics);
        rig.stage().hides_lock = true;
        works_again(&rig);
        rig.fault(Fault::EventsLost(1));
        wait_and_confirm(&mut rig);
        assert!(
            !rig.is_open() && rig.has(ClosingCause::DeviceLocked),
            "{metrics:?}: {:?}",
            rig.state().closing_causes()
        );
        // Only a report of an unlock, and a check after it, end the lock.
        rig.fault(Fault::DeviceLocked);
        rig.fault(Fault::DeviceUnlocked);
        wait_and_confirm(&mut rig);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.check();
        rig.check_replay();
    }
}

/// A connection that ends is no unlock either.
#[test]
fn a_connection_that_ends_during_the_metrics_does_not_hide_a_lock() {
    let mut rig = check(CoordinateMode::Both, is_locked, Metrics::Hang);
    rig.stage().reports.push_back(cannot_tell);
    rig.fault(Fault::Disconnect);
    rig.run(5 * MS);
    assert!(rig.has(ClosingCause::DeviceLocked));
    assert_eq!(rig.times(|m| m == Method::Metrics, Mark::Returned), []);
    rig.check();
    rig.check_replay();
}
