//! CR-61: the link of an old control connection is really closed, and a backend object that could
//! not close it is never used again (ADR-0004, points 4, 6 and 7, and ADR-0030).
//!
//! Every test looks at the phone on which the key went down, and not only at the newest one.
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, BackendKind, ControlError, ControlState, CoordinateMode,
    Delivery, ErrorKind, RecoveryReason, SessionLifecycle, StreamState,
};
use mirrorbridge_control::mock::{Fault, MockHandle, Outcome};
use mirrorbridge_control::{backend_events, EventSnapshot, SlotReading};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, Obstacle, ReleaseOwner, Report, Subsystem, UiEvent,
    UserEvent, Way,
};
use rig::{Mark, Method, Rig};
use support::{dpi, empty_snapshot, key, other_target, second_target, target, Auto, Sim, MS};

const S: u64 = 1_000 * MS;

/// The connection that pressed the key.
const FIRST: Option<ReleaseOwner> = Some(ReleaseOwner {
    backend: BackendKind::Mock,
    control_epoch: 1,
});

/// A key is down, and every later backend object belongs to the same phone.
fn holding() -> (Rig, MockHandle) {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.is_strict = true;
    rig.stage().is_same_phone = true;
    rig.begin(None, key(true));
    rig.run(50 * MS);
    rig.clear();
    let phone = rig.phone();
    assert_eq!(phone.pressed(), 1);
    (rig, phone)
}

/// The channel ends because its counter is at its maximum. Nobody says `Disconnected`, and the
/// link lives on.
fn close_the_channel(rig: &Rig) {
    rig.fault(Fault::EventsLost(u64::MAX - 1));
    rig.fault(Fault::EventsLost(u64::MAX - 1));
}

fn plan(rig: &Rig, method: Method, kind: ErrorKind) {
    let error = ControlError::new(kind, Delivery::Unknown);
    rig.stage().planned.push((method, Err(error)));
}

fn first(rig: &Rig, method: Method, mark: Mark) -> u64 {
    rig.times(|m| m == method, mark)[0]
}

/// How many backend objects there were.
fn objects(rig: &Rig) -> usize {
    rig.stage().phones.len()
}

/// Control came back with one start and one charge, and only the release of the new connection
/// let go of the key.
fn came_back_once(rig: &mut Rig, phone: &MockHandle) {
    // Lost events may have been about a turn, so input needs another picture.
    rig.frame();
    rig.run(200 * MS);
    let state = rig.state();
    let view = state.snapshot().expect("a session");
    assert_eq!(view.control.state, ControlState::Ready, "{}", rig.story());
    assert_eq!(rig.calls(Method::Connect), 1);
    let status = state.retry_status(Subsystem::Control).expect("a session");
    assert_eq!((status.automatic_starts, status.used_attempts), (1, 1));
    assert_eq!(phone.pressed(), 0, "the phone that held it");
    assert_eq!(state.release_owner(), None);
    assert!(rig.is_open(), "{:?}", state.closing_causes());
    assert_eq!(view.presentation.stream, StreamState::Live);
    assert_eq!(state.stream_epoch(), Some(1), "the stream never noticed");
    let is_receiver = |(_, e): &(u64, Effect)| matches!(e, Effect::StartReceiver { .. });
    assert!(!rig.stage().performed.iter().any(is_receiver));
    rig.check();
    rig.check_replay();
}

/// The backend says that the link is gone. Nobody closes it again, and the object is used again.
#[test]
fn a_link_that_reported_its_end_is_not_closed_again() {
    let (mut rig, phone) = holding();
    rig.fault(Fault::Disconnect);
    rig.run(100 * MS);
    assert_eq!(phone.pressed(), 1, "the end of a link releases nothing");
    assert_eq!(rig.state().release_owner(), FIRST);
    rig.run(3 * S);
    assert_eq!(rig.calls(Method::Disconnect), 0);
    assert_eq!(objects(&rig), 1);
    came_back_once(&mut rig, &phone);
}

/// The channel closes, and the link does not. It is closed first, and only then the next
/// connection begins.
#[test]
fn a_silent_end_of_the_channel_closes_the_link_before_the_next_one() {
    let (mut rig, phone) = holding();
    close_the_channel(&rig);
    rig.run(100 * MS);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    assert_eq!(phone.pressed(), 1, "a closed link releases nothing");
    assert_eq!(rig.state().release_owner(), FIRST);
    assert!(rig.has(ClosingCause::ReleasePending));
    rig.run(3 * S);
    assert_eq!(rig.calls(Method::Disconnect), 1, "once");
    let closed = first(&rig, Method::Disconnect, Mark::Returned);
    assert!(closed <= first(&rig, Method::Connect, Mark::Called));
    assert_eq!(objects(&rig), 1, "it closed its link, so it can go on");
    came_back_once(&mut rig, &phone);
}

