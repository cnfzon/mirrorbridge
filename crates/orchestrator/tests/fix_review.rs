//! What the independent reviews of the hardening found (S3 record, section 18).
//!
//! Every defect here had a test that failed before its fix. Several of the defects came
//! from fixes. The rest closes gaps that a changed copy of the code went through.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, ControlCommand, ControlError, ControlState, CoordinateMode,
    Delivery, ErrorKind, InputGate, Orientation, RecoveryReason,
};
use mirrorbridge_control::mock::{Fault, MockScript, Outcome};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, ControlTarget, Effect, Event, Report, StateReading,
    StreamEvent, Subsystem, UiEvent, UserEvent,
};
use rig::{finish, Mark, Method, Point, Rig, Shared};
use support::{
    button, connect_failed, dpi, key, landscape, motion, other_target, tap, target, Auto, Sim,
    CENTER, MS, SESSION,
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

/// The error of a command counts on every connection, and not only on the first one.
#[test]
fn a_later_connection_reports_its_errors_too() {
    for (kind, cause) in [
        (ErrorKind::DeviceLocked, ClosingCause::DeviceLocked),
        (ErrorKind::AuthExpired, ClosingCause::AuthorizationRequired),
        (ErrorKind::TransportLost, ClosingCause::ControlUnavailable),
    ] {
        let mut rig = ready(|_| {});
        rig.user(UserEvent::SelectControl(other_target()));
        confirm_and_wait(&mut rig);
        rig.frame();
        rig.settle();
        assert!(rig.is_open());
        rig.stage().is_manual = true;
        rig.give(None, tap());
        rig.run(10 * MS);
        assert_eq!(rig.executions(), 1);
        end_with(&mut rig, kind, Delivery::NotSent);
        assert!(
            rig.has(cause),
            "{kind:?}: {:?}",
            rig.state().closing_causes()
        );
        rig.check();
        rig.check_replay();
    }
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
        // The schedule makes this one, after its delay.
        ("retry", vec![user(UserEvent::RetryControl)], 1),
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
        let starts = rig.state().automatic_starts(Subsystem::Control);
        assert_eq!(starts, u64::from(name == "retry"), "{name}");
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
/// locked. A proof about one target does not count for the next one.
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
            // The heartbeat of a backend without events looks by itself (ADR-0018).
            rig.run(500 * MS);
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

/// The event channel of the running connection. Its counters go on, as in a backend.
struct Channel {
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
}

impl Channel {
    fn of(sim: &Sim) -> Self {
        let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
        Self { sender, receiver }
    }

    /// The event of one read of everything that the backend saw at these times.
    fn read(&mut self, sim: &Sim, events: &[(BackendEventKind, u64)]) -> Event {
        for &(kind, at_us) in events {
            self.sender.send(kind, at_us);
        }
        control_event(sim, ControlEvent::Observed(Box::new(self.receiver.read())))
    }

    fn report(&mut self, sim: &mut Sim, events: &[(BackendEventKind, u64)]) {
        let event = self.read(sim, events);
        sim.send(event);
    }
}

fn control_event(sim: &Sim, event: ControlEvent) -> Event {
    Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event,
    }
}

/// The only read of a channel.
fn report(sim: &mut Sim, events: &[(BackendEventKind, u64)]) {
    Channel::of(sim).report(sim, events);
}

/// The answer of the health check that runs: what it says about the lock, or its error.
fn answer(sim: &Sim, says: Result<Option<bool>, ErrorKind>) -> Event {
    let request_id = sim.state_request();
    let mut reading = sim.state_reading();
    let result = says.map(|locked| {
        reading.health.device_locked = locked;
        Box::new(reading)
    });
    let began_us = sim.state_request_us();
    control_event(
        sim,
        ControlEvent::StateRead {
            request_id,
            began_us,
            result: result.map_err(Into::into),
        },
    )
}

/// The user chooses this target.
fn select(sim: &Sim, target: ControlTarget) -> Event {
    Event::User {
        session_id: sim.session,
        event: UserEvent::SelectControl(target),
    }
}

/// Everything arrives in one turn of the actor, or one after another.
fn arrive(sim: &mut Sim, in_one_batch: bool, events: Vec<Event>) {
    if in_one_batch {
        sim.send_batch(events);
    } else {
        for event in events {
            sim.send(event);
        }
    }
}

/// The connection to the target that was chosen comes up, whoever started it.
fn finish_connecting(sim: &mut Sim) {
    sim.auto = Auto::ALL;
    if sim.view().control.state == ControlState::Pairing {
        sim.connected();
    }
    wait_and_confirm(sim);
}

/// The state of the connection has to be read again.
fn check_again(sim: &mut Sim, channel: &mut Channel) {
    let kind = BackendEventKind::CapabilitiesChanged {
        capability_revision: 1,
    };
    let now = sim.now;
    channel.report(sim, &[(kind, now)]);
}

/// Everything except the lock lets input open.
fn wait_and_confirm(sim: &mut Sim) {
    sim.run(300 * MS);
    sim.confirm();
    sim.frame();
    sim.run(500 * MS);
    // What a backend owes that could not release it, only the user can end after a change
    // (ADR-0012). Nobody asks as long as the phone is locked.
    if sim.question().is_some() {
        sim.confirm_recovery();
        sim.run(500 * MS);
    }
}

/// The other backend of the same phone.
fn second_backend() -> ControlTarget {
    ControlTarget {
        backend: BackendKind::Wda,
        ..target()
    }
}

const LOCKED: BackendEventKind = BackendEventKind::DeviceLocked;
const UNLOCKED: BackendEventKind = BackendEventKind::DeviceUnlocked;

/// A backend may report what it saw long ago. An unlock from before the lock, or from before
/// the change of the target, says nothing about the phone of this connection.
#[test]
fn an_unlock_that_is_older_than_the_lock_proves_nothing() {
    // The lock is an event, or an answer that has no exact time.
    for is_event in [false, true] {
        for next in [None, Some(second_backend()), Some(other_target())] {
            let mut sim = Sim::active(CoordinateMode::Both);
            let sequence = sim.dispatch(None, tap());
            let locked_us = sim.now;
            if is_event {
                report(&mut sim, &[(LOCKED, locked_us)]);
            }
            sim.control(ControlEvent::CommandFinished {
                sequence,
                delivery: Delivery::BackendAcknowledged,
                error: (!is_event).then(|| ErrorKind::DeviceLocked.into()),
                longest_us: None,
            });
            sim.locked = None;
            sim.run(10 * MS);
            let left_us = sim.now;
            sim.user(next.map_or(UserEvent::RetryControl, UserEvent::SelectControl));
            wait_and_confirm(&mut sim);
            assert!(sim.has(ClosingCause::DeviceLocked));
            // The last moment that is too early.
            let latest_us = match next {
                Some(_) => left_us,
                None if is_event => locked_us - 1,
                None => locked_us,
            };
            let mut channel = Channel::of(&sim);
            for (at_us, opens) in [
                (latest_us - 200 * MS, false),
                (latest_us, false),
                (latest_us + 1, true),
            ] {
                sim.clear();
                channel.report(&mut sim, &[(UNLOCKED, at_us)]);
                wait_and_confirm(&mut sim);
                let context = format!("event {is_event}, {next:?}, unlocked {at_us}");
                assert_eq!(checks(&sim), 1, "{context}: the report is news");
                assert_eq!(sim.is_open(), opens, "{context}");
            }
        }
    }
}

fn checks(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::ReadState { .. }))
}

