//! CR-58 and ADR-0031: a release that fails while the phone is certainly locked waits for the
//! unlock on its own connection, and the wait costs nothing.
//!
//! Two questions are kept apart here on purpose. The release can fail only while the phone is
//! locked, or it can go on failing after that. The second one still uses up the retries.
//!
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, ControlError, ControlState, CoordinateMode, ErrorKind,
    OperationIsolation, RecoveryReason, StreamState,
};
use mirrorbridge_control::mock::{Fault, Outcome};
use mirrorbridge_control::{backend_events, EventSnapshot};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, Failure, Obstacle, Path, ReleaseOwner, Report,
    Subsystem, UiEvent, UserEvent, Way,
};
use rig::{Mark, Method, Rig};
use support::{button, connect_failed, dpi, empty_snapshot, key, other_target, Auto, Sim, MS};

const S: u64 = 1_000 * MS;
const HOUR: u64 = 3_600 * S;
const WAITS: Option<RecoveryReason> = Some(RecoveryReason::WaitingForUnlock);
/// The errors that the same connection can get over.
const PASSING: [ErrorKind; 3] = [
    ErrorKind::Transient,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
];
/// The connection that pressed the key.
const FIRST: Option<ReleaseOwner> = Some(ReleaseOwner {
    backend: BackendKind::Mock,
    control_epoch: 1,
});

// --- The actor and the mock --------------------------------------------------------------------

/// A key is down, and every later backend object belongs to the same phone.
fn holding() -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.is_strict = true;
    rig.stage().is_same_phone = true;
    rig.begin(None, key(true));
    rig.run(50 * MS);
    assert_eq!(rig.phone().pressed(), 1);
    rig.clear();
    rig
}

/// From now on, every release fails in this way: with an error, or with no answer at all.
fn releases_fail(rig: &Rig, kind: ErrorKind) {
    let mut stage = rig.stage();
    if kind == ErrorKind::Timeout {
        stage.stuck.release = true;
    } else {
        let error = || Err(ControlError::not_sent(kind));
        stage
            .planned
            .extend((0..99).map(|_| (Method::Release, error())));
    }
}

/// From now on, releases work.
fn releases_work(rig: &Rig) {
    let mut stage = rig.stage();
    stage.stuck.release = false;
    stage.planned.clear();
}

/// The attempts of the budget that are used up, and all automatic starts.
fn used(rig: &Rig) -> (u8, u64) {
    let status = rig.state().retry_status(Subsystem::Control);
    let status = status.expect("control");
    (status.used_attempts, status.automatic_starts)
}

/// Each release that began, with its time and the number of the backend object.
fn releases(rig: &Rig) -> Vec<u64> {
    rig.times(|m| m == Method::Release, Mark::Called)
}

/// Nothing opened, nothing was forgotten, and the stream never noticed.
fn is_safe(rig: &Rig) {
    let state = rig.state();
    let view = state.snapshot().expect("a session");
    assert!(!rig.is_open());
    assert!(rig.has(ClosingCause::ReleasePending));
    assert_eq!(state.release_owner(), FIRST);
    assert_eq!(view.presentation.stream, StreamState::Live);
    assert_eq!(state.automatic_starts(Subsystem::Stream), 0);
    assert_eq!(rig.executions(), 0, "no command is sent again");
}

