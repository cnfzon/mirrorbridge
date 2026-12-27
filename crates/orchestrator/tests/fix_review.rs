//! What the independent review of the hardening found (S3 record, section 18).
//!
//! Every test here failed before its fix. Several of the defects came from fixes.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendKind, ControlCommand, ControlError, ControlState, CoordinateMode, Delivery, ErrorKind,
    Orientation, RecoveryReason,
};
use mirrorbridge_control::mock::{Fault, MockScript, Outcome};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlTarget, Event, Report, StreamEvent, Subsystem, UiEvent, UserEvent,
};
use rig::{finish, Mark, Method, Point, Rig, Shared};
use support::{button, dpi, key, motion, other_target, tap, target, CENTER, MS, SESSION};

fn ready(change: impl FnOnce(&mut MockScript)) -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, change);
    rig.run(30 * MS);
    rig.frame();
    rig.settle();
    rig.clear();
    rig
}

/// After every transition and before its effects, these events arrive.
fn after_every_turn(rig: &Rig, mut news: impl FnMut(&Shared) -> Vec<Event> + Send + 'static) {
    rig.stage().hook = Some(Box::new(move |point, shared| {
        if point != Point::Transitioned {
            return;
        }
        let outbox = shared.lock().expect("no panic").outbox.clone();
        for event in news(shared) {
            outbox
                .as_ref()
                .expect("a sender")
                .send(event)
                .expect("room");
        }
    }));
}

/// The running command ends with this error.
fn end_with(rig: &mut Rig, kind: ErrorKind, delivery: Delivery) {
    rig.stage().fails_with = Some(ControlError::new(kind, delivery));
    finish(&rig.shared);
    rig.stage().is_manual = false;
    rig.settle();
}

/// Everything that the user does to get control back, with a picture that moves.
fn confirm_and_wait(rig: &mut Rig) {
    rig.run(2_000 * MS);
    rig.confirm();
    rig.frame();
    rig.run(1_000 * MS);
}

fn first(rig: &Rig, method: fn(Method) -> bool, mark: Mark) -> Option<u64> {
    rig.times(method, mark).first().copied()
}

// --- A command that never started ---------------------------------------------------

/// The reducer dispatches a command, and before the actor calls the backend, the connection
/// ends and the user acts. The command was never called, so nothing is in doubt.
#[test]
fn a_command_that_never_started_leaves_no_doubt() {
    let stopped = Event::Stream {
        session_id: SESSION,
        stream_epoch: 1,
        event: StreamEvent::Stopped,
    };
    let user = |event| Event::User {
        session_id: SESSION,
        event,
    };
    for (name, news) in [
        (
            "select",
            vec![user(UserEvent::SelectControl(other_target()))],
        ),
        ("retry", vec![user(UserEvent::RetryControl)]),
        ("stop", vec![user(UserEvent::Stop), stopped]),
    ] {
        let mut rig = ready(|_| {});
        rig.stage().receiver_stops = name != "stop";
        let id = rig.submit(None, tap()).expect("room");
        let mut news = Some(news);
        after_every_turn(&rig, move |shared| {
            let (is_dispatched, phone) = {
                let stage = shared.lock().expect("no panic");
                (!stage.dispatches.is_empty(), stage.phones[0].clone())
            };
            if !is_dispatched {
                return Vec::new();
            }
            let news = news.take().unwrap_or_default();
            if !news.is_empty() {
                phone.inject(Fault::Disconnect);
            }
            news
        });
        rig.settle();
        rig.run(3_000 * MS);
        assert_eq!(rig.executions(), 0, "{name}");
        assert_eq!(rig.delivery(id), Some(Delivery::NotSent), "{name}");
        assert!(rig.state().doubt().is_none(), "{name}: nothing was called");
        assert_eq!(rig.reports(Report::UnknownResult), 0, "{name}");
        rig.check();
        rig.check_replay();
    }
}

// --- Locks --------------------------------------------------------------------------

fn locked(reports_events: bool, hides_lock: bool, release_hangs: bool) -> Rig {
    let mut rig = ready(|script| script.reports_events = reports_events);
    rig.stage().hides_lock = hides_lock;
    rig.stage().stuck.release = release_hangs;
    rig.fault(Fault::DeviceLocked);
    if !reports_events {
        rig.give(None, tap());
    }
    rig.run(50 * MS);
    assert!(rig.has(ClosingCause::DeviceLocked));
    rig
}

