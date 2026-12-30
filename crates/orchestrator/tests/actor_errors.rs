//! What an error of `execute` says about the connection (CR-16, KI-24).
//!
//! The result of a command and the state of the connection are two questions. The delivery
//! answers the first one and is never changed. The kind of the error answers the second one,
//! and it does so before the next command can be dispatched.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, ControlError, ControlState, CoordinateMode, Delivery,
    ErrorKind, RecoveryReason,
};
use mirrorbridge_control::mock::{Fault, MockScript, Outcome};
use mirrorbridge_control::SlotReading;
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, ControlEvent, Event, Refusal, Report, Subsystem, UserEvent,
};
use rig::{finish, Mark, Method, Rig};
use support::{button, empty_snapshot, key, other_target, tap, Sim, MS, SESSION};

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
const DELIVERIES: [Delivery; 4] = [
    Delivery::NotSent,
    Delivery::Submitted,
    Delivery::BackendAcknowledged,
    Delivery::Unknown,
];

/// What happened to the second command within the turn that heard the end of the first one,
/// and later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Second {
    dispatched: bool,
    executions: usize,
}

/// The first command runs and the second one waits. Then the first one fails. The backend
/// reports no event of its own.
fn fail(reports_events: bool, second_is_key: bool, error: ControlError) -> (Rig, [u64; 2]) {
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        script.reports_events = reports_events;
    });
    rig.run(30 * MS);
    rig.frame();
    rig.settle();
    rig.clear();
    rig.stage().is_manual = true;
    rig.stage().errors.push_back(error);
    let first = rig.give(None, tap());
    rig.run(10 * MS); // The next one may go at once (120 Hz).
    let command = if second_is_key { key(true) } else { tap() };
    let second = rig.give(None, command);
    assert_eq!((rig.executions(), rig.outcome(second)), (1, None));
    finish(&rig.shared);
    rig.settle();
    (rig, [first, second])
}

fn second(rig: &Rig, id: u64) -> Second {
    Second {
        dispatched: matches!(rig.outcome(id), Some(CommandOutcome::Dispatched(_))),
        executions: rig.executions(),
    }
}

