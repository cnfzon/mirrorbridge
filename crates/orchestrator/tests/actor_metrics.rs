//! RT-05-31 with the real actor: the metrics cannot be read (ADR-0005, points 7 and 8;
//! ADR-0017). One failure ends the old metrics for good. Input at a position waits for new
//! ones, relative input goes on where the backend has it, and nobody reconnects.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    CoordinateMode, Delivery, DeviceMetrics, ErrorKind, Orientation, Rotation,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{ClosingCause, CommandOutcome, Refusal, Subsystem, UiEvent};
use rig::{Mark, Method, Rig};
use support::{
    capabilities, dpi, landscape, metrics, motion, portrait, reconnects, scroll, tap, CENTER, MS,
};

const S: u64 = 1_000 * MS;
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

/// How the metrics fail.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Failure {
    Error(ErrorKind),
    Missing,
    Hangs,
    Senseless(DeviceMetrics),
}

const NO_WIDTH: DeviceMetrics = DeviceMetrics {
    width_pt: 0.0,
    height_pt: 800.0,
    scale: 3.0,
    rotation: Rotation::R0,
};

const FAILURES: [Failure; 5] = [
    Failure::Error(ErrorKind::Transient),
    Failure::Error(ErrorKind::Internal),
    Failure::Missing,
    Failure::Hangs,
    Failure::Senseless(NO_WIDTH),
];

fn fail(rig: &Rig, failure: Failure) {
    let mut stage = rig.stage();
    match failure {
        Failure::Error(kind) => stage.metrics_fail = Some(Err(kind)),
        Failure::Missing => stage.metrics_fail = Some(Ok(())),
        Failure::Hangs => stage.stuck.metrics = true,
        Failure::Senseless(metrics) => stage.metrics_are = Some(metrics),
    }
}

fn work(rig: &Rig, metrics: Option<DeviceMetrics>) {
    let mut stage = rig.stage();
    stage.metrics_fail = None;
    stage.stuck.metrics = false;
    stage.metrics_are = metrics;
}

fn ready(mode: CoordinateMode) -> Rig {
    let mut rig = Rig::active(mode, |_| {});
    rig.run(20 * MS);
    assert!(rig.is_open());
    rig.clear();
    rig
}

/// The time passes, and the picture goes on with 100 Hz.
fn live(rig: &mut Rig, duration: u64) {
    let end = rig.now() + duration;
    while rig.now() < end {
        rig.frame();
        rig.run(10 * MS);
    }
}

/// Nothing at a position is sent, and relative input goes on where the backend has it.
fn assert_limited(rig: &mut Rig, mode: CoordinateMode, context: &str) {
    assert_eq!(rig.is_open(), mode != CoordinateMode::Absolute, "{context}");
    let before = rig.executions();
    // A wheel without positions ignores the position of a scroll (ADR-0010).
    let at_a_position = match mode {
        CoordinateMode::Relative => vec![tap()],
        _ => vec![tap(), scroll(Some(CENTER))],
    };
    for command in at_a_position {
        let id = rig.give(None, command);
        rig.run(260 * MS);
        let outcome = rig.outcome(id).expect("an end");
        let refused = matches!(
            outcome,
            CommandOutcome::NotSent(Refusal::Rejected(_) | Refusal::GateClosed(_))
        );
        assert!(refused, "{context}: {outcome:?}");
    }
    assert_eq!(
        rig.executions(),
        before,
        "{context}: refused before any I/O"
    );
    if mode != CoordinateMode::Absolute {
        for command in [motion(), scroll(None)] {
            // A check that waited too long may hold it back for one read.
            let id = rig.give(None, command);
            rig.run(60 * MS);
            let sent = matches!(rig.outcome(id), Some(CommandOutcome::Dispatched(_)));
            assert!(sent, "{context}: {:?}", rig.outcome(id));
        }
    }
}

/// The connection is as good as before.
fn assert_connected(rig: &Rig, context: &str) {
    let state = rig.state();
    assert_eq!(state.needed_attempt(Subsystem::Control), None, "{context}");
    assert_eq!(state.failed_checks(), Some(0), "{context}");
    for method in [Method::Connect, Method::Disconnect] {
        assert_eq!(rig.calls(method), 0, "{context}: {method:?}");
    }
}

fn assert_works(rig: &mut Rig, expected: DeviceMetrics, context: &str) {
    assert!(
        rig.is_open(),
        "{context}: {:?}",
        rig.state().closing_causes()
    );
    let used = rig.state().geometry().expect("a snapshot").metrics();
    assert_eq!(used, Some(expected), "{context}");
    let id = rig.begin(None, tap());
    rig.run(50 * MS);
    let done = Some(Delivery::BackendAcknowledged);
    assert_eq!(rig.delivery(id), done, "{context}");
}