/// The fault ends with the lock. However long that took, the wait started nothing and cost
/// nothing. The unlock is followed by one release, one good check, and input.
#[test]
fn a_fault_that_ends_with_the_lock_costs_nothing() {
    for kind in PASSING {
        for locked_us in [S, 20 * S, 75 * S, 90 * S, 200 * S, HOUR] {
            let context = format!("{kind:?}, {} s", locked_us / S);
            let mut rig = holding();
            let (phone, epoch) = (rig.phone(), rig.state().control_epoch());
            releases_fail(&rig, kind);
            rig.fault(Fault::DeviceLocked);
            rig.run(locked_us + S);
            is_safe(&rig);
            assert!(rig.has(ClosingCause::DeviceLocked), "{context}");
            let control = rig.state().snapshot().expect("a session").control;
            assert_eq!(control.state, ControlState::Recovering, "{context}");
            assert_eq!(control.recovery, WAITS, "{context}");
            assert_eq!(phone.pressed(), 1, "{context}: nobody let go of it");
            assert_eq!(used(&rig), (0, 0), "{context}: nothing is charged");
            assert_eq!(rig.calls(Method::Connect), 0, "{context}");
            assert_eq!(rig.calls(Method::Disconnect), 0, "{context}");
            assert_eq!(releases(&rig).len(), 1, "{context}: nothing to try yet");
            let checks = rig.calls(Method::Health) as u64;
            let seconds = locked_us / S;
            assert!(
                (seconds.saturating_sub(1)..=seconds + 2).contains(&checks),
                "{context}: {checks} checks"
            );
            releases_work(&rig);
            rig.fault(Fault::DeviceUnlocked);
            let unlocked = rig.now();
            rig.run(100 * MS);
            assert_eq!(phone.pressed(), 0, "{context}: the phone that held it");
            let released = rig.times(|m| m == Method::Release, Mark::Returned);
            let released = *released.last().expect("a release");
            let checked = rig.times(|m| m == Method::Health, Mark::Called);
            let checked = *checked.last().expect("a check");
            assert!(
                unlocked <= released && released <= checked,
                "{context}: first the release, then the check"
            );
            assert_eq!(releases(&rig).len(), 2, "{context}");
            let state = rig.state();
            assert_eq!(state.release_owner(), None, "{context}");
            let control = state.snapshot().expect("a session").control;
            assert_eq!(control.state, ControlState::Ready, "{context}");
            assert!(rig.is_open(), "{context}: {:?}", state.closing_causes());
            assert_eq!(state.control_epoch(), epoch, "{context}");
            assert_eq!(used(&rig), (0, 0), "{context}");
            let id = rig.begin(None, key(true));
            assert!(rig.identity(id).is_some(), "{context}: input goes on");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The fault outlives the lock. The same connection gets one more release, and after that
/// everything is as for any release that fails: ten charged attempts, and then only the user can
/// go on. Nobody pretends that control has recovered.
#[test]
fn a_fault_that_outlives_the_lock_uses_up_the_retries() {
    for kind in PASSING {
        let mut rig = holding();
        let phone = rig.phone();
        releases_fail(&rig, kind);
        rig.fault(Fault::DeviceLocked);
        rig.run(200 * S);
        assert_eq!(used(&rig), (0, 0), "{kind:?}");
        is_safe(&rig);
        rig.fault(Fault::DeviceUnlocked);
        let unlocked = rig.now();
        rig.run(600 * S);
        is_safe(&rig);
        let control = rig.state().snapshot().expect("a session").control;
        assert_eq!(control.state, ControlState::Failed, "{kind:?}");
        assert_eq!(used(&rig).1, 10, "{kind:?}");
        assert_eq!(rig.calls(Method::Connect), 10, "{kind:?}");
        let after = releases(&rig);
        let after = after.iter().filter(|at| **at >= unlocked).count();
        assert_eq!(after, 11, "{kind:?}: one here, and one for each attempt");
        assert_eq!(phone.pressed(), 1, "{kind:?}");
        // The fault ends, and the user goes on.
        releases_work(&rig);
        rig.user(UserEvent::RetryControl);
        rig.run(2 * S);
        rig.confirm();
        rig.frame();
        rig.run(S);
        assert_eq!(phone.pressed(), 0, "{kind:?}");
        assert!(rig.is_open(), "{kind:?}: {:?}", rig.state());
        rig.check();
    }
}

/// The script of the first test for CR-58, which asked for control after the unlock. Its twenty
/// planned hangs are one each for a release, and the unlock takes none of them away. So its fault
/// outlives the lock, and the rule that a lasting fault uses up the retries is right. That test was
/// removed, see `docs/phase-1b3-corrections.md`.
#[test]
fn the_planned_hangs_of_cr_58_outlive_the_lock() {
    let planned = 20;
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        script.cleanups = [vec![Outcome::Succeed], vec![Outcome::Hang; planned]]
            .concat()
            .into();
    });
    rig.begin(None, key(true));
    rig.run(50 * MS);
    rig.clear();
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(100 * MS);
    rig.fault(Fault::DeviceLocked);
    rig.run(200 * S);
    rig.fault(Fault::DeviceUnlocked);
    let unlocked = rig.now();
    rig.run(600 * S);
    // The entry of the script, the connection, and the time.
    let connects = rig.times(|m| m == Method::Connect, Mark::Called);
    let calls = releases(&rig);
    for (entry, at) in calls.iter().enumerate() {
        let epoch = 1 + connects.iter().filter(|connect| *connect <= at).count();
        let phase = if *at < unlocked { "locked" } else { "unlocked" };
        println!(
            "hang {:>2} in epoch {epoch:>2} at {at:>9} us, {phase}",
            entry + 1
        );
    }
    let (during, after): (Vec<u64>, Vec<u64>) = calls.iter().partition(|at| **at < unlocked);
    assert_eq!((during.len(), after.len()), (1, 11));
    assert!(calls.len() < planned, "hangs are left for more attempts");
    let state = rig.state().snapshot().expect("a session").control.state;
    assert_eq!(state, ControlState::Failed);
}

/// The first release of a reconnect also finds the phone locked. That attempt was a real one, so
/// it is charged, once. The wait after it costs nothing more, also if it was the last one.
#[test]
fn a_reconnect_is_charged_once_and_then_it_waits() {
    for before in [0, 4, 9] {
        let mut rig = holding();
        let phone = rig.phone();
        // So many attempts fail without a lock.
        let error = || Err(ControlError::not_sent(ErrorKind::TransportLost));
        let planned = (0..before).map(|_| (Method::Connect, error()));
        rig.stage().planned.extend(planned);
        rig.fault(Fault::Disconnect);
        while rig.calls(Method::Connect) < before {
            rig.run(100 * MS);
        }
        releases_fail(&rig, ErrorKind::Timeout);
        while releases(&rig).is_empty() {
            rig.run(MS);
        }
        rig.fault(Fault::DeviceLocked);
        rig.run(2 * S);
        let start = before as u64 + 1;
        let charged = match before {
            9 => 5,
            _ => before as u8 + 1,
        };
        assert_eq!(used(&rig), (charged, start), "{before}");
        rig.run(HOUR);
        assert_eq!(used(&rig), (charged, start), "{before}: the wait is free");
        is_safe(&rig);
        releases_work(&rig);
        rig.fault(Fault::DeviceUnlocked);
        rig.run(200 * MS);
        assert_eq!(phone.pressed(), 0, "{before}");
        assert_eq!(used(&rig), (charged, start), "{before}");
        let control = rig.state().snapshot().expect("a session").control;
        assert_eq!(control.state, ControlState::Ready, "{before}");
        rig.check();
    }
}

/// A known limit (KI-60). The link is lost during the lock, or the user tries again. The first
/// release of the new connection comes before anything can say that the phone is locked. So it
/// fails like any other, and the budget is used up while the phone is still locked. After that,
/// an unlock alone brings nothing back, and the user has to go on. Nothing opens before that.
#[test]
fn a_new_connection_during_the_lock_still_uses_up_the_retries() {
    for by_user in [false, true] {
        let mut rig = holding();
        let phone = rig.phone();
        releases_fail(&rig, ErrorKind::Timeout);
        rig.fault(Fault::DeviceLocked);
        rig.run(10 * S);
        assert_eq!(rig.calls(Method::Connect), 0);
        if by_user {
            rig.user(UserEvent::RetryControl);
        } else {
            rig.fault(Fault::Disconnect);
        }
        rig.run(200 * S);
        is_safe(&rig);
        let state = |rig: &Rig| rig.state().snapshot().expect("a session").control.state;
        assert_eq!(state(&rig), ControlState::Failed, "by the user: {by_user}");
        let connects = rig.calls(Method::Connect);
        assert!(connects <= 11, "by the user: {by_user}: {connects}");
        releases_work(&rig);
        rig.fault(Fault::DeviceUnlocked);
        rig.run(HOUR);
        assert_eq!(state(&rig), ControlState::Failed, "by the user: {by_user}");
        assert_eq!(rig.calls(Method::Connect), connects);
        assert_eq!(phone.pressed(), 1, "by the user: {by_user}");
        rig.user(UserEvent::RetryControl);
        rig.run(2 * S);
        rig.confirm();
        rig.frame();
        rig.run(S);
        assert_eq!(phone.pressed(), 0, "by the user: {by_user}");
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.check();
    }
}

// --- The reducer alone ---------------------------------------------------------------------------

/// What the channel of the connection of now says next. The channel counts on.
struct Channel {
    sender: mirrorbridge_control::BackendEventSender,
    receiver: mirrorbridge_control::BackendEventReceiver,
}

impl Channel {
    fn new(sim: &Sim) -> Self {
        let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
        Self { sender, receiver }
    }

    fn says(&mut self, kind: BackendEventKind, at_us: u64) -> EventSnapshot {
        self.sender.send(kind, at_us);
        self.receiver.read()
    }

    fn loses(&mut self) -> EventSnapshot {
        self.sender.report_lost(1);
        self.receiver.read()
    }
}

/// A button is down, the phone is locked, and the release has begun.
fn releasing(mode: CoordinateMode) -> (Sim, Channel) {
    let mut sim = Sim::active(mode);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    sim.wait(MS);
    sim.clear();
    let mut channel = Channel::new(&sim);
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = Some(true);
    assert_eq!(sim.releases(), 1);
    (sim, channel)
}

/// The same, and the release has failed.
fn waiting(mode: CoordinateMode) -> (Sim, Channel) {
    let (mut sim, channel) = releasing(mode);
    sim.wait(20 * MS);
    sim.answer_release(Err(ErrorKind::Timeout));
    still_waits(&sim, "at once");
    (sim, channel)
}

/// The running release fails, and the backend asks to wait.
fn fail_with_hint(sim: &mut Sim, hint_ms: u64) {
    let failure = Failure {
        kind: ErrorKind::Transient,
        retry_after_ms: Some(hint_ms),
    };
    fail(sim, failure, sim.now);
}

/// The running release fails. Its call began at this time.
fn fail(sim: &mut Sim, failure: impl Into<Failure>, began_us: u64) {
    let (epoch, cleanup_id, attempt) = sim.release();
    let event = ControlEvent::CleanupFinished {
        cleanup_id,
        attempt,
        began_us,
        result: Err(failure.into()),
    };
    sim.send_control(epoch, event);
}

/// The link is lost, and the locked phone refuses the next attempt. The one after that connects,
/// says that the phone is locked, and begins its release. Also returns when the first one was
/// refused.
fn releasing_after_a_refusal() -> (Sim, Channel, u64) {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    sim.auto.connect = false;
    let mut channel = Channel::new(&sim);
    let gone = channel.says(BackendEventKind::Disconnected, sim.now);
    sim.observe(gone);
    let next_start = |sim: &mut Sim| {
        sim.clear();
        while sim.connects() == 0 {
            sim.run(10 * MS);
        }
    };
    next_start(&mut sim);
    sim.control(connect_failed(ErrorKind::DeviceLocked));
    let refused = sim.now;
    next_start(&mut sim);
    sim.clear();
    sim.connected();
    sim.locked = Some(true);
    let mut channel = Channel::new(&sim);
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    assert_eq!((sim.releases(), sim.connects()), (1, 0));
    (sim, channel, refused)
}

fn disconnects(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::Disconnect { .. }))
}

