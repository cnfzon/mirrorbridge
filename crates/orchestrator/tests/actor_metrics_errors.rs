//! CR-33: what an error of `device_metrics` means (ADR-0019).
//!
//! Some errors are about the size of the phone alone, and input that needs no size goes on
//! (ADR-0005, point 7). Others say that the backend must not or cannot work with this phone at
//! all, whichever call found out. Those count at once, like the same error of a health check or
//! of a command. The numbers are the situations of Master Task 007.4.1.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlError, ControlState, CoordinateMode, Delivery, ErrorKind,
    SessionLifecycle,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::{Fault, Outcome};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, GeometryReading, ReadRefusal, Report, Subsystem, UiEvent, UserEvent,
};
use rig::{finish, Mark, Method, Rig};
use support::{button, dpi, motion, other_target, reconnects, tap, Sim, MS};

const S: u64 = 1_000 * MS;
const MODES: [CoordinateMode; 2] = [CoordinateMode::Absolute, CoordinateMode::Both];
const KINDS: [ErrorKind; 16] = [
    ErrorKind::Transient,
    ErrorKind::AuthExpired,
    ErrorKind::HardwareUnsupported,
    ErrorKind::TransportLost,
    ErrorKind::PermissionDenied,
    ErrorKind::UnsupportedOperation,
    ErrorKind::InvalidArgument,
    ErrorKind::InvalidSequence,
    ErrorKind::StaleSession,
    ErrorKind::StaleGeometry,
    ErrorKind::CapabilityChanged,
    ErrorKind::DeviceLocked,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
    ErrorKind::ProtocolMismatch,
    ErrorKind::Internal,
];
/// Only the user can go on after these.
const FATAL: [ErrorKind; 4] = [
    ErrorKind::HardwareUnsupported,
    ErrorKind::ProtocolMismatch,
    ErrorKind::PermissionDenied,
    ErrorKind::AuthExpired,
];

/// What one error of the metrics call has to mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meaning {
    /// Nothing but missing metrics.
    NoMetrics,
    /// Only the user can go on, from this state.
    User(ControlState),
    /// The connection is over, and one new attempt is needed.
    Lost,
    Locked,
    /// The abilities are read again, and input opens after that.
    Recheck,
}

/// Every kind is listed, so a new one needs a decision here.
fn meaning(kind: ErrorKind) -> Meaning {
    match kind {
        ErrorKind::AuthExpired => Meaning::User(ControlState::Unauthorized),
        ErrorKind::PermissionDenied => Meaning::User(ControlState::Failed),
        ErrorKind::HardwareUnsupported | ErrorKind::ProtocolMismatch => {
            Meaning::User(ControlState::Unsupported)
        }
        ErrorKind::TransportLost | ErrorKind::StaleSession => Meaning::Lost,
        ErrorKind::DeviceLocked => Meaning::Locked,
        ErrorKind::CapabilityChanged => Meaning::Recheck,
        ErrorKind::UnsupportedOperation
        | ErrorKind::Transient
        | ErrorKind::Timeout
        | ErrorKind::Cancelled
        | ErrorKind::InvalidArgument
        | ErrorKind::InvalidSequence
        | ErrorKind::StaleGeometry
        | ErrorKind::Internal => Meaning::NoMetrics,
    }
}

/// Who asked for the metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Heartbeat,
    Proof,
    Barrier,
    /// A newer barrier has replaced the read before its answer.
    ReplacedBarrier,
}

const SOURCES: [Source; 4] = [
    Source::Heartbeat,
    Source::Proof,
    Source::Barrier,
    Source::ReplacedBarrier,
];

fn ready(mode: CoordinateMode, reports_events: bool) -> Rig {
    let mut rig = Rig::active(mode, |script| script.reports_events = reports_events);
    rig.run(20 * MS);
    assert!(rig.is_open());
    rig.clear();
    rig
}

fn live(rig: &mut Rig, duration: u64) {
    let end = rig.now() + duration;
    while rig.now() < end {
        rig.frame();
        rig.run(10 * MS);
    }
}