/// The order of the reports is not the order of what they say.
#[test]
fn the_time_of_a_lock_counts_and_not_its_place() {
    let start = |sim: &mut Sim| {
        sim.locked = None;
        sim.now
    };
    // Both in one read. The snapshot keeps only the later report.
    for (early_us, opens) in [(0, true), (1, false), (500 * MS, false)] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let now = start(&mut sim);
        report(&mut sim, &[(LOCKED, now), (UNLOCKED, now - early_us)]);
        wait_and_confirm(&mut sim);
        assert_eq!(sim.is_open(), opens, "{early_us} us before the lock");
    }
    // An older lock is reported after a newer one.
    let mut sim = Sim::active(CoordinateMode::Both);
    let now = start(&mut sim);
    let mut channel = Channel::of(&sim);
    channel.report(&mut sim, &[(LOCKED, now)]);
    channel.report(&mut sim, &[(LOCKED, now - 20)]);
    channel.report(&mut sim, &[(UNLOCKED, now - 10)]);
    wait_and_confirm(&mut sim);
    assert!(!sim.is_open());
}

/// The clock of the backend is wrong: a time is later than the moment in which the actor hears
/// of it. Nobody can compare such a time, so only a health check ends the lock. Another target
/// begins again.
#[test]
fn a_time_from_the_future_opens_nothing() {
    const AHEAD_US: u64 = 1_000 * MS;
    // When the backend saw the unlock, since the lock, and with its wrong clock or not.
    for (offset_ms, is_ahead) in [
        (-500, true),
        (0, true),
        (100, true),
        (-500, false),
        (100, false),
    ] {
        for is_answer in [false, true] {
            for ends_link in [false, true] {
                for tells in [None, Some(false)] {
                    let context =
                        format!("{offset_ms} {is_ahead} {is_answer} {ends_link} {tells:?}");
                    let mut sim = Sim::active(CoordinateMode::Both);
                    let mut channel = Channel::of(&sim);
                    let locked_us = sim.now;
                    if is_answer {
                        let sequence = sim.dispatch(None, tap());
                        sim.control(ControlEvent::CommandFinished {
                            sequence,
                            delivery: Delivery::NotSent,
                            error: Some(ErrorKind::DeviceLocked.into()),
                            longest_us: None,
                        });
                    } else {
                        channel.report(&mut sim, &[(LOCKED, locked_us + AHEAD_US)]);
                    }
                    sim.locked = tells;
                    sim.run(100 * MS);
                    if ends_link {
                        let now = sim.now;
                        channel.report(&mut sim, &[(BackendEventKind::Disconnected, now)]);
                        sim.attempt(Subsystem::Control);
                        sim.run(100 * MS);
                        channel = Channel::of(&sim);
                    }
                    let unlocked_us = locked_us.saturating_add_signed(offset_ms * 1_000);
                    let unlocked_us = unlocked_us + if is_ahead { AHEAD_US } else { 0 };
                    channel.report(&mut sim, &[(UNLOCKED, unlocked_us)]);
                    sim.run(100 * MS);
                    sim.confirm();
                    sim.frame();
                    sim.run(100 * MS);
                    // The lock of an answer has a time of the actor, and this unlock is newer.
                    let is_proven = is_answer && !is_ahead && offset_ms > 0;
                    assert_eq!(sim.is_open(), is_proven || tells.is_some(), "{context}");
                    sim.locked = None;
                    sim.user(UserEvent::SelectControl(second_backend()));
                    sim.wait(1);
                    let now = sim.now;
                    report(&mut sim, &[(UNLOCKED, now)]);
                    wait_and_confirm(&mut sim);
                    assert!(sim.is_open(), "{context}: another target");
                }
            }
        }
    }
}