fn starts(sim: &Sim) -> u64 {
    sim.state.automatic_starts(Subsystem::Control)
}

fn still_waits(sim: &Sim, context: &str) {
    let control = sim.view().control;
    assert_eq!(control.state, ControlState::Recovering, "{context}");
    assert_eq!(control.recovery, WAITS, "{context}");
    assert!(!sim.reconnects(Subsystem::Control), "{context}");
    assert_eq!((disconnects(sim), sim.connects()), (0, 0), "{context}");
    assert!(sim.has(ClosingCause::ReleasePending), "{context}");
    assert!(sim.has(ClosingCause::DeviceLocked), "{context}");
    let way = Some(Way::Unavailable(Obstacle::Locked));
    assert_eq!(sim.ways().1, way, "{context}");
}

fn unlocked(sim: &Sim, channel: &mut Channel) -> Event {
    event(
        sim,
        ControlEvent::Observed(Box::new(
            channel.says(BackendEventKind::DeviceUnlocked, sim.now),
        )),
    )
}

fn event(sim: &Sim, event: ControlEvent) -> Event {
    Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event,
    }
}

/// The unlock is reported, the same request gets its second attempt, and a check after that
/// opens input.
#[test]
fn the_same_request_is_repeated_once_after_the_unlock() {
    for mode in [
        CoordinateMode::Relative,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
    ] {
        let (mut sim, mut channel) = waiting(mode);
        let first = sim.release();
        sim.run(60 * S);
        still_waits(&sim, "a minute of good checks that say locked");
        assert_eq!(sim.releases(), 1);
        sim.auto.read_state = false;
        sim.locked = Some(false);
        let report = unlocked(&sim, &mut channel);
        sim.send(report);
        let (epoch, id, attempt) = sim.release();
        assert_eq!((epoch, id, attempt), (first.0, first.1, first.2 + 1));
        assert_eq!(sim.releases(), 2);
        // The same report again, while the release runs and after it.
        for _ in 0..3 {
            let again = unlocked(&sim, &mut channel);
            sim.send(again);
        }
        assert_eq!(sim.releases(), 2, "never two at a time");
        sim.wait(5 * MS);
        sim.answer_release(Ok(()));
        assert!(!sim.is_open(), "{mode:?}: a check is missing");
        assert!(sim.has(ClosingCause::DeviceLocked), "{mode:?}");
        sim.answer_state(Ok(()));
        sim.auto = Auto::ALL;
        sim.run(100 * MS);
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
        assert_eq!((sim.releases(), starts(&sim)), (2, 0), "{mode:?}");
    }
}

/// Only a fresh answer or report that the phone is locked, on a channel that still hears, lets the
/// release wait. Everything else goes on as before.
#[test]
fn without_certainty_about_the_lock_nothing_waits() {
    // The backend reports no events, so nobody would hear of the unlock.
    let mut sim = Sim::active_with(CoordinateMode::Relative, |sim| sim.reports_events = false);
    sim.auto.release = false;
    sim.locked = Some(true);
    sim.run(2 * S);
    assert!(sim.has(ClosingCause::DeviceLocked));
    sim.answer_release(Err(ErrorKind::Timeout));
    assert!(sim.reconnects(Subsystem::Control), "no events");

    // The unlock was reported, and only the check after it is missing.
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
    sim.wait(MS);
    let report = unlocked(&sim, &mut channel);
    sim.send(report);
    sim.answer_release(Err(ErrorKind::Timeout));
    assert!(sim.reconnects(Subsystem::Control), "unlocked already");

    // Events are missing, and the unlock can be among them.
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
    sim.wait(MS);
    let lost = channel.loses();
    sim.observe(lost);
    sim.answer_release(Err(ErrorKind::Timeout));
    assert!(sim.reconnects(Subsystem::Control), "events are missing");

    // The phone was locked on an older connection. Nobody has heard of it since.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    let mut channel = Channel::new(&sim);
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    let gone = channel.says(BackendEventKind::Disconnected, sim.now);
    sim.observe(gone);
    sim.locked = None;
    while sim.connects() == 0 {
        sim.run(100 * MS);
    }
    assert!(sim.has(ClosingCause::DeviceLocked));
    sim.answer_release(Err(ErrorKind::Timeout));
    assert!(sim.reconnects(Subsystem::Control), "an older connection");
}

