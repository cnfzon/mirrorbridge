//! CR-52 at the level of the reducer: what the answer of `connect()` and the start of a receiver
//! say about the time of the call, and who closes a connection that ran out of time. The events are
//! injected, so this also holds what an actor never does.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, ErrorKind, OperationIsolation, RecoveryReason,
    StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, Effect, Event, Failure, Report, RetryStatus,
    StreamEvent, Subsystem, TestCounter, UserEvent, RELEASE_LIMIT_US,
};
use plan::{control_delay, LOCKED, LOST, S};
use support::{connect_failed, other_target, target, Auto, Sim, MS};

const HUNG: ErrorKind = ErrorKind::Timeout;
const EVERY_KIND: [ErrorKind; 16] = [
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

/// The first connection of a session was asked for, and nobody answers by himself.
fn asked() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.auto = Auto {
        connect: false,
        disconnect: false,
        ..Auto::ALL
    };
    sim.start(Some(target()));
    sim.go_live();
    assert_eq!(sim.connects(), 1);
    sim
}

fn status(sim: &Sim) -> RetryStatus {
    let status = sim.state.retry_status(Subsystem::Control);
    status.expect("a session")
}

fn disconnects(sim: &Sim) -> Vec<(u64, u64)> {
    let of = |(at, effect): &(u64, Effect)| match effect {
        Effect::Disconnect { control_epoch, .. } => Some((*at, *control_epoch)),
        _ => None,
    };
    sim.log.iter().filter_map(of).collect()
}

/// The session exists, also while it ends.
fn is_running(sim: &Sim) -> bool {
    sim.state.stream_epoch().is_some()
}

/// The state asks for the next connection. Returns when.
fn until_connect(sim: &mut Sim) -> u64 {
    let before = sim.connects();
    for _ in 0..400_000 {
        if sim.connects() > before {
            return sim.now;
        }
        sim.wait(MS / 2);
    }
    panic!("no connection within 200 s");
}

fn failed_at(called_us: u64, kind: ErrorKind) -> ControlEvent {
    ControlEvent::ConnectFailed {
        called_us,
        failure: kind.into(),
    }
}

/// The first automatic start is asked for now.
fn first_start() -> Sim {
    let mut sim = asked();
    sim.control(connect_failed(LOST));
    until_connect(&mut sim);
    sim
}

// --- Who closes the link -----------------------------------------------------------------------

/// After a timeout the state closes the link, once, and starts nothing before the answer. After
/// every other error there is no link.
#[test]
fn ki_39_only_a_timeout_leaves_a_link_to_close() {
    for kind in EVERY_KIND {
        let mut sim = asked();
        let failed = sim.now;
        sim.control(connect_failed(kind));
        let expected: &[_] = if kind == HUNG { &[(failed, 1)] } else { &[] };
        assert_eq!(disconnects(&sim), expected, "{kind:?}");
        sim.wait(790 * MS);
        if kind == HUNG {
            assert_eq!(sim.connects(), 1, "the link still closes");
            assert!(status(&sim).next_start_us < Some(sim.now), "it is due");
            sim.control(ControlEvent::Disconnected);
        }
        let again = !matches!(
            kind,
            ErrorKind::AuthExpired
                | ErrorKind::PermissionDenied
                | ErrorKind::HardwareUnsupported
                | ErrorKind::ProtocolMismatch
                | ErrorKind::UnsupportedOperation
                | ErrorKind::DeviceLocked
        );
        assert_eq!(sim.connects(), 1 + usize::from(again), "{kind:?}");
        assert_eq!(disconnects(&sim), expected, "{kind:?}: never twice");
    }
}

/// The delay counts from the failure and not from the end of the link.
#[test]
fn ki_39_the_delay_goes_on_while_the_link_closes() {
    for closes_us in [0, 200 * MS, 700 * MS] {
        let mut sim = asked();
        let failed = sim.now;
        sim.control(connect_failed(HUNG));
        sim.wait(closes_us);
        sim.control(ControlEvent::Disconnected);
        if sim.connects() == 1 {
            until_connect(&mut sim);
        }
        let started = failed + control_delay(1, 1).max(closes_us);
        assert!((started..started + MS).contains(&sim.now), "{closes_us}");
    }
}

