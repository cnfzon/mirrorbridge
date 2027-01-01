//! KI-42, CR-63 and ADR-0033: the end of an operation was reported, and the release after it
//! failed. The same connection repeats that release, at most twice, and only after new evidence.
//!
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CommandIdentity, ControlError, CoordinateMode, Delivery, ErrorKind,
    OperationIsolation,
};
use mirrorbridge_control::mock::{Answer, CommandScript, Fault, RemoteBehavior};
use mirrorbridge_control::{backend_events, EventSnapshot};
use mirrorbridge_orchestrator::{
    next_deadline, ClosingCause, ControlEvent, Effect, Event, Failure, Obstacle, Path, Report,
    Subsystem, UserEvent, Way, PATH_A_US,
};
use rig::{Mark, Method, Rig};
use support::{empty_snapshot, key, other_target, Auto, Sim, MS};

const S: u64 = 1_000 * MS;
const HOUR: u64 = 3_600 * S;
/// The errors that the same connection can get over.
const PASSING: [ErrorKind; 3] = [
    ErrorKind::Transient,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
];
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

// --- The actor and the mock --------------------------------------------------------------------

/// Nobody knows whether the key went down, and the first release has worked. The phone presses it
/// only after this time, and then it reports the end.
fn presses_late(after_us: u64) -> Rig {
    let first = CommandIdentity {
        session_id: support::SESSION,
        control_epoch: 1,
        sequence: 1,
    };
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.longest_operation = None;
        let late = CommandScript {
            remote: RemoteBehavior::ExecuteAfterUs(after_us),
            answer: Answer::AfterCompletion,
            ..CommandScript::default()
        };
        script.commands.insert(first, late);
    });
    rig.is_strict = true;
    rig.clear();
    rig.begin(None, key(true));
    rig.run(1_510 * MS);
    assert!(rig.state().doubt().is_some());
    assert_eq!((rig.phone().pressed(), releases(&rig)), (0, 1));
    rig
}

/// The next releases fail in this way, so many times.
fn releases_fail(rig: &Rig, kind: ErrorKind, count: usize) {
    let error = || Err(ControlError::not_sent(kind));
    let planned = (0..count).map(|_| (Method::Release, error()));
    rig.stage().planned.extend(planned);
}

fn releases(rig: &Rig) -> usize {
    rig.calls(Method::Release)
}

/// The original connection is still there, nothing was started and nothing was sent again.
fn is_untouched(rig: &Rig, context: &str) {
    let calls = [Method::Connect, Method::Disconnect].map(|method| rig.calls(method));
    assert_eq!(calls, [0, 0], "{context}");
    assert_eq!(rig.state().control_epoch(), Some(1), "{context}");
    let starts = rig.state().automatic_starts(Subsystem::Control);
    assert_eq!(starts, 0, "{context}");
    assert_eq!(rig.executions(), 1, "{context}: nothing is sent again");
}

/// The phone pressed the key late, and the release after the report fails once. The next good
/// heartbeat shows that the connection works, so the same request gets its next attempt. Only a
/// check after it ends the doubt.
#[test]
fn a_late_key_is_released_after_one_failure() {
    for kind in PASSING {
        let mut rig = presses_late(4 * S);
        releases_fail(&rig, kind, 1);
        while releases(&rig) < 2 {
            rig.run(10 * MS);
        }
        rig.run(20 * MS);
        assert_eq!(rig.phone().pressed(), 1, "{kind:?}: pressed late");
        assert!(rig.state().doubt().is_some(), "{kind:?}");
        rig.run(1_100 * MS);
        assert_eq!(releases(&rig), 3, "{kind:?}");
        assert_eq!(rig.phone().pressed(), 0, "{kind:?}");
        let state = rig.state();
        assert!(state.doubt().is_none(), "{kind:?}: {:?}", state.recovery());
        assert_eq!(state.release_owner(), None, "{kind:?}");
        let released = rig.times(|m| m == Method::Release, Mark::Returned);
        let checked = rig.times(|m| m == Method::Health, Mark::Called);
        assert!(released.last() <= checked.last(), "{kind:?}: a check last");
        is_untouched(&rig, "after the repetition");
        rig.confirm();
        rig.frame();
        rig.run(100 * MS);
        assert!(
            rig.is_open(),
            "{kind:?}: {:?}",
            rig.state().closing_causes()
        );
        rig.check();
        rig.check_replay();
    }
}