/// A snapshot is in use, or a barrier waits. The metrics come back equal or different.
#[test]
fn rt_05_31_every_failure_in_every_mode_and_every_return() {
    for mode in MODES {
        for failure in FAILURES {
            for in_use in [true, false] {
                for other in [false, true] {
                    let context = format!("{mode:?} {failure:?} in use: {in_use} other: {other}");
                    let mut rig = ready(mode);
                    let old = rig.state().geometry_epoch();
                    fail(&rig, failure);
                    if !in_use {
                        rig.fault(Fault::GeometryChanged(Some(portrait())));
                    }
                    live(&mut rig, 4 * S);
                    assert_connected(&rig, &context);
                    if mode == CoordinateMode::Relative {
                        assert_eq!(rig.calls(Method::Metrics), 0, "{context}");
                        assert!(rig.is_open(), "{context}: nobody needs them");
                        rig.check();
                        continue;
                    }
                    assert!(rig.state().geometry_epoch() > old, "{context}");
                    assert!(
                        rig.state().geometry().is_none_or(|g| g.metrics().is_none()),
                        "{context}: the old ones are gone"
                    );
                    if failure == Failure::Hangs {
                        // The next check runs already, so only the position can be tried.
                        let before = rig.executions();
                        let id = rig.give(None, tap());
                        rig.run(260 * MS);
                        let outcome = rig.outcome(id);
                        let is_refused = matches!(outcome, Some(CommandOutcome::NotSent(_)));
                        assert!(is_refused, "{context}: {outcome:?}");
                        assert_eq!(rig.executions(), before, "{context}");
                    } else {
                        assert_limited(&mut rig, mode, &context);
                    }
                    let expected = if other {
                        metrics(400.0, 860.0)
                    } else {
                        portrait()
                    };
                    work(&rig, Some(expected));
                    live(&mut rig, 3 * S);
                    assert_connected(&rig, &context);
                    assert_works(&mut rig, expected, &context);
                    rig.check();
                    rig.check_replay();
                }
            }
        }
    }
}

/// A backend whose metrics hang keeps the connection. Each check takes its whole limit, and
/// relative input still goes in between: for about 1,000 of every 2,500 ms, because each check
/// goes first after 1,000 ms. In particular, the check does not start the barrier each time.
#[test]
fn rt_05_31_metrics_that_hang_leave_room_for_relative_input() {
    let mut rig = ready(CoordinateMode::Both);
    fail(&rig, Failure::Hangs);
    let mut sent = 0;
    for _ in 0..200 {
        rig.frame();
        let id = rig.give(None, motion());
        rig.run(100 * MS);
        sent += usize::from(rig.identity(id).is_some());
    }
    assert_connected(&rig, "hangs");
    println!("{sent} of 200 movements were sent");
    assert!(sent >= 60, "{sent}");
    rig.check();
    rig.check_replay();
}

/// The first failure ends the snapshot at once. A tap that arrives with it is not sent.
#[test]
fn rt_05_31_the_first_failure_ends_the_snapshot_before_the_next_command() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        let mut rig = ready(mode);
        fail(&rig, Failure::Missing);
        let before = rig.state().geometry_epoch();
        while rig
            .times(|m| m == Method::Metrics, Mark::Returned)
            .is_empty()
        {
            assert_eq!(rig.state().geometry_epoch(), before);
            rig.run(1);
        }
        assert!(rig.state().geometry_epoch() > before, "{mode:?}: at once");
        assert!(!rig.is_open() && rig.has(ClosingCause::GeometryPending));
        let id = rig.give(None, tap());
        rig.run(210 * MS);
        assert!(rig.refusal(id).is_some());
        assert_eq!(rig.executions(), 0);
        rig.check();
        rig.check_replay();
    }
}

/// The health part fails too: that counts, and three in a row end the connection.
#[test]
fn rt_05_31_failures_of_both_parts_count_as_failures_of_the_health_check() {
    let mut rig = ready(CoordinateMode::Both);
    fail(&rig, Failure::Error(ErrorKind::Transient));
    rig.stage().health_fails = Some(ErrorKind::Transient);
    while rig.is_open() {
        assert!(rig.now() < 60 * S);
        let ended = rig.times(|m| m == Method::Health, Mark::Returned).len();
        assert_eq!(rig.state().failed_checks().map(usize::from), Some(ended));
        rig.run(MS);
    }
    assert_eq!(rig.calls(Method::Health), 3, "not before the third one");
    rig.run(1_100 * MS);
    assert!(reconnects(&rig.state(), Subsystem::Control));
    assert_eq!(rig.calls(Method::Metrics), 0, "without health, no metrics");
    rig.check();
    rig.check_replay();
}