/// The backend called its connection dead, and the last release says "locked". Nobody would
/// hear of an unlock on this connection, so nobody waits for one.
#[test]
fn a_dead_connection_waits_for_no_unlock() {
    for reports_events in [false, true] {
        for kind in [ErrorKind::Transient, ErrorKind::DeviceLocked] {
            let mut rig = ready(|script| {
                script.reports_events = reports_events;
                script.cleanups = [Outcome::Succeed, Outcome::Fail(kind)].into();
            });
            rig.stage().is_manual = true;
            rig.give(None, tap());
            rig.run(10 * MS);
            end_with(&mut rig, ErrorKind::TransportLost, Delivery::NotSent);
            rig.run(100 * MS);
            let context = format!(
                "{reports_events} {kind:?}: {:?}",
                rig.state().closing_causes()
            );
            let is_locked = kind == ErrorKind::DeviceLocked;
            assert_eq!(rig.has(ClosingCause::DeviceLocked), is_locked, "{context}");
            let attempt = rig.state().needed_attempt(Subsystem::Control);
            assert!(attempt.is_some(), "{context}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The phone was unlocked just before its link ended. The next connection only has to check.
#[test]
fn an_unlock_counts_although_the_link_ended() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let mut channel = Channel::of(&sim);
    let now = sim.now;
    channel.report(&mut sim, &[(LOCKED, now)]);
    sim.locked = None;
    let end = BackendEventKind::Disconnected;
    channel.report(&mut sim, &[(UNLOCKED, now), (end, now)]);
    assert!(!sim.is_open());
    sim.attempt(Subsystem::Control);
    wait_and_confirm(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// The answer of a call that nobody waits for any more opens nothing, but it can still show
/// that the phone is locked. The user then chooses another backend of the same phone, which
/// cannot tell.
#[test]
fn a_late_answer_can_still_show_a_lock() {
    let answers = [
        (Ok(Some(true)), true),
        (Ok(Some(false)), false),
        (Ok(None), false),
        (Err(ErrorKind::DeviceLocked), true),
        (Err(ErrorKind::Timeout), false),
    ];
    for (says, is_locked) in answers {
        // What makes the answer late, in the same batch or one before.
        for reason in [
            None,
            Some(BackendEventKind::Disconnected),
            Some(BackendEventKind::AuthorizationLost),
            Some(BackendEventKind::CapabilitiesChanged {
                capability_revision: 2,
            }),
        ] {
            for reason_comes_before in [false, true] {
                for in_one_batch in [false, true] {
                    let mut sim = Sim::active(CoordinateMode::Both);
                    sim.auto.read_state = false;
                    let mut channel = Channel::of(&sim);
                    check_again(&mut sim, &mut channel);
                    sim.auto.connect = false;
                    let answer = answer(&sim, says);
                    let now = sim.now;
                    let news = reason.map(|kind| channel.read(&sim, &[(kind, now)]));
                    let mut events = Vec::from_iter(news);
                    if reason_comes_before {
                        arrive(&mut sim, false, std::mem::take(&mut events));
                    }
                    // The order of the inbox means nothing.
                    events.insert(0, answer);
                    events.insert(0, select(&sim, second_backend()));
                    if !in_one_batch {
                        events.reverse();
                    }
                    arrive(&mut sim, in_one_batch, events);
                    let context =
                        format!("{says:?}, {reason:?} {reason_comes_before} {in_one_batch}");
                    assert!(!sim.is_open(), "{context}");
                    assert_eq!(sim.has(ClosingCause::DeviceLocked), is_locked, "{context}");
                    sim.locked = None;
                    finish_connecting(&mut sim);
                    assert_eq!(sim.is_open(), !is_locked, "{context}");
                }
            }
        }
    }
}

/// The lock of the phone that is left counts for every later target, not only for the next one.
#[test]
fn a_lock_that_is_heard_while_the_user_leaves_is_remembered() {
    for says in [Ok(Some(true)), Err(ErrorKind::DeviceLocked)] {
        for in_one_batch in [false, true] {
            let mut sim = Sim::active(CoordinateMode::Both);
            sim.auto.read_state = false;
            let mut channel = Channel::of(&sim);
            check_again(&mut sim, &mut channel);
            sim.auto.connect = false;
            let events = vec![answer(&sim, says), select(&sim, other_target())];
            arrive(&mut sim, in_one_batch, events);
            sim.locked = Some(false);
            finish_connecting(&mut sim);
            assert!(sim.is_open(), "the other phone proves it");
            sim.locked = None;
            sim.user(UserEvent::SelectControl(second_backend()));
            wait_and_confirm(&mut sim);
            assert!(
                sim.has(ClosingCause::DeviceLocked),
                "{says:?} {in_one_batch}"
            );
        }
    }
}

/// The last release of a connection without authorization says "locked", and the user authorizes
/// again in the same turn. That begins another connection, which must know of the lock.
#[test]
fn a_locked_release_counts_before_the_user_authorizes_again() {
    for is_first in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        sim.auto.release = false;
        let now = sim.now;
        channel.report(&mut sim, &[(BackendEventKind::AuthorizationLost, now)]);
        let (_, cleanup_id, attempt) = sim.release();
        let began_us = sim.now;
        let result = Err(ErrorKind::DeviceLocked);
        let release = ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us,
            result: result.map_err(Into::into),
        };
        let release = control_event(&sim, release);
        let authorized = Event::User {
            session_id: sim.session,
            event: UserEvent::Reauthorized,
        };
        let mut events = vec![authorized, release];
        if is_first {
            events.reverse();
        }
        sim.auto = Auto::ALL;
        sim.locked = None;
        sim.send_batch(events);
        wait_and_confirm(&mut sim);
        assert!(sim.has(ClosingCause::DeviceLocked), "{is_first}");
        assert!(!sim.is_open(), "{is_first}");
        let now = sim.now;
        report(&mut sim, &[(UNLOCKED, now)]);
        wait_and_confirm(&mut sim);
        assert!(sim.is_open(), "{is_first}: {:?}", sim.causes());
    }
}

/// A connection or a release that fails because the phone is locked. The end of the link and
/// the choice of the user are found in the same turn.
#[test]
fn a_failed_call_can_show_a_lock_too() {
    let release = |sim: &mut Sim, kind: ErrorKind| {
        let mut channel = Channel::of(sim);
        sim.auto = Auto::NONE;
        check_again(sim, &mut channel);
        let (_, cleanup_id, attempt) = sim.release();
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us: sim.now,
            result: Err(kind.into()),
        }
    };
    let connect = |sim: &mut Sim, kind: ErrorKind| {
        sim.auto = Auto::NONE;
        sim.auto.release = true;
        sim.user(UserEvent::SelectControl(other_target()));
        sim.control(ControlEvent::Disconnected); // The old link is closed.
        connect_failed(kind)
    };
    type Fail<'a> = &'a dyn Fn(&mut Sim, ErrorKind) -> ControlEvent;
    let calls: [(&str, Fail); 2] = [("release", &release), ("connect", &connect)];
    for (name, fail) in calls {
        for kind in [ErrorKind::DeviceLocked, ErrorKind::Transient] {
            for news in [
                None,
                Some(BackendEventKind::Disconnected),
                Some(BackendEventKind::AuthorizationLost),
            ] {
                // The channel of a connection that never opened is never read.
                if name == "connect" && news.is_some() {
                    continue;
                }
                let mut sim = Sim::active(CoordinateMode::Both);
                let event = fail(&mut sim, kind);
                let failed = control_event(&sim, event);
                // The order of the inbox means nothing.
                let mut events = vec![select(&sim, target())];
                if let Some(news) = news {
                    let now = sim.now;
                    events.push(Channel::of(&sim).read(&sim, &[(news, now)]));
                }
                events.push(failed);
                arrive(&mut sim, true, events);
                sim.locked = None;
                sim.auto = Auto::ALL;
                // Nobody answered while it was off. The actor always does.
                sim.control(ControlEvent::Disconnected);
                sim.user(UserEvent::SelectControl(second_backend()));
                wait_and_confirm(&mut sim);
                let is_locked = kind == ErrorKind::DeviceLocked;
                let context = format!("{name}, {kind:?}, {news:?}");
                assert_eq!(sim.has(ClosingCause::DeviceLocked), is_locked, "{context}");
                assert_eq!(sim.is_open(), !is_locked, "{context}");
            }
        }
    }
}

/// The user has chosen already, and the link ends while the old backend still releases. The
/// new connection waits until everything of this turn was heard.
#[test]
fn the_end_of_the_link_does_not_hide_a_locked_release() {
    for kind in [ErrorKind::DeviceLocked, ErrorKind::Transient] {
        for in_one_batch in [false, true] {
            let mut sim = Sim::active(CoordinateMode::Both);
            let mut channel = Channel::of(&sim);
            (sim.auto.release, sim.auto.connect) = (false, false);
            sim.user(UserEvent::SelectControl(second_backend()));
            let (_, cleanup_id, attempt) = sim.release();
            let failed = ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us: sim.now,
                result: Err(kind.into()),
            };
            let failed = control_event(&sim, failed);
            let now = sim.now;
            let ended = channel.read(&sim, &[(BackendEventKind::Disconnected, now)]);
            let old_epoch = sim.control_epoch();
            sim.clear();
            // The answer is of no use after the turn in which the link ended.
            arrive(&mut sim, in_one_batch, vec![failed, ended]);
            assert!(sim.control_epoch() > old_epoch);
            let connects = sim.count(|effect| matches!(effect, Effect::Connect { .. }));
            assert_eq!(connects, 1, "{kind:?} {in_one_batch}");
            // The new backend cannot tell.
            sim.locked = None;
            sim.auto = Auto::ALL;
            sim.connected();
            wait_and_confirm(&mut sim);
            assert_eq!(sim.is_open(), kind == ErrorKind::Transient, "{kind:?}");
        }
    }
}

/// The link ended while the backend released. A later answer still counts for the lock, once.
#[test]
fn a_release_of_an_ended_link_can_show_a_lock_once() {
    for (kind, is_locked) in [
        (ErrorKind::DeviceLocked, true),
        (ErrorKind::Transient, false),
    ] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        sim.auto = Auto::NONE;
        check_again(&mut sim, &mut channel);
        let (epoch, cleanup_id, attempt) = sim.release();
        let now = sim.now;
        channel.report(&mut sim, &[(BackendEventKind::Disconnected, now)]);
        let stale = sim.state.counters().stale;
        sim.finish_cleanup(epoch, cleanup_id, attempt, Err(kind));
        assert_eq!(sim.has(ClosingCause::DeviceLocked), is_locked);
        assert!(sim.has(ClosingCause::ReleasePending), "it does not count");
        assert_eq!(sim.state.counters().stale, stale + u64::from(!is_locked));
        let before = sim.state.clone();
        sim.finish_cleanup(epoch, cleanup_id, attempt, Err(kind));
        assert_eq!(
            sim.state.counters().stale,
            stale + 1 + u64::from(!is_locked)
        );
        assert_eq!(sim.state.closing_causes(), before.closing_causes());
    }
}