/// The phone is locked and refuses the release. Nothing is repeated before the unlock, and the
/// unlock is enough.
#[test]
fn the_unlock_brings_the_release_back() {
    for locked_us in [5 * S, HOUR] {
        let mut rig = presses_late(4 * S);
        rig.run(S);
        rig.fault(Fault::DeviceLocked);
        releases_fail(&rig, ErrorKind::DeviceLocked, 1);
        rig.run(locked_us);
        assert_eq!(releases(&rig), 2, "one after the report, and no other one");
        assert!(rig.state().doubt().is_some());
        is_untouched(&rig, "locked");
        rig.fault(Fault::DeviceUnlocked);
        rig.run(1_200 * MS);
        assert_eq!((releases(&rig), rig.phone().pressed()), (3, 0));
        assert!(rig.state().doubt().is_none());
        is_untouched(&rig, "unlocked");
        rig.check();
        rig.check_replay();
    }
}

/// A release that always fails is tried twice more. Then an hour passes, and nothing is called but
/// the heartbeat. What is owed stays owed, and the doubt stays.
#[test]
fn a_lasting_failure_is_tried_twice_more_and_never_again() {
    for kind in PASSING {
        let mut rig = presses_late(4 * S);
        if kind == ErrorKind::Timeout {
            rig.stage().stuck.release = true;
        } else {
            releases_fail(&rig, kind, 99);
        }
        rig.run(30 * S);
        assert_eq!(releases(&rig), 4, "{kind:?}: one, and two more");
        rig.run(HOUR);
        assert_eq!(releases(&rig), 4, "{kind:?}: an hour later");
        let state = rig.state();
        assert!(state.doubt().is_some() && !rig.is_open(), "{kind:?}");
        assert!(rig.has(ClosingCause::ReleasePending), "{kind:?}");
        assert!(rig.calls(Method::Health) > 3_000, "{kind:?}: it goes on");
        is_untouched(&rig, "an hour later");
        rig.check();
        rig.check_replay();
    }
}

// --- The reducer alone ---------------------------------------------------------------------------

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

/// The channel of the connection of now. It counts on.
struct Channel {
    sender: mirrorbridge_control::BackendEventSender,
    receiver: mirrorbridge_control::BackendEventReceiver,
}

impl Channel {
    fn says(&mut self, kind: BackendEventKind, at_us: u64) -> EventSnapshot {
        self.sender.send(kind, at_us);
        self.receiver.read()
    }

    fn loses(&mut self) -> EventSnapshot {
        self.sender.report_lost(1);
        self.receiver.read()
    }
}

/// A command is in doubt, and its first release has worked.
fn doubtful(mode: CoordinateMode, change: impl FnOnce(&mut Sim)) -> (Sim, Channel, u64) {
    let mut sim = Sim::active_with(mode, change);
    let sequence = sim.lose_a_command();
    sim.run(200 * MS);
    let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
    sim.auto.release = false;
    sim.clear();
    (sim, Channel { sender, receiver }, sequence)
}

/// The end was reported, and the release after it runs.
fn releasing(mode: CoordinateMode, change: impl FnOnce(&mut Sim)) -> (Sim, Channel) {
    let (mut sim, mut channel, command_sequence) = doubtful(mode, change);
    let end = channel.says(
        BackendEventKind::OperationEnded { command_sequence },
        sim.now,
    );
    sim.observe(end);
    assert_eq!(sim.releases(), 1);
    (sim, channel)
}

/// That release has failed.
fn owing(mode: CoordinateMode) -> (Sim, Channel) {
    let (mut sim, channel) = releasing(mode, |_| {});
    sim.wait(20 * MS);
    sim.answer_release(Err(ErrorKind::Transient));
    still_owes(&sim, 1, "at once");
    (sim, channel)
}

fn checks(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::ReadState { .. }))
}

fn ended(sim: &Sim) -> Vec<Path> {
    let paths = sim.log.iter().filter_map(|(_, effect)| match effect {
        Effect::Report(Report::DoubtEnded(path)) => Some(*path),
        _ => None,
    });
    paths.collect()
}

/// Nothing has ended, and nobody gave the connection up.
fn still_owes(sim: &Sim, releases: usize, context: &str) {
    assert_eq!(sim.releases(), releases, "{context}");
    assert!(sim.state.doubt().is_some(), "{context}");
    assert!(sim.has(ClosingCause::ReleasePending), "{context}");
    assert!(!sim.is_open(), "{context}");
    let gave_up = |e: &Effect| matches!(e, Effect::Disconnect { .. } | Effect::Connect { .. });
    assert_eq!(sim.count(gave_up), 0, "{context}");
    assert!(!sim.reconnects(Subsystem::Control), "{context}");
}

/// The next good check after this one, whether it is a heartbeat or a proof.
fn next_check(sim: &mut Sim) {
    let before = checks(sim);
    while checks(sim) == before {
        sim.run(50 * MS);
    }
}