/// The lock belongs to the phone and not to the backend. Another backend that cannot tell
/// whether the phone is locked is no proof that it is not (ADR-0003).
#[test]
fn a_lock_stays_until_somebody_proves_the_opposite() {
    let same_phone = ControlTarget {
        backend: BackendKind::Wda,
        ..target()
    };
    let unknown_phone = ControlTarget {
        device: None,
        ..same_phone
    };
    for reports_events in [false, true] {
        for (next, back, is_other) in [
            (same_phone, false, false),
            (unknown_phone, false, false),
            (same_phone, true, false),
            (other_target(), false, true),
        ] {
            for hides_lock in [false, true] {
                let mut rig = locked(reports_events, hides_lock, back);
                let before = rig.executions();
                rig.user(UserEvent::SelectControl(next));
                if back {
                    // The first backend still releases, so it is never replaced.
                    rig.run(10 * MS);
                    rig.user(UserEvent::SelectControl(target()));
                }
                rig.stage().stuck.release = false;
                confirm_and_wait(&mut rig);
                let context = format!("{next:?} {back} events {reports_events} hides {hides_lock}");
                // Another phone has its own lock. Another backend gets a new simulation of the
                // phone, which is not locked, but only a backend that can tell proves it.
                let opens = is_other || (!hides_lock && !back);
                assert_eq!(rig.has(ClosingCause::DeviceLocked), !opens, "{context}");
                assert_eq!(rig.is_open(), opens, "{context}");
                rig.give(None, tap());
                rig.run(50 * MS);
                assert_eq!(rig.executions() - before, usize::from(opens), "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// A backend without events said that the phone is locked. The user unlocks it and asks to
/// try again. The check of the new connection decides.
#[test]
fn the_user_can_have_a_locked_phone_checked_again() {
    for reports_events in [false, true] {
        for (hides_lock, unlocks) in [(false, true), (false, false), (true, true)] {
            let mut rig = ready(|script| script.reports_events = reports_events);
            rig.stage().hides_lock = hides_lock;
            rig.stage().is_manual = true;
            rig.give(None, tap());
            rig.run(5 * MS);
            // Only the command says it, so no channel reports the unlock either.
            end_with(
                &mut rig,
                ErrorKind::DeviceLocked,
                Delivery::BackendAcknowledged,
            );
            if !unlocks {
                rig.fault(Fault::DeviceLocked);
            }
            rig.run(1_000 * MS);
            assert!(rig.has(ClosingCause::DeviceLocked));
            rig.user(UserEvent::RetryControl);
            confirm_and_wait(&mut rig);
            let context = format!("events {reports_events} hides {hides_lock} unlocks {unlocks}");
            assert_eq!(rig.calls(Method::Connect), 1, "{context}");
            // Without a statement, input stays closed.
            assert_eq!(rig.is_open(), unlocks && !hides_lock, "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

// --- A connection that its own command calls dead -----------------------------------

/// Spec 3.5, case A: a release is tried before the connection is rebuilt. Nothing else can
/// let go of the button until then, and the link may still work.
#[test]
fn a_lost_connection_still_tries_to_release() {
    for kind in [ErrorKind::TransportLost, ErrorKind::StaleSession] {
        for delivery in [Delivery::Submitted, Delivery::Unknown] {
            for link in ["works", "is dead", "hangs"] {
                let mut rig = ready(|_| {});
                rig.stage().is_manual = true;
                rig.give(Some(7), button(true));
                rig.run(10 * MS);
                let start = rig.now();
                match link {
                    "is dead" => rig.fault(Fault::SilentDisconnect),
                    "hangs" => rig.stage().stuck.release = true,
                    _ => {}
                }
                end_with(&mut rig, kind, delivery);
                let context = format!("{kind:?} {delivery:?}, the link {link}");
                assert!(!rig.is_open(), "{context}");
                let control = rig.state().snapshot().expect("a session").control;
                assert_eq!(control.state, ControlState::Recovering, "{context}");
                rig.run(1_100 * MS);
                // The channel of a dead link says so in the same moment.
                let expected = (link != "is dead").then_some(start);
                let releases = rig.times(|m| m == Method::Release, Mark::Called);
                assert_eq!(releases, Vec::from_iter(expected), "{context}");
                if link == "works" {
                    assert_eq!(rig.phone().pressed(), 0, "{context}");
                }
                // The connection is rebuilt in any case, and S5 decides when.
                let attempt = rig.state().needed_attempt(Subsystem::Control);
                assert!(attempt.is_some(), "{context}");
                assert_eq!(rig.calls(Method::Health), 0, "{context}");
                assert_eq!(rig.calls(Method::Connect), 0, "{context}");
                assert!(!rig.is_open(), "{context}");
                rig.stage().stuck.release = false;
                rig.user(UserEvent::RetryControl);
                confirm_and_wait(&mut rig);
                assert_eq!(rig.calls(Method::Connect), 1, "{context}");
                assert_eq!(rig.is_open(), delivery != Delivery::Unknown, "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// A command is in doubt and its release fails. Only the next connection can release, so the
/// user must be able to ask for one, whatever else the command said.
#[test]
fn a_failed_release_in_doubt_leaves_a_way_out() {
    for kind in [
        ErrorKind::Internal,
        ErrorKind::CapabilityChanged,
        ErrorKind::UnsupportedOperation,
        ErrorKind::Timeout,
    ] {
        for news in [None, Some(Fault::EventsLost(1))] {
            let mut rig = ready(|script| {
                script.cleanups = [Outcome::Succeed, Outcome::Fail(ErrorKind::Transient)].into();
            });
            rig.stage().is_manual = true;
            rig.give(Some(7), button(true));
            rig.run(10 * MS);
            end_with(&mut rig, kind, Delivery::Unknown);
            rig.run(1_000 * MS);
            if let Some(news) = news {
                rig.fault(news);
                rig.run(1_000 * MS);
            }
            rig.user(UserEvent::RetryControl);
            rig.run(1_000 * MS);
            assert_eq!(rig.calls(Method::Connect), 1, "{kind:?}");
            assert_eq!(rig.calls(Method::Release), 2, "{kind:?}");
            assert!(!rig.has(ClosingCause::ReleasePending), "{kind:?}");
            assert_eq!(rig.phone().pressed(), 0, "{kind:?}");
            // The doubt stays until S6.
            let control = rig.state().snapshot().expect("a session").control;
            assert_eq!(control.recovery, Some(RecoveryReason::UnknownOperation));
            assert!(!rig.is_open(), "{kind:?}");
            rig.check();
            rig.check_replay();
        }
    }
}

// --- Too strict ---------------------------------------------------------------------

/// The backend needs 60 ms for a movement, and the next one lives for 50 ms. Only a movement
/// is lost, and the release is asked for at once. The one that runs keeps the time of any
/// other closure (ADR-0004), or every slow drag would leave a doubt that nobody can end.
#[test]
fn a_movement_that_expires_does_not_give_up_the_running_one() {
    for slow in [30, 60, 200, 540, 560] {
        let mut rig = ready(|_| {});
        rig.begin(Some(7), button(true));
        rig.run(10 * MS);
        rig.frame();
        rig.settle();
        rig.clear();
        rig.stage().is_manual = true;
        let start = rig.now();
        let running = rig.give(Some(7), motion());
        rig.give(Some(7), motion());
        rig.give(Some(7), button(false));
        rig.run(slow * MS);
        finish(&rig.shared);
        rig.stage().is_manual = false;
        rig.settle();
        // 50 ms until the movement expires, and at most 500 ms after that.
        let is_over = slow > 550;
        let delivery = if is_over {
            Delivery::Unknown
        } else {
            Delivery::BackendAcknowledged
        };
        assert_eq!(rig.delivery(running), Some(delivery), "{slow} ms");
        let release = first(&rig, |m| m == Method::Release, Mark::Called);
        // A step of the simulation takes a microsecond.
        let release_ms = release.map(|at| (at - start) / MS);
        let expected = (slow > 50).then_some(slow.min(550));
        assert_eq!(release_ms, expected, "{slow} ms");
        rig.run(1_000 * MS);
        assert_eq!(rig.phone().pressed(), 0, "{slow} ms");
        assert_eq!(rig.is_open(), !is_over, "{slow} ms");
        rig.check();
        rig.check_replay();
    }
}

/// The backend says that the geometry of a command is old, and the picture stands still. The
/// barrier reads the phone again. Only a phone that really changed needs a new picture.
#[test]
fn stale_geometry_on_a_static_screen_reads_the_phone_again() {
    for turned in [false, true] {
        let mut rig = ready(|_| {});
        rig.run(300 * MS); // Only probes, no new frame.
        rig.clear();
        rig.stage().is_manual = true;
        rig.give(None, tap());
        rig.run(50 * MS); // It waits for a probe.
        assert_eq!(rig.executions(), 1);
        if turned {
            // The phone stands on its head, and nobody has reported it.
            rig.stage().orientation = Some(Orientation::PortraitUpsideDown);
        }
        end_with(
            &mut rig,
            ErrorKind::StaleGeometry,
            Delivery::BackendAcknowledged,
        );
        assert!(!rig.is_open() && rig.has(ClosingCause::GeometryPending));
        rig.run(5_000 * MS);
        assert!(rig.calls(Method::Metrics) >= 1);
        assert_eq!(rig.is_open(), !turned, "{:?}", rig.state().closing_causes());
        rig.frame();
        rig.run(1_000 * MS);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.check();
        rig.check_replay();
    }
}

// --- Time ---------------------------------------------------------------------------

/// A sender that is faster than the turns sends only events of an older epoch. They count
/// for nothing, and they do not stop the time either.
#[test]
fn stale_events_hold_back_no_deadline() {
    let flood = |rig: &Rig| {
        let clock = rig.clock.clone();
        let mut rounds = 0;
        after_every_turn(rig, move |_| {
            rounds += 1;
            if rounds > 3_000 {
                return Vec::new();
            }
            clock.advance_by(MS);
            vec![Event::Ui {
                session_id: SESSION,
                event: UiEvent::GeometryPresented {
                    stream_epoch: 1,
                    control_epoch: 1,
                    geometry_epoch: 1,
                    geometry_revision: 1,
                    frame_id: 1,
                },
            }]
        });
    };
    // The grace time of a command that hangs.
    let mut rig = ready(|_| {});
    rig.stage().stuck.execute = true;
    let press = ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 300,
    };
    rig.begin(Some(7), press);
    rig.run(10 * MS);
    let start = rig.now();
    flood(&rig);
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.settle();
    let is_command = |method| matches!(method, Method::Execute(_));
    let dropped = first(&rig, is_command, Mark::Dropped).expect("it hangs");
    assert!(dropped <= start + 501 * MS, "{}", dropped - start);
    rig.check();
    rig.check_replay();

    // The end of a stop.
    let mut rig = ready(|_| {});
    rig.stage().receiver_stops = false;
    let start = rig.now();
    flood(&rig);
    rig.user(UserEvent::Stop);
    rig.settle();
    let ended = rig.stage().ends.first().map(|(at, _)| *at);
    let ended = ended.expect("the session ends");
    assert!(ended <= start + 2_001 * MS, "{}", ended - start);
    rig.check_replay();
}

// --- What the user has seen ---------------------------------------------------------

/// "Try again" is an answer to what the window showed. The failure that arrives in the same
/// moment is news, and only the user can say what to do about it.
#[test]
fn try_again_does_not_answer_a_failure_that_nobody_saw() {
    for kind in [ErrorKind::PermissionDenied, ErrorKind::TransportLost] {
        let mut rig = ready(|_| {});
        rig.stage().is_manual = true;
        rig.give(None, key(true));
        rig.run(10 * MS);
        rig.stage().fails_with = Some(ControlError::new(kind, Delivery::BackendAcknowledged));
        finish(&rig.shared);
        rig.stage().is_manual = false;
        rig.fault(Fault::Disconnect);
        rig.user(UserEvent::RetryControl);
        rig.run(1_000 * MS);
        assert_eq!(rig.calls(Method::Connect), 0, "{kind:?}");
        rig.user(UserEvent::RetryControl);
        rig.run(1_000 * MS);
        assert_eq!(rig.calls(Method::Connect), 1, "{kind:?}");
        rig.check();
        rig.check_replay();
    }
}