/// The phone was unlocked while the release ran, which then says "locked". Nobody knows which
/// was first, so the lock counts. But no other unlock may follow, so nobody waits for one: the
/// next connection finds out. If its backend cannot tell, only a new unlock helps.
#[test]
fn an_unlock_during_a_locked_release_is_not_waited_for() {
    for in_one_batch in [false, true] {
        for tells in [Some(false), None] {
            // Since the release began. An unlock from before says nothing about the answer.
            for (offset_us, is_waiting) in [(-1, true), (0, false), (5_000, false)] {
                let mut sim = Sim::active(CoordinateMode::Both);
                let mut channel = Channel::of(&sim);
                sim.auto.release = false;
                check_again(&mut sim, &mut channel);
                let (_, cleanup_id, attempt) = sim.release();
                let began_us = sim.now;
                sim.wait(10 * MS);
                let failed = ControlEvent::CleanupFinished {
                    cleanup_id,
                    attempt,
                    began_us,
                    result: Err(ErrorKind::DeviceLocked.into()),
                };
                let failed = control_event(&sim, failed);
                let unlocked_us = began_us.saturating_add_signed(offset_us);
                let unlocked = channel.read(&sim, &[(UNLOCKED, unlocked_us)]);
                sim.auto = Auto::ALL;
                sim.locked = tells;
                arrive(&mut sim, in_one_batch, vec![unlocked, failed]);
                let context = format!("{in_one_batch} {tells:?} {offset_us}");
                assert!(sim.has(ClosingCause::DeviceLocked), "{context}");
                let waits = sim.view().control.recovery == Some(RecoveryReason::WaitingForUnlock);
                assert_eq!(waits, is_waiting, "{context}");
                let attempt = sim.state.needed_attempt(Subsystem::Control);
                assert_eq!(attempt.is_some(), !is_waiting, "{context}");
                if is_waiting {
                    continue;
                }
                sim.attempt(Subsystem::Control);
                wait_and_confirm(&mut sim);
                assert_eq!(sim.is_open(), tells.is_some(), "{context}");
                let now = sim.now;
                report(&mut sim, &[(LOCKED, now), (UNLOCKED, now)]);
                wait_and_confirm(&mut sim);
                assert!(sim.is_open(), "{context}: unlocked once more");
            }
        }
    }
}

/// The same with the real actor. It finds the unlock before, together with or after the
/// answer.
#[test]
fn a_quick_unlock_needs_no_help_of_the_user() {
    for (after_ms, stall_ms) in [(0, 0), (10, 0), (19, 0), (15, 10), (20, 0), (21, 0)] {
        let mut rig = ready(|script| {
            script.latency_us = 20 * MS;
            let results = [Outcome::Succeed, Outcome::Fail(ErrorKind::DeviceLocked)];
            script.cleanups = results.into();
        });
        rig.run(300 * MS);
        rig.frame();
        rig.settle();
        assert!(rig.is_open());
        rig.fault(Fault::DeviceLocked);
        rig.run(after_ms * MS);
        rig.fault(Fault::DeviceUnlocked);
        rig.stall(stall_ms * MS);
        rig.run(100 * MS);
        assert!(!rig.is_open());
        let attempt_id = rig.state().needed_attempt(Subsystem::Control);
        rig.send(Event::AttemptDue {
            session_id: SESSION,
            subsystem: Subsystem::Control,
            attempt_id: attempt_id.expect("nobody waits for the user"),
        });
        confirm_and_wait(&mut rig);
        assert!(
            rig.is_open(),
            "{after_ms}: {:?}",
            rig.state().closing_causes()
        );
        rig.check();
        rig.check_replay();
    }
}

/// The connection failed because the phone is locked, and its channel says that it is over.
/// Only the reducer can meet this: the actor has no channel before the connection.
#[test]
fn a_locked_connection_counts_before_the_end_of_its_channel() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto = Auto::NONE;
    sim.auto.release = true;
    sim.user(UserEvent::SelectControl(other_target()));
    sim.control(ControlEvent::Disconnected); // The old link is closed.
    let now = sim.now;
    let ended = Channel::of(&sim).read(&sim, &[(BackendEventKind::Disconnected, now)]);
    let failed = connect_failed(ErrorKind::DeviceLocked);
    let failed = control_event(&sim, failed);
    sim.send_batch(vec![ended, failed]);
    assert!(sim.has(ClosingCause::DeviceLocked));
}