/// The request keeps its number and its connection, and the attempt goes up by one. The doubt
/// ends with the check after the release and not before.
#[test]
fn one_heartbeat_allows_one_attempt_of_the_same_request() {
    for mode in MODES {
        let (mut sim, _channel) = owing(mode);
        let (epoch, id, attempt) = sim.release();
        next_check(&mut sim);
        assert_eq!(sim.releases(), 2, "{mode:?}");
        assert_eq!(sim.release(), (epoch, id, attempt + 1), "{mode:?}");
        assert!(ended(&sim).is_empty(), "{mode:?}: the release still runs");
        sim.wait(20 * MS);
        sim.auto.read_state = false;
        sim.answer_release(Ok(()));
        assert!(ended(&sim).is_empty(), "{mode:?}: a check has to follow");
        sim.answer_state(Ok(()));
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{mode:?}");
        sim.auto = Auto::ALL;
        sim.frame();
        sim.run(300 * MS);
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
        assert!(sim.sent.is_empty(), "{mode:?}: nothing is sent again");
    }
}

/// Time alone, half an answer, one that fails and one that is not from its time allow nothing.
#[test]
fn only_a_good_check_counts() {
    let (mut sim, _channel) = owing(CoordinateMode::Relative);
    next_check(&mut sim);
    sim.answer_release(Err(ErrorKind::Transient));
    // The check that the report asked for has ended, so the next ones are heartbeats.
    sim.auto.read_state = false;
    sim.run(900 * MS);
    still_owes(&sim, 2, "time");
    next_check(&mut sim);
    still_owes(&sim, 2, "no answer yet");
    let (began_us, request_id) = sim.last_state_request();
    let reading = sim.state_reading();
    sim.control(ControlEvent::HealthChecked {
        request_id,
        began_us,
        health: reading.health,
        capability_revision: reading.capabilities.capability_revision,
    });
    still_owes(&sim, 2, "half an answer");
    sim.answer_state(Err(ErrorKind::Transient));
    still_owes(&sim, 2, "a check that fails");
    next_check(&mut sim);
    let (began_us, request_id) = sim.last_state_request();
    let mut old = sim.state_reading();
    old.health.observed_us = began_us - 1;
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result: Ok(Box::new(old)),
    });
    still_owes(&sim, 2, "from another time");
    next_check(&mut sim);
    sim.answer_state(Ok(()));
    still_owes(&sim, 3, "a good one");
}

/// The backend asked to wait, and a heartbeat still runs when the next attempt begins. That one
/// fails as well. The heartbeat began before, so its answer is no evidence for a third one.
#[test]
fn a_check_from_before_the_failure_does_not_count() {
    for is_later in [false, true] {
        let (mut sim, _channel) = releasing(CoordinateMode::Relative, |_| {});
        fail_with_hint(&mut sim, 1_500);
        next_check(&mut sim);
        sim.auto.read_state = false;
        let allowed = sim.now;
        still_owes(&sim, 1, "allowed, but too early");
        while sim.releases() < 2 {
            sim.run(50 * MS);
            assert!(sim.now < allowed + 1_500 * MS);
        }
        let (began_us, _) = sim.last_state_request();
        assert!(began_us > allowed - 50 * MS, "another check runs");
        sim.answer_release(Err(ErrorKind::Transient));
        assert!(began_us < sim.now);
        if is_later {
            sim.auto.read_state = true;
            sim.answer_state(Err(ErrorKind::Transient));
            next_check(&mut sim);
            still_owes(&sim, 3, "a later one");
        } else {
            sim.answer_state(Ok(()));
            still_owes(&sim, 2, "an older one");
        }
    }
}

/// Two more attempts, whatever allows them. After that, no evidence starts a third one.
#[test]
fn two_repetitions_and_no_more() {
    for is_lock in [false, true] {
        let (mut sim, mut channel) = owing(CoordinateMode::Relative);
        for round in 1..=4_usize {
            if is_lock {
                sim.wait(MS);
                let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
                sim.observe(locked);
                sim.wait(MS);
                let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
                sim.observe(unlocked);
            }
            // Without an unlock, the next heartbeat.
            sim.run(1_100 * MS);
            let expected = 1 + round.min(2);
            still_owes(&sim, expected, &format!("round {round}, lock: {is_lock}"));
            if round <= 2 {
                sim.answer_release(Err(ErrorKind::Transient));
            }
        }
        sim.run(60 * S);
        still_owes(&sim, 3, "a minute later");
    }
}

/// The same report again and again, and several in one turn with a heartbeat, start one attempt.
/// Nothing starts while it runs.
#[test]
fn repeated_evidence_counts_once() {
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = Some(true);
    sim.answer_release(Err(ErrorKind::DeviceLocked));
    sim.run(3 * S);
    still_owes(&sim, 1, "locked");
    sim.locked = Some(false);
    let (session_id, control_epoch) = (sim.session, sim.control_epoch());
    let events = (0..3).map(|_| {
        let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
        Event::Control {
            session_id,
            control_epoch,
            event: ControlEvent::Observed(Box::new(unlocked)),
        }
    });
    let events = events.collect();
    sim.send_batch(events);
    still_owes(&sim, 2, "three reports in one turn");
    for _ in 0..5 {
        sim.run(700 * MS);
        let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
        sim.observe(unlocked);
        still_owes(&sim, 2, "the attempt runs");
    }
    sim.answer_release(Ok(()));
    sim.run(200 * MS);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
    assert_eq!(sim.releases(), 2);
}