/// Only the answer of this connection ends its link. One of another session or epoch does not, and
/// neither does a second answer to `connect()`.
#[test]
fn ki_39_an_old_answer_closes_nothing_new() {
    let mut sim = first_start();
    let epoch = sim.control_epoch();
    assert_eq!(epoch, 2);
    let failed = sim.now;
    sim.control(connect_failed(HUNG));
    assert_eq!(disconnects(&sim), [(failed, 2)]);
    let before = sim.state.counters();
    sim.send_control(1, ControlEvent::Disconnected);
    let session_id = sim.session + 1;
    sim.send(Event::Control {
        session_id,
        control_epoch: 2,
        event: ControlEvent::Disconnected,
    });
    sim.control(connect_failed(HUNG));
    sim.connected();
    let after = sim.state.counters();
    assert_eq!(after.stale - before.stale, 2);
    assert_eq!(after.ignored - before.ignored, 2);
    sim.wait(5 * S);
    assert_eq!(sim.connects(), 2, "it still closes");
    sim.control(ControlEvent::Disconnected);
    assert_eq!(sim.connects(), 3);
    // The answer comes again. The next connection does not mind.
    sim.send_control(2, ControlEvent::Disconnected);
    sim.auto = Auto::ALL;
    sim.connected();
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert_eq!(disconnects(&sim).len(), 1);
}

/// The user acts in the same batch as the timeout, before it or after it. One `disconnect()`
/// goes out, and the old link never comes back.
#[test]
fn ki_39_the_user_acts_in_the_turn_of_the_timeout() {
    for action in [
        UserEvent::Stop,
        UserEvent::SelectControl(other_target()),
        UserEvent::RetryControl,
    ] {
        for comes_first in [false, true] {
            let mut sim = asked();
            let user = Event::User {
                session_id: sim.session,
                event: action,
            };
            let failed = Event::Control {
                session_id: sim.session,
                control_epoch: 1,
                event: connect_failed(HUNG),
            };
            let mut batch = vec![failed, user];
            if comes_first {
                batch.reverse();
            }
            sim.send_batch(batch);
            assert_eq!(disconnects(&sim).len(), 1, "{action:?}");
            let is_other = matches!(action, UserEvent::SelectControl(_));
            assert_eq!(sim.connects(), 1 + usize::from(is_other), "{action:?}");
            sim.send_control(1, ControlEvent::Disconnected);
            sim.wait(S);
            let starts = usize::from(action != UserEvent::Stop);
            assert_eq!(sim.connects(), 1 + starts, "{action:?}");
            assert_eq!(disconnects(&sim).len(), 1, "{action:?}");
        }
    }
}

/// The last epoch is used up. The link still closes, and nothing starts any more.
#[test]
fn ki_39_a_used_up_counter_leaves_no_link_open() {
    let mut sim = asked();
    sim.state = sim.state.with_remaining(TestCounter::ControlEpoch, 0);
    sim.control(connect_failed(HUNG));
    assert_eq!(disconnects(&sim).len(), 1);
    sim.control(ControlEvent::Disconnected);
    sim.wait(5 * S);
    assert_eq!(sim.connects(), 1);
    assert_eq!(sim.view().control.state, ControlState::Failed);
}

/// The user stops the session while the old link closes. Nobody asks for that twice, and the
/// session ends with the answer that was still to come.
#[test]
fn ki_39_a_stop_waits_for_the_link_that_closes_already() {
    let mut sim = asked();
    let failed = sim.now;
    sim.control(connect_failed(HUNG));
    sim.wait(100 * MS);
    sim.user(UserEvent::Stop);
    sim.wait(600 * MS);
    assert_eq!(disconnects(&sim), [(failed, 1)]);
    assert!(is_running(&sim), "it still closes");
    sim.control(ControlEvent::Disconnected);
    assert!(!is_running(&sim));
    assert_eq!(disconnects(&sim).len(), 1);
}

/// `connect()` answers after the stop, in time or not. The link closes already, so nothing of the
/// answer counts, and nobody releases, reads or closes anything more.
#[test]
fn ki_39_an_answer_after_the_stop_changes_nothing() {
    for answer in [
        None,
        Some(HUNG),
        Some(LOST),
        Some(LOCKED),
        Some(ErrorKind::AuthExpired),
    ] {
        let mut sim = asked();
        sim.user(UserEvent::Stop);
        assert_eq!(disconnects(&sim).len(), 1);
        let before = sim.state.counters().ignored;
        sim.clear();
        sim.wait(MS);
        match answer {
            None => sim.connected(),
            Some(kind) => {
                sim.control(connect_failed(kind));
            }
        }
        assert_eq!(sim.state.counters().ignored, before + 1, "{answer:?}");
        assert_eq!(sim.effects(), [], "{answer:?}");
        assert!(is_running(&sim), "{answer:?}");
        sim.control(ControlEvent::Disconnected);
        assert!(!is_running(&sim), "{answer:?}");
    }
}