/// A lost input and a locked release are found in any order, also if another backend follows.
#[test]
fn a_locked_release_and_a_lost_input_have_one_order() {
    for leaves in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        sim.auto = Auto::NONE;
        check_again(&mut sim, &mut channel);
        if leaves {
            sim.user(UserEvent::SelectControl(second_backend()));
        }
        let (_, cleanup_id, attempt) = sim.release();
        let failed = ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us: sim.now,
            result: Err(ErrorKind::DeviceLocked.into()),
        };
        let failed = control_event(&sim, failed);
        let session_id = sim.session;
        let lost = Event::InputLost { session_id };
        let one = reduce_batch(&sim.state, [failed.clone(), lost.clone()], sim.now);
        let other = reduce_batch(&sim.state, [lost, failed], sim.now);
        assert_eq!(one, other, "{leaves}");
    }
}

/// The release has to be repeated, so the result of this attempt does not count. What it says
/// about the phone does.
#[test]
fn a_release_that_is_repeated_can_show_a_lock() {
    for kind in [ErrorKind::DeviceLocked, ErrorKind::Transient] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.auto.release = false;
        let sequence = sim.lose_a_command();
        let (epoch, cleanup_id, attempt) = sim.release();
        // The lost command was still running, and may have pressed again.
        let ended = BackendEventKind::OperationEnded {
            command_sequence: sequence,
        };
        let now = sim.now;
        report(&mut sim, &[(ended, now)]);
        sim.finish_cleanup(epoch, cleanup_id, attempt, Err(kind));
        assert_eq!(sim.release(), (epoch, cleanup_id, attempt + 1));
        assert_eq!(
            sim.has(ClosingCause::DeviceLocked),
            kind == ErrorKind::DeviceLocked
        );
    }
}

/// A newer check replaced the one that said "locked", and it cannot tell.
#[test]
fn a_check_that_was_replaced_can_still_show_a_lock() {
    for (says, is_locked) in [
        (Ok(Some(true)), true),
        (Err(ErrorKind::DeviceLocked), true),
        (Ok(Some(false)), false),
    ] {
        for in_one_batch in [false, true] {
            let mut sim = Sim::active(CoordinateMode::Both);
            sim.auto.read_state = false;
            let mut channel = Channel::of(&sim);
            check_again(&mut sim, &mut channel);
            let answer = answer(&sim, says);
            let old = sim.state_request();
            let now = sim.now;
            let changed = BackendEventKind::CapabilitiesChanged {
                capability_revision: 2,
            };
            let news = channel.read(&sim, &[(changed, now)]);
            // Twice: what was heard once says nothing new.
            arrive(&mut sim, in_one_batch, vec![news, answer.clone()]);
            let context = format!("{says:?} {in_one_batch}");
            assert_eq!(sim.has(ClosingCause::DeviceLocked), is_locked, "{context}");
            sim.capabilities.capability_revision = 2;
            sim.auto = Auto::ALL;
            sim.locked = None;
            let request_id = old + 1;
            let result = Ok(Box::new(sim.state_reading()));
            let began_us = sim.now;
            sim.control(ControlEvent::StateRead {
                request_id,
                began_us,
                result,
            });
            wait_and_confirm(&mut sim);
            assert_eq!(sim.is_open(), !is_locked, "{context}");
            let now = sim.now;
            channel.report(&mut sim, &[(UNLOCKED, now)]);
            wait_and_confirm(&mut sim);
            assert!(sim.is_open(), "{context}: unlocked");
            // The actor never repeats an answer. If one came back, a new check would end it.
            sim.locked = Some(false);
            sim.send(answer);
            wait_and_confirm(&mut sim);
            assert!(sim.is_open(), "{context}: an old answer");
        }
    }
}

/// A reading that ends the connection for another reason says "locked" too.
#[test]
fn a_bad_reading_can_show_a_lock() {
    type Fault = fn(&mut StateReading);
    let faults: [(&str, Fault); 3] = [
        ("authorization", |reading| {
            reading.health.authenticated = false
        }),
        ("link", |reading| reading.health.connected = false),
        ("revision", |reading| {
            reading.capabilities.capability_revision = 0;
        }),
    ];
    for (name, fault) in faults {
        for is_locked in [false, true] {
            let mut sim = Sim::active(CoordinateMode::Both);
            sim.auto.read_state = false;
            let mut channel = Channel::of(&sim);
            check_again(&mut sim, &mut channel);
            sim.locked = Some(is_locked);
            let mut reading = sim.state_reading();
            fault(&mut reading);
            let request_id = sim.state_request();
            let result = Ok(Box::new(reading));
            let began_us = sim.now;
            sim.control(ControlEvent::StateRead {
                request_id,
                began_us,
                result,
            });
            assert!(!sim.view().control.state.eq(&ControlState::Ready), "{name}");
            sim.auto = Auto::ALL;
            sim.locked = None;
            sim.user(UserEvent::SelectControl(second_backend()));
            wait_and_confirm(&mut sim);
            assert_eq!(sim.is_open(), !is_locked, "{name}");
        }
    }
}

/// A check says "locked" when nobody waits for it any more, and the phone was unlocked before.
/// If the unlock can be the newer one, a new check finds out. Otherwise only another unlock
/// helps, and nobody looks before.
#[test]
fn only_an_unlock_since_the_check_asks_for_another_one() {
    for (early_us, asks) in [(1, 0), (0, 1)] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        sim.auto.read_state = false;
        let began_us = sim.now;
        let news = [(LOCKED, began_us - 2), (UNLOCKED, began_us - early_us)];
        channel.report(&mut sim, &news);
        assert_eq!(sim.state_request_us(), began_us);
        let answer = answer(&sim, Err(ErrorKind::DeviceLocked));
        sim.wait(5 * MS);
        let now = sim.now;
        channel.report(&mut sim, &[(LOCKED, now)]);
        sim.clear();
        sim.send(answer);
        assert!(sim.has(ClosingCause::DeviceLocked));
        assert_eq!(checks(&sim), asks, "{early_us} us before the check");
    }
}

/// An unlock from before the check hides nothing that the check has seen, also if the turn
/// finds both together. Only a new check or a new unlock ends the lock.
#[test]
fn an_unlock_never_hides_the_answer_of_a_check() {
    for in_one_batch in [false, true] {
        for early_us in [0, 1] {
            for says in [Ok(Some(true)), Err(ErrorKind::DeviceLocked)] {
                let mut sim = Sim::active(CoordinateMode::Both);
                sim.auto.read_state = false;
                let mut channel = Channel::of(&sim);
                check_again(&mut sim, &mut channel);
                let requested_us = sim.now;
                sim.wait(10 * MS);
                let answer = answer(&sim, says);
                let unlocked = channel.read(&sim, &[(UNLOCKED, requested_us - early_us)]);
                sim.auto = Auto::ALL;
                sim.locked = None;
                arrive(&mut sim, in_one_batch, vec![unlocked, answer]);
                let context = format!("{in_one_batch} {early_us} {says:?}");
                assert!(sim.has(ClosingCause::DeviceLocked), "{context}");
                wait_and_confirm(&mut sim);
                assert!(!sim.is_open(), "{context}: nobody can tell");
                let now = sim.now;
                channel.report(&mut sim, &[(UNLOCKED, now)]);
                wait_and_confirm(&mut sim);
                assert!(sim.is_open(), "{context}: unlocked once more");
            }
        }
    }
}