/// A phone that is locked when the release fails: only its unlock counts, and no heartbeat.
#[test]
fn a_locked_phone_is_left_alone() {
    for kind in [
        ErrorKind::DeviceLocked,
        ErrorKind::Transient,
        ErrorKind::Timeout,
    ] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
        let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
        sim.observe(locked);
        sim.locked = Some(true);
        sim.answer_release(Err(kind));
        sim.run(60 * S);
        still_owes(&sim, 1, "locked");
        let locked = Some(Way::Unavailable(Obstacle::Locked));
        assert_eq!(sim.ways(), (locked, None), "{kind:?}");
        sim.locked = Some(false);
        let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
        sim.observe(unlocked);
        still_owes(&sim, 2, "unlocked");
        sim.answer_release(Ok(()));
        sim.run(200 * MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{kind:?}");
    }
}

/// The unlock may be among lost events, or it came while the refused release ran. Then a check
/// that has to prove it decides.
#[test]
fn an_unlock_that_nobody_reports_later_is_found_by_a_check() {
    for how in ["lost", "crossed"] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
        if how == "crossed" {
            sim.wait(10 * MS);
            let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
            sim.observe(unlocked);
            sim.wait(10 * MS);
            let began_us = sim.now - 20 * MS;
            fail(&mut sim, ErrorKind::DeviceLocked, began_us);
        } else {
            let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
            sim.observe(locked);
            sim.locked = Some(true);
            sim.answer_release(Err(ErrorKind::DeviceLocked));
            sim.run(5 * S);
            still_owes(&sim, 1, how);
            sim.locked = Some(false);
            let lost = channel.loses();
            sim.observe(lost);
        }
        sim.run(1_100 * MS);
        still_owes(&sim, 2, how);
        sim.answer_release(Ok(()));
        sim.run(200 * MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{how}");
    }
}

/// The repetition is refused, and an unlock crossed it. Nobody reports that unlock again, so the
/// next good check allows the last attempt.
#[test]
fn an_unlock_that_crossed_the_repetition_is_found_by_a_check() {
    let (mut sim, mut channel) = owing(CoordinateMode::Relative);
    next_check(&mut sim);
    still_owes(&sim, 2, "the repetition");
    let began_us = sim.now;
    sim.wait(10 * MS);
    let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
    sim.observe(unlocked);
    sim.wait(10 * MS);
    fail(&mut sim, ErrorKind::DeviceLocked, began_us);
    sim.run(1_100 * MS);
    still_owes(&sim, 3, "a check said that it is not locked");
}

/// The same with a backend whose health reports never say whether the phone is locked. Nobody can tell
/// which of the two was newer, and a lock ends only with a proof (ADR-0018). So everything stays as it
/// is, until an unlock is reported that is certainly newer.
#[test]
fn an_unlock_that_crossed_the_refusal_is_not_enough_if_no_check_can_tell() {
    for is_first in [true, false] {
        let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
        sim.locked = None;
        let began_us = sim.now;
        sim.wait(10 * MS);
        let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
        sim.wait(10 * MS);
        if is_first {
            sim.observe(unlocked);
            fail(&mut sim, ErrorKind::DeviceLocked, began_us);
        } else {
            fail(&mut sim, ErrorKind::DeviceLocked, began_us);
            sim.observe(unlocked);
        }
        sim.run(HOUR);
        still_owes(&sim, 1, "nobody knows");
        assert!(sim.has(ClosingCause::DeviceLocked));
        let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
        sim.observe(locked);
        sim.wait(MS);
        let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
        sim.observe(unlocked);
        still_owes(&sim, 2, "a new unlock");
        sim.answer_release(Ok(()));
        sim.run(200 * MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd]);
    }
}

/// Events go on missing, and no check can answer in between. Without a doubt, the connection would be
/// given up after a while (ADR-0031). This one stays, because no other one could complete path A.
#[test]
fn losses_without_an_end_keep_the_original_connection() {
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = Some(true);
    sim.answer_release(Err(ErrorKind::Timeout));
    sim.auto.read_state = false;
    for _ in 0..100 {
        sim.run(400 * MS);
        let lost = channel.loses();
        sim.observe(lost);
        still_owes(&sim, 1, "a loss");
    }
}