/// Nobody asked for the end of this link, so an answer that says so is not of this world.
#[test]
fn ki_39_an_end_that_nobody_asked_for_changes_nothing() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let before = sim.state.counters().ignored;
    sim.clear();
    sim.control(ControlEvent::Disconnected);
    assert_eq!(sim.state.counters().ignored, before + 1);
    assert!(sim.is_open());
    sim.run(5 * S);
    assert_eq!(sim.connects(), 0);
    let mut sim = asked();
    sim.control(ControlEvent::Disconnected);
    sim.connected();
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert_eq!(sim.connects(), 1);
}

/// After the stop only the answer of `disconnect()` counts, and not what the channel says while it
/// runs. If the channel was first, there is nothing to ask for.
#[test]
fn cr_52_the_report_of_a_link_that_closes_does_not_end_the_session() {
    for is_first in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto.disconnect = false;
        sim.clear();
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        sender.send(BackendEventKind::Disconnected, sim.now);
        let gone = ControlEvent::Observed(Box::new(receiver.read()));
        if is_first {
            sim.auto.connect = false;
            sim.control(gone);
            sim.user(UserEvent::Stop);
            assert!(!is_running(&sim));
            assert_eq!(disconnects(&sim), []);
            continue;
        }
        sim.user(UserEvent::Stop);
        assert_eq!(disconnects(&sim).len(), 1);
        sim.control(gone);
        sim.wait(700 * MS);
        assert!(is_running(&sim), "it still closes");
        sim.control(ControlEvent::Disconnected);
        assert!(!is_running(&sim));
        assert_eq!(disconnects(&sim).len(), 1);
    }
}

/// A release that is still owed answers during the stop. As long as the link closes, it counts. After
/// that the connection is gone, and what it says about its fingers and keys is worth nothing.
#[test]
fn cr_52_a_release_says_nothing_after_the_end_of_its_link() {
    for is_late in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = Auto::NONE;
        sim.clear();
        sim.user(UserEvent::Stop);
        let (epoch, cleanup_id, attempt) = sim.release();
        sim.wait(RELEASE_LIMIT_US);
        assert_eq!(disconnects(&sim).len(), 1, "it does not wait any longer");
        if is_late {
            sim.control(ControlEvent::Disconnected);
        }
        sim.finish_cleanup(epoch, cleanup_id, attempt, Ok(()));
        if !is_late {
            sim.control(ControlEvent::Disconnected);
        }
        assert!(is_running(&sim), "the receiver has not stopped");
        sim.stream(StreamEvent::Stopped);
        assert!(!is_running(&sim));
        let unconfirmed = sim.reports(Report::ReleaseUnconfirmed);
        assert_eq!(unconfirmed, usize::from(is_late));
    }
}

/// Control waits for the phone to be unlocked, and the user stops. Nothing connects any more, so the
/// window must not say so while the receiver still stops.
#[test]
fn cr_52_a_stop_during_a_lock_announces_no_reconnect() {
    let mut sim = asked();
    sim.auto.release = false;
    sim.connected();
    let (epoch, cleanup_id, attempt) = sim.release();
    sim.finish_cleanup(epoch, cleanup_id, attempt, Err(LOCKED));
    let waits = Some(RecoveryReason::WaitingForUnlock);
    assert_eq!(sim.view().control.recovery, waits);
    sim.auto = Auto::NONE;
    sim.user(UserEvent::Stop);
    assert_eq!(disconnects(&sim).len(), 1);
    sim.control(ControlEvent::Disconnected);
    assert!(is_running(&sim), "the receiver has not stopped");
    assert_eq!(sim.view().control.recovery, waits);
    sim.stream(StreamEvent::Stopped);
    assert!(!is_running(&sim));
}

// --- When the backend was called ---------------------------------------------------------------

/// Six starts. The first one reaches the backend late, and the sixth waits for that call.
#[test]
fn cr_52_the_window_counts_from_the_reported_call() {
    for late_us in [0, 1, 400 * MS, 3 * S] {
        let mut sim = first_start();
        let called = sim.now + late_us;
        sim.wait(late_us + MS);
        sim.control(failed_at(called, LOST));
        for _ in 0..4 {
            let called = until_connect(&mut sim);
            sim.control(failed_at(called, LOST));
        }
        assert_eq!(status(&sim).next_start_us, Some(called + 60 * S));
        assert_eq!(status(&sim).automatic_starts, 5, "one entry for each");
    }
}