/// The phone is locked and unlocked again while a check runs, which then says "locked". Nobody
/// knows which was first, so the lock counts, whoever waits for the check. A new check ends it.
/// If the backend cannot tell, the phone has to be unlocked once more.
#[test]
fn a_lock_and_an_unlock_during_a_check_end_together() {
    let says = [Ok(Some(true)), Err(ErrorKind::DeviceLocked)];
    for in_one_read in [false, true] {
        for in_one_batch in [false, true] {
            for is_ready in [false, true] {
                for tells in [None, Some(false)] {
                    for says in says {
                        let mut sim = Sim::active(CoordinateMode::Both);
                        let mut channel = Channel::of(&sim);
                        sim.auto.read_state = false;
                        if is_ready {
                            let now = sim.now;
                            channel.report(&mut sim, &[(LOCKED, now)]);
                            channel.report(&mut sim, &[(UNLOCKED, now)]);
                        } else {
                            check_again(&mut sim, &mut channel);
                        }
                        let answer = answer(&sim, says);
                        sim.wait(5 * MS);
                        let (locked, unlocked) = ((LOCKED, sim.now), (UNLOCKED, sim.now + 1));
                        sim.wait(5 * MS);
                        let news = if in_one_read {
                            channel.read(&sim, &[locked, unlocked])
                        } else {
                            channel.report(&mut sim, &[locked]);
                            channel.read(&sim, &[unlocked])
                        };
                        sim.auto = Auto::ALL;
                        sim.locked = tells;
                        arrive(&mut sim, in_one_batch, vec![news, answer]);
                        wait_and_confirm(&mut sim);
                        let context =
                            format!("{in_one_read} {in_one_batch} {is_ready} {tells:?} {says:?}");
                        let causes = sim.causes();
                        assert_eq!(sim.is_open(), tells.is_some(), "{context}: {causes:?}");
                        let now = sim.now;
                        channel.report(&mut sim, &[(LOCKED, now), (UNLOCKED, now)]);
                        wait_and_confirm(&mut sim);
                        assert!(sim.is_open(), "{context}: unlocked once more");
                    }
                }
            }
        }
    }
}

/// The same with the real actor. The first check takes long, and the second one waits for it.
#[test]
fn a_slow_check_does_not_lock_the_phone_for_ever() {
    for can_tell in [false, true] {
        let mut rig = ready(|_| {});
        rig.fault(Fault::DeviceLocked);
        rig.run(20 * MS);
        (rig.stage().health_us, rig.stage().metrics_us) = (5 * MS, 60 * MS);
        rig.fault(Fault::DeviceUnlocked);
        rig.run(2 * MS);
        assert_eq!(rig.calls(Method::Health), 1);
        rig.fault(Fault::DeviceLocked);
        rig.run(20 * MS); // Now the check has seen the lock, and still runs.
        rig.stage().hides_lock = !can_tell;
        rig.fault(Fault::DeviceUnlocked);
        rig.run(500 * MS);
        // The second one is a heartbeat, which also looks at a locked phone.
        assert_eq!(rig.calls(Method::Health), 3);
        confirm_and_wait(&mut rig);
        // The lock was known when the health part ended, so it is older than the unlock that
        // was reported later. In step S3 it was known only after the metrics.
        assert!(
            rig.is_open(),
            "{can_tell}: {:?}",
            rig.state().closing_causes()
        );
        rig.fault(Fault::DeviceLocked);
        rig.fault(Fault::DeviceUnlocked);
        confirm_and_wait(&mut rig);
        assert!(rig.is_open(), "{can_tell}: unlocked once more");
        rig.check();
        rig.check_replay();
    }
}

/// The time of an unlock can be wrong. It must not hide what a later check has seen.
#[test]
fn an_unlock_from_the_future_does_not_hide_a_later_lock() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let mut channel = Channel::of(&sim);
    let now = sim.now;
    channel.report(&mut sim, &[(LOCKED, now)]);
    channel.report(&mut sim, &[(UNLOCKED, now + 3_600_000 * MS)]);
    sim.wait(5 * MS);
    sim.auto.read_state = false;
    check_again(&mut sim, &mut channel);
    let late = answer(&sim, Err(ErrorKind::DeviceLocked));
    check_again(&mut sim, &mut channel);
    sim.send(late);
    assert!(sim.has(ClosingCause::DeviceLocked));
}

/// The time of the unlock is from the future, and the running call says "locked" afterwards.
/// The backend can tell that the phone is unlocked, so somebody has to ask it.
#[test]
fn a_backend_with_a_wrong_clock_is_asked_again() {
    for ahead_us in [0, 1, 3_600_000 * MS] {
        for tells in [None, Some(false)] {
            // A release that runs while the unlock is reported.
            let mut sim = Sim::active(CoordinateMode::Both);
            let mut channel = Channel::of(&sim);
            sim.auto.release = false;
            let now = sim.now;
            channel.report(&mut sim, &[(LOCKED, now + ahead_us)]);
            let (_, cleanup_id, attempt) = sim.release();
            let began_us = sim.now;
            sim.wait(5 * MS);
            let now = sim.now;
            channel.report(&mut sim, &[(UNLOCKED, now + ahead_us)]);
            sim.auto = Auto::ALL;
            sim.locked = tells;
            sim.control(ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us,
                result: Err(ErrorKind::DeviceLocked.into()),
            });
            let attempt = sim.state.needed_attempt(Subsystem::Control);
            assert!(attempt.is_some(), "{ahead_us} {tells:?}");
            sim.attempt(Subsystem::Control);
            wait_and_confirm(&mut sim);
            assert_eq!(sim.is_open(), tells.is_some(), "{ahead_us} {tells:?}");

            // A health check that was replaced.
            let mut sim = Sim::active(CoordinateMode::Both);
            let mut channel = Channel::of(&sim);
            sim.auto.read_state = false;
            check_again(&mut sim, &mut channel);
            let old = answer(&sim, Err(ErrorKind::DeviceLocked));
            sim.wait(5 * MS);
            let at_us = sim.now + ahead_us;
            channel.report(&mut sim, &[(LOCKED, at_us), (UNLOCKED, at_us)]);
            sim.auto = Auto::ALL;
            sim.locked = tells;
            sim.send(old);
            wait_and_confirm(&mut sim);
            assert_eq!(sim.is_open(), tells.is_some(), "{ahead_us} {tells:?}");
        }
    }
}