/// No other connection could complete path A. So a heartbeat that fails after the refusal ends this
/// one only if two more do so in a row, like any other (ADR-0016).
#[test]
fn a_heartbeat_after_the_refusal_proves_nothing() {
    for kind in [ErrorKind::DeviceLocked, ErrorKind::Transient] {
        let (mut sim, _channel) = owing(CoordinateMode::Relative);
        next_check(&mut sim);
        still_owes(&sim, 2, "the repetition");
        sim.auto.read_state = false;
        sim.answer_release(Err(kind));
        for failures in 1..=2 {
            next_check(&mut sim);
            sim.answer_state(Err(ErrorKind::Transient));
            still_owes(&sim, 2, &format!("{kind:?}: {failures} failures"));
        }
        next_check(&mut sim);
        sim.answer_state(Err(ErrorKind::Transient));
        let has_ended = sim.count(|e| matches!(e, Effect::Disconnect { .. })) == 1;
        assert!(has_ended, "{kind:?}: three in a row");
    }
}

/// The phone is unlocked, no event is missing, and the backend never says so. Its health reports do.
#[test]
fn a_heartbeat_can_say_that_it_is_not_locked_any_more() {
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = Some(true);
    sim.answer_release(Err(ErrorKind::DeviceLocked));
    sim.run(3 * S);
    still_owes(&sim, 1, "locked");
    sim.locked = Some(false);
    sim.run(1_100 * MS);
    still_owes(&sim, 2, "a check said that it is not locked");
}

/// Events are lost while the phone is locked, and no check can tell how it is now. No other
/// connection could complete path A, so this one stays. It repeats nothing until a check can tell.
#[test]
fn the_original_connection_stays_if_no_check_can_tell() {
    let (mut sim, mut channel) = releasing(CoordinateMode::Relative, |_| {});
    let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(locked);
    sim.locked = None;
    sim.answer_release(Err(ErrorKind::DeviceLocked));
    sim.run(3 * S);
    let lost = channel.loses();
    sim.observe(lost);
    sim.run(HOUR);
    still_owes(&sim, 1, "an hour later");
    sim.locked = Some(false);
    sim.run(1_100 * MS);
    still_owes(&sim, 2, "now a check can tell");
}

/// The phone was not locked, and the backend says that it was unlocked. That ends nothing, so it
/// is no reason to try again. The next heartbeat is one.
#[test]
fn an_unlock_without_a_lock_is_no_evidence() {
    let (mut sim, mut channel) = owing(CoordinateMode::Relative);
    for _ in 0..3 {
        sim.wait(MS);
        let unlocked = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
        sim.observe(unlocked);
        still_owes(&sim, 1, "a report alone");
    }
    next_check(&mut sim);
    still_owes(&sim, 2, "the heartbeat");
}

/// Any other error says more than "not now". It is settled like without a doubt, and the original
/// connection never calls that release again.
#[test]
fn no_other_error_is_repeated() {
    for kind in support::ERROR_KINDS {
        if PASSING.contains(&kind) || kind == ErrorKind::DeviceLocked {
            continue;
        }
        let (mut sim, _channel) = releasing(CoordinateMode::Relative, |_| {});
        let epoch = sim.control_epoch();
        sim.answer_release(Err(kind));
        sim.run(60 * S);
        let is_here = |e: &Effect| matches!(*e, Effect::Release { control_epoch, .. } if control_epoch == epoch);
        assert_eq!(sim.count(is_here), 1, "{kind:?}");
        assert!(ended(&sim).is_empty(), "{kind:?}");
        assert!(sim.state.doubt().is_some(), "{kind:?}");
    }
}

/// The backend can ask to wait. Evidence does not make that shorter. Nobody waits longer than five
/// minutes.
#[test]
fn the_hint_of_the_backend_counts() {
    for (hint_ms, waits) in [(5_000, true), (300_000, true), (300_001, false)] {
        let (mut sim, _channel) = releasing(CoordinateMode::Relative, |_| {});
        let failed = sim.now;
        fail_with_hint(&mut sim, hint_ms);
        sim.run(hint_ms * MS - 1);
        still_owes(&sim, 1, "before the time");
        if waits {
            assert_eq!(next_deadline(&sim.state), Some(failed + hint_ms * MS));
        }
        sim.run(1);
        still_owes(&sim, 1 + usize::from(waits), "at the time");
        sim.run(10 * S);
        still_owes(&sim, 1 + usize::from(waits), "later");
    }
}