/// The same for the pace of a lock, for an attempt that is automatic or not.
#[test]
fn cr_52_the_pace_counts_from_the_reported_call() {
    for is_automatic in [false, true] {
        for late_us in [0, 1, 400 * MS, 3 * S] {
            let mut sim = if is_automatic { first_start() } else { asked() };
            let called = sim.now + late_us;
            sim.wait(late_us + MS);
            sim.control(failed_at(called, LOCKED));
            assert_eq!(status(&sim).next_start_us, Some(called + 30 * S));
            // It answers only once, so nothing moves the plan any more.
            sim.control(failed_at(called + MS, LOCKED));
            assert_eq!(status(&sim).next_start_us, Some(called + 30 * S));
            assert_eq!(status(&sim).refusals, 1);
        }
    }
}

/// `Connected` says it too, and the phone refuses the first release.
#[test]
fn cr_52_the_pace_of_a_refused_release_counts_from_the_reported_call() {
    let mut sim = first_start();
    sim.auto.release = false;
    sim.reports_events = false;
    let called = sim.now + 400 * MS;
    sim.wait(500 * MS);
    sim.control(ControlEvent::Connected {
        capabilities: Box::new(sim.capabilities.clone()),
        reports_events: false,
        called_us: called,
        isolation: OperationIsolation::NotGuaranteed,
    });
    let (epoch, id, attempt) = sim.release();
    sim.wait(100 * MS);
    sim.finish_cleanup(epoch, id, attempt, Err(LOCKED));
    assert_eq!(status(&sim).next_start_us, Some(called + 30 * S));
}

/// The same for a connection that works and then ends.
#[test]
fn cr_52_an_impossible_time_of_a_connection_that_works() {
    let next = |reported: fn(u64, u64) -> u64| {
        let mut sim = first_start();
        let started = sim.now;
        sim.wait(100 * MS);
        sim.auto.release = false;
        let called_us = reported(started, sim.now);
        sim.control(ControlEvent::Connected {
            capabilities: Box::new(sim.capabilities.clone()),
            reports_events: false,
            called_us,
            isolation: OperationIsolation::NotGuaranteed,
        });
        let (epoch, id, attempt) = sim.release();
        sim.finish_cleanup(epoch, id, attempt, Err(LOST));
        sim.control(ControlEvent::Disconnected);
        for _ in 0..4 {
            until_connect(&mut sim);
            sim.control(connect_failed(LOST));
        }
        status(&sim).next_start_us.expect("a plan") - started
    };
    assert_eq!(next(|_, _| 0), 60 * S);
    assert_eq!(next(|started, _| started - 1), 60 * S);
    assert_eq!(next(|started, _| started), 60 * S);
    assert_eq!(next(|_, now| now), 60 * S + 100 * MS);
    assert_eq!(next(|_, _| u64::MAX), 60 * S + 100 * MS);
}

/// Times that no actor reports: from before the start, and from the future.
#[test]
fn cr_52_an_impossible_time_changes_nothing() {
    for kind in [LOST, LOCKED] {
        let next = |reported: fn(u64, u64) -> u64| {
            let mut sim = first_start();
            let started = sim.now;
            sim.wait(100 * MS);
            sim.control(failed_at(reported(started, sim.now), kind));
            for _ in 0..4 {
                if kind == LOST {
                    until_connect(&mut sim);
                    sim.control(connect_failed(LOST));
                }
            }
            status(&sim).next_start_us.expect("a plan") - started
        };
        let expected = if kind == LOST { 60 * S } else { 30 * S };
        assert_eq!(next(|_, _| 0), expected, "{kind:?}");
        assert_eq!(next(|started, _| started - 1), expected, "{kind:?}");
        assert_eq!(next(|started, _| started), expected, "{kind:?}");
        // Never later than the moment at which it is heard.
        assert_eq!(next(|_, now| now), expected + 100 * MS, "{kind:?}");
        assert_eq!(next(|_, _| u64::MAX), expected + 100 * MS, "{kind:?}");
    }
}

/// The user chose another target while the attempt ran. Its answer says when it was called, and
/// that is no start of the new budget.
#[test]
fn cr_52_the_call_of_a_forgotten_attempt_counts_nowhere() {
    let mut sim = first_start();
    let called = sim.now;
    let batch = vec![
        Event::User {
            session_id: sim.session,
            event: UserEvent::SelectControl(other_target()),
        },
        Event::Control {
            session_id: sim.session,
            control_epoch: 2,
            event: failed_at(called, LOST),
        },
    ];
    sim.send_batch(batch);
    sim.send_control(3, connect_failed(LOST));
    for _ in 0..5 {
        until_connect(&mut sim);
        sim.control(connect_failed(LOST));
    }
    assert!(sim.now < called + 20 * S, "five starts fit into the window");
    assert_eq!((status(&sim).cycle, status(&sim).automatic_starts), (2, 6));
}