/// A read of the metrics runs, and it will fail in 40 ms.
fn during_the_read(rig: &mut Rig, kind: ErrorKind, source: Source) {
    rig.stage().metrics_fail = Some(Err(kind));
    rig.stage().metrics_us = 40 * MS;
    match source {
        Source::Heartbeat => {}
        Source::Proof => rig.fault(Fault::EventsLost(1)),
        Source::Barrier | Source::ReplacedBarrier => rig.ui(UiEvent::DpiChanged(dpi(144))),
    }
    let start = rig.now();
    while rig.calls(Method::Metrics) == 0 {
        assert!(rig.now() - start < 3 * S);
        rig.frame();
        rig.run(5 * MS);
    }
    let is_barrier = matches!(source, Source::Barrier | Source::ReplacedBarrier);
    assert_eq!(rig.calls(Method::Health) == 0, is_barrier, "{source:?}");
    if source == Source::ReplacedBarrier {
        rig.ui(UiEvent::DpiChanged(dpi(120)));
        rig.settle();
    }
}

/// The time at which the read answers. The mock itself needs 1 ms more.
fn answer(rig: &mut Rig) {
    while rig
        .times(|m| m == Method::Metrics, Mark::Returned)
        .is_empty()
    {
        rig.run(MS / 2);
    }
}

fn state(rig: &Rig) -> ControlState {
    rig.state().snapshot().expect("a session").control.state
}

fn attempt(rig: &Rig) -> bool {
    reconnects(&rig.state(), Subsystem::Control)
}