/// Without a valid report of the end, a failed release starts nothing (P1B2-P08-04).
#[test]
fn without_a_valid_report_nothing_is_repeated() {
    for how in ["none", "other", "lost"] {
        let (mut sim, mut channel, sequence) = doubtful(CoordinateMode::Relative, |_| {});
        // The user has to be asked before anything else is released.
        sim.clear();
        match how {
            "other" => {
                let end = BackendEventKind::OperationEnded {
                    command_sequence: sequence + 1,
                };
                let end = channel.says(end, sim.now);
                sim.observe(end);
            }
            "lost" => {
                let end = BackendEventKind::OperationEnded {
                    command_sequence: sequence,
                };
                channel.sender.send(end, sim.now);
                channel.sender.report_lost(1);
                let lost = channel.receiver.read();
                sim.observe(lost);
            }
            _ => {}
        }
        if sim.releases() > 0 {
            sim.answer_release(Err(ErrorKind::Transient));
        }
        let before = sim.releases();
        sim.run(60 * S);
        assert_eq!(sim.releases(), before, "{how}");
        assert!(sim.state.doubt().is_some(), "{how}");
    }
    // The first release fails, and no end is reported at all.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.clear();
    sim.lose_a_command();
    sim.answer_release(Err(ErrorKind::Transient));
    sim.run(HOUR);
    still_owes(&sim, 1, "no report");
}

/// The same as [`releasing`], but the first release had not ended when the end was reported. So
/// it does not count, and the key may still be down.
fn releasing_for_the_first_time() -> (Sim, Channel) {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
    let mut channel = Channel { sender, receiver };
    sim.auto.release = false;
    sim.clear();
    let command_sequence = sim.lose_a_command();
    sim.wait(5 * MS);
    let end = channel.says(
        BackendEventKind::OperationEnded { command_sequence },
        sim.now,
    );
    sim.observe(end);
    assert_eq!(sim.releases(), 1, "the first one runs");
    sim.answer_release(Ok(()));
    assert_eq!(sim.releases(), 2);
    assert!(sim.state.release_owner().is_some());
    (sim, channel)
}

/// A stop, another target, a retry, a lost authorization, a loss of the link and a final error end
/// the automatic way. Evidence that comes later, or in the same turn, starts nothing on the old
/// connection, and what is owed is still owed.
#[test]
fn whatever_goes_first_ends_the_repetitions() {
    for what in ["stop", "target", "retry", "authorization", "gone", "silent"] {
        for is_together in [false, true] {
            let context = format!("{what}, together: {is_together}");
            let (mut sim, mut channel) = releasing_for_the_first_time();
            let locked = channel.says(BackendEventKind::DeviceLocked, sim.now);
            sim.observe(locked);
            sim.locked = Some(true);
            sim.answer_release(Err(ErrorKind::DeviceLocked));
            sim.run(3 * S);
            still_owes(&sim, 2, &context);
            sim.auto = Auto::NONE;
            let (session_id, control_epoch) = (sim.session, sim.control_epoch());
            let (_, request, _) = sim.release();
            let user = |event| Event::User { session_id, event };
            let control = |event| Event::Control {
                session_id,
                control_epoch,
                event,
            };
            let mut unlocked = || {
                let report = channel.says(BackendEventKind::DeviceUnlocked, sim.now);
                control(ControlEvent::Observed(Box::new(report)))
            };
            let report = unlocked();
            let first = match what {
                "stop" => user(UserEvent::Stop),
                "target" => user(UserEvent::SelectControl(other_target())),
                "retry" => user(UserEvent::RetryControl),
                "silent" => control(ControlEvent::Observed(Box::new(EventSnapshot {
                    closed: true,
                    ..empty_snapshot()
                }))),
                _ => {
                    let kind = if what == "gone" {
                        BackendEventKind::Disconnected
                    } else {
                        BackendEventKind::AuthorizationLost
                    };
                    let snapshot = channel.says(kind, sim.now);
                    control(ControlEvent::Observed(Box::new(snapshot)))
                }
            };
            if is_together {
                sim.send_batch(vec![report, first]);
            } else {
                sim.send(first);
                sim.send(report);
            }
            sim.wait(20 * S);
            let again = |effect: &Effect| matches!(effect, Effect::Release { cleanup_id, attempt, .. } if *cleanup_id == request && *attempt > 2);
            assert_eq!(sim.count(again), 0, "{context}");
            assert!(
                sim.releases() <= 2 + usize::from(what == "stop"),
                "{context}"
            );
            assert!(ended(&sim).is_empty(), "{context}");
            assert!(sim.state.doubt().is_some(), "{context}");
            assert!(sim.state.release_owner().is_some(), "{context}");
        }
    }
}

/// Every release fails for this time.
fn run_failing(sim: &mut Sim, for_us: u64) {
    let end_us = sim.now + for_us;
    let mut answered = sim.releases();
    while sim.now < end_us {
        sim.run(10 * MS);
        if sim.releases() > answered {
            answered = sim.releases();
            sim.answer_release(Err(ErrorKind::Transient));
        }
    }
}