/// The phone was unlocked before the user clicked or in that moment, and the backend is called
/// 400 ms later. So the refusal is the newer news, and the 30 s apply.
#[test]
fn cr_52_an_unlock_is_compared_with_the_reported_call() {
    for before_us in [0, 1, 100 * MS] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto.connect = false;
        let clicked = sim.now;
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        sender.send(BackendEventKind::DeviceUnlocked, clicked - before_us);
        let batch = vec![
            Event::Control {
                session_id: sim.session,
                control_epoch: sim.control_epoch(),
                event: ControlEvent::Observed(Box::new(receiver.read())),
            },
            Event::User {
                session_id: sim.session,
                event: UserEvent::SelectControl(other_target()),
            },
        ];
        sim.send_batch(batch);
        assert_eq!(sim.connects(), 2, "asked for at once");
        let called = clicked + 400 * MS;
        sim.wait(500 * MS);
        sim.control(failed_at(called, LOCKED));
        let next = status(&sim).next_start_us;
        assert_eq!(next, Some(called + 30 * S), "{before_us}");
        assert!(sim.has(ClosingCause::DeviceLocked));
    }
}

// --- When nobody called ------------------------------------------------------------------------

/// The phone refused the first attempt, and its hint ends 1 ms before the five minutes do. The
/// state asks for the second one now. Returns when the first one was refused.
fn last_start() -> (Sim, u64) {
    let mut sim = asked();
    let refused = sim.now;
    let mut failure = Failure::from(LOCKED);
    failure.retry_after_ms = Some(299_999);
    sim.control(ControlEvent::ConnectFailed {
        called_us: refused,
        failure,
    });
    sim.wait(299_999 * MS);
    assert_eq!((sim.connects(), sim.now), (2, refused + 299_999 * MS));
    assert_eq!(
        (status(&sim).automatic_starts, status(&sim).is_trying),
        (1, true)
    );
    (sim, refused)
}

fn control_state(sim: &Sim) -> Option<ControlState> {
    sim.state.snapshot().map(|view| view.control.state)
}

/// The actor did not call the backend, because the five minutes were over. So there was no start,
/// no failure and no link, and the user has to go on. The lock is as true as before.
#[test]
fn cr_54_a_start_without_a_call_was_none() {
    let (mut sim, refused) = last_start();
    sim.wait(MS);
    assert_eq!(sim.now, refused + 300 * S);
    let epoch = sim.control_epoch();
    let effects = sim.control(ControlEvent::ConnectWithheld);
    assert_eq!(effects, [], "nobody closes what never was");
    let end = status(&sim);
    assert_eq!((end.automatic_starts, end.used_attempts), (0, 0));
    assert_eq!((end.refusals, end.cycle), (1, 1));
    assert_eq!((end.is_trying, end.next_start_us), (false, None));
    assert_eq!(control_state(&sim), Some(ControlState::Failed));
    assert!(sim.has(ClosingCause::DeviceLocked));
    sim.wait(1_000 * S);
    assert_eq!((sim.connects(), disconnects(&sim)), (2, vec![]));

    // The user goes on at once, with a new connection and an empty window.
    sim.user(UserEvent::RetryControl);
    assert_eq!(sim.connects(), 3);
    assert_eq!(sim.control_epoch(), epoch + 1);
    sim.control(connect_failed(LOST));
    assert_eq!(status(&sim).automatic_starts, 0);
    assert!(status(&sim).next_start_us.is_some());
}

