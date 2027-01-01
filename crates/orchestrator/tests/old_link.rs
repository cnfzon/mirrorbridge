//! CR-61: the link of an old control connection is really closed, and a backend object that could
//! not close it is never used again (ADR-0004, points 4, 6 and 7, and ADR-0030).
//!
//! Every test looks at the phone on which the key went down, and not only at the newest one.
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendKind, ControlError, ControlState, CoordinateMode, Delivery, ErrorKind, RecoveryReason,
    StreamState,
};
use mirrorbridge_control::mock::{Fault, MockHandle, Outcome};
use mirrorbridge_orchestrator::{
    ClosingCause, Effect, Obstacle, ReleaseOwner, Report, Subsystem, UserEvent, Way,
};
use rig::{Mark, Method, Rig};
use support::{key, other_target, MS};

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

/// Both ends at once, or one after the other, and a release that fails beside them. There is one
/// `disconnect` at most, one start and one charge.
#[test]
fn several_ends_of_one_link_count_once() {
    for (faults, closes) in [
        (vec![Fault::Disconnect, Fault::SilentDisconnect], 0),
        (vec![Fault::SilentDisconnect, Fault::Disconnect], 1),
        (vec![Fault::SilentDisconnect, Fault::SilentDisconnect], 1),
    ] {
        for gap_us in [0, 1, 10 * MS, 300 * MS] {
            let (mut rig, phone) = holding();
            for fault in &faults {
                rig.fault(fault.clone());
                if gap_us > 0 {
                    rig.run(gap_us);
                }
            }
            rig.run(3 * S);
            let context = format!("{faults:?} {gap_us}");
            assert_eq!(rig.calls(Method::Disconnect), closes, "{context}");
            came_back_once(&mut rig, &phone);
        }
    }
}

/// A report `Disconnected` that is read together with the end of its channel is explicit, and the
/// link is gone.
#[test]
fn an_explicit_end_wins_over_the_closed_channel() {
    let (mut rig, phone) = holding();
    rig.fault(Fault::Disconnect); // The mock reports it and closes the channel at once.
    rig.run(3 * S);
    assert_eq!(rig.calls(Method::Disconnect), 0);
    came_back_once(&mut rig, &phone);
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
                if stop_first {
                    rig.user(UserEvent::Stop);
                    rig.run(gap_us);
                    close_the_channel(&rig);
                } else {
                    close_the_channel(&rig);
                    rig.run(gap_us);
                    rig.user(UserEvent::Stop);
                }
                let limit = 2 * S;
                rig.run(limit);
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