/// With a proven isolation, the new connection of path B is still the way out after two seconds.
/// Until then, the original connection tries.
#[test]
fn path_b_is_not_held_back() {
    let (mut sim, _channel) = releasing(CoordinateMode::Relative, |sim| {
        sim.isolation = OperationIsolation::Verified;
    });
    // The doubt began a little earlier.
    let end_us = sim.now + PATH_A_US;
    sim.answer_release(Err(ErrorKind::Transient));
    run_failing(&mut sim, S + 200 * MS);
    still_owes(&sim, 2, "the original connection tries");
    while sim.connects() == 0 {
        assert!(sim.now < end_us + S, "path B begins");
        run_failing(&mut sim, 10 * MS);
    }
    sim.auto.release = true;
    sim.run(2 * S);
    assert_eq!(ended(&sim), [Path::Isolation]);
}

/// A release that works gives the two repetitions back.
#[test]
fn the_count_ends_with_a_release_that_works() {
    let (mut sim, mut channel) = owing(CoordinateMode::Relative);
    for round in 1..=3 {
        next_check(&mut sim);
        sim.answer_release(Err(ErrorKind::Transient));
        next_check(&mut sim);
        assert_eq!(sim.releases(), 3, "round {round}");
        sim.answer_release(Ok(()));
        sim.run(200 * MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "round {round}");
        assert!(sim.is_open(), "{:?}", sim.causes());
        sim.auto.release = true;
        let command_sequence = sim.lose_a_command();
        sim.run(200 * MS);
        sim.auto.release = false;
        sim.clear();
        let end = channel.says(
            BackendEventKind::OperationEnded { command_sequence },
            sim.now,
        );
        sim.observe(end);
        sim.answer_release(Err(ErrorKind::Transient));
        still_owes(&sim, 1, "another operation");
    }
}

// --- Other evidence --------------------------------------------------------------------------

/// "The end can still be reported" and "the end was reported, and its release is missing" are two
/// things. The first one keeps its meaning.
#[test]
fn the_state_says_that_only_the_release_is_missing() {
    let status = |sim: &Sim| {
        let status = sim.state.recovery().expect("a doubt");
        (status.hears_end, status.awaits_release_after_end)
    };
    let (mut sim, mut channel, command_sequence) = doubtful(CoordinateMode::Relative, |_| {});
    assert_eq!(status(&sim), (true, false), "the end can come");
    let end = BackendEventKind::OperationEnded { command_sequence };
    let end = channel.says(end, sim.now);
    sim.observe(end);
    assert_eq!(status(&sim), (false, true), "the release runs");
    for left in [true, true, false] {
        sim.answer_release(Err(ErrorKind::Transient));
        assert_eq!(status(&sim), (false, true), "it failed");
        let way = sim.ways().0.expect("a doubt");
        if left {
            assert_eq!(way, Way::InProgress(Path::ReportedEnd));
            next_check(&mut sim);
            assert_eq!(status(&sim), (false, true), "the next one runs");
        } else {
            assert_eq!(way, Way::Unavailable(Obstacle::WaitsForEnd));
        }
    }
    sim.run(2 * S);
    assert_eq!(status(&sim), (false, true), "its attempts are used up");
    let way = sim.ways().0.expect("a doubt");
    assert_eq!(way, Way::Unavailable(Obstacle::LimitUnknown));
    // The link is lost, so the report helps nobody any more.
    let disconnected = channel.says(BackendEventKind::Disconnected, sim.now);
    sim.observe(disconnected);
    assert_eq!(status(&sim), (false, false), "another connection");

    let (mut sim, _channel) = releasing(CoordinateMode::Relative, |_| {});
    sim.auto.read_state = false;
    sim.answer_release(Ok(()));
    assert_eq!(status(&sim), (false, false), "only the check is missing");
    assert_eq!(sim.ways().0, Some(Way::InProgress(Path::ReportedEnd)));
}

/// The view says whether the next attempt comes by itself. While the backend wants to wait, it
/// does not, and nobody claims that something is in progress.
#[test]
fn the_ways_tell_a_repetition_from_a_wait() {
    let soon = (
        Some(Way::InProgress(Path::ReportedEnd)),
        Some(Way::InProgress(Path::Release)),
    );
    let (mut sim, _channel) = releasing_for_the_first_time();
    assert_eq!(sim.ways(), soon, "it runs");
    sim.answer_release(Err(ErrorKind::Transient));
    assert_eq!(sim.ways(), soon, "it waits for the next check");

    let (mut sim, _channel) = releasing_for_the_first_time();
    fail_with_hint(&mut sim, 5_000);
    for _ in 0..4 {
        let (doubt, obligation) = sim.ways();
        assert_eq!(doubt, Some(Way::Unavailable(Obstacle::WaitsForEnd)));
        let is_waiting = matches!(obligation, Some(Way::Unavailable(_)));
        assert!(is_waiting, "{obligation:?}");
        sim.run(300 * MS);
    }
    let later = Some(Way::Unavailable(Obstacle::ReleaseFailed));
    assert_eq!(sim.ways().1, later, "the backend wants to wait");
    sim.run(3_799 * MS);
    assert_eq!((sim.releases(), sim.ways().1), (2, later));
    sim.run(MS);
    assert_eq!((sim.releases(), sim.ways()), (3, soon), "the time is over");
}