/// The same if the link itself was gone too. `disconnect` is safe to repeat.
#[test]
fn a_silent_end_of_the_link_is_closed_too() {
    let (mut rig, phone) = holding();
    rig.fault(Fault::SilentDisconnect);
    rig.run(3 * S);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    assert_eq!(objects(&rig), 1);
    came_back_once(&mut rig, &phone);
}

/// `disconnect` returns an error, whatever its kind is. Nobody knows what the object still holds,
/// so another one takes its place. The key stays down until a release succeeds.
#[test]
fn an_object_that_could_not_close_its_link_is_not_used_again() {
    for kind in support::ERROR_KINDS {
        let (mut rig, phone) = holding();
        plan(&rig, Method::Disconnect, kind);
        close_the_channel(&rig);
        rig.run(100 * MS);
        assert_eq!(rig.calls(Method::Disconnect), 1, "{kind:?}");
        assert_eq!(phone.pressed(), 1, "{kind:?}");
        assert_eq!(rig.state().release_owner(), FIRST, "{kind:?}");
        assert!(rig.has(ClosingCause::ReleasePending), "{kind:?}");
        rig.run(3 * S);
        assert_eq!(rig.calls(Method::Disconnect), 1, "{kind:?}: no second try");
        assert_eq!(objects(&rig), 2, "{kind:?}: a new object");
        came_back_once(&mut rig, &phone);
    }
}

/// `disconnect` never returns. After 800 ms its object is given up, and the start that was due
/// before comes now. It costs the same.
#[test]
fn an_object_that_hangs_while_it_closes_its_link_is_not_used_again() {
    let (mut rig, phone) = holding();
    rig.stage().stuck.disconnect = true;
    close_the_channel(&rig);
    rig.run(799 * MS);
    rig.stage().stuck.disconnect = false;
    assert_eq!(rig.calls(Method::Connect), 0, "one link at a time");
    rig.run(2 * MS);
    assert_eq!(phone.pressed(), 1);
    assert_eq!(rig.state().release_owner(), FIRST);
    rig.run(3 * S);
    let given_up = first(&rig, Method::Disconnect, Mark::Dropped);
    assert!(given_up <= first(&rig, Method::Connect, Mark::Called));
    assert_eq!(rig.calls(Method::Disconnect), 1);
    assert_eq!(objects(&rig), 2);
    came_back_once(&mut rig, &phone);
}

/// The new object cannot release. The old one is gone, and that proves nothing.
#[test]
fn a_dropped_object_is_no_proof_of_a_release() {
    let (mut rig, phone) = holding();
    plan(&rig, Method::Disconnect, ErrorKind::Internal);
    for _ in 0..30 {
        plan(&rig, Method::Release, ErrorKind::Timeout);
    }
    close_the_channel(&rig);
    rig.run(600 * S);
    assert!(objects(&rig) >= 2);
    let view = rig.state().snapshot().expect("a session");
    assert_eq!(view.control.state, ControlState::Failed, "after its budget");
    assert_eq!(rig.calls(Method::Connect), 10, "no more than before");
    assert_eq!(phone.pressed(), 1);
    assert_eq!(rig.state().release_owner(), FIRST);
    assert!(!rig.is_open() && rig.has(ClosingCause::ReleasePending));
    // Another phone proves nothing either.
    rig.stage().planned.clear();
    rig.stage().is_same_phone = false;
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(2 * S);
    rig.confirm();
    rig.frame();
    rig.run(2 * S);
    assert_eq!(rig.phone().pressed(), 0, "the new phone holds nothing");
    assert_eq!(phone.pressed(), 1, "the old one does");
    assert_eq!(rig.state().release_owner(), FIRST);
    assert!(!rig.is_open() && rig.has(ClosingCause::ReleasePending));
    rig.check();
}