/// An answer of a heartbeat is as good as a report.
#[test]
fn a_heartbeat_can_say_that_it_is_locked() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    sim.locked = Some(true);
    sim.clear();
    sim.run(2 * S);
    assert_eq!(sim.releases(), 1, "the answer closed input");
    sim.answer_release(Err(ErrorKind::Transient));
    still_waits(&sim, "a heartbeat said it");
    sim.run(HOUR);
    still_waits(&sim, "after an hour");
}

/// A lock hides no other error. Each one does what it does without a lock.
#[test]
fn every_other_error_is_settled_as_before() {
    for kind in support::ERROR_KINDS {
        if PASSING.contains(&kind) {
            continue;
        }
        let (mut sim, _) = releasing(CoordinateMode::Relative);
        sim.answer_release(Err(kind));
        let control = sim.view().control;
        let expected = match kind {
            ErrorKind::AuthExpired => ControlState::Unauthorized,
            ErrorKind::PermissionDenied => ControlState::Failed,
            ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
            | ErrorKind::UnsupportedOperation => ControlState::Unsupported,
            _ => ControlState::Recovering,
        };
        assert_eq!(control.state, expected, "{kind:?}");
        let is_refused = kind == ErrorKind::DeviceLocked;
        assert_eq!(control.recovery == WAITS, is_refused, "{kind:?}");
        let starts_again = expected == ControlState::Recovering && !is_refused;
        assert_eq!(sim.reconnects(Subsystem::Control), starts_again, "{kind:?}");
        assert!(sim.has(ClosingCause::ReleasePending), "{kind:?}");
    }
}

/// The phone has refused attempts for five minutes. Then nobody waits for it any longer, also not
/// with a release that fails (ADR-0024).
#[test]
fn after_the_five_minutes_nothing_waits() {
    for (later_us, waits) in [(300 * S - 1, true), (300 * S, false)] {
        let (mut sim, _channel, refused) = releasing_after_a_refusal();
        sim.auto = Auto::NONE;
        sim.wait(refused + later_us - sim.now);
        sim.answer_release(Err(ErrorKind::Timeout));
        if waits {
            still_waits(&sim, "in the last moment");
        } else {
            assert_eq!(sim.view().control.state, ControlState::Failed);
        }
        assert_eq!(sim.releases(), 1, "waits: {waits}");
    }
}

/// An attempt was refused before, and now a connection waits for the unlock. That wait has no limit,
/// so its hours are no part of the five minutes. The same after an unlock that a new lock has taken
/// back, and with health reports that never say whether the phone is locked.
#[test]
fn the_wait_is_no_part_of_the_five_minutes() {
    for (is_taken_back, tells) in [(false, true), (false, false), (true, true), (true, false)] {
        let (mut sim, mut channel, _) = releasing_after_a_refusal();
        sim.locked = tells.then_some(true);
        fail_with_hint(&mut sim, 5_000);
        still_waits(&sim, "after a refusal");
        sim.auto.connect = false;
        if is_taken_back {
            sim.run(S + 100 * MS);
            let report = unlocked(&sim, &mut channel);
            sim.send(report);
            assert_eq!(sim.view().control.recovery, None, "the evidence is here");
            sim.run(S);
            let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
            sim.observe(locked);
            still_waits(&sim, "locked again");
        }
        sim.run(HOUR + 10 * MS);
        still_waits(&sim, "an hour");
        sim.locked = Some(false);
        let report = unlocked(&sim, &mut channel);
        sim.send(report);
        assert_eq!(sim.releases(), 2, "taken back: {is_taken_back}");
        sim.answer_release(Err(ErrorKind::Timeout));
        assert!(
            sim.reconnects(Subsystem::Control),
            "taken back: {is_taken_back}: {:?}",
            sim.view().control
        );
    }
}

/// The same if a check that failed had taken the evidence of the unlock back, before the phone was
/// locked again.
#[test]
fn a_new_lock_after_a_failed_check_has_no_limit_either() {
    let (mut sim, mut channel, _) = releasing_after_a_refusal();
    fail_with_hint(&mut sim, 20_000);
    sim.auto.connect = false;
    sim.run(5 * S + 100 * MS);
    sim.auto.read_state = false;
    sim.run(S);
    let (began_us, request_id) = sim.last_state_request();
    sim.wait(MS);
    let report = unlocked(&sim, &mut channel);
    let old_check = ControlEvent::StateRead {
        request_id,
        began_us,
        result: Err(ErrorKind::Timeout.into()),
    };
    let old_check = event(&sim, old_check);
    sim.send_batch(vec![report, old_check]);
    assert_eq!(sim.view().control.recovery, None, "the check took it back");
    sim.wait(300 * MS);
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.auto.read_state = true;
    sim.observe(locked);
    still_waits(&sim, "locked again");
    sim.run(HOUR + 10 * MS);
    still_waits(&sim, "an hour");
    sim.locked = Some(false);
    let report = unlocked(&sim, &mut channel);
    sim.send(report);
    assert_eq!(sim.releases(), 2);
}