/// A wrong time from the future counts only for the calls that run now. Later, the phone is
/// locked again, and everybody waits for the next unlock, as with a right clock.
#[test]
fn an_unlock_from_the_future_does_not_repeat_connections() {
    for ahead_us in [0, 3_600_000 * MS] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        let now = sim.now;
        channel.report(&mut sim, &[(LOCKED, now)]);
        channel.report(&mut sim, &[(UNLOCKED, now + ahead_us)]);
        wait_and_confirm(&mut sim);
        assert!(sim.is_open(), "{ahead_us}");
        sim.auto.release = false;
        let now = sim.now;
        channel.report(&mut sim, &[(LOCKED, now)]);
        let (_, cleanup_id, attempt) = sim.release();
        let began_us = sim.now;
        sim.control(ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us,
            result: Err(ErrorKind::DeviceLocked.into()),
        });
        assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
    }
}

/// Two checks run one after the other. The first one says "locked" after the second one was
/// asked for, and it counts whenever the phone was unlocked. The next check ends the lock if
/// the backend can tell. Otherwise only another unlock does.
#[test]
fn an_answer_of_a_replaced_check_counts() {
    for offset_us in [-1, 0, 1] {
        for tells in [None, Some(false)] {
            let mut sim = Sim::active(CoordinateMode::Both);
            let mut channel = Channel::of(&sim);
            sim.auto.read_state = false;
            sim.wait(5 * MS);
            check_again(&mut sim, &mut channel);
            let first = answer(&sim, Err(ErrorKind::DeviceLocked));
            let unlocked_us = sim.now.saturating_add_signed(offset_us);
            sim.wait(5 * MS);
            check_again(&mut sim, &mut channel);
            channel.report(&mut sim, &[(UNLOCKED, unlocked_us)]);
            sim.auto = Auto::ALL;
            sim.locked = tells;
            sim.send(first);
            wait_and_confirm(&mut sim);
            assert_eq!(sim.is_open(), tells.is_some(), "{offset_us} {tells:?}");
            let now = sim.now;
            channel.report(&mut sim, &[(UNLOCKED, now)]);
            wait_and_confirm(&mut sim);
            assert!(sim.is_open(), "{offset_us} {tells:?}: unlocked once more");
        }
    }
}

/// Without authorization nobody checks the phone. So an old answer "locked" asks for nothing,
/// and it never hides that the user has to act.
#[test]
fn a_late_lock_does_not_hide_a_lost_authorization() {
    for tells in [None, Some(false)] {
        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        sim.auto.read_state = false;
        check_again(&mut sim, &mut channel);
        let old = answer(&sim, Err(ErrorKind::DeviceLocked));
        sim.wait(5 * MS);
        for kind in [BackendEventKind::AuthorizationLost, UNLOCKED] {
            let now = sim.now;
            channel.report(&mut sim, &[(kind, now)]);
        }
        sim.clear();
        sim.auto = Auto::ALL;
        sim.locked = tells;
        sim.send(old);
        wait_and_confirm(&mut sim);
        assert_eq!(checks(&sim), 0, "nobody may ask");
        assert!(sim.has(ClosingCause::AuthorizationRequired));
        assert!(!sim.is_open());
        sim.user(UserEvent::Reauthorized);
        wait_and_confirm(&mut sim);
        assert_eq!(sim.is_open(), tells.is_some(), "{:?}", sim.causes());
    }
}

/// A later check found the phone unlocked, and then an older one says "locked". The actor makes
/// one call after another, so only the reducer can meet this. A new check ends it.
#[test]
fn an_answer_from_before_a_proof_is_checked_again() {
    for (says, asks) in [(Some(false), 1), (None, 0)] {
        for hears_old_unlock in [false, true] {
            let mut sim = Sim::active(CoordinateMode::Both);
            let mut channel = Channel::of(&sim);
            sim.auto.read_state = false;
            let start_us = sim.now;
            sim.wait(5 * MS);
            check_again(&mut sim, &mut channel);
            let first = answer(&sim, Err(ErrorKind::DeviceLocked));
            sim.wait(5 * MS);
            check_again(&mut sim, &mut channel);
            let second = answer(&sim, Ok(says));
            sim.send(second);
            if hears_old_unlock {
                // It takes nothing away from the newer proof.
                channel.report(&mut sim, &[(UNLOCKED, start_us)]);
            }
            sim.clear();
            sim.send(first);
            let context = format!("{says:?} {hears_old_unlock}");
            assert!(sim.has(ClosingCause::DeviceLocked), "{context}");
            assert_eq!(checks(&sim), asks, "{context}");
        }
    }
}

/// The last news of the old backend count before the user's choice takes effect: a turn of
/// the phone needs a new picture, and the end of a lost command repeats the release.
#[test]
fn a_locked_release_does_not_hide_the_last_news() {
    for kind in [ErrorKind::DeviceLocked, ErrorKind::Transient] {
        let failed = |sim: &Sim| {
            let (_, cleanup_id, attempt) = sim.release();
            let result = Err(kind);
            control_event(
                sim,
                ControlEvent::CleanupFinished {
                    cleanup_id,
                    attempt,
                    began_us: sim.now,
                    result: result.map_err(Into::into),
                },
            )
        };
        let mut sim = Sim::active(CoordinateMode::Absolute);
        let mut channel = Channel::of(&sim);
        (sim.auto.release, sim.auto.connect) = (false, false);
        sim.user(UserEvent::SelectControl(second_backend()));
        sim.wait(10 * MS);
        sim.frame();
        let now = sim.now;
        let turned = channel.read(&sim, &[(BackendEventKind::GeometryChanged, now)]);
        // The same size, so the old picture looks right.
        sim.orientation = Some(Orientation::PortraitUpsideDown);
        let events = vec![failed(&sim), turned];
        arrive(&mut sim, true, events);
        sim.locked = Some(false);
        sim.auto = Auto::ALL;
        sim.connected();
        sim.confirm();
        sim.run(1_000 * MS);
        assert!(sim.has(ClosingCause::GeometryPending), "{kind:?}");
        sim.frame();
        sim.run(500 * MS);
        assert_eq!(sim.gate(), InputGate::ReleasePending, "ADR-0012");
        sim.confirm_recovery();
        sim.run(500 * MS);
        assert!(sim.is_open(), "{kind:?}: {:?}", sim.causes());

        let mut sim = Sim::active(CoordinateMode::Both);
        let mut channel = Channel::of(&sim);
        sim.auto.release = false;
        let sequence = sim.lose_a_command();
        let now = sim.now;
        let ended = BackendEventKind::OperationEnded {
            command_sequence: sequence,
        };
        let ended = channel.read(&sim, &[(ended, now)]);
        let events = vec![failed(&sim), ended];
        sim.clear();
        arrive(&mut sim, true, events);
        assert_eq!(sim.releases(), 1, "{kind:?}: the release is repeated");
    }
}