/// The same link ends again and again: silently, with a report, and with a release that fails beside
/// them, in every order, each alone or all in one turn. There is one `disconnect` at most, one start
/// and one charge, and the owner stays. A report that the link is gone saves the `disconnect`, if it
/// comes before that call.
#[test]
fn several_ends_of_one_link_count_once() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for is_together in [false, true] {
            let context = format!("{order:?}, together: {is_together}");
            let mut sim = Sim::active(CoordinateMode::Relative);
            sim.perform(None, key(true));
            sim.auto = Auto::NONE;
            sim.wait(MS);
            sim.clear();
            sim.ui(UiEvent::DpiChanged(dpi(144)));
            let (epoch, cleanup_id, attempt) = sim.release();
            let silent = EventSnapshot {
                closed: true,
                ..empty_snapshot()
            };
            let (sender, mut receiver) = backend_events(sim.session, epoch);
            sender.send(BackendEventKind::Disconnected, sim.now);
            let reported = receiver.read();
            let failed = ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us: sim.now,
                result: Err(ErrorKind::TransportLost.into()),
            };
            let all = [
                ControlEvent::Observed(Box::new(silent)),
                ControlEvent::Observed(Box::new(reported)),
                failed,
            ];
            let ends = order.map(|number| Event::Control {
                session_id: sim.session,
                control_epoch: epoch,
                event: all[number].clone(),
            });
            for _ in 0..2 {
                if is_together {
                    sim.send_batch(ends.to_vec());
                } else {
                    for end in &ends {
                        sim.send(end.clone());
                        sim.wait(MS);
                    }
                }
            }
            let closes = sim.count(|effect| matches!(effect, Effect::Disconnect { .. }));
            let is_reported_in_time = is_together || order[0] == 1;
            assert_eq!(closes, usize::from(!is_reported_in_time), "{context}");
            assert_eq!(sim.state.release_owner(), FIRST, "{context}");
            assert!(sim.has(ClosingCause::ReleasePending), "{context}");
            sim.control(ControlEvent::Disconnected);
            sim.auto = Auto::ALL;
            sim.run(S);
            assert_eq!(sim.connects(), 1, "{context}");
            let status = sim.state.retry_status(Subsystem::Control).expect("control");
            let starts = (status.automatic_starts, status.used_attempts);
            assert_eq!(starts, (1, 1), "{context}");
        }
    }
}

/// The user stops at any moment around the end of the channel. Two seconds hold, the link gets one
/// `disconnect`, and nobody says that the key was released.
#[test]
fn a_stop_closes_such_a_link_within_its_limit() {
    for hangs in [false, true] {
        for stop_first in [false, true] {
            for gap_us in [0, 1, 500, 100 * MS, 350 * MS] {
                let context = format!("hangs {hangs}, stop first {stop_first}, {gap_us}");
                let (mut rig, phone) = holding();
                rig.stage().stuck.disconnect = hangs;
                rig.stage().stuck.release = true;
                let stopped;
                if stop_first {
                    rig.user(UserEvent::Stop);
                    stopped = rig.now();
                    rig.run(gap_us);
                    close_the_channel(&rig);
                } else {
                    close_the_channel(&rig);
                    rig.run(gap_us);
                    rig.user(UserEvent::Stop);
                    stopped = rig.now();
                }
                rig.run_until(stopped + 2 * S);
                assert!(!rig.is_live(), "{context}\n{}", rig.story());
                assert_eq!(rig.calls(Method::Disconnect), 1, "{context}");
                assert_eq!(rig.calls(Method::Connect), 0, "{context}");
                assert_eq!(phone.pressed(), 1, "{context}");
                assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 1, "{context}");
                assert_eq!(rig.state().release_owner(), FIRST, "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// `disconnect` fails while the user stops. The session still ends in time, and it says that nobody
/// confirmed the release. The next session gets another backend object, which releases the key.
#[test]
fn an_error_of_disconnect_during_a_stop_costs_the_object() {
    for fails in [false, true] {
        let (mut rig, phone) = holding();
        plan(&rig, Method::Release, ErrorKind::TransportLost);
        if fails {
            plan(&rig, Method::Disconnect, ErrorKind::Internal);
        }
        rig.user(UserEvent::Stop);
        rig.run(2 * S);
        assert!(!rig.is_live(), "{}", rig.story());
        assert_eq!(rig.calls(Method::Disconnect), 1, "fails: {fails}");
        assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 1, "fails: {fails}");
        assert_eq!(phone.pressed(), 1, "fails: {fails}");
        assert_eq!(rig.state().release_owner(), FIRST, "fails: {fails}");
        rig.session += 1;
        rig.start();
        rig.go_live();
        rig.run(S);
        rig.confirm();
        rig.run(MS);
        assert_eq!(objects(&rig), 1 + usize::from(fails));
        assert_eq!(phone.pressed(), 0, "fails: {fails}");
        assert_eq!(rig.state().release_owner(), None, "fails: {fails}");
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.check();
    }
}

/// An operation is in doubt, and its channel ends. Its end can never be reported any more, so the
/// doubt stays. Closing the link does not prove anything about it.
#[test]
fn a_doubt_outlives_the_link_that_was_closed() {
    for fails in [false, true] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().is_same_phone = true;
        let error = ControlError::new(ErrorKind::Transient, Delivery::Unknown);
        rig.stage().errors.push_back(error);
        rig.begin(None, key(true));
        rig.run(100 * MS);
        assert!(rig.state().doubt().is_some());
        let doubt = rig.state().doubt().cloned();
        rig.clear();
        if fails {
            plan(&rig, Method::Disconnect, ErrorKind::Timeout);
        }
        close_the_channel(&rig);
        rig.run(10 * S);
        assert_eq!(rig.calls(Method::Disconnect), 1);
        assert_eq!(rig.calls(Method::Connect), 1);
        assert_eq!(objects(&rig), 1 + usize::from(fails));
        assert_eq!(rig.state().doubt().cloned(), doubt);
        let status = rig.state().recovery().expect("a doubt");
        assert!(!status.hears_end);
        assert_eq!(status.doubt, Some(Way::Unavailable(Obstacle::LimitUnknown)));
        assert!(!rig.is_open());
        rig.check();
        rig.check_replay();
    }
}

/// Control waits for a reported unlock, and the channel that would bring it closes. Nobody waits
/// for a source that is gone: the link is closed, and the schedule goes on (ADR-0024).
#[test]
fn a_wait_for_the_unlock_ends_with_its_channel() {
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        let locked = Outcome::Fail(ErrorKind::DeviceLocked);
        script.cleanups = [Outcome::Succeed, locked].into();
    });
    rig.stage().is_same_phone = true;
    rig.begin(None, key(true));
    rig.run(50 * MS);
    rig.clear();
    rig.fault(Fault::DeviceLocked);
    rig.run(S);
    let waits = Some(RecoveryReason::WaitingForUnlock);
    assert_eq!(
        rig.state().snapshot().expect("a session").control.recovery,
        waits
    );
    assert_eq!(
        rig.calls(Method::Disconnect),
        0,
        "it can still bring the news"
    );
    close_the_channel(&rig);
    rig.run(100 * MS);
    assert_ne!(
        rig.state().snapshot().expect("a session").control.recovery,
        waits
    );
    assert_eq!(rig.calls(Method::Disconnect), 1);
    rig.run(40 * S);
    assert!(rig.calls(Method::Connect) >= 1, "{}", rig.story());
    rig.check();
    rig.check_replay();
}