/// The wait is over with the unlock, or with a check that cannot tell after a loss. The five minutes
/// begin again at that moment, and not with whatever fails next.
#[test]
fn the_five_minutes_begin_again_with_the_end_of_the_wait() {
    for is_loss in [false, true] {
        let (mut sim, mut channel, _) = releasing_after_a_refusal();
        sim.auto.connect = false;
        sim.answer_release(Err(ErrorKind::Timeout));
        sim.run(HOUR + 10 * MS);
        still_waits(&sim, "an hour");
        let mut over_us = sim.now;
        // The next start would be later than the end of the five minutes.
        let with_hint = |kind| Failure {
            kind,
            retry_after_ms: Some(299_500),
        };
        if is_loss {
            sim.locked = None;
            let lost = channel.loses();
            sim.observe(lost);
            while !sim.reconnects(Subsystem::Control) {
                sim.run(MS);
            }
            over_us = sim.state_request_us(); // Its answer came at once.
            sim.control(ControlEvent::Disconnected);
            sim.run(0);
            assert_eq!(sim.connects(), 1);
            sim.wait(S);
            sim.control(connect_failed(with_hint(ErrorKind::DeviceLocked)));
        } else {
            let report = unlocked(&sim, &mut channel);
            sim.auto.read_state = false;
            sim.send(report);
            assert_eq!(sim.releases(), 2);
            sim.wait(S);
            let now = sim.now;
            fail(&mut sim, with_hint(ErrorKind::Timeout), now);
        }
        sim.run(over_us + 300 * S - 1 - sim.now);
        let state = sim.view().control.state;
        assert_eq!(state, ControlState::Recovering, "a loss: {is_loss}");
        sim.run(1);
        let state = sim.view().control.state;
        assert_eq!(state, ControlState::Failed, "a loss: {is_loss}");
    }
}

/// Two more releases are for one connection. The next one has its own two.
#[test]
fn the_next_connection_counts_on_its_own() {
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
    for connection in 1..=2 {
        for release in 1..=3 {
            let context = format!("connection {connection}, release {release}");
            let (epoch, _, attempt) = sim.release();
            assert_eq!((epoch, attempt), (connection, release), "{context}");
            sim.wait(MS);
            sim.answer_release(Err(ErrorKind::Timeout));
            assert_eq!(sim.reconnects(Subsystem::Control), release == 3);
            if release < 3 {
                sim.run(S);
                let report = unlocked(&sim, &mut channel);
                sim.send(report);
                sim.wait(MS);
                let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
                sim.observe(locked);
            }
        }
        while sim.control_epoch() == connection {
            sim.run(100 * MS);
        }
        channel = Channel::new(&sim);
        let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
        sim.observe(locked);
    }
}

/// The new connection that should prove the isolation (path B) finds a locked phone. It waits like
/// any other, and after the unlock it completes its proof.
#[test]
fn the_new_connection_of_path_b_waits_too() {
    let mut sim = Sim::active_with(CoordinateMode::Relative, |sim| {
        sim.isolation = OperationIsolation::Verified;
    });
    sim.lose_a_command();
    sim.run(200 * MS);
    sim.auto.release = false;
    sim.clear();
    while sim.releases() == 0 {
        sim.run(10 * MS);
    }
    let started = (sim.connects(), disconnects(&sim), starts(&sim));
    let mut channel = Channel::new(&sim);
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = Some(true);
    sim.answer_release(Err(ErrorKind::Timeout));
    sim.run(HOUR);
    let now = (sim.connects(), disconnects(&sim), starts(&sim));
    assert_eq!((now, sim.releases()), (started, 1), "an hour later");
    assert_eq!(sim.view().control.recovery, WAITS);
    sim.locked = Some(false);
    let report = unlocked(&sim, &mut channel);
    sim.send(report);
    assert_eq!(sim.releases(), 2);
    sim.auto = Auto::ALL;
    sim.answer_release(Ok(()));
    sim.run(200 * MS);
    assert_eq!(sim.reports(Report::DoubtEnded(Path::Isolation)), 1);
    assert!(sim.state.doubt().is_none());
}

// --- How the wait ends without a reported unlock ------------------------------------------------------

/// The phone is unlocked, no event is missing, and the backend never says so. Its health reports do.
/// Nobody waits for a report for ever then: the next good check lets the release go on.
#[test]
fn a_heartbeat_can_say_that_it_is_not_locked_any_more() {
    let (mut sim, _channel) = waiting(CoordinateMode::Relative);
    sim.run(3 * S);
    sim.locked = Some(false);
    sim.run(1_100 * MS);
    assert_eq!(sim.releases(), 2);
    assert!(sim.has(ClosingCause::DeviceLocked), "a check has to follow");
    sim.auto = Auto::ALL;
    sim.answer_release(Ok(()));
    sim.run(200 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!((sim.releases(), starts(&sim)), (2, 0));
}

/// An unlock that the backend saw before the release began proves nothing about a phone that was
/// locked after it. One from the time of the call is newer than the lock that made it fail.
#[test]
fn an_unlock_counts_from_the_start_of_the_release() {
    for (after_us, counts) in [(-1, false), (0, true), (5_000, true)] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
        sim.auto.read_state = false;
        sim.wait(10 * MS);
        let began_us = sim.now;
        sim.wait(10 * MS);
        fail(&mut sim, ErrorKind::Timeout, began_us);
        still_waits(&sim, "before the report");
        sim.wait(MS);
        let at_us = began_us.checked_add_signed(after_us).expect("a time");
        let report = channel.says(BackendEventKind::DeviceUnlocked, at_us);
        sim.observe(report);
        assert_eq!(sim.releases(), 1 + usize::from(counts), "{after_us}");
        if !counts {
            // The lock is over, so a check finds out.
            sim.locked = Some(false);
            sim.auto.read_state = true;
            sim.run(1_100 * MS);
            assert_eq!(sim.releases(), 2, "{after_us}");
        }
    }
}

/// The unlock was reported, and the backend asked to wait. A check that fails before that time takes
/// the evidence back, and the next good one gives it again.
#[test]
fn a_failed_check_takes_the_evidence_back() {
    for is_good_again in [false, true] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
        let failed = sim.now;
        fail_with_hint(&mut sim, 10_000);
        sim.run(S);
        sim.locked = Some(false);
        let report = unlocked(&sim, &mut channel);
        sim.send(report);
        sim.run(7 * S);
        sim.auto.read_state = false;
        sim.run(S);
        sim.answer_state(Err(ErrorKind::Timeout));
        sim.run(500 * MS);
        sim.auto.read_state = is_good_again;
        sim.run(failed + 10 * S - sim.now);
        assert_eq!(sim.releases(), 1 + usize::from(is_good_again));
        assert!(!sim.reconnects(Subsystem::Control), "one failure");
    }
}