/// The end was reported, and the backend asked to wait for a long time. The user says earlier that
/// the operation is over. Their release replaces the one that waits, so nothing comes at the old
/// time, whatever becomes of the new one.
#[test]
fn the_user_can_be_faster_than_the_hint() {
    for result in [Ok(()), Err(ErrorKind::Internal)] {
        let (mut sim, _channel) = releasing(CoordinateMode::Relative, |sim| {
            sim.longest_us = Some(5 * S);
        });
        let failed = sim.now;
        fail_with_hint(&mut sim, 100_000);
        sim.run(10 * S);
        still_owes(&sim, 1, "the backend wants to wait");
        let (_, waiting, _) = sim.release();
        assert!(sim.question().is_some(), "the user can be faster");
        sim.confirm_recovery();
        let (epoch, request, attempt) = sim.release();
        assert!(request != waiting && attempt == 1);
        // It hangs until after the old time, and that time wakes nobody.
        sim.auto = Auto::NONE;
        sim.wait(failed + 100 * S - sim.now);
        let next = next_deadline(&sim.state);
        assert!(next.is_none_or(|at_us| at_us > sim.now), "{next:?}");
        assert_eq!(sim.releases(), 2);
        sim.auto = Auto::ALL;
        sim.auto.release = false;
        sim.answer_release(result);
        sim.run(30 * S);
        let is_old = |e: &Effect| {
            matches!(*e, Effect::Release { control_epoch, cleanup_id, attempt, .. }
            if control_epoch == epoch && (cleanup_id == waiting || attempt > 1))
        };
        assert_eq!(sim.count(is_old), 1, "{result:?}: only the one that failed");
        // The report is the better evidence, and a release after it has worked too.
        let is_over = ended(&sim) == [Path::ReportedEnd];
        assert_eq!(is_over, result.is_ok(), "{result:?}: {:?}", ended(&sim));
    }
}

/// The release of the user fails in a way that passes. The end was reported, so the connection
/// repeats this one, and both reasons together still allow only two repetitions.
#[test]
fn the_release_of_the_user_takes_what_is_left() {
    for used in [0, 1] {
        let (mut sim, _channel) = releasing(CoordinateMode::Relative, |sim| {
            sim.longest_us = Some(5 * S);
        });
        for _ in 0..used {
            sim.answer_release(Err(ErrorKind::Transient));
            next_check(&mut sim);
        }
        fail_with_hint(&mut sim, 100_000);
        sim.run(10 * S);
        assert!(sim.question().is_some(), "{used}");
        sim.confirm_recovery();
        let (_, request, _) = sim.release();
        let mut attempts = 1;
        for _ in 0..5 {
            let before = sim.releases();
            sim.answer_release(Err(ErrorKind::Transient));
            sim.run(1_100 * MS);
            if sim.releases() == before {
                break;
            }
            attempts += 1;
            assert_eq!(sim.release().1, request, "{used}: the same request");
        }
        assert_eq!(attempts, 3 - used, "{used}");
    }
}

/// The user said that the operation is over, and the release for that failed. That is no report of
/// the backend, so nothing is repeated, and the user is asked again.
#[test]
fn what_the_user_says_is_no_reported_end() {
    let (mut sim, _channel, _) = doubtful(CoordinateMode::Relative, |sim| {
        sim.longest_us = Some(5 * S);
    });
    sim.run(6 * S);
    let first = sim.question().expect("a question");
    sim.confirm_recovery();
    assert_eq!(sim.releases(), 1);
    sim.answer_release(Err(ErrorKind::Transient));
    sim.run(30 * S);
    still_owes(&sim, 1, "no report");
    let second = sim.question().expect("another question");
    assert_ne!(first.request_id(), second.request_id());
    assert!(ended(&sim).is_empty());
}

/// A late result of the command changes nothing, and the old command is not sent again.
#[test]
fn a_late_result_changes_nothing() {
    let (mut sim, _channel) = owing(CoordinateMode::Relative);
    let sent = sim.sent.len();
    sim.control(ControlEvent::CommandFinished {
        sequence: sim.sequence,
        delivery: Delivery::BackendAcknowledged,
        error: None,
        longest_us: None,
    });
    still_owes(&sim, 1, "a late result");
    next_check(&mut sim);
    still_owes(&sim, 2, "the heartbeat");
    assert_eq!(sim.sent.len(), sent);
}