/// It is about one connection that was asked for, and it can come once. Anything else is ignored.
#[test]
fn cr_54_only_the_newest_attempt_can_stay_without_a_call() {
    let is_ignored = |sim: &mut Sim, event: Event| {
        let before = sim.state.clone();
        let count = before.counters().ignored + before.counters().stale;
        let effects = sim.send(event);
        let counters = sim.state.counters();
        effects.is_empty()
            && counters.ignored + counters.stale == count + 1
            && sim.state.retry_status(Subsystem::Control) == before.retry_status(Subsystem::Control)
            && control_state(sim) == before.snapshot().map(|view| view.control.state)
    };
    let withheld = |session_id, control_epoch| Event::Control {
        session_id,
        control_epoch,
        event: ControlEvent::ConnectWithheld,
    };
    let (mut sim, _) = last_start();
    sim.wait(MS);
    let (session, epoch) = (sim.session, sim.control_epoch());
    for (session, epoch) in [
        (session, epoch - 1),
        (session, epoch + 1),
        (session + 1, epoch),
    ] {
        let event = withheld(session, epoch);
        assert!(is_ignored(&mut sim, event), "{session} {epoch}");
    }
    sim.control(ControlEvent::ConnectWithheld);
    assert_eq!(control_state(&sim), Some(ControlState::Failed));
    let event = withheld(session, epoch);
    assert!(is_ignored(&mut sim, event), "again");
    // Nor when the connection has its answer, or works.
    let mut sim = Sim::active(CoordinateMode::Relative);
    let event = withheld(sim.session, sim.control_epoch());
    assert!(is_ignored(&mut sim, event), "it works");
    assert_eq!(control_state(&sim), Some(ControlState::Ready));
}

/// The same batch can bring what the user did meanwhile. The missing call comes first, so a stop
/// finds no link, another target starts at once, and a retry answers a window that still showed an
/// attempt.
#[test]
fn cr_54_the_user_acts_in_the_turn_of_the_missing_call() {
    for is_first in [false, true] {
        for action in [
            UserEvent::Stop,
            UserEvent::SelectControl(other_target()),
            UserEvent::RetryControl,
        ] {
            let (mut sim, _) = last_start();
            sim.wait(MS);
            let mut batch = vec![
                Event::Control {
                    session_id: sim.session,
                    control_epoch: sim.control_epoch(),
                    event: ControlEvent::ConnectWithheld,
                },
                Event::User {
                    session_id: sim.session,
                    event: action,
                },
            ];
            if is_first {
                batch.reverse();
            }
            sim.send_batch(batch);
            assert_eq!(disconnects(&sim), [], "{action:?}");
            match action {
                UserEvent::Stop => {
                    assert!(!is_running(&sim), "nothing to wait for");
                    assert_eq!(sim.connects(), 2);
                    continue;
                }
                UserEvent::RetryControl => {
                    assert_eq!(control_state(&sim), Some(ControlState::Failed));
                    assert_eq!((sim.connects(), sim.state.counters().ignored), (2, 1));
                    sim.user(action);
                    assert_eq!(sim.connects(), 3);
                }
                _ => {
                    assert_eq!(sim.connects(), 3);
                    assert_eq!(status(&sim).refusals, 0);
                }
            }
            assert_eq!(status(&sim).automatic_starts, 0, "{action:?}");
        }
    }
}

/// No actor says so before the end of the five minutes. If one did, control would only try again,
/// and the start would not count.
#[test]
fn cr_54_a_missing_call_before_the_end_is_tried_again() {
    let mut sim = first_start();
    let first = sim.now;
    sim.control(ControlEvent::ConnectWithheld);
    let now = status(&sim);
    assert_eq!((now.automatic_starts, now.used_attempts), (0, 0));
    assert_eq!(control_state(&sim), Some(ControlState::Recovering));
    assert_eq!(now.next_start_us, Some(first + control_delay(1, 1)));
    let again = until_connect(&mut sim);
    assert_eq!(status(&sim).automatic_starts, 1);
    assert!(again >= first + control_delay(1, 1));
}

// --- When a receiver started -------------------------------------------------------------------

/// The stream was lost, and its first automatic start is asked for now.
fn first_receiver() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(None);
    sim.go_live();
    sim.stream(StreamEvent::TransportClosed);
    assert_eq!(sim.receiver_starts(), [sim.now], "at once");
    sim
}

/// The application was told to start this receiver at that time.
fn started(sim: &Sim, stream_epoch: u64, called_us: u64) -> Event {
    Event::ReceiverStarted {
        session_id: sim.session,
        stream_epoch,
        called_us,
    }
}

/// Four more starts fail. Then the stream works for more than 30 s, so only the window holds the
/// sixth one back. Returns when that comes.
fn sixth_receiver(sim: &mut Sim) -> u64 {
    for count in 2..=5 {
        sim.go_live();
        sim.stream(StreamEvent::TransportClosed);
        while sim.receiver_starts().len() < count {
            sim.wait(MS);
        }
    }
    sim.go_live();
    sim.run(31 * S);
    sim.stream(StreamEvent::TransportClosed);
    let status = sim.state.retry_status(Subsystem::Stream);
    let status = status.expect("a session");
    assert_eq!(status.automatic_starts, 5, "one entry for each");
    status.next_start_us.expect("a plan")
}