/// The answer to a check from before the loss says "locked". What is missing may be newer, so the
/// next check has to say it too.
#[test]
fn an_answer_from_before_the_loss_is_no_certainty() {
    let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
    sim.auto = Auto::NONE;
    sim.run(1_100 * MS);
    let (began_us, request_id) = sim.last_state_request();
    let lost = channel.loses();
    sim.observe(lost);
    let mut reading = sim.state_reading();
    reading.health.observed_us = began_us;
    assert_eq!(reading.health.device_locked, Some(true));
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result: Ok(Box::new(reading)),
    });
    sim.locked = None;
    sim.run(1_100 * MS);
    assert_ne!(sim.last_state_request().1, request_id, "another check");
    sim.answer_state(Ok(()));
    assert!(sim.reconnects(Subsystem::Control), "nobody knows");
}

/// The check after a loss gives no answer at all. It had to prove something, so the wait ends, and
/// the next start is 30 s after the failure.
#[test]
fn a_check_that_fails_after_the_loss_ends_the_wait() {
    let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
    let failed = sim.now;
    sim.auto = Auto::NONE;
    sim.run(900 * MS);
    let lost = channel.loses();
    sim.observe(lost);
    sim.run(300 * MS);
    sim.answer_state(Err(ErrorKind::Timeout));
    assert!(sim.reconnects(Subsystem::Control));
    sim.control(ControlEvent::Disconnected);
    sim.run(failed + 30 * S - 1 - sim.now);
    assert_eq!(sim.connects(), 0);
    sim.run(1);
    assert_eq!((sim.connects(), starts(&sim)), (1, 1));
}

/// The backend asked for more than 30 s, and the link is lost during the wait. The next connection
/// does not come earlier (ADR-0026).
#[test]
fn the_hint_counts_for_the_next_connection_too() {
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
    sim.auto.connect = false;
    let failed = sim.now;
    fail_with_hint(&mut sim, 100_000);
    sim.run(5 * S);
    let gone = channel.says(BackendEventKind::Disconnected, sim.now);
    sim.observe(gone);
    sim.run(failed + 100 * S - 1 - sim.now);
    assert_eq!(sim.connects(), 0);
    sim.run(1);
    assert_eq!(sim.connects(), 1);
}

/// The connection ends: by a report, silently, or after three checks without an answer. Then the
/// rules of ADR-0024 for a lost connection apply: one start, and not before 30 s after the
/// failure.
#[test]
fn a_connection_that_ends_also_ends_the_wait() {
    for how in ["reported", "silent", "checks", "transport"] {
        let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
        let failed = sim.now;
        sim.auto.connect = false;
        sim.run(3 * S);
        still_waits(&sim, how);
        sim.auto.read_state = false;
        match how {
            "reported" => {
                let gone = channel.says(BackendEventKind::Disconnected, sim.now);
                sim.observe(gone);
            }
            "silent" => {
                let mut gone = empty_snapshot();
                gone.closed = true;
                gone.last_sequence = 1;
                sim.observe(gone);
            }
            "checks" => {
                for _ in 0..3 {
                    still_waits(&sim, how);
                    sim.run(S);
                    sim.answer_state(Err(ErrorKind::Timeout));
                }
            }
            _ => {
                sim.run(S);
                sim.answer_state(Err(ErrorKind::TransportLost));
            }
        }
        assert!(sim.reconnects(Subsystem::Control), "{how}");
        assert_eq!(sim.releases(), 1, "{how}");
        assert_eq!(disconnects(&sim), usize::from(how != "reported"), "{how}");
        sim.run(failed + 30 * S - 1 - sim.now);
        assert_eq!(sim.connects(), 0, "{how}: not before 30 s");
        sim.run(1);
        assert_eq!((sim.connects(), starts(&sim)), (1, 1), "{how}");
        assert!(sim.has(ClosingCause::ReleasePending), "{how}");
        assert!(sim.has(ClosingCause::DeviceLocked), "{how}");
    }
}

/// Events are lost during the wait, perhaps the unlock too. The connection works, so the next
/// check says how it is. If it cannot tell, nobody waits any longer.
#[test]
fn lost_events_are_followed_by_a_question() {
    for answer in [Some(true), Some(false), None] {
        let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
        let failed = sim.now;
        sim.auto.connect = false;
        sim.run(3 * S);
        let lost = channel.loses();
        sim.locked = answer;
        sim.observe(lost);
        sim.run(1_100 * MS);
        match answer {
            Some(true) => {
                still_waits(&sim, "it is locked");
                assert_eq!(sim.releases(), 1);
                sim.run(HOUR);
                still_waits(&sim, "for an hour");
                sim.locked = Some(false);
                let report = unlocked(&sim, &mut channel);
                sim.send(report);
                assert_eq!(sim.releases(), 2, "the channel still hears");
            }
            Some(false) => {
                assert_eq!(sim.releases(), 2, "not locked any more");
                assert!(!sim.reconnects(Subsystem::Control));
                sim.answer_release(Ok(()));
                sim.frame();
                sim.run(200 * MS);
                assert!(sim.is_open(), "{:?}", sim.causes());
                assert_eq!(starts(&sim), 0);
            }
            None => {
                assert_eq!(sim.releases(), 1);
                assert!(sim.reconnects(Subsystem::Control), "nobody knows");
                sim.run(failed + 30 * S - 1 - sim.now);
                assert_eq!(sim.connects(), 0);
                sim.run(1);
                assert_eq!((sim.connects(), starts(&sim)), (1, 1));
            }
        }
    }
}

/// The locked phone refuses the release. If events are missing since that call began, the unlock may
/// be one of them, and nobody waits for a report that may never come. The same microsecond counts as
/// since then, because nobody knows which was first.
#[test]
fn a_refusal_from_before_the_loss_is_no_certainty() {
    for (after_us, waits) in [(-1, false), (0, false), (1, true)] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
        sim.wait(10 * MS);
        let lost = channel.loses();
        sim.observe(lost);
        let began_us = sim.now.strict_add_signed(after_us);
        sim.wait(10 * MS);
        fail(&mut sim, ErrorKind::DeviceLocked, began_us);
        let waited = sim.view().control.recovery == WAITS;
        assert_eq!(waited, waits, "{after_us}");
        assert_eq!(sim.reconnects(Subsystem::Control), !waits, "{after_us}");
    }
}

/// Events go on missing, and each time before the check that follows can answer. So no check ever
/// says how the phone is now, and nobody waits for ever for a source that loses its events. It makes
/// no difference that the same old lock is reported again each time.
#[test]
fn losses_without_an_end_end_the_wait() {
    for repeats_the_lock in [false, true] {
        let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
        sim.auto.connect = false;
        sim.auto.read_state = false;
        let (locked_us, mut first) = (sim.now, None);
        while !sim.reconnects(Subsystem::Control) {
            sim.run(400 * MS);
            if repeats_the_lock {
                channel
                    .sender
                    .send(BackendEventKind::DeviceLocked, locked_us);
            }
            let lost = channel.loses();
            sim.observe(lost);
            let first = *first.get_or_insert(sim.now);
            assert!(
                sim.now - first < 6 * S,
                "the lock again: {repeats_the_lock}"
            );
        }
        assert_eq!(sim.releases(), 1);
    }
}