/// The same answer again says nothing new. The phone was unlocked in between.
#[test]
fn an_answer_counts_only_once() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let mut channel = Channel::of(&sim);
    sim.auto.read_state = false;
    check_again(&mut sim, &mut channel);
    let answer = answer(&sim, Ok(Some(true)));
    sim.send(answer.clone());
    assert!(sim.has(ClosingCause::DeviceLocked));
    sim.auto = Auto::ALL;
    let now = sim.now + 1;
    channel.report(&mut sim, &[(UNLOCKED, now)]);
    wait_and_confirm(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.send(answer);
    assert!(sim.is_open());
}

/// While the phone is locked, no check can open input. So a check that the next lock made
/// useless is repeated after the next unlock, and not at once.
#[test]
fn a_locked_phone_is_not_checked_before_it_is_unlocked() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let mut channel = Channel::of(&sim);
    sim.auto.read_state = false;
    for expected in [(LOCKED, 0), (UNLOCKED, 1), (LOCKED, 0), (UNLOCKED, 1)] {
        sim.clear();
        let now = sim.now;
        channel.report(&mut sim, &[(expected.0, now)]);
        sim.run(100 * MS);
        assert_eq!(checks(&sim), expected.1, "{expected:?}");
        assert_eq!(sim.view().control.state, ControlState::Ready);
    }
}

/// The locked phone that was left need not have a name, and an unlock counts also if the new
/// connection never reported a lock.
#[test]
fn a_locked_phone_without_a_name_is_not_forgotten() {
    let unnamed = |target| ControlTarget {
        device: None,
        ..target
    };
    for next in [target(), other_target(), unnamed(target())] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.user(UserEvent::SelectControl(unnamed(other_target())));
        wait_and_confirm(&mut sim);
        assert!(sim.is_open());
        let now = sim.now;
        report(&mut sim, &[(LOCKED, now)]);
        sim.locked = None;
        sim.user(UserEvent::SelectControl(next));
        wait_and_confirm(&mut sim);
        assert!(sim.has(ClosingCause::DeviceLocked), "{next:?}");
        let now = sim.now;
        report(&mut sim, &[(UNLOCKED, now)]);
        wait_and_confirm(&mut sim);
        assert!(sim.is_open(), "{next:?}");
    }
}

/// Without authorization, a connection that still comes up is not checked, and only the user
/// can go on. The actor never reports this order.
#[test]
fn a_connection_without_authorization_checks_nothing() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.connect = false;
    sim.user(UserEvent::SelectControl(other_target()));
    let now = sim.now;
    report(&mut sim, &[(BackendEventKind::AuthorizationLost, now)]);
    sim.auto = Auto::ALL;
    sim.connected();
    wait_and_confirm(&mut sim);
    assert!(sim.has(ClosingCause::AuthorizationRequired));
    sim.user(UserEvent::Reauthorized);
    wait_and_confirm(&mut sim);
    assert!(sim.is_open());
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
                let until = rig.now() + 5_000 * MS;
                while rig.calls(Method::Connect) == 0 && rig.now() < until {
                    rig.run(MS);
                }
                // The channel of a dead link says so in the same moment.
                let expected = (link != "is dead").then_some(start);
                let connects = rig.times(|m| m == Method::Connect, Mark::Called);
                // The delay counts from the end of the link, so the release that hangs is
                // given up first.
                assert_eq!(connects.len(), 1, "{context}");
                let mut releases = rig.times(|m| m == Method::Release, Mark::Called);
                releases.retain(|at| *at < connects[0]);
                assert_eq!(releases, Vec::from_iter(expected), "{context}");
                if link == "works" {
                    assert_eq!(rig.phone().pressed(), 0, "{context}");
                }
                // The connection is rebuilt in any case, after its delay.
                assert!(connects[0] >= start + 400 * MS, "{context}");
                assert_eq!(rig.calls(Method::Health), 0, "{context}");
                assert!(!rig.is_open(), "{context}");
                rig.stage().stuck.release = false;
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
        // The proof still waits for the release at first, and a heartbeat takes its place later.
        // The user does not have to wait for that.
        for (news, pause) in [
            (None, 100 * MS),
            (None, 1_000 * MS),
            (Some(Fault::EventsLost(1)), 100 * MS),
            (Some(Fault::EventsLost(1)), 1_000 * MS),
        ] {
            let mut rig = ready(|script| {
                script.cleanups = [Outcome::Succeed, Outcome::Fail(ErrorKind::Transient)].into();
            });
            rig.stage().is_manual = true;
            rig.give(Some(7), button(true));
            rig.run(10 * MS);
            end_with(&mut rig, kind, Delivery::Unknown);
            rig.run(pause);
            if let Some(news) = news {
                rig.fault(news);
                rig.run(pause);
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
            error: Some(ErrorKind::StaleGeometry.into()),
            longest_us: None,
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

/// The phone turned, and the link ended in the same read. The next connection sees the same
/// phone, so it must not use the picture from before the turn either.
#[test]
fn a_turn_counts_although_the_link_ended() {
    for mode in [
        CoordinateMode::Both,
        CoordinateMode::Absolute,
        CoordinateMode::Relative,
    ] {
        for is_one_read in [true, false] {
            let mut sim = Sim::active(mode);
            let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
            sender.send(BackendEventKind::GeometryChanged, sim.now);
            if !is_one_read {
                sim.observe(receiver.read());
            }
            sender.send(BackendEventKind::Disconnected, sim.now);
            sim.observe(receiver.read());
            sim.run(100 * MS);
            sim.attempt(Subsystem::Control);
            for has_new_picture in [false, true] {
                if has_new_picture {
                    sim.frame();
                }
                sim.run(500 * MS);
                sim.confirm();
                sim.run(500 * MS);
                let context = format!("{mode:?} in one read {is_one_read}");
                assert_eq!(sim.is_open(), has_new_picture, "{context}");
            }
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
            error: Some(kind.into()),
            longest_us: None,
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
        rig.run(390 * MS);
        assert_eq!(rig.calls(Method::Connect), 0, "{kind:?}");
        rig.user(UserEvent::RetryControl);
        rig.settle();
        assert_eq!(rig.calls(Method::Connect), 1, "{kind:?}");
        rig.run(1_000 * MS);
        assert_eq!(rig.calls(Method::Connect), 1, "{kind:?}");
        assert_eq!(rig.state().automatic_starts(Subsystem::Control), 0);
        rig.check();
        rig.check_replay();
    }
}