/// Situations 1 to 8 and 10: every kind, every mode with positions, every source, with and
/// without events. Prints one line for each, and fails after the last one.
#[test]
fn every_error_of_the_metrics_has_one_meaning_whoever_asks() {
    let mut wrong = Vec::new();
    println!("kind | mode | source | events | state | gate closed | attempt | relative sent | calls after");
    for kind in KINDS {
        for mode in MODES {
            for source in SOURCES {
                for reports_events in [true, false] {
                    if source == Source::Proof && !reports_events {
                        continue; // Nobody can lose events then.
                    }
                    let mut rig = ready(mode, reports_events);
                    during_the_read(&mut rig, kind, source);
                    let connects = rig.calls(Method::Connect);
                    answer(&mut rig);
                    let (at_once, closed) = (state(&rig), !rig.is_open());
                    let is_locked = rig.has(ClosingCause::DeviceLocked);
                    rig.stage().metrics_us = 0;
                    if kind == ErrorKind::CapabilityChanged {
                        rig.stage().metrics_fail = None;
                    }
                    rig.clear();
                    // No reconnect has started before that.
                    let is_lost = meaning(kind) == Meaning::Lost;
                    live(&mut rig, if is_lost { 390 * MS } else { 3_300 * MS });
                    let calls = rig.calls(Method::Health)
                        + rig.calls(Method::Metrics)
                        + rig.calls(Method::Connect);
                    let needs_attempt = attempt(&rig);
                    let id = rig.give(None, motion());
                    rig.run(60 * MS);
                    let sent = rig.identity(id).is_some();
                    let found = format!(
                        "{kind:?} | {mode:?} | {source:?} | {reports_events} | {at_once:?} | \
                         {closed} | {needs_attempt} | {sent} | {calls}"
                    );
                    println!("{found}");
                    let is_both = mode == CoordinateMode::Both;
                    let is_right = connects == 0
                        && match meaning(kind) {
                            Meaning::NoMetrics => {
                                !is_locked && !needs_attempt && sent == is_both && calls > 0
                            }
                            Meaning::User(expected) => {
                                at_once == expected
                                    && closed
                                    && state(&rig) == expected
                                    && !needs_attempt
                                    && !sent
                                    && calls == 0
                            }
                            Meaning::Lost => {
                                at_once == ControlState::Recovering
                                    && closed
                                    && needs_attempt
                                    && !sent
                                    && calls == 0
                            }
                            Meaning::Locked => is_locked && closed && !needs_attempt && !sent,
                            Meaning::Recheck => {
                                at_once != ControlState::Ready
                                    && closed
                                    && !needs_attempt
                                    && sent == is_both
                            }
                        };
                    if !is_right {
                        wrong.push(found);
                    }
                    rig.check();
                    rig.check_replay();
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Situation 9, the second read of a barrier: the picture was shown, and input would open.
#[test]
fn a_fatal_error_of_the_second_read_opens_nothing() {
    for mode in MODES {
        for kind in FATAL {
            let mut rig = ready(mode, false);
            rig.stage().metrics_us = 10 * MS;
            rig.ui(UiEvent::DpiChanged(dpi(144)));
            while rig.calls(Method::Metrics) < 2 {
                rig.frame();
                rig.run(5 * MS);
            }
            assert_eq!(rig.calls(Method::Health), 0);
            rig.stage().metrics_fail = Some(Err(kind));
            live(&mut rig, 2 * S);
            assert_eq!(Meaning::User(state(&rig)), meaning(kind), "{mode:?}");
            assert!(!rig.is_open(), "{mode:?} {kind:?}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// Situation 11: the answer names a connection that is over. It says nothing about the new one.
#[test]
fn an_error_from_an_old_connection_does_not_close_the_new_one() {
    for mode in MODES {
        for kind in KINDS {
            let mut sim = Sim::active(mode);
            let old = sim.control_epoch();
            let (sender, mut receiver) = backend_events(sim.session, old);
            sender.send(BackendEventKind::Disconnected, sim.now);
            sim.observe(receiver.read());
            sim.attempt(Subsystem::Control);
            sim.run(S);
            if !sim.is_open() {
                sim.confirm();
                sim.run(S);
            }
            assert!(sim.is_open() && sim.control_epoch() > old);
            let (epoch, view, opened) = (sim.control_epoch(), sim.view(), sim.causes());
            for request_id in [1, sim.geometry_request(), sim.state_request()] {
                let reading = GeometryReading {
                    refusal: Some(ReadRefusal {
                        failure: kind.into(),
                        began_us: sim.now,
                    }),
                    ..GeometryReading::default()
                };
                let read = ControlEvent::GeometryRead {
                    request_id,
                    reading,
                };
                sim.send_control(old, read);
                let check = ControlEvent::StateRead {
                    request_id,
                    began_us: sim.now,
                    result: Err(kind.into()),
                };
                sim.send_control(old, check);
            }
            assert_eq!(sim.view(), view, "{kind:?}");
            assert_eq!((sim.causes(), sim.control_epoch()), (opened, epoch));
            assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
        }
    }
}

/// Situations 12 and 13: a command is in doubt, and its release has failed. Both stay, and
/// nothing is sent again.
#[test]
fn a_fatal_error_keeps_the_doubt_and_the_missing_release() {
    for kind in FATAL {
        for release_fails in [false, true] {
            let context = format!("{kind:?}, release fails: {release_fails}");
            let mut rig = Rig::active(CoordinateMode::Both, |script| {
                if release_fails {
                    script.cleanups =
                        [Outcome::Succeed, Outcome::Fail(ErrorKind::Transient)].into();
                }
            });
            rig.run(20 * MS);
            rig.stage().is_manual = true;
            rig.give(Some(7), button(true));
            rig.run(10 * MS);
            let error = ControlError::new(ErrorKind::Timeout, Delivery::Unknown);
            rig.stage().fails_with = Some(error);
            finish(&rig.shared);
            rig.stage().is_manual = false;
            rig.run(50 * MS);
            let doubt = rig.state().doubt().copied();
            assert!(doubt.is_some(), "{context}");
            assert_eq!(rig.has(ClosingCause::ReleasePending), release_fails);
            let executions = rig.executions();
            rig.stage().metrics_fail = Some(Err(kind));
            rig.clear();
            live(&mut rig, 3 * S);
            assert_eq!(Meaning::User(state(&rig)), meaning(kind), "{context}");
            assert_eq!(
                rig.state().doubt().copied(),
                doubt,
                "{context}: the doubt stays"
            );
            assert_eq!(
                rig.has(ClosingCause::ReleasePending),
                release_fails,
                "{context}"
            );
            assert!(!rig.is_open() && !attempt(&rig), "{context}");
            assert_eq!(rig.executions(), 0, "{context}: {executions} before");
            rig.check();
            rig.check_replay();
        }
    }
}

/// Situation 14: a relative command arrives in the same moment as the error.
#[test]
fn a_relative_command_in_the_same_batch_is_not_sent() {
    for source in [Source::Heartbeat, Source::Proof, Source::Barrier] {
        for kind in FATAL {
            let mut rig = ready(CoordinateMode::Both, true);
            during_the_read(&mut rig, kind, source);
            let until = rig.times(|m| m == Method::Metrics, Mark::Called)[0] + 41 * MS;
            let batches = rig.stage().batches.len();
            rig.run_until(until - 1);
            let id = rig.submit(None, motion()).expect("room");
            rig.stall(1);
            let together = rig.stage().batches[batches..]
                .iter()
                .any(|b| b.1.len() == 2);
            assert!(together, "{source:?} {kind:?}");
            live(&mut rig, S);
            assert!(rig.refusal(id).is_some(), "{source:?} {kind:?}");
            assert_eq!(rig.executions(), 0, "{source:?} {kind:?}");
            assert_eq!(Meaning::User(state(&rig)), meaning(kind), "{source:?}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// Situations 15 and 16: the user stops, or has just chosen another backend.
#[test]
fn a_stop_or_a_newer_backend_in_the_same_batch_wins() {
    for source in [Source::Heartbeat, Source::Proof, Source::Barrier] {
        for kind in FATAL {
            for stops in [true, false] {
                let context = format!("{source:?} {kind:?}, stop: {stops}");
                let mut rig = ready(CoordinateMode::Both, true);
                during_the_read(&mut rig, kind, source);
                let until = rig.times(|m| m == Method::Metrics, Mark::Called)[0] + 41 * MS;
                rig.run_until(until - 1);
                rig.user(if stops {
                    UserEvent::Stop
                } else {
                    UserEvent::SelectControl(other_target())
                });
                rig.stall(1);
                assert!(!rig.is_open(), "{context}");
                rig.stage().metrics_fail = None;
                rig.stage().metrics_us = 0;
                live(&mut rig, 2 * S);
                if stops {
                    let view = rig.state().snapshot().expect("a session");
                    assert_eq!(view.lifecycle, SessionLifecycle::Stopped, "{context}");
                } else {
                    assert_eq!(state(&rig), ControlState::Ready, "{context}");
                    rig.confirm();
                    live(&mut rig, 100 * MS);
                    assert!(
                        rig.is_open(),
                        "{context}: {:?}",
                        rig.state().closing_causes()
                    );
                }
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// The user goes on after each of them, and the new connection is not harmed.
#[test]
fn the_user_can_go_on_after_a_fatal_error() {
    for kind in FATAL {
        let mut rig = ready(CoordinateMode::Both, true);
        during_the_read(&mut rig, kind, Source::Heartbeat);
        answer(&mut rig);
        live(&mut rig, S);
        rig.stage().metrics_fail = None;
        rig.stage().metrics_us = 0;
        assert_eq!(rig.calls(Method::Connect), 0, "{kind:?}: nobody else tries");
        rig.user(if kind == ErrorKind::AuthExpired {
            UserEvent::Reauthorized
        } else {
            UserEvent::RetryControl
        });
        live(&mut rig, S);
        rig.confirm();
        live(&mut rig, S);
        assert!(
            rig.is_open(),
            "{kind:?}: {:?}",
            rig.state().closing_causes()
        );
        let id = rig.begin(None, tap());
        rig.run(50 * MS);
        assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
        rig.check();
        rig.check_replay();
    }
}

/// The backend says again and again that its abilities change, although the health part is good.
/// The connection works, so nothing connects again. Input stays closed, one check a second asks,
/// and the first good answer opens input.
#[test]
fn abilities_that_keep_changing_do_not_end_the_connection() {
    for mode in MODES {
        for source in [Source::Heartbeat, Source::Proof] {
            let context = format!("{mode:?} {source:?}");
            let mut rig = ready(mode, true);
            during_the_read(&mut rig, ErrorKind::CapabilityChanged, source);
            answer(&mut rig);
            rig.stage().metrics_us = 0;
            rig.clear();
            for _ in 0..10 {
                live(&mut rig, S);
                assert!(!rig.is_open() && !attempt(&rig), "{context}");
            }
            let checks = rig.calls(Method::Health);
            assert!((9..=11).contains(&checks), "{context}: {checks}");
            assert_eq!(rig.reports(Report::InternalDefect), 0, "{context}");
            assert_eq!(rig.executions(), 0, "{context}");
            rig.stage().metrics_fail = None;
            live(&mut rig, 1_500 * MS);
            assert!(
                rig.is_open(),
                "{context}: {:?}",
                rig.state().closing_causes()
            );
            assert_eq!(rig.calls(Method::Connect), 0, "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The same from the health part. Three in a row say that this connection does not work.
#[test]
fn a_health_check_that_never_finishes_ends_the_connection() {
    let mut rig = ready(CoordinateMode::Both, true);
    rig.stage().health_fails = Some(ErrorKind::CapabilityChanged);
    rig.fault(Fault::EventsLost(1));
    live(&mut rig, 500 * MS);
    assert!(!rig.is_open() && !attempt(&rig));
    while !attempt(&rig) {
        assert!(rig.calls(Method::Health) <= 3 && !rig.is_open());
        live(&mut rig, 10 * MS);
    }
    assert_eq!(rig.calls(Method::Health), 3);
    assert_eq!(rig.calls(Method::Connect), 0);
    rig.check();
    rig.check_replay();
}

/// The connection ends in the same moment as the answer. Only the user can go on all the same,
/// and nothing tries again by itself.
#[test]
fn a_disconnect_in_the_same_batch_does_not_hide_that_the_user_is_needed() {
    for source in SOURCES {
        for kind in FATAL {
            let mut rig = ready(CoordinateMode::Both, true);
            rig.stage().asks_first = true;
            during_the_read(&mut rig, kind, source);
            let until = rig.times(|m| m == Method::Metrics, Mark::Called)[0] + 41 * MS;
            rig.run_until(until - 1);
            let batches = rig.stage().batches.len();
            rig.fault(Fault::Disconnect);
            rig.stall(1);
            let together = format!("{:?}", rig.stage().batches[batches].1);
            assert!(together.contains(&format!("{kind:?}")), "{together}");
            assert_eq!(Meaning::User(state(&rig)), meaning(kind), "{source:?}");
            live(&mut rig, S);
            assert_eq!(Meaning::User(state(&rig)), meaning(kind), "{source:?}");
            assert!(!attempt(&rig) && !rig.is_open(), "{source:?} {kind:?}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The connection has ended already, so that the link is gone is no news. It is not reported as a
/// defect, and there is still one attempt for the next connection. The barrier does not end with
/// the connection, so somebody still waits for its read.
#[test]
fn a_lost_link_is_no_news_after_a_disconnect() {
    for source in [Source::Heartbeat, Source::Proof, Source::ReplacedBarrier] {
        for kind in [ErrorKind::TransportLost, ErrorKind::StaleSession] {
            let mut rig = ready(CoordinateMode::Both, true);
            rig.stage().asks_first = true;
            during_the_read(&mut rig, kind, source);
            let until = rig.times(|m| m == Method::Metrics, Mark::Called)[0] + 41 * MS;
            rig.run_until(until - 1);
            let batches = rig.stage().batches.len();
            rig.fault(Fault::Disconnect);
            rig.stall(1);
            let together = format!("{:?}", rig.stage().batches[batches].1);
            assert!(together.contains(&format!("{kind:?}")), "{together}");
            assert_eq!(
                rig.reports(Report::InternalDefect),
                0,
                "{source:?} {kind:?}"
            );
            assert_eq!(state(&rig), ControlState::Recovering, "{source:?}");
            assert!(attempt(&rig) && !rig.is_open(), "{source:?} {kind:?}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// An unlock is reported, and the check that has to prove it finds other abilities. Control is
/// not ready then, although it was before the lock.
#[test]
fn a_proof_of_an_unlock_that_finds_other_abilities_leaves_ready() {
    for mode in MODES {
        let mut rig = ready(mode, true);
        rig.fault(Fault::DeviceLocked);
        live(&mut rig, 100 * MS);
        assert_eq!(state(&rig), ControlState::Ready);
        rig.stage().health_fails = Some(ErrorKind::CapabilityChanged);
        rig.clear();
        rig.fault(Fault::DeviceUnlocked);
        rig.run(20 * MS);
        assert_eq!(rig.calls(Method::Health), 1, "{mode:?}");
        assert_eq!(state(&rig), ControlState::Recovering, "{mode:?}");
        assert!(!rig.is_open() && !attempt(&rig), "{mode:?}");
        rig.stage().health_fails = None;
        live(&mut rig, 1_500 * MS);
        assert!(
            rig.is_open(),
            "{mode:?}: {:?}",
            rig.state().closing_causes()
        );
        rig.check();
        rig.check_replay();
    }
}

/// A read of the barrier waits behind the read that finds the error. It is not made any more.
#[test]
fn a_waiting_read_is_not_made_after_a_fatal_error() {
    for kind in FATAL {
        let mut rig = ready(CoordinateMode::Both, true);
        rig.stage().metrics_fail = Some(Err(kind));
        rig.stage().metrics_us = 200 * MS;
        while rig.calls(Method::Metrics) == 0 {
            rig.frame();
            rig.run(5 * MS);
        }
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        while rig
            .times(|m| m == Method::Metrics, Mark::Returned)
            .is_empty()
        {
            rig.frame();
            rig.run(5 * MS);
        }
        assert_eq!(Meaning::User(state(&rig)), meaning(kind));
        live(&mut rig, 3 * S);
        let failed = rig.times(|m| m == Method::Metrics, Mark::Returned)[0];
        let is_question = |m| !matches!(m, Method::Release | Method::Disconnect);
        let later = rig.times(is_question, Mark::Called);
        assert!(later.iter().all(|at| *at < failed), "{kind:?}: {later:?}");
        // Only the user can go on, and that needs another link (KI-34).
        assert_eq!(rig.calls(Method::Disconnect), 1, "{kind:?}");
        rig.check();
        rig.check_replay();
    }
}