/// The limit for that is 5 s after the first loss. Any good check in between ends the count, whatever
/// it says about the lock, and so does the evidence that it brings.
#[test]
fn a_loss_counts_from_the_first_one_without_an_answer() {
    for (later_us, is_over) in [(5 * S - 1, false), (5 * S, true)] {
        for answer in [None, Some(true), Some(false)] {
            let context = format!("{later_us} us, a check said {answer:?}");
            let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
            sim.auto.connect = false;
            fail_with_hint(&mut sim, 200_000);
            let first = sim.now;
            sim.auto.read_state = false;
            let lost = channel.loses();
            sim.observe(lost);
            if answer.is_some() {
                sim.run(S);
                sim.locked = answer;
                sim.answer_state(Ok(()));
                sim.run(1_100 * MS);
                sim.answer_state(Ok(()));
                // The next heartbeat fails. It takes the evidence back, if there was any.
                sim.run(1_100 * MS);
                sim.answer_state(Err(ErrorKind::Transient));
            }
            sim.run(first + later_us - sim.now);
            assert!(!sim.reconnects(Subsystem::Control), "{context}");
            let lost = channel.loses();
            sim.observe(lost);
            let has_ended = sim.reconnects(Subsystem::Control);
            assert_eq!(has_ended, is_over && answer.is_none(), "{context}");
        }
    }
}

/// A backend can also answer every check with the error that the phone is locked. That is as good as
/// a report (ADR-0018), so it ends the count as well. An old loss then ends no wait, however long ago
/// it was. Such an answer from before the loss says nothing.
#[test]
fn a_check_that_is_refused_by_the_lock_is_an_answer_too() {
    for is_newer in [true, false] {
        let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
        sim.auto.connect = false;
        sim.auto.read_state = false;
        let checks = |sim: &Sim| sim.count(|e| matches!(e, Effect::ReadState { .. }));
        let asked = checks(&sim);
        while checks(&sim) == asked {
            sim.run(10 * MS);
        }
        if is_newer {
            sim.answer_state(Ok(()));
        }
        let lost = channel.loses();
        sim.observe(lost);
        let first = sim.now;
        if is_newer {
            sim.run(1_100 * MS);
        }
        sim.answer_state(Err(ErrorKind::DeviceLocked));
        sim.auto.read_state = is_newer;
        sim.run(first + 5 * S - sim.now);
        assert!(!sim.reconnects(Subsystem::Control), "newer: {is_newer}");
        let lost = channel.loses();
        sim.observe(lost);
        assert_eq!(
            sim.reconnects(Subsystem::Control),
            !is_newer,
            "newer: {is_newer}"
        );
    }
}

/// The same with the actor and the mock, for minutes, and then the unlock.
#[test]
fn a_refused_check_keeps_the_wait_for_the_unlock() {
    let mut rig = holding();
    let phone = rig.phone();
    releases_fail(&rig, ErrorKind::Timeout);
    let refused = || Err(ControlError::not_sent(ErrorKind::DeviceLocked));
    let answers = (0..999).map(|_| (Method::Health, refused()));
    rig.stage().planned.extend(answers);
    rig.fault(Fault::DeviceLocked);
    for _ in 0..3 {
        rig.run(60 * S);
        rig.fault(Fault::EventsLost(1));
    }
    rig.run(10 * S);
    is_safe(&rig);
    assert_eq!(used(&rig), (0, 0), "nothing is charged");
    assert_eq!(rig.calls(Method::Connect), 0);
    releases_work(&rig);
    rig.fault(Fault::DeviceUnlocked);
    rig.run(S);
    assert_eq!(phone.pressed(), 0, "the phone that held it");
    // A turn of the phone may be among the lost events.
    rig.frame();
    rig.run(S);
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    rig.check();
    rig.check_replay();
}

/// The lock comes with a time from the future, so its clock is another one. That time must not hide
/// the unlock that is reported later: then a check has to tell, and if it cannot, the wait ends.
#[test]
fn a_lock_from_the_future_hides_no_unlock() {
    for answer in [Some(false), None] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.perform(Some(1), button(true));
        sim.auto.release = false;
        sim.auto.connect = false;
        sim.wait(MS);
        sim.clear();
        let mut channel = Channel::new(&sim);
        let locked = channel.says(BackendEventKind::DeviceLocked, sim.now + 10 * S);
        sim.locked = Some(true);
        sim.observe(locked);
        sim.wait(20 * MS);
        sim.answer_release(Err(ErrorKind::Timeout));
        still_waits(&sim, "locked");
        sim.run(2 * S + 100 * MS);
        sim.locked = answer;
        let report = unlocked(&sim, &mut channel);
        sim.send(report);
        sim.run(1_100 * MS);
        let (releases, is_over) = (sim.releases(), sim.reconnects(Subsystem::Control));
        let is_unlocked = answer.is_some();
        assert_eq!(
            (releases, is_over),
            (1 + usize::from(is_unlocked), !is_unlocked)
        );
    }
}

/// The check that follows a loss begins in the same microsecond here. It is the newer one, because
/// it was asked for only then. So its "locked" is new evidence, and the wait goes on.
#[test]
fn a_check_right_after_the_loss_is_newer() {
    let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
    sim.auto = Auto::NONE;
    sim.run(3 * S);
    let lost = channel.loses();
    let now = sim.now;
    sim.observe(lost);
    assert_eq!(sim.state_request_us(), now);
    sim.answer_state(Ok(()));
    sim.run(HOUR);
    still_waits(&sim, "it is locked");
}

/// A check has shown that the phone is not locked, and the next release fails all the same. That
/// failure has nothing to do with the lock, so the next start does not wait for the 30 s.
#[test]
fn after_an_unlock_the_pace_of_the_lock_is_over() {
    for is_report in [true, false] {
        let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
        sim.auto.connect = false;
        sim.run(3 * S);
        sim.locked = Some(false);
        if is_report {
            let report = unlocked(&sim, &mut channel);
            sim.send(report);
        } else {
            let lost = channel.loses();
            sim.observe(lost);
            sim.run(1_100 * MS);
        }
        assert_eq!(sim.releases(), 2, "report: {is_report}");
        sim.answer_release(Err(ErrorKind::Timeout));
        assert!(sim.reconnects(Subsystem::Control), "report: {is_report}");
        sim.run(600 * MS);
        assert_eq!(starts(&sim), 1, "report: {is_report}");
    }
}