// --- CR-70: the user wants another connection while the old link still works -----------------------

/// Only the user replaces a link that works, or an attempt that still runs.
fn leaves(sim: &mut Sim, is_connecting: bool, action: UserEvent) -> u64 {
    if is_connecting {
        sim.auto.connect = false;
        sim.user(UserEvent::SelectControl(second_target()));
        assert!(sim.connects() > 0 && sim.view().control.state == ControlState::Pairing);
    } else {
        sim.control(ControlEvent::Observed(Box::new(EventSnapshot {
            lock: reported(sim, BackendEventKind::DeviceLocked, 1),
            ..empty_snapshot()
        })));
    }
    sim.auto = Auto::NONE;
    sim.auto.release = true;
    sim.clear();
    let epoch = sim.control_epoch();
    sim.user(action);
    epoch
}

/// The report with this number of the connection that the state knows now.
fn reported(sim: &Sim, kind: BackendEventKind, sequence: u64) -> SlotReading {
    SlotReading {
        latest: Some(BackendEvent {
            session_id: sim.session,
            control_epoch: sim.control_epoch(),
            sequence,
            observed_us: sim.now,
            kind,
        }),
        counter: sequence,
        new_events: 1,
        first_unread_us: Some(sim.now),
    }
}

fn closes(sim: &Sim) -> Vec<Effect> {
    let mut effects = sim.effects();
    effects.retain(|effect| matches!(effect, Effect::Disconnect { .. } | Effect::Connect { .. }));
    effects
}