/// The window counts from the time at which the application was called. That can be after the wait
/// for the first picture, when the attempt is charged already.
#[test]
fn cr_52_the_window_of_the_stream_counts_from_the_reported_start() {
    for late_us in [0, 1, 400 * MS, 5 * S, 6 * S] {
        let mut sim = first_receiver();
        let called = sim.now + late_us;
        sim.wait(late_us);
        let event = started(&sim, sim.stream_epoch(), called);
        assert_eq!(sim.send(event), [], "it starts nothing");
        assert_eq!(sixth_receiver(&mut sim), called + 60 * S, "{late_us}");
    }
}

/// Another session, another epoch, a second report, and times that no actor reports.
#[test]
fn cr_52_only_the_first_report_of_the_newest_receiver_counts() {
    let mut sim = first_receiver();
    let (decided, epoch) = (sim.now, sim.stream_epoch());
    sim.wait(100 * MS);
    let before = sim.state.clone();
    for old in [0, epoch - 1, epoch + 1, u64::MAX] {
        sim.send(started(&sim, old, sim.now));
    }
    sim.send(Event::ReceiverStarted {
        session_id: sim.session + 1,
        stream_epoch: epoch,
        called_us: sim.now,
    });
    assert_eq!(sim.state.counters().stale - before.counters().stale, 5);
    let expected = sim.now + 60 * S;
    sim.send(started(&sim, epoch, sim.now));
    assert!(sim.now > decided);
    sim.wait(100 * MS);
    sim.send(started(&sim, epoch, sim.now));
    let mut again = sim.state.counters();
    assert_eq!(sixth_receiver(&mut sim), expected);

    for (reported, late_us) in [(0, 0), (decided - 1, 0), (u64::MAX, 100 * MS)] {
        let mut sim = first_receiver();
        assert_eq!(sim.now, decided, "the same story");
        sim.wait(100 * MS);
        sim.send(started(&sim, epoch, reported));
        assert_eq!(sixth_receiver(&mut sim), decided + late_us + 60 * S);
        again = sim.state.counters();
    }
    assert_eq!(again.ignored, 0);
}

/// The report comes in one batch with everything that the new receiver has to say, up to its end.
/// The order in which the actor collected them does not matter.
#[test]
fn cr_52_the_report_comes_with_the_events_of_the_receiver() {
    for is_last in [false, true] {
        let mut sim = first_receiver();
        let epoch = sim.stream_epoch();
        sim.wait(400 * MS);
        let called = sim.now;
        let mut frame = sim.next_frame();
        frame.received_us = called;
        let of_stream = |event| Event::Stream {
            session_id: sim.session,
            stream_epoch: epoch,
            event,
        };
        let mut batch = vec![
            of_stream(StreamEvent::SenderConnected {
                support: sim.support,
                same_device: None,
                appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
            }),
            of_stream(StreamEvent::FramePresented(frame)),
            of_stream(StreamEvent::TransportClosed),
        ];
        let place = if is_last { batch.len() } else { 0 };
        batch.insert(place, started(&sim, epoch, called));
        sim.send_batch(batch);
        let failed = sim.state.retry_status(Subsystem::Stream);
        assert_eq!(failed.map(|status| status.used_attempts), Some(1));
        while sim.receiver_starts().len() < 2 {
            sim.wait(MS);
        }
        for count in 3..=5 {
            sim.go_live();
            sim.stream(StreamEvent::TransportClosed);
            while sim.receiver_starts().len() < count {
                sim.wait(MS);
            }
        }
        sim.go_live();
        sim.run(31 * S);
        sim.stream(StreamEvent::TransportClosed);
        let status = sim.state.retry_status(Subsystem::Stream);
        let next = status.and_then(|status| status.next_start_us);
        assert_eq!(next, Some(called + 60 * S), "{is_last}");
    }
}