/// Every second read fails for a minute. The connection stays, and input at a position is
/// open only with metrics from after the last failure.
#[test]
fn rt_05_31_metrics_that_come_and_go_never_reconnect() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        let mut rig = ready(mode);
        live(&mut rig, S / 2); // The reads are in the middle of each second.
        let mut open = [0, 0];
        for second in 0..60 {
            let fails = second % 2 == 0;
            if fails {
                fail(&rig, Failure::Missing);
            } else {
                work(&rig, None);
            }
            live(&mut rig, S);
            open[usize::from(fails)] += usize::from(rig.is_open());
            let has = rig
                .state()
                .geometry()
                .is_some_and(|g| g.metrics().is_some());
            assert!(!(fails && has), "{mode:?} {second}: old metrics are in use");
        }
        assert_connected(&rig, "every second");
        assert!(open[0] >= 25, "{mode:?}: {open:?}");
        assert_eq!(open[1] == 0, mode == CoordinateMode::Absolute, "{open:?}");
        println!("{mode:?}: open after good and bad reads: {open:?}");
        assert!(rig.calls(Method::Health) <= 121);
        rig.check();
        rig.check_replay();
    }
}

/// The phone turns while nobody can read its metrics.
#[test]
fn rt_05_31_a_turn_during_the_failure_is_not_forgotten() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        let mut rig = ready(mode);
        fail(&rig, Failure::Missing);
        live(&mut rig, 2 * S);
        rig.stage().orientation = Some(Orientation::LandscapeLeft);
        rig.fault(Fault::GeometryChanged(Some(landscape())));
        live(&mut rig, 2 * S);
        assert_connected(&rig, "turned");
        assert!(rig.state().geometry().is_none_or(|g| g.metrics().is_none()));
        work(&rig, None);
        live(&mut rig, 2 * S);
        // The picture is still upright, so a position would be wrong.
        let id = rig.give(None, tap());
        rig.run(260 * MS);
        assert!(rig.refusal(id).is_some(), "{mode:?}: {:?}", rig.outcome(id));
        assert_eq!(rig.phone().counters().duplicate_dispatches, 0);
        // The phone turns back.
        rig.stage().orientation = Some(Orientation::Portrait);
        rig.fault(Fault::GeometryChanged(Some(portrait())));
        live(&mut rig, 2 * S);
        assert_works(&mut rig, portrait(), "upright again");
        rig.check();
        rig.check_replay();
    }
}

/// The backend changes its mode while the metrics fail.
#[test]
fn rt_05_31_a_change_of_the_mode_during_the_failure() {
    for before in MODES {
        for after in MODES.into_iter().filter(|mode| *mode != before) {
            let context = format!("{before:?} to {after:?}");
            let mut rig = ready(before);
            fail(&rig, Failure::Missing);
            live(&mut rig, 2 * S);
            rig.fault(Fault::CapabilitiesChanged(Box::new(capabilities(after))));
            live(&mut rig, 2 * S);
            assert_connected(&rig, &context);
            assert_limited(&mut rig, after, &context);
            work(&rig, None);
            live(&mut rig, 3 * S);
            assert!(
                rig.is_open(),
                "{context}: {:?}",
                rig.state().closing_causes()
            );
            if after != CoordinateMode::Relative {
                assert_works(&mut rig, portrait(), &context);
            }
            rig.check();
            rig.check_replay();
        }
    }
}

