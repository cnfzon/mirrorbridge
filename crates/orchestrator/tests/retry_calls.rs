//! CR-52 at the level of the reducer: what the answer of `connect()` says about the time of the
//! call, and who closes a connection that ran out of time. The events are injected, so this also
//! holds what an actor never does.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
mod support;

use mirrorbridge_contracts::{BackendEventKind, ControlState, CoordinateMode, ErrorKind};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, RetryStatus, Subsystem, TestCounter, UserEvent,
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
    });
    let (epoch, id, attempt) = sim.release();
    sim.wait(100 * MS);
    sim.finish_cleanup(epoch, id, attempt, Err(LOCKED));
    assert_eq!(status(&sim).next_start_us, Some(called + 30 * S));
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