/// Beside anything else in a batch, the report changes only the schedule. The user sees the same
/// snapshot with the same revision, and nobody is asked for anything more, wherever the actor put
/// it. For this it is read before the events that can be the last ones of an attempt or a session.
#[test]
fn cr_52_the_report_beside_other_events_shows_nothing() {
    let mut sim = first_receiver();
    sim.wait(400 * MS);
    let (session_id, stream_epoch) = (sim.session, sim.stream_epoch());
    let of_stream = |event| Event::Stream {
        session_id,
        stream_epoch,
        event,
    };
    let stop = Event::User {
        session_id,
        event: UserEvent::Stop,
    };
    let frame = of_stream(StreamEvent::FramePresented(sim.next_frame()));
    let batches = [
        vec![frame.clone()],
        vec![frame, of_stream(StreamEvent::TransportClosed)],
        vec![of_stream(StreamEvent::TransportClosed)],
        vec![stop.clone()],
        vec![stop, of_stream(StreamEvent::Stopped)],
    ];
    for batch in batches {
        let alone = reduce_batch(&sim.state, batch.clone(), sim.now);
        for place in 0..=batch.len() {
            let mut beside = batch.clone();
            beside.insert(place, started(&sim, stream_epoch, sim.now));
            let beside = reduce_batch(&sim.state, beside, sim.now);
            assert_eq!(beside.effects, alone.effects, "{batch:?}");
            assert_eq!(beside.next.snapshot(), alone.next.snapshot(), "{batch:?}");
            assert_eq!(beside.next.counters(), alone.next.counters(), "{batch:?}");
        }
    }
}

/// The first receiver of a session and one that waits for the user again are no automatic starts.
#[test]
fn cr_52_a_receiver_that_is_no_automatic_start_has_no_place_in_the_window() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(None);
    sim.wait(300 * MS);
    sim.send(started(&sim, 1, sim.now));
    // A sender without a picture. After 5 s the receiver begins again, and nothing is charged.
    sim.connect_sender(None);
    while sim.stream_epoch() == 1 {
        sim.wait(100 * MS);
        sim.prove(1);
    }
    assert_eq!(sim.view().presentation.stream, StreamState::Discovering);
    sim.wait(300 * MS);
    sim.send(started(&sim, 2, sim.now));
    sim.go_live();
    sim.stream(StreamEvent::TransportClosed);
    let first = sim.now;
    sim.log.retain(|(at_us, _)| *at_us >= first);
    assert_eq!(sim.receiver_starts(), [first]);
    assert_eq!(sixth_receiver(&mut sim), first + 60 * S);
}

/// The same after an automatic start whose receiver was not late, so that nobody reported it. Its
/// entry stays where it is, however late the receiver is that waits for the user.
#[test]
fn cr_52_a_receiver_that_begins_again_does_not_move_an_older_start() {
    for late_us in [1, 300 * MS, 3 * S] {
        let mut sim = first_receiver();
        let first = sim.now;
        let epoch = sim.stream_epoch();
        sim.connect_sender(None);
        while sim.stream_epoch() == epoch {
            sim.wait(100 * MS);
            sim.prove(1);
        }
        assert_eq!(sim.view().presentation.stream, StreamState::Discovering);
        sim.wait(late_us);
        sim.send(started(&sim, epoch + 1, sim.now));
        assert_eq!(sim.receiver_starts().len(), 2, "one of them automatic");
        sim.log.retain(|(at_us, _)| *at_us <= first);
        assert_eq!(sixth_receiver(&mut sim), first + 60 * S, "{late_us}");
    }
}

/// After the end of the stream, during the stop and after the session, the report does nothing. The
/// same after the last epoch, when no receiver could be started.
#[test]
fn cr_52_the_report_of_a_receiver_that_nobody_needs_any_more() {
    let nothing_happens = |sim: &mut Sim, epoch: u64| {
        let event = started(sim, epoch, sim.now);
        let starts = sim.receiver_starts().len();
        assert_eq!(sim.send(event), []);
        sim.wait(100 * S);
        assert_eq!(sim.receiver_starts().len(), starts);
    };
    let mut sim = first_receiver();
    let epoch = sim.stream_epoch();
    sim.stream(StreamEvent::Fatal);
    nothing_happens(&mut sim, epoch);
    assert_eq!(sim.view().presentation.stream, StreamState::Failed);

    let mut sim = first_receiver();
    sim.auto.stop_receiver = false;
    sim.user(UserEvent::Stop);
    assert!(is_running(&sim));
    nothing_happens(&mut sim, epoch);
    assert!(!is_running(&sim));
    let stale = sim.state.counters().stale;
    nothing_happens(&mut sim, epoch);
    assert_eq!(sim.state.counters().stale, stale + 1);

    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(None);
    sim.go_live();
    sim.state = sim.state.with_remaining(TestCounter::StreamEpoch, 0);
    sim.stream(StreamEvent::TransportClosed);
    assert_eq!(sim.view().presentation.stream, StreamState::Failed);
    nothing_happens(&mut sim, 1);
}