/// Some errors of a read of the metrics are about more than the metrics. They count at once,
/// whether a check or the barrier asked.
#[test]
fn rt_05_31_what_the_metrics_call_says_about_the_phone_is_not_lost() {
    let cases = [
        (ErrorKind::TransportLost, ClosingCause::ControlUnavailable),
        (ErrorKind::StaleSession, ClosingCause::ControlUnavailable),
        (ErrorKind::AuthExpired, ClosingCause::AuthorizationRequired),
        (ErrorKind::DeviceLocked, ClosingCause::DeviceLocked),
    ];
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        for (kind, cause) in cases {
            for in_barrier in [false, true] {
                let context = format!("{mode:?} {kind:?}, barrier: {in_barrier}");
                let mut rig = Rig::active(mode, |script| script.reports_events = false);
                rig.run(20 * MS);
                rig.clear();
                rig.stage().metrics_fail = Some(Err(kind));
                if in_barrier {
                    rig.ui(UiEvent::DpiChanged(dpi(144)));
                }
                while rig.calls(Method::Metrics) == 0 {
                    rig.frame();
                    rig.run(10 * MS);
                }
                rig.run(5 * MS);
                assert_eq!(in_barrier, rig.calls(Method::Health) == 0, "{context}");
                assert!(
                    rig.has(cause),
                    "{context}: {:?}",
                    rig.state().closing_causes()
                );
                live(&mut rig, 500 * MS);
                assert!(!rig.is_open(), "{context}");
                let is_lost = cause == ClosingCause::ControlUnavailable;
                let attempt = rig.state().needed_attempt(Subsystem::Control);
                assert_eq!(attempt.is_some(), is_lost, "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// CR-24: a second change during the read makes its answer useless for the barrier, but not
/// what it says about the phone.
#[test]
fn a_replaced_read_of_the_barrier_still_shows_what_ends_input() {
    let kinds = [
        ErrorKind::DeviceLocked,
        ErrorKind::TransportLost,
        ErrorKind::AuthExpired,
        ErrorKind::StaleSession,
    ];
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        for kind in kinds {
            let context = format!("{mode:?} {kind:?}");
            let mut rig = Rig::active(mode, |script| script.reports_events = false);
            rig.run(20 * MS);
            rig.clear();
            rig.stage().metrics_us = 40 * MS;
            rig.stage().metrics_fail = Some(Err(kind));
            rig.stage().health_us = 2 * MS;
            rig.ui(UiEvent::DpiChanged(dpi(144)));
            while rig.calls(Method::Metrics) == 0 {
                rig.frame();
                rig.run(5 * MS);
            }
            rig.ui(UiEvent::DpiChanged(dpi(120)));
            rig.run(50 * MS);
            rig.stage().metrics_fail = None;
            let cause = match kind {
                ErrorKind::DeviceLocked => ClosingCause::DeviceLocked,
                ErrorKind::AuthExpired => ClosingCause::AuthorizationRequired,
                _ => ClosingCause::ControlUnavailable,
            };
            assert!(
                rig.has(cause),
                "{context}: {:?}",
                rig.state().closing_causes()
            );
            rig.run(50 * MS);
            assert_eq!(rig.executions(), 0, "{context}");
        }
    }
}

/// An unlock is reported while the barrier reads the metrics, and then the read says "locked".
/// Nobody knows which was first, and no other report has to follow. So a new check finds out.
#[test]
fn an_unlock_during_a_read_of_the_barrier_may_be_the_newer_news() {
    for unlocks in [false, true] {
        let mut rig = ready(CoordinateMode::Both);
        rig.stage().metrics_us = 40 * MS;
        rig.stage().metrics_fail = Some(Err(ErrorKind::DeviceLocked));
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        while rig.calls(Method::Metrics) == 0 {
            rig.frame();
            rig.run(5 * MS);
        }
        assert_eq!(rig.calls(Method::Health), 0, "the barrier asks");
        if unlocks {
            rig.fault(Fault::DeviceUnlocked);
        }
        rig.run(50 * MS);
        assert!(rig.has(ClosingCause::DeviceLocked));
        rig.stage().metrics_fail = None;
        live(&mut rig, 3 * S);
        assert_eq!(rig.is_open(), unlocks, "{:?}", rig.state().closing_causes());
    }
}

/// One call of a proof says "locked", so the connection works. It stays, and a backend without
/// events is asked until the phone is unlocked.
#[test]
fn a_lock_that_a_proof_has_seen_as_an_error_can_end() {
    for is_health in [false, true] {
        let mut rig = Rig::active(CoordinateMode::Both, |script| script.reports_events = false);
        rig.run(20 * MS);
        let mut new = support::capabilities(CoordinateMode::Both);
        new.capability_revision += 1;
        rig.stage().health_us = 100 * MS;
        rig.fault(Fault::CapabilitiesChanged(Box::new(new)));
        while !rig.has(ClosingCause::ControlUnavailable) {
            rig.run(MS);
        }
        if is_health {
            rig.stage().health_fails = Some(ErrorKind::DeviceLocked);
        } else {
            rig.stage().metrics_fail = Some(Err(ErrorKind::DeviceLocked));
        }
        live(&mut rig, 1_500 * MS);
        assert!(rig.has(ClosingCause::DeviceLocked), "{is_health}");
        assert_eq!(rig.state().needed_attempt(Subsystem::Control), None);
        rig.stage().health_fails = None;
        rig.stage().metrics_fail = None;
        live(&mut rig, 2_500 * MS);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    }
}
