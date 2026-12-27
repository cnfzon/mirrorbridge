//! What the independent reviews of the hardening found (S3 record, section 18).
//!
//! Every defect here had a test that failed before its fix. Several of the defects came
//! from fixes. The rest closes gaps that a changed copy of the code went through.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, ControlCommand, ControlError, ControlState, CoordinateMode,
    Delivery, ErrorKind, Orientation, RecoveryReason,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::{Fault, MockScript, Outcome};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, ControlTarget, Event, Report, StreamEvent, Subsystem, UiEvent,
    UserEvent,
};
use rig::{finish, Mark, Method, Point, Rig, Shared};
use support::{
    button, dpi, key, landscape, motion, other_target, tap, target, Sim, CENTER, MS, SESSION,
};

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
///
/// "Try again" does not count in the same moment, because the user cannot have seen the end.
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
    for (name, news, connects) in [
        (
            "select",
            vec![user(UserEvent::SelectControl(other_target()))],
            1,
        ),
        ("retry", vec![user(UserEvent::RetryControl)], 0),
        ("stop", vec![user(UserEvent::Stop), stopped], 0),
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
        assert_eq!(rig.calls(Method::Connect), connects, "{name}");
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
        for (next, back) in [
            (same_phone, false),
            (unknown_phone, false),
            (same_phone, true),
            (other_target(), false),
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
                // Another backend gets a new simulation of the phone, which is not locked, but
                // only a backend that can tell proves it.
                let opens = !hides_lock && !back;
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

/// Somebody left a locked phone. Nobody hears of its unlock, and not every target names its
/// phone, so from then on every target of this session has to prove that its phone is not
/// locked. A proof that belongs to one connection does not count for the next one.
#[test]
fn a_locked_phone_that_was_left_makes_every_target_prove_itself() {
    let (a, b) = (target(), other_target());
    let unnamed = |target| ControlTarget {
        device: None,
        ..target
    };
    let ways: [&[ControlTarget]; 7] = [
        &[b],
        &[b, a],
        &[unnamed(b), unnamed(a)],
        &[unnamed(b), b],
        &[b, a, b, a],
        &[unnamed(a), b, unnamed(a)],
        &[unnamed(a), a],
    ];
    for reports_events in [false, true] {
        for way in ways {
            for is_fast in [false, true] {
                let mut rig = locked(reports_events, true, false);
                let before = rig.executions();
                for next in way {
                    rig.stage().hides_lock = false;
                    rig.run(if is_fast { 20 * MS } else { 1_000 * MS });
                    // The last one cannot tell. The others could prove something.
                    rig.stage().hides_lock = next == way.last().expect("a target");
                    rig.user(UserEvent::SelectControl(*next));
                    if !is_fast && !rig.stage().hides_lock {
                        confirm_and_wait(&mut rig);
                        assert!(rig.is_open(), "{way:?}: {next:?} has proven it");
                        rig.stage().hides_lock = true;
                    }
                }
                rig.stage().hides_lock = true;
                confirm_and_wait(&mut rig);
                let context = format!("{way:?} fast {is_fast} events {reports_events}");
                assert!(rig.has(ClosingCause::DeviceLocked), "{context}");
                rig.give(None, tap());
                rig.run(50 * MS);
                assert_eq!(rig.executions(), before, "{context}");
                // A report that the phone was unlocked and then a check that finds nothing
                // wrong are enough. So is a check that can tell.
                if reports_events {
                    rig.fault(Fault::DeviceLocked);
                    rig.fault(Fault::DeviceUnlocked);
                } else {
                    rig.stage().hides_lock = false;
                    rig.user(UserEvent::RetryControl);
                }
                confirm_and_wait(&mut rig);
                assert!(rig.is_open(), "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// A lock that ended before the user left the phone costs nothing later.
#[test]
fn a_lock_that_ended_is_not_remembered() {
    for next in [target(), other_target()] {
        let mut rig = locked(true, false, false);
        rig.fault(Fault::DeviceUnlocked);
        rig.run(1_000 * MS);
        assert!(rig.is_open());
        rig.stage().hides_lock = true;
        let first = ControlTarget {
            device: None,
            ..other_target()
        };
        for next in [first, next] {
            rig.user(UserEvent::SelectControl(next));
            confirm_and_wait(&mut rig);
            assert!(rig.is_open(), "{next:?}");
        }
        rig.check();
        rig.check_replay();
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

/// The backend needs 60 ms for a movement, the next one lives for 50 ms, and the button goes
/// up around that time. The end of the drag is lost in any case, so the order decides nothing:
/// the button is released at once (ADR-0015). A drag that ends in time is not disturbed.
#[test]
fn an_end_that_is_lost_with_its_movement_never_waits() {
    for (end_ms, release_ms) in [(0, 50), (40, 50), (49, 50), (51, 51), (55, 55)] {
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
        rig.run(end_ms * MS);
        rig.give(Some(7), button(false));
        rig.run((60 - end_ms) * MS);
        finish(&rig.shared);
        rig.stage().is_manual = false;
        rig.settle();
        let context = format!("up after {end_ms} ms");
        assert_eq!(rig.delivery(running), Some(Delivery::Unknown), "{context}");
        // A step of the simulation takes a microsecond.
        let release = first(&rig, |m| m == Method::Release, Mark::Called);
        let release = release.map(|at| (at - start) / MS);
        assert_eq!(release, Some(release_ms), "{context}");
        rig.run(1_000 * MS);
        assert_eq!(rig.phone().pressed(), 0, "{context}");
        rig.check();
        rig.check_replay();
    }
}

fn landscape_frame(rig: &mut Rig) {
    let mut frame = rig.next_frame();
    frame.size = support::size(frame.size.height_px, frame.size.width_px);
    frame.crop.size = frame.size;
    frame.geometry_revision = 2;
    rig.stream(StreamEvent::FramePresented(frame));
}

/// The backend says that the geometry of a command is old. Nobody knows when the phone
/// changed, so every picture up to this moment can be older than that (spec section 3.10).
/// Input waits for a new one, also if the phone looks unchanged or explained.
#[test]
fn stale_geometry_waits_for_a_new_picture() {
    let turn = |rig: &Rig, orientation| rig.stage().orientation = Some(orientation);
    for case in ["nothing", "one turn", "two turns"] {
        for reports_events in [false, true] {
            let mut rig = ready(|script| script.reports_events = reports_events);
            rig.run(300 * MS); // Only probes, no new frame.
            rig.clear();
            rig.stage().is_manual = true;
            rig.give(None, tap());
            rig.run(50 * MS); // It waits for a probe.
            assert_eq!(rig.executions(), 1);
            match case {
                // The phone stands on its head, and nobody has reported it.
                "one turn" => turn(&rig, Orientation::PortraitUpsideDown),
                "two turns" => {
                    // The picture follows the first turn. The second one has the same size,
                    // so nobody reports it, and its picture is late.
                    turn(&rig, Orientation::LandscapeLeft);
                    rig.fault(Fault::GeometryChanged(Some(landscape())));
                    rig.run(10 * MS);
                    landscape_frame(&mut rig);
                    rig.run(100 * MS);
                    turn(&rig, Orientation::LandscapeRight);
                    rig.run(50 * MS);
                }
                _ => {}
            }
            end_with(
                &mut rig,
                ErrorKind::StaleGeometry,
                Delivery::BackendAcknowledged,
            );
            let context = format!("{case}, events {reports_events}");
            assert!(rig.has(ClosingCause::GeometryPending), "{context}");
            rig.run(5_000 * MS);
            assert!(!rig.is_open(), "{context}");
            assert_eq!(rig.reports(Report::GeometryDelayed), 1, "{context}");
            if case == "two turns" {
                landscape_frame(&mut rig);
            } else {
                rig.frame();
            }
            rig.run(1_000 * MS);
            assert!(rig.calls(Method::Metrics) >= 1, "{context}");
            assert!(
                rig.is_open(),
                "{context} {:?}",
                rig.state().closing_causes()
            );
            rig.check();
            rig.check_replay();
        }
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

// --- When "try again" counts --------------------------------------------------------

/// The last release over a link that may be dead still runs. A new connection would cut it.
#[test]
fn try_again_waits_for_the_last_release() {
    for kind in [ErrorKind::TransportLost, ErrorKind::StaleSession] {
        let mut rig = ready(|_| {});
        rig.stage().is_manual = true;
        rig.give(Some(7), button(true));
        rig.run(10 * MS);
        rig.stage().stuck.release = true;
        end_with(&mut rig, kind, Delivery::BackendAcknowledged);
        rig.run(100 * MS);
        rig.user(UserEvent::RetryControl);
        rig.run(100 * MS);
        assert_eq!(rig.times(|m| m == Method::Release, Mark::Dropped), []);
        assert_eq!(rig.calls(Method::Release), 1, "{kind:?}");
        assert_eq!(rig.calls(Method::Connect), 0, "{kind:?}");
        rig.check();
        rig.check_replay();
    }
}

/// A command uses its grace time. A new connection would make an unknown command of it.
#[test]
fn try_again_waits_for_the_running_command() {
    let mut rig = ready(|_| {});
    rig.stage().is_manual = true;
    let id = rig.give(None, tap());
    rig.run(10 * MS);
    let other = support::capabilities(CoordinateMode::Both);
    rig.fault(Fault::CapabilitiesChanged(Box::new(other)));
    rig.run(20 * MS);
    assert!(rig.has(ClosingCause::ControlUnavailable));
    rig.user(UserEvent::RetryControl);
    rig.run(20 * MS);
    finish(&rig.shared);
    rig.settle();
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert!(rig.state().doubt().is_none());
    assert_eq!(rig.calls(Method::Connect), 0);
    rig.check();
    rig.check_replay();
}

/// The user can try again in every state that only the user ends, except without an
/// authorization, and a connection that works is left alone.
#[test]
fn try_again_counts_only_if_there_is_a_need() {
    for (kind, connects) in [
        (None, 0),
        (Some(ErrorKind::ProtocolMismatch), 1),
        (Some(ErrorKind::HardwareUnsupported), 1),
        (Some(ErrorKind::PermissionDenied), 1),
        (Some(ErrorKind::AuthExpired), 0),
    ] {
        let mut rig = ready(|_| {});
        if let Some(kind) = kind {
            rig.stage().is_manual = true;
            rig.give(None, key(true));
            rig.run(10 * MS);
            end_with(&mut rig, kind, Delivery::BackendAcknowledged);
            rig.run(1_000 * MS);
            assert!(!rig.is_open(), "{kind:?}");
        }
        rig.user(UserEvent::RetryControl);
        rig.run(1_000 * MS);
        assert_eq!(rig.calls(Method::Connect), connects, "{kind:?}");
        assert!(kind.is_some() || rig.is_open());
        rig.check();
        rig.check_replay();
    }
}

/// The link ended before its command said that the geometry is old. The next connection must
/// not use the old picture either.
#[test]
fn stale_geometry_counts_without_a_connection() {
    for is_ended_first in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let sequence = sim.dispatch(None, tap());
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        sender.send(BackendEventKind::Disconnected, sim.now);
        if is_ended_first {
            sim.observe(receiver.read());
        }
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::BackendAcknowledged,
            error: Some(ErrorKind::StaleGeometry),
        });
        if !is_ended_first {
            sim.observe(receiver.read());
        }
        sim.run(100 * MS);
        sim.user(UserEvent::RetryControl);
        for has_new_picture in [false, true] {
            if has_new_picture {
                sim.frame();
            }
            sim.run(500 * MS);
            sim.confirm();
            sim.run(500 * MS);
            assert_eq!(sim.is_open(), has_new_picture, "{is_ended_first}");
        }
    }
}

/// The actor always hears the end of a command together with whatever drops it, so only the
/// reducer can meet this order.
#[test]
fn a_lost_link_does_not_hide_a_lost_authorization() {
    for kind in [ErrorKind::TransportLost, ErrorKind::StaleSession] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let sequence = sim.dispatch(None, tap());
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        sender.send(BackendEventKind::AuthorizationLost, sim.now);
        sim.observe(receiver.read());
        assert!(sim.has(ClosingCause::AuthorizationRequired));
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::BackendAcknowledged,
            error: Some(kind),
        });
        sim.run(100 * MS);
        assert!(sim.has(ClosingCause::AuthorizationRequired), "{kind:?}");
        assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
    }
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