/// The new connection gets its number when the old link is closed, and not before. Until then the
/// state still hears the old one. The last choice of the user counts, and the link is closed once.
#[test]
fn another_connection_begins_when_the_old_link_is_closed() {
    let retry = UserEvent::RetryControl;
    let choice = UserEvent::SelectControl(other_target());
    for (is_connecting, action) in [(false, retry), (false, choice), (true, choice)] {
        for changes_mind in [false, true] {
            let context = format!("{action:?}, connecting {is_connecting}, {changes_mind}");
            let mut sim = Sim::active(CoordinateMode::Both);
            let old = leaves(&mut sim, is_connecting, action);
            let closing = Effect::Disconnect {
                session_id: sim.session,
                control_epoch: old,
            };
            assert_eq!(closes(&sim), [closing], "{context}");
            let snapshot = sim.state.geometry();
            assert!(snapshot.is_none(), "{context}: of a backend given up");
            sim.wait(5 * S);
            let mut expected = if action == retry {
                target()
            } else {
                other_target()
            };
            if changes_mind {
                sim.user(UserEvent::SelectControl(other_target()));
                sim.user(UserEvent::SelectControl(target()));
                expected = target();
            }
            sim.wait(5 * S);
            assert_eq!(closes(&sim), [closing], "{context}: nobody answered");
            // Nobody asks the old backend for anything else.
            let asks = |effect: &Effect| {
                matches!(
                    effect,
                    Effect::ReadState { .. }
                        | Effect::ReadGeometry { .. }
                        | Effect::PresentGeometry(_)
                        | Effect::Dispatch(_)
                )
            };
            assert_eq!(sim.count(asks), 0, "{context}");
            assert_eq!(sim.control_epoch(), old, "{context}");
            sim.control(ControlEvent::Disconnected);
            let next = Effect::Connect {
                session_id: sim.session,
                control_epoch: old + 1,
                target: expected,
            };
            assert_eq!(closes(&sim), [closing, next], "{context}");
            // From now on, the old one changes nothing (RT-06-10).
            let (view, stale) = (sim.view(), sim.state.counters().stale);
            sim.send_control(old, ControlEvent::Disconnected);
            assert_eq!((sim.view(), sim.state.counters().stale), (view, stale + 1));
            assert_eq!(closes(&sim), [closing, next], "{context}");
        }
    }
}

fn is_running(sim: &Sim) -> bool {
    sim.view().lifecycle != SessionLifecycle::Stopped
}

/// What the old link still says about the phone counts for the next connection: a lock and a turn.
/// It brings the old connection back in no way.
#[test]
fn what_the_old_link_says_while_it_closes_counts() {
    for kind in [
        BackendEventKind::DeviceLocked,
        BackendEventKind::GeometryChanged,
    ] {
        for action in [
            UserEvent::RetryControl,
            UserEvent::SelectControl(second_target()),
        ] {
            let context = format!("{kind:?}, {action:?}");
            let mut sim = Sim::active(CoordinateMode::Both);
            if action == UserEvent::RetryControl {
                // The user can retry a link that works only while the phone is locked.
                leaves(&mut sim, false, action);
            } else {
                sim.auto = Auto::NONE;
                sim.auto.release = true;
                sim.clear();
                sim.user(action);
            }
            sim.frame(); // The one that another backend needs anyway.
            sim.wait(MS);
            let is_lock = kind == BackendEventKind::DeviceLocked;
            // First an unlock. With it alone, the check of the next connection ends the lock that
            // the retry began with, so a lock below that nobody hears would show.
            sim.control(ControlEvent::Observed(Box::new(EventSnapshot {
                lock: reported(&sim, BackendEventKind::DeviceUnlocked, 2),
                ..empty_snapshot()
            })));
            let mut news = empty_snapshot();
            if is_lock {
                news.lock = reported(&sim, kind, 3);
            } else {
                news.geometry = reported(&sim, kind, 3);
            }
            sim.control(ControlEvent::Observed(Box::new(news)));
            assert_eq!(sim.connects(), 0, "{context}");
            // The next backend knows nothing of a lock.
            (sim.auto, sim.locked) = (Auto::ALL, None);
            sim.control(ControlEvent::Disconnected);
            sim.run(500 * MS);
            sim.confirm();
            sim.run(500 * MS);
            assert_eq!(sim.has(ClosingCause::DeviceLocked), is_lock, "{context}");
            assert!(!sim.is_open(), "{context}");
            if !is_lock {
                assert!(sim.has(ClosingCause::GeometryPending), "{context}");
                sim.frame();
                sim.run(500 * MS);
                assert!(sim.is_open(), "{context}: {:?}", sim.causes());
            }
        }
    }
}

/// The user stops while the old link closes for the next connection. The same answer ends the
/// session, and no other connection begins.
#[test]
fn a_stop_needs_no_second_answer_of_the_old_link() {
    for action in [
        UserEvent::RetryControl,
        UserEvent::SelectControl(other_target()),
    ] {
        let mut sim = Sim::active(CoordinateMode::Both);
        leaves(&mut sim, false, action);
        sim.auto.stop_receiver = true;
        sim.wait(100 * MS);
        sim.user(UserEvent::Stop);
        assert!(is_running(&sim), "the link still closes");
        sim.control(ControlEvent::Disconnected);
        assert!(!is_running(&sim), "{action:?}");
        assert_eq!(closes(&sim).len(), 1, "{action:?}");
    }
}