/// D1. A backend without events says it only here. So nobody may send the next command and
/// find out later.
#[test]
fn cr_16_nothing_follows_an_error_that_ends_the_authority_to_send() {
    let mut wrong = Vec::new();
    for kind in [
        ErrorKind::DeviceLocked,
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::TransportLost,
        ErrorKind::StaleGeometry,
        ErrorKind::CapabilityChanged,
        ErrorKind::ProtocolMismatch,
        ErrorKind::HardwareUnsupported,
    ] {
        for reports_events in [false, true] {
            for is_key in [false, true] {
                let error = ControlError::not_sent(kind);
                let (rig, [_, waiting]) = fail(reports_events, is_key, error);
                let found = second(&rig, waiting);
                if found.dispatched || found.executions != 1 {
                    wrong.push((kind, reports_events, is_key, found));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of 32: {wrong:#?}", wrong.len());
}

/// The same with a phone that is really locked in the simulation, and not a scripted error.
#[test]
fn cr_16_a_locked_phone_without_events_gets_no_second_command() {
    let mut rig = Rig::active(CoordinateMode::Both, |script| script.reports_events = false);
    rig.frame();
    rig.settle();
    rig.clear();
    rig.fault(Fault::DeviceLocked);
    let ids = [
        rig.submit(None, tap()).expect("room"),
        rig.submit(None, key(true)).expect("room"),
    ];
    rig.run(150 * MS);
    let starts = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called);
    assert_eq!(rig.delivery(ids[0]), Some(Delivery::BackendAcknowledged));
    assert_eq!(starts.len(), 1, "the phone said that it is locked");
}

// --- The whole matrix ---------------------------------------------------------------

/// What must follow from one kind of error, apart from the delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Verdict {
    /// Without a doubt. With one, `Ready` becomes `Recovering`.
    state: ControlState,
    /// Input closes even if nothing was sent.
    closes: bool,
    /// The connection is over. One release is tried, and then a new connection is needed.
    is_over: bool,
    /// Input opens again by itself, if the phone is fine and nothing is in doubt.
    reopens: bool,
    /// It can only come from a defect.
    is_defect: bool,
}

fn verdict(kind: ErrorKind) -> Verdict {
    let goes_on = Verdict {
        state: ControlState::Ready,
        closes: false,
        is_over: false,
        reopens: true,
        is_defect: false,
    };
    let user = |state| Verdict {
        state,
        closes: true,
        reopens: false,
        ..goes_on
    };
    let over = Verdict {
        is_over: true,
        ..user(ControlState::Recovering)
    };
    let checks = Verdict {
        state: ControlState::Recovering,
        closes: true,
        ..goes_on
    };
    match kind {
        ErrorKind::Transient | ErrorKind::Timeout | ErrorKind::Cancelled => goes_on,
        ErrorKind::InvalidArgument => Verdict {
            is_defect: true,
            ..goes_on
        },
        ErrorKind::InvalidSequence => Verdict {
            closes: true,
            is_defect: true,
            ..goes_on
        },
        ErrorKind::StaleGeometry => Verdict {
            closes: true,
            ..goes_on
        },
        ErrorKind::CapabilityChanged | ErrorKind::UnsupportedOperation => checks,
        ErrorKind::Internal => Verdict {
            is_defect: true,
            ..checks
        },
        ErrorKind::DeviceLocked => user(ControlState::Ready),
        ErrorKind::AuthExpired => user(ControlState::Unauthorized),
        ErrorKind::PermissionDenied => user(ControlState::Failed),
        ErrorKind::HardwareUnsupported | ErrorKind::ProtocolMismatch => {
            user(ControlState::Unsupported)
        }
        ErrorKind::TransportLost => over,
        ErrorKind::StaleSession => Verdict {
            is_defect: true,
            ..over
        },
    }
}

/// D2: 16 kinds and 4 deliveries. The delivery stays as the backend said it, and the kind
/// decides about the connection, before the next command.
#[test]
fn cr_16_every_kind_with_every_delivery() {
    println!("kind | delivery | second | gate | state | release | attempt | reopens");
    for kind in KINDS {
        for delivery in DELIVERIES {
            for reports_events in [false, true] {
                let error = ControlError::new(kind, delivery);
                let (mut rig, [first, waiting]) = fail(reports_events, false, error);
                let verdict = verdict(kind);
                let context = format!("{kind:?} {delivery:?} {reports_events}");
                let in_doubt = delivery == Delivery::Unknown;
                let closes = verdict.closes || delivery != Delivery::NotSent;
                assert_eq!(rig.delivery(first), Some(delivery), "{context}");
                assert_eq!(rig.state().doubt().is_some(), in_doubt, "{context}");
                assert_eq!(rig.is_open(), !closes, "{context}");
                let found = second(&rig, waiting);
                assert_eq!(found.dispatched, !closes, "{context}");
                if closes {
                    let refusal = rig.refusal(waiting);
                    assert!(matches!(refusal, Some(Refusal::GateClosed(_))), "{context}");
                }
                let control = rig.state().snapshot().expect("a session").control;
                let state = match verdict.state {
                    ControlState::Ready if in_doubt => ControlState::Recovering,
                    state => state,
                };
                assert_eq!(control.state, state, "{context}");
                let releases = usize::from(closes);
                assert_eq!(rig.calls(Method::Release), releases, "{context}");
                let defects = usize::from(verdict.is_defect);
                assert_eq!(rig.reports(Report::InternalDefect), defects, "{context}");
                rig.run(2 * MS); // The release returns.
                let attempt = rig.state().needed_attempt(Subsystem::Control);
                assert_eq!(attempt.is_some(), verdict.is_over, "{context}");
                assert_eq!(rig.calls(Method::Connect), 0, "{context}: after a delay");
                if reports_events {
                    println!(
                        "{kind:?} | {delivery:?} | {} | {} | {:?} {:?} | {} | {} | {}",
                        if closes { "refused" } else { "dispatched" },
                        if closes { "closed" } else { "open" },
                        control.state,
                        control.recovery,
                        releases,
                        if attempt.is_some() { "needed" } else { "none" },
                        verdict.reopens && !in_doubt,
                    );
                }

                // Later: nothing is sent again, and only the user or S5 can go on where the
                // table says so.
                rig.stage().is_manual = false;
                rig.stage().stuck.connect = true; // The next connection is another story.
                rig.run(5 * MS);
                finish(&rig.shared); // The second command ends, if it was sent.
                for _ in 0..4 {
                    rig.run(500 * MS);
                    rig.frame();
                }
                rig.settle();
                // The phone is not really locked. Without events, the heartbeat finds that out.
                // With them, the unlock has to be reported (ADR-0018).
                let is_polled = kind == ErrorKind::DeviceLocked && !reports_events;
                let opens = (verdict.reopens || is_polled) && !in_doubt;
                assert_eq!(
                    rig.is_open(),
                    opens,
                    "{context}: {:?}",
                    rig.state().closing_causes()
                );
                assert_eq!(rig.executions(), 1 + usize::from(!closes), "{context}");
                let connects = usize::from(verdict.is_over);
                assert_eq!(rig.calls(Method::Connect), connects, "{context}");
                assert!(rig.calls(Method::Release) <= 1, "{context}: one release");
                assert_eq!(rig.state().doubt().is_some(), in_doubt, "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

// --- With other causes --------------------------------------------------------------

/// A press runs, and the actor hears of its end when the test says so. Input is open.
fn running() -> (Rig, u64) {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.run(30 * MS);
    rig.frame();
    rig.settle();
    rig.stage().is_manual = true;
    let id = rig.give(None, key(true));
    rig.run(10 * MS);
    assert_eq!(rig.delivery(id), None);
    rig.clear();
    (rig, id)
}

/// The command ends with this error in the next poll.
fn end_with(rig: &Rig, kind: ErrorKind, delivery: Delivery) {
    rig.stage().fails_with = Some(ControlError::new(kind, delivery));
    finish(&rig.shared);
}

fn causes(rig: &Rig) -> [bool; 4] {
    [
        ClosingCause::DeviceLocked,
        ClosingCause::AuthorizationRequired,
        ClosingCause::GeometryPending,
        ClosingCause::ControlUnavailable,
    ]
    .map(|cause| rig.has(cause))
}

/// The event says the same as the error, in the same batch or later. Nothing happens twice.
#[test]
fn cr_16_an_event_that_says_the_same_changes_nothing() {
    for (kind, fault) in [
        (ErrorKind::DeviceLocked, Fault::DeviceLocked),
        (ErrorKind::AuthExpired, Fault::AuthenticationExpired),
        (ErrorKind::TransportLost, Fault::Disconnect),
        (ErrorKind::StaleGeometry, Fault::GeometryChanged(None)),
    ] {
        for delay in [0, 1, 50 * MS] {
            let (mut rig, id) = running();
            end_with(&rig, kind, Delivery::BackendAcknowledged);
            if delay > 0 {
                rig.run(delay);
            }
            rig.fault(fault.clone());
            rig.run(400 * MS);
            let context = format!("{kind:?} after {delay}");
            assert_eq!(
                rig.delivery(id),
                Some(Delivery::BackendAcknowledged),
                "{context}"
            );
            let locked = usize::from(kind == ErrorKind::DeviceLocked);
            assert_eq!(rig.reports(Report::DeviceLocked), locked, "{context}");
            let is_over = kind == ErrorKind::TransportLost;
            // A second change of the geometry is news, but input is closed already.
            // The event ends the connection before the release begins, or later.
            let releases = usize::from(!is_over || delay > 0);
            assert_eq!(rig.calls(Method::Release), releases, "{context}");
            let attempt = rig.state().needed_attempt(Subsystem::Control);
            assert_eq!(attempt.is_some(), is_over, "{context}");
            assert_eq!(rig.calls(Method::Connect), 0, "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The user stops while the error arrives. The stop wins, and the end of the command counts.
#[test]
fn cr_16_a_stop_together_with_an_error() {
    for kind in KINDS {
        for delivery in DELIVERIES {
            let (mut rig, id) = running();
            end_with(&rig, kind, delivery);
            rig.user(UserEvent::Stop);
            rig.run(3_000 * MS);
            let context = format!("{kind:?} {delivery:?}");
            assert!(!rig.is_live(), "{context}");
            assert_eq!(rig.delivery(id), Some(delivery), "{context}");
            let in_doubt = delivery == Delivery::Unknown;
            assert_eq!(rig.state().doubt().is_some(), in_doubt, "{context}");
            // A key was held, and a release is tried whatever the command said.
            assert_eq!(rig.calls(Method::Release), 1, "{context}");
            assert_eq!(rig.calls(Method::Disconnect), 1, "{context}");
            assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 0, "{context}");
            assert_eq!(rig.phone().pressed(), 0, "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// Input closed before, and a release waits for the end of the command. The error neither
/// asks for a second release nor takes the first one away.
#[test]
fn cr_16_an_error_while_a_release_waits() {
    for kind in KINDS {
        for delivery in DELIVERIES {
            let (mut rig, id) = running();
            rig.fault(Fault::GeometryChanged(None));
            rig.run(100 * MS);
            assert_eq!((rig.is_open(), rig.calls(Method::Release)), (false, 0));
            end_with(&rig, kind, delivery);
            rig.run(400 * MS);
            let context = format!("{kind:?} {delivery:?}");
            assert_eq!(rig.delivery(id), Some(delivery), "{context}");
            assert_eq!(rig.calls(Method::Release), 1, "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The user chose another backend. What the old one says cannot hold up the new one.
#[test]
fn cr_16_an_error_of_a_backend_that_is_being_replaced() {
    for kind in KINDS {
        for delivery in DELIVERIES {
            let (mut rig, id) = running();
            end_with(&rig, kind, delivery);
            rig.user(UserEvent::SelectControl(other_target()));
            rig.run(400 * MS);
            let context = format!("{kind:?} {delivery:?}");
            assert_eq!(rig.delivery(id), Some(delivery), "{context}");
            assert_eq!(rig.calls(Method::Connect), 1, "{context}");
            let control = rig.state().snapshot().expect("a session").control;
            let in_doubt = delivery == Delivery::Unknown;
            let state = if in_doubt {
                ControlState::Recovering
            } else {
                ControlState::Ready
            };
            assert_eq!(control.state, state, "{context}");
            assert!(rig.has(ClosingCause::TargetUnconfirmed), "{context}");
            assert!(!rig.is_open(), "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// Several causes at once. Each of them stays until its own condition is met.
#[test]
fn cr_16_several_causes_in_one_moment() {
    let (mut rig, id) = running();
    end_with(&rig, ErrorKind::DeviceLocked, Delivery::Unknown);
    rig.fault(Fault::AuthenticationExpired);
    rig.fault(Fault::GeometryChanged(None));
    rig.settle();
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    assert_eq!(causes(&rig), [true; 4]);
    assert_eq!(rig.calls(Method::Release), 1);
    assert!(rig.state().doubt().is_some());
    rig.run(500 * MS);
    assert_eq!(rig.calls(Method::Release), 1);
    rig.user(UserEvent::Reauthorized);
    rig.fault(Fault::DeviceUnlocked);
    rig.fault(Fault::Reauthorized);
    rig.run(2_000 * MS);
    // The doubt stays until S6.
    assert!(!rig.is_open() && rig.state().doubt().is_some());
    rig.check();
    rig.check_replay();
}

/// The backend reports the time limit in the same moment in which the actor gives up.
#[test]
fn cr_16_an_error_at_the_time_limit() {
    for kind in [ErrorKind::Timeout, ErrorKind::TransportLost] {
        let (mut rig, id) = running();
        let start = rig.now();
        end_with(&rig, kind, Delivery::Unknown);
        rig.stall(1_500 * MS);
        assert_eq!(
            rig.times(|m| matches!(m, Method::Execute(_)), Mark::Dropped),
            []
        );
        assert_eq!(rig.delivery(id), Some(Delivery::Unknown), "since {start}");
        assert_eq!(rig.reports(Report::UnknownResult), 1);
        rig.check();
        rig.check_replay();
    }
}

/// `Unknown` stays, whatever the kind is, and also after the connection was replaced.
#[test]
fn cr_16_no_kind_ends_a_doubt() {
    for kind in KINDS {
        let (mut rig, id) = running();
        end_with(&rig, kind, Delivery::Unknown);
        rig.settle();
        let doubt = rig.state().doubt().copied();
        assert_eq!(doubt.map(|d| d.command()), rig.identity(id), "{kind:?}");
        let state = rig.state().snapshot().expect("a session").control;
        let needs_user = !matches!(state.state, ControlState::Recovering);
        assert!(needs_user || state.recovery == Some(RecoveryReason::UnknownOperation));
        rig.user(UserEvent::SelectControl(other_target()));
        rig.stage().is_manual = false;
        rig.run(1_000 * MS);
        rig.confirm();
        rig.run(1_000 * MS);
        assert_eq!(rig.state().doubt().copied(), doubt, "{kind:?}");
        assert!(!rig.is_open(), "{kind:?}");
        assert_eq!(rig.executions(), 0, "{kind:?}");
        rig.check();
    }
}

// --- Locks --------------------------------------------------------------------------

fn lock_report(sequence: u64, observed_us: u64, kind: BackendEventKind) -> SlotReading {
    SlotReading {
        latest: Some(BackendEvent {
            session_id: SESSION,
            control_epoch: 1,
            sequence,
            observed_us,
            kind,
        }),
        counter: sequence,
        new_events: sequence,
        first_unread_us: Some(observed_us),
    }
}

/// The phone was locked and unlocked, and then locked again. The command hears of the second
/// lock before the channel does. So the unlock in the channel is no proof, and only a health
/// check that sees the phone, or a later unlock, opens input.
#[test]
fn cr_16_an_older_unlock_does_not_open_a_locked_phone() {
    for (health, unlock_is_later, opens) in [
        (None, false, false),
        (Some(true), false, false),
        (Some(false), false, true),
        (None, true, true),
    ] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.dispatch(None, tap());
        sim.wait(10 * MS);
        let earlier = sim.now - 5 * MS;
        let sequence = sim.sequence;
        sim.locked = health;
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::BackendAcknowledged,
            error: Some(ErrorKind::DeviceLocked.into()),
            longest_us: None,
        });
        assert!(sim.has(ClosingCause::DeviceLocked));
        let observed_us = if unlock_is_later {
            sim.wait(MS);
            sim.now
        } else {
            earlier
        };
        let mut snapshot = empty_snapshot();
        snapshot.lock = lock_report(2, observed_us, BackendEventKind::DeviceUnlocked);
        snapshot.last_sequence = 2;
        sim.observe(snapshot);
        sim.run(1_000 * MS);
        assert_eq!(!sim.has(ClosingCause::DeviceLocked), opens, "{health:?}");
        assert_eq!(sim.is_open(), opens, "{health:?}: {:?}", sim.causes());
    }
}

/// A backend without events reports no unlock either. The heartbeat looks again, and only
/// "not locked" ends the lock. If the backend cannot tell, input stays closed until the user
/// leaves for another target that can (ADR-0018).
#[test]
fn cr_16_a_lock_without_events_waits_for_a_heartbeat_that_can_tell() {
    let error = ControlError::new(ErrorKind::DeviceLocked, Delivery::BackendAcknowledged);
    let (mut rig, _) = fail(false, false, error);
    rig.stage().is_manual = false;
    rig.stage().hides_lock = true;
    rig.run(10_000 * MS);
    assert!(!rig.is_open() && rig.has(ClosingCause::DeviceLocked));
    assert!(rig.calls(Method::Health) >= 9, "it keeps asking");
    rig.stage().hides_lock = false;
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(1_000 * MS);
    rig.confirm();
    rig.frame();
    rig.run(1_000 * MS);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    rig.check();
    rig.check_replay();
}

// --- Old and repeated answers -------------------------------------------------------

/// The numbers decide first. An error of an old connection, and one of a command that has
/// ended already, say nothing about the connection of now.
#[test]
fn cr_16_a_late_or_repeated_error_is_stale() {
    for kind in KINDS {
        for delivery in DELIVERIES {
            let mut sim = Sim::active(CoordinateMode::Both);
            let sequence = sim.dispatch(None, tap());
            sim.finish(sequence, Delivery::BackendAcknowledged);
            assert!(sim.is_open());
            let epoch = sim.control_epoch();
            let before = sim.state.clone();
            for (epoch, sequence) in [(epoch, sequence), (epoch - 1, sequence), (epoch, 99)] {
                sim.send_control(
                    epoch,
                    ControlEvent::CommandFinished {
                        sequence,
                        delivery,
                        error: Some(kind.into()),
                        longest_us: None,
                    },
                );
                assert!(sim.state.same_core(&before), "{kind:?} {delivery:?}");
            }
            assert_eq!(sim.state.counters().stale, before.counters().stale + 3);
        }
    }
}

/// The same answer twice in one batch: the second one belongs to no command.
#[test]
fn cr_16_an_error_counts_once_in_a_batch() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let sequence = sim.dispatch(Some(7), button(true));
    let end = Event::Control {
        session_id: SESSION,
        control_epoch: sim.control_epoch(),
        event: ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            error: Some(ErrorKind::TransportLost.into()),
            longest_us: None,
        },
    };
    let batch = vec![end.clone(), end];
    let transition = mirrorbridge_orchestrator::reduce_batch(&sim.state, batch, sim.now + MS);
    let reports = transition.effects.iter();
    let unknown = mirrorbridge_orchestrator::Effect::Report(Report::UnknownResult);
    assert_eq!(reports.filter(|effect| **effect == unknown).count(), 1);
    assert_eq!(
        transition.next.counters().stale,
        sim.state.counters().stale + 1
    );
}

/// The authorization of the old backend is of no interest to the new one. Otherwise its first
/// failed attempt would look like a missing authorization, and nobody would try again.
#[test]
fn an_old_authorization_does_not_follow_to_the_next_backend() {
    for by_event in [true, false] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().scripts.push_back(MockScript {
            connects: [Outcome::Fail(ErrorKind::Transient)].into(),
            ..MockScript::default()
        });
        rig.run(30 * MS);
        rig.frame();
        rig.settle();
        rig.stage().is_manual = true;
        rig.give(None, key(true));
        rig.run(10 * MS);
        rig.user(UserEvent::SelectControl(other_target()));
        rig.settle(); // The old backend still has to release the key.
        if by_event {
            rig.fault(Fault::AuthenticationExpired);
        } else {
            end_with(&rig, ErrorKind::AuthExpired, Delivery::BackendAcknowledged);
        }
        rig.run(1_000 * MS);
        assert!(!rig.has(ClosingCause::AuthorizationRequired), "{by_event}");
        assert_eq!(
            rig.calls(Method::Connect),
            3,
            "{by_event}: the old one, and two"
        );
        assert_eq!(rig.state().automatic_starts(Subsystem::Control), 1);
        rig.check();
        rig.check_replay();
    }
}

// --- What is still open --------------------------------------------------------------

/// KI-25. In step S3, a failure of the metrics alone counted as a lost connection. ADR-0005,
/// points 7 and 8, forbids that also after lost events (ADR-0017). Control goes on, and input
/// at a position waits for the metrics, which the next heartbeat brings back.
#[test]
fn ki_25_a_failed_read_of_the_metrics_keeps_the_connection() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        // One reading of the state and two of the barrier work.
        let good = Outcome::Succeed;
        let failed = Outcome::Fail(ErrorKind::Transient);
        let mut rig = Rig::active(mode, |script| {
            script.metrics_reads = [good, good, good, failed].into();
        });
        rig.clear();
        rig.fault(Fault::EventsLost(1));
        rig.run(1_600 * MS);
        let state = rig.state();
        let control = state.snapshot().expect("a session").control;
        assert_eq!(control.state, ControlState::Ready, "{mode:?}");
        assert_eq!(control.recovery, None);
        assert!(state.needed_attempt(Subsystem::Control).is_none());
        assert_eq!(state.failed_checks(), Some(0), "health was good");
        for method in [Method::Disconnect, Method::Connect] {
            assert_eq!(rig.calls(method), 0, "{mode:?} {method:?}");
        }
        rig.frame();
        rig.run(100 * MS);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.check();
        rig.check_replay();
    }
}