// --- What goes first ----------------------------------------------------------------------------------

/// A stop, another target, a lost authorization and a retry end the wait, before the unlock and in
/// one turn with it, in both orders. None of them is followed by a release of the old request.
#[test]
fn the_user_and_the_authorization_go_first() {
    for what in ["stop", "target", "retry", "authorization"] {
        for order in ["alone", "before", "after"] {
            let context = format!("{what} {order}");
            let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
            let old = sim.release();
            sim.run(3 * S);
            sim.auto = Auto::NONE;
            let session_id = sim.session;
            let user = |event| Event::User { session_id, event };
            // One channel keeps its order.
            let early = (order == "before").then(|| unlocked(&sim, &mut channel));
            let first = match what {
                "stop" => user(UserEvent::Stop),
                "target" => user(UserEvent::SelectControl(other_target())),
                "retry" => user(UserEvent::RetryControl),
                _ => {
                    let lost = channel.says(BackendEventKind::AuthorizationLost, sim.now);
                    event(&sim, ControlEvent::Observed(Box::new(lost)))
                }
            };
            let report = early.unwrap_or_else(|| unlocked(&sim, &mut channel));
            sim.clear();
            let events = match order {
                "alone" => vec![first],
                "before" => vec![report, first],
                _ => vec![first, report],
            };
            sim.send_batch(events);
            let is_old = |effect: &Effect| {
                matches!(*effect, Effect::Release { control_epoch, cleanup_id, .. }
                    if (control_epoch, cleanup_id) == (old.0, old.1))
            };
            assert_eq!(sim.count(is_old), 0, "{context}");
            assert!(!sim.is_open(), "{context}");
            assert!(sim.state.release_owner().is_some(), "{context}");
            sim.auto = Auto::ALL;
            sim.run(5 * S);
            assert_eq!(sim.count(is_old), 0, "{context}");
            assert_eq!(starts(&sim), 0, "{context}: nothing by itself");
        }
    }
}

/// The phone is unlocked and locked again in one turn: nothing is tried, and the next unlock
/// counts.
#[test]
fn a_new_lock_takes_the_unlock_back() {
    let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
    sim.run(S);
    let report = unlocked(&sim, &mut channel);
    sim.now += 1;
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    let locked = event(&sim, ControlEvent::Observed(Box::new(locked)));
    sim.send_batch(vec![report, locked]);
    assert_eq!(sim.releases(), 1);
    still_waits(&sim, "locked again");
    sim.run(S);
    let report = unlocked(&sim, &mut channel);
    sim.send(report);
    assert_eq!(sim.releases(), 2);
}

/// An unlock from before the lock ends nothing. Neither do a day and a good check that says
/// nothing about a lock.
#[test]
fn nothing_but_an_unlock_ends_the_wait() {
    let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
    // The lock was reported 20 ms ago, and nothing else has said anything about it.
    sim.locked = None;
    let old = channel.says(BackendEventKind::DeviceUnlocked, sim.now - 20 * MS - 1);
    sim.observe(old);
    sim.run(24 * HOUR);
    assert_eq!((sim.releases(), starts(&sim)), (1, 0));
    assert!(sim.has(ClosingCause::DeviceLocked) && !sim.is_open());
    let report = unlocked(&sim, &mut channel);
    sim.send(report);
    assert_eq!(sim.releases(), 2);
}

/// The backend asked to wait for some time. The unlock comes earlier, and the release still waits
/// for that time. A longer time than anybody waits for is none to wait for (ADR-0026).
#[test]
fn the_release_respects_the_hint_of_the_backend() {
    for hint_ms in [5_000, 300_000, 300_001, u64::MAX] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative);
        let failed = sim.now;
        fail_with_hint(&mut sim, hint_ms);
        if hint_ms > 300_000 {
            let state = sim.view().control.state;
            assert_eq!(state, ControlState::Failed, "{hint_ms}: only the user");
            continue;
        }
        still_waits(&sim, "with a hint");
        sim.run(S);
        sim.locked = Some(false);
        let report = unlocked(&sim, &mut channel);
        sim.send(report);
        sim.run(failed + hint_ms * MS - 1 - sim.now);
        assert_eq!(sim.releases(), 1, "{hint_ms}: too early");
        sim.run(1);
        assert_eq!(sim.releases(), 2, "{hint_ms}");
    }
}

/// A phone that is unlocked and locked again and again, and never releases. The same connection
/// tries twice more, and then the budget of the reconnects counts.
#[test]
fn a_hostile_phone_gets_two_more_releases_on_one_connection() {
    let (mut sim, mut channel) = waiting(CoordinateMode::Relative);
    sim.auto.connect = false;
    for round in 1..=3 {
        sim.run(S);
        let report = unlocked(&sim, &mut channel);
        sim.send(report);
        assert_eq!(sim.releases(), 1 + round, "round {round}");
        sim.wait(MS);
        let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
        sim.observe(locked);
        sim.answer_release(Err(ErrorKind::Timeout));
        if sim.reconnects(Subsystem::Control) {
            assert_eq!(round, 2);
            return;
        }
        still_waits(&sim, &format!("round {round}"));
    }
    panic!("nothing limits it");
}

/// In doubt, a failed release starts nothing by itself (P1B2-P08-04). The lock changes nothing
/// about that, and nobody claims that control waits for the unlock.
#[test]
fn a_doubt_keeps_its_own_rules() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.clear();
    let sequence = sim.dispatch(None, key(true));
    sim.finish(sequence, mirrorbridge_contracts::Delivery::Unknown);
    let mut channel = Channel::new(&sim);
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = Some(true);
    sim.answer_release(Err(ErrorKind::Timeout));
    sim.run(60 * S);
    assert_eq!((sim.releases(), starts(&sim)), (1, 0));
    sim.locked = Some(false);
    let report = unlocked(&sim, &mut channel);
    sim.send(report);
    sim.run(60 * S);
    assert_eq!((sim.releases(), starts(&sim)), (1, 0));
    assert!(sim.state.doubt().is_some() && !sim.is_open());
}
