//! The three ways out of a doubt and the end of a pending release, on the reducer alone
//! (ADR-0004 point 5, ADR-0012, ADR-0013 and ADR-0028).
//!
//! `Sim` checks every transition here against its own books (`support/ledger.rs`). The same
//! contracts with the real actor and the mock are in `actor_recovery.rs`.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, CommandIdentity, ControlState, CoordinateMode, Delivery,
    ErrorKind, OperationIsolation, Orientation, RecoveryReason, SessionLifecycle, SessionState,
    StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    next_deadline, AskedOperation, AskedRelease, ClosingCause, CommandOutcome, ControlEvent,
    ControlTarget, DeviceHandle, Effect, Event, Obstacle, Path, PipelineHealth,
    RecoveryConfirmation, RecoveryQuestion, Refusal, ReleaseOwner, Report, SameDeviceProof,
    StateReading, Statements, StreamEvent, Subsystem, TargetConfirmation, TestCounter, UiEvent,
    UserEvent, Way, PATH_A_US,
};
use support::{
    button, connect_failed, empty_snapshot, key, motion, other_target, scroll, second_target, tap,
    target, Auto, Sim, MS, NO, SESSION, YES,
};

const HOUR: u64 = 3_600_000 * MS;
/// What the backend of these tests declares for every command.
const LIMIT: u64 = 5_000 * MS;
const VERIFIED: OperationIsolation = OperationIsolation::Verified;
const NOT_GUARANTEED: OperationIsolation = OperationIsolation::NotGuaranteed;

/// Input is open, and the backend declares a limit.
fn ready(change: impl FnOnce(&mut Sim)) -> Sim {
    Sim::active_with(CoordinateMode::Relative, |sim| {
        sim.longest_us = Some(LIMIT);
        change(sim);
    })
}

/// A key has gone down, and nobody knows whether it did. The first release has worked. Returns
/// the command and the moment when its result became unknown.
fn doubtful(change: impl FnOnce(&mut Sim)) -> (Sim, CommandIdentity, u64) {
    let mut sim = ready(change);
    let sequence = sim.lose_a_command();
    let command = CommandIdentity {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        sequence,
    };
    let since_us = sim.now;
    assert_eq!(sim.state.doubt().expect("a doubt").command(), command);
    assert!(!sim.is_open());
    (sim, command, since_us)
}

/// The user is asked about the operation.
fn asked(change: impl FnOnce(&mut Sim)) -> (Sim, RecoveryQuestion) {
    let (mut sim, ..) = doubtful(change);
    sim.run(LIMIT);
    let question = sim.question().expect("the limit has passed");
    assert!(question.operation().is_some() && question.release().is_none());
    (sim, question)
}

/// The user chooses another target, and the old backend cannot release what it pressed. The new
/// one can clean up.
fn leave(sim: &mut Sim, second: ControlTarget) -> ReleaseOwner {
    let old = sim.control_epoch();
    sim.auto.release = false;
    sim.user(UserEvent::SelectControl(second));
    let owner = sim.state.release_owner().expect("it pressed something");
    if sim.control_epoch() == old {
        sim.answer_release(Err(ErrorKind::Timeout));
    }
    sim.auto.release = true;
    sim.answer_release(Ok(()));
    owner
}

/// The first backend could not release what it pressed, and the user chose another one. This one
/// works, and its target is confirmed.
fn owing(second: ControlTarget) -> (Sim, ReleaseOwner) {
    let mut sim = ready(|_| {});
    sim.perform(Some(1), button(true));
    let owner = leave(&mut sim, second);
    look(&mut sim);
    assert_eq!(sim.state.release_owner(), Some(owner));
    assert_eq!(sim.view().control.state, ControlState::Ready);
    (sim, owner)
}

/// An operation of the first backend is in doubt, and it could not release anything. The user chose
/// another one, looked at its phone, and is asked about both.
fn in_doubt_and_owing() -> (Sim, RecoveryQuestion) {
    let mut sim = ready(|_| {});
    sim.auto.release = false;
    let sequence = sim.dispatch(None, key(true));
    sim.finish(sequence, Delivery::Unknown);
    sim.answer_release(Err(ErrorKind::Transient));
    assert!(sim.state.doubt().is_some());
    let owner = leave(&mut sim, other_target());
    look(&mut sim);
    // The release has no limit to wait for, so it is asked first and alone.
    let first = sim.question().expect("about the release");
    assert!(first.operation().is_none());
    assert_eq!(first.release().map(|release| release.owner), Some(owner));
    sim.run(LIMIT);
    let question = sim.question().expect("about both");
    assert!(question.operation().is_some() && question.release().is_some());
    assert_ne!(question.request_id(), first.request_id());
    assert!(withdrawn(&sim).contains(&first.request_id()));
    (sim, question)
}

/// The link breaks, and the backend reports it.
fn lose_the_link(sim: &mut Sim) {
    let mut snapshot = empty_snapshot();
    snapshot.closed = true;
    sim.observe(snapshot);
}

/// The first report of this kind on the connection of now.
fn news(sim: &Sim, kind: BackendEventKind) -> Event {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(kind, sim.now);
    Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event: ControlEvent::Observed(Box::new(receiver.read())),
    }
}

/// The unknown result and the report of the end, in one turn of the actor.
fn end_with_the_result(sim: &mut Sim, sequence: u64) {
    let (session_id, control_epoch) = (sim.session, sim.control_epoch());
    let snapshot = sim.end_of(session_id, control_epoch, sequence);
    let result = ControlEvent::CommandFinished {
        sequence,
        delivery: Delivery::Unknown,
        error: None,
        longest_us: sim.longest_us,
    };
    let events = [result, ControlEvent::Observed(Box::new(snapshot))];
    let events = events.map(|event| Event::Control {
        session_id,
        control_epoch,
        event,
    });
    sim.send_batch(events.into());
}

/// The user looks at the new connection and confirms its phone. A new picture completes the
/// barrier of the geometry.
fn look(sim: &mut Sim) {
    sim.confirm();
    sim.run(MS);
    sim.frame();
    sim.run(200 * MS);
}

fn is_closed(sim: &Sim, command: CommandIdentity) -> bool {
    sim.state.doubt().map(|doubt| doubt.command()) == Some(command) && !sim.is_open()
}

fn ended(sim: &Sim) -> Vec<Path> {
    let paths = sim.log.iter().filter_map(|(_, effect)| match effect {
        Effect::Report(Report::DoubtEnded(path)) => Some(*path),
        _ => None,
    });
    paths.collect()
}

fn disconnects(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::Disconnect { .. }))
}

fn withdrawn(sim: &Sim) -> Vec<u64> {
    let ids = sim.log.iter().filter_map(|(_, effect)| match effect {
        Effect::WithdrawRecovery { request_id, .. } => Some(*request_id),
        _ => None,
    });
    ids.collect()
}

fn confirmation(question: RecoveryQuestion) -> Event {
    Event::RecoveryConfirmed(Box::new(RecoveryConfirmation::new(question, YES, YES)))
}

// --- ADR-0004, point 5 --------------------------------------------------------------------

/// A tap in doubt is refused at once on every step of every path. It is not kept for later, and
/// the first command after the recovery is a new one.
#[test]
fn rt_04_04_no_tap_in_doubt_ever_reaches_the_phone() {
    for path in [Path::ReportedEnd, Path::Isolation, Path::User] {
        let (mut sim, command, _) = doubtful(|sim| {
            if path == Path::Isolation {
                sim.isolation = VERIFIED;
            }
        });
        let sent = sim.sent.len();
        let mut refused = Vec::new();
        let mut offer = |sim: &mut Sim| {
            let id = sim.submit(None, tap());
            assert!(
                matches!(sim.refusal(id), Some(Refusal::GateClosed(_))),
                "{path:?}: {:?}",
                sim.outcome(id)
            );
            refused.push(id);
        };
        offer(&mut sim);
        sim.auto.release = false;
        sim.auto.read_state = false;
        match path {
            Path::ReportedEnd => {
                sim.report_end(command.control_epoch, command.sequence);
            }
            Path::Isolation => sim.run(PATH_A_US + 1_000 * MS),
            _ => {
                sim.run(LIMIT);
                offer(&mut sim);
                sim.confirm_recovery();
            }
        }
        offer(&mut sim);
        sim.answer_release(Ok(()));
        offer(&mut sim);
        assert!(is_closed(&sim, command), "{path:?}");
        sim.auto = Auto::ALL;
        sim.answer_state(Ok(()));
        assert!(sim.is_open(), "{path:?}: {:?}", sim.causes());
        assert_eq!(ended(&sim), [path]);
        assert_eq!(sim.sent.len(), sent, "{path:?}: nothing waits for the end");
        sim.wait(1);
        let id = sim.submit(None, key(true));
        assert!(sim.was_dispatched(id), "{path:?}: {:?}", sim.outcome(id));
        assert_eq!(sim.sent.len(), sent + 1);
        let last = &sim.sent.last().expect("a key").1;
        let old = (command.control_epoch, command.sequence);
        assert_ne!((last.control_epoch, last.sequence), old);
    }
}

/// None of these is evidence, one after the other and all together.
#[test]
fn rt_04_05_nothing_of_this_ends_a_doubt() {
    let (mut sim, command, _) = doubtful(|sim| sim.longest_us = None);
    let is_left = |sim: &Sim, what: &str| {
        assert!(is_closed(sim, command), "{what}");
        assert_eq!(ended(sim), [], "{what}");
    };
    is_left(&sim, "a release that worked");
    sim.run(PATH_A_US);
    is_left(&sim, "2,000 ms");
    sim.run(HOUR);
    is_left(&sim, "an hour with good checks");
    // The link breaks, and a new one does not prove anything.
    lose_the_link(&mut sim);
    sim.run(30_000 * MS);
    assert!(sim.control_epoch() > command.control_epoch);
    sim.confirm();
    sim.run(30_000 * MS);
    is_left(&sim, "a reconnect without isolation");
    assert_eq!(sim.state.closing_causes(), Some(sim.causes()));
    assert!(sim.has(ClosingCause::ControlUnavailable));
    sim.user(UserEvent::RetryControl);
    sim.run(5_000 * MS);
    is_left(&sim, "a retry by the user");
    for locked in [Some(true), Some(false)] {
        sim.locked = locked;
        sim.run(5_000 * MS);
    }
    is_left(&sim, "a lock and an unlock");
    sim.user(UserEvent::Stop);
    sim.session += 1;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.run(60_000 * MS);
    is_left(&sim, "a new session");
}

/// The last step of the order, "recover", comes after the other five and after the evidence.
#[test]
fn rt_04_06_the_recovery_is_the_last_step() {
    let mut sim = ready(|_| {});
    sim.auto.release = false;
    sim.auto.read_state = false;
    sim.wait(1);
    let id = sim.submit(None, key(true));
    let Some(CommandOutcome::Dispatched(CommandIdentity { sequence, .. })) = sim.outcome(id) else {
        panic!("{:?}", sim.outcome(id));
    };
    let waits = sim.submit(None, key(false));
    assert_eq!(sim.outcome(waits), None, "behind the first one");
    let epoch = sim.control_epoch();
    sim.clear();
    // The time limit of the command has passed.
    sim.finish(sequence, Delivery::Unknown);
    assert!(!sim.is_open(), "1. close");
    assert!(sim.refusal(waits).is_some(), "2. discard");
    assert!(sim.state.doubt().is_some(), "4. record");
    assert_eq!(sim.releases(), 1, "5. release");
    assert_eq!(sim.view().control.state, ControlState::Recovering);
    sim.answer_release(Ok(()));
    assert_eq!(ended(&sim), [], "nothing proves anything yet");
    sim.report_end(epoch, sequence);
    sim.answer_release(Ok(()));
    assert_eq!(ended(&sim), []);
    sim.answer_state(Ok(()));
    assert_eq!(ended(&sim), [Path::ReportedEnd], "6. recover");
    assert!(sim.is_open());
    let place = |find: fn(&Effect) -> bool| {
        let mut places = sim.log.iter().map(|(_, effect)| effect);
        places.position(find).expect("it happened")
    };
    let release = place(|e| matches!(e, Effect::Release { .. }));
    let end = place(|e| matches!(e, Effect::Report(Report::DoubtEnded(_))));
    assert!(release < end);
}

/// Only the end of this very command counts, and only on its own connection.
#[test]
fn rt_04_17_only_the_right_end_counts() {
    let (mut sim, command, _) = doubtful(|_| {});
    let (epoch, sequence) = (command.control_epoch, command.sequence);
    sim.clear();
    for wrong in [sequence - 1, sequence + 1, u64::MAX, 0] {
        sim.report_end(epoch, wrong);
        sim.run(100 * MS);
    }
    assert_eq!(sim.releases(), 0, "another command");
    let stale = sim.state.counters().stale;
    // From an old connection and from an old session.
    sim.report_end(epoch - 1, sequence);
    let snapshot = sim.end_of(SESSION - 1, epoch, sequence);
    let event = ControlEvent::Observed(Box::new(snapshot));
    sim.send(Event::Control {
        session_id: SESSION - 1,
        control_epoch: epoch,
        event,
    });
    assert_eq!(sim.state.counters().stale, stale + 2);
    // The envelope is right, and the channel in it belongs to somebody else.
    for (session_id, epoch) in [(SESSION - 1, epoch), (SESSION, epoch + 1)] {
        let snapshot = sim.end_of(session_id, epoch, sequence);
        sim.observe(snapshot);
    }
    sim.run(100 * MS);
    assert!(is_closed(&sim, command));
    assert_eq!(sim.releases(), 0);
    sim.report_end(epoch, sequence);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
    assert_eq!(sim.releases(), 1, "one more after the end (KI-38)");
    assert!(sim.is_open());
}

/// Nobody read the channel for a while. That is like a gap, so everything is read again, but the
/// report is still the report of this command (ADR-0004, points 5 and 7).
#[test]
fn rt_04_17_an_end_that_waited_still_counts() {
    for waited_us in [999_999, 1_000_000, 1_000_001, HOUR] {
        let (mut sim, command, _) = doubtful(|sim| {
            sim.now += HOUR;
            sim.longest_us = None;
        });
        sim.clear();
        let mut snapshot = sim.end_of(sim.session, command.control_epoch, command.sequence);
        snapshot.operation.first_unread_us = Some(sim.now - waited_us);
        sim.observe(snapshot);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{waited_us}");
        assert_eq!(sim.releases(), 1, "{waited_us}");
        look(&mut sim); // After a gap, the picture has to be a new one.
        assert!(sim.is_open(), "{waited_us}: {:?}", sim.causes());
        assert_eq!(sim.state.counters().lost, 0);
    }
}

/// Among lost events, the report is not used. The state says that no other one will come.
#[test]
fn rt_04_17_an_end_among_lost_events_is_not_used() {
    let (mut sim, command, _) = doubtful(|sim| sim.longest_us = None);
    let hears_end = |sim: &Sim| sim.state.recovery().expect("a doubt").hears_end;
    assert!(hears_end(&sim));
    let mut snapshot = sim.end_of(sim.session, command.control_epoch, command.sequence);
    snapshot.lost_events = 1;
    snapshot.last_sequence += 1;
    sim.observe(snapshot);
    sim.run(HOUR);
    assert!(is_closed(&sim, command));
    assert!(!hears_end(&sim), "one operation ends once");
    // A backend that says it again without a gap is heard.
    sim.report_end(command.control_epoch, command.sequence);
    assert!(sim.state.doubt().is_none() || hears_end(&sim));
}

/// The backend knows the end before anybody gives up on the answer. Every release after the
/// unknown result comes after that end.
#[test]
fn rt_04_17_an_end_before_the_unknown_result_counts() {
    for before_us in [1, MS, 1_000 * MS] {
        for wrong in [0, 1] {
            let mut sim = ready(|sim| sim.longest_us = None);
            let sequence = sim.dispatch(None, key(true));
            let epoch = sim.control_epoch();
            sim.clear();
            sim.report_end(epoch, sequence + wrong);
            sim.run(before_us);
            assert!(sim.is_open(), "the command still runs");
            assert_eq!(sim.releases(), 0);
            sim.finish(sequence, Delivery::Unknown);
            let context = format!("{before_us} {wrong}");
            assert_eq!(sim.is_open(), wrong == 0, "{context}");
            assert_eq!(ended(&sim).len(), usize::from(wrong == 0), "{context}");
            let unknown = Effect::Report(Report::UnknownResult);
            assert_eq!(
                sim.count(|effect| *effect == unknown),
                1,
                "it stays unknown"
            );
            if wrong == 0 {
                continue;
            }
            // The end of another command changes nothing for the right one.
            assert!(sim.state.recovery().expect("a doubt").hears_end);
            sim.report_end(epoch, sequence);
            assert!(sim.is_open(), "{context}");
        }
    }
}

/// The report of a command that ends well says nothing about the next one.
#[test]
fn rt_04_17_an_end_belongs_to_one_command() {
    let mut sim = ready(|sim| sim.longest_us = None);
    let first = sim.dispatch(None, key(true));
    sim.report_end(sim.control_epoch(), first);
    sim.finish(first, Delivery::BackendAcknowledged);
    let second = sim.dispatch(None, key(false));
    sim.finish(second, Delivery::Unknown);
    sim.run(HOUR);
    let doubt = sim.state.doubt().expect("nobody reported its end");
    assert_eq!(
        (doubt.command().sequence, doubt.end_reported()),
        (second, false)
    );
    assert!(sim.state.recovery().expect("a doubt").hears_end);
}

/// A release that begins after the report is the one that path A needs, so nobody asks for
/// another one. Without a second request, no second failure can take the evidence away.
#[test]
fn rt_04_17_a_release_after_the_report_counts() {
    // How input closed: by the result itself, or while the command still ran. The release waits
    // for the backend then, so it also begins after the report.
    for closed_before in [None, Some(false), Some(true)] {
        let mut sim = ready(|sim| sim.longest_us = None);
        sim.auto.release = false;
        let sequence = sim.dispatch(None, key(true));
        let epoch = sim.control_epoch();
        sim.clear();
        if closed_before == Some(true) {
            sim.pipeline(PipelineHealth::Impaired);
        }
        sim.report_end(epoch, sequence);
        if closed_before == Some(false) {
            sim.pipeline(PipelineHealth::Impaired);
        }
        assert_eq!(sim.releases(), usize::from(closed_before.is_some()));
        sim.wait(MS);
        sim.finish(sequence, Delivery::Unknown);
        assert_eq!(sim.releases(), 1, "{closed_before:?}");
        sim.answer_release(Ok(()));
        assert_eq!(sim.releases(), 1, "{closed_before:?}");
        assert_eq!(sim.state.release_owner(), None);
        sim.run(MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{closed_before:?}");
        sim.pipeline(PipelineHealth::Healthy);
        sim.go_live();
        look(&mut sim);
        assert!(sim.is_open(), "{closed_before:?}: {:?}", sim.causes());
    }
}

/// The release was asked for while the command ran, so it waits for the command. One turn brings
/// the unknown result and the report. The call begins after that turn, so it counts.
#[test]
fn rt_04_17_a_release_that_waited_for_the_command() {
    let mut sim = ready(|sim| sim.longest_us = None);
    sim.auto.release = false;
    let sequence = sim.dispatch(None, key(true));
    sim.clear();
    sim.pipeline(PipelineHealth::Impaired);
    assert_eq!(sim.releases(), 1);
    sim.wait(100 * MS);
    end_with_the_result(&mut sim, sequence);
    sim.answer_release(Ok(()));
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.state.release_owner(), None);
    sim.run(1_000 * MS);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// The same with a stop. One release that works is enough, with the report as without it.
#[test]
fn rt_04_17_a_stop_and_the_report_with_the_result() {
    for is_reported in [false, true] {
        let mut sim = ready(|sim| sim.longest_us = None);
        sim.auto.release = false;
        sim.auto.disconnect = false;
        let sequence = sim.dispatch(None, key(true));
        sim.clear();
        sim.user(UserEvent::Stop);
        if is_reported {
            end_with_the_result(&mut sim, sequence);
        } else {
            sim.finish(sequence, Delivery::Unknown);
        }
        sim.wait(600 * MS);
        sim.answer_release(Ok(()));
        assert_eq!(sim.releases(), 1, "{is_reported}");
        assert_eq!(sim.state.release_owner(), None, "{is_reported}");
        assert_eq!(ended(&sim), []);
    }
}

/// The release after the report fails, and so do the two repetitions that the connection makes by
/// itself (ADR-0033). After that, nobody releases again without the user.
fn every_release_fails(sim: &mut Sim) {
    let before = sim.releases();
    for attempt in 0..3 {
        assert_eq!(sim.releases(), before + attempt);
        sim.answer_release(Err(ErrorKind::Transient));
        sim.run(1_100 * MS);
    }
    assert_eq!(sim.releases(), before + 2);
}

/// The reported end stays true, whatever happens to the release after it. So the next release on
/// this connection that works is enough, also if the user had asked for it (ADR-0004, point 5).
#[test]
fn rt_04_17_a_later_release_completes_the_reported_end() {
    let (mut sim, command, _) = doubtful(|_| {});
    sim.auto.release = false;
    sim.report_end(command.control_epoch, command.sequence);
    every_release_fails(&mut sim);
    sim.auto.release = true;
    sim.run(LIMIT);
    assert!(is_closed(&sim, command), "nobody releases again by itself");
    sim.locked = Some(true);
    sim.confirm_recovery();
    sim.run(100 * MS);
    assert!(
        is_closed(&sim, command),
        "the first check says that it is locked"
    );
    sim.locked = Some(false);
    let unlock = news(&sim, BackendEventKind::DeviceUnlocked);
    sim.send(unlock);
    sim.run(2_000 * MS);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// The end was reported, and the release after it failed. The report waits for a later release that
/// works and for a good check after that, and only as long as the session, the connection and the
/// command are the same. Whatever is new begins without it.
#[test]
fn rt_04_17_the_end_that_waits_for_a_release_belongs_to_one_command_of_one_connection() {
    let waiting = || {
        let (mut sim, command, _) = doubtful(|_| {});
        sim.auto.release = false;
        sim.report_end(command.control_epoch, command.sequence);
        every_release_fails(&mut sim);
        sim.auto.release = true;
        sim.run(LIMIT);
        assert!(is_closed(&sim, command), "nobody releases again by itself");
        sim.clear();
        (sim, command)
    };
    // Everything is the same. The user asks for the next release, and then takes the answer back.
    // So only the report is left, and it still needs the release and the check.
    let release_again = |checks: &[Result<(), ErrorKind>]| {
        let (mut sim, command) = waiting();
        sim.auto.read_state = false;
        sim.auto.release = false;
        sim.confirm_recovery();
        sim.confirm();
        assert_eq!((sim.releases(), ended(&sim)), (1, vec![]));
        sim.answer_release(Ok(()));
        assert!(is_closed(&sim, command), "no check yet");
        for check in checks {
            assert!(is_closed(&sim, command), "no good check yet");
            sim.answer_state(*check);
        }
        (sim, command)
    };
    let (sim, command) = release_again(&[Err(ErrorKind::Transient)]);
    assert!(is_closed(&sim, command), "the check failed");
    let (mut sim, _) = release_again(&[Ok(())]);
    assert_eq!(ended(&sim), [Path::ReportedEnd], "and not the user");
    assert!(sim.is_open(), "{:?}", sim.causes());

    // The next command of the same connection has nothing of it.
    sim.auto = Auto::ALL;
    sim.clear();
    let next = sim.lose_a_command();
    assert_eq!(next, command.sequence + 1);
    sim.run(PATH_A_US);
    assert_eq!((sim.releases(), ended(&sim)), (1, vec![]));
    assert_eq!(sim.state.doubt().expect("a doubt").command().sequence, next);

    // Another connection of the same session. Its release and its check are good.
    let (mut sim, command) = waiting();
    lose_the_link(&mut sim);
    sim.run(5_000 * MS);
    assert_eq!(sim.control_epoch(), command.control_epoch + 1);
    assert_eq!((sim.releases(), ended(&sim)), (1, vec![]));
    assert!(is_closed(&sim, command));
    look(&mut sim);
    sim.confirm_recovery();
    assert_eq!(
        ended(&sim),
        [Path::User],
        "the user, and not the old report"
    );

    // Another session. No number of a connection comes twice, so its first one has a new one.
    let (mut sim, command) = waiting();
    sim.user(UserEvent::Stop);
    sim.run(3_000 * MS);
    sim.session += 1;
    sim.clear();
    sim.start(Some(target()));
    sim.go_live();
    sim.run(5_000 * MS);
    assert!(sim.control_epoch() > command.control_epoch);
    assert_eq!((sim.releases(), ended(&sim)), (1, vec![]));
    assert!(is_closed(&sim, command));
    look(&mut sim);
    sim.confirm_recovery();
    assert_eq!(
        ended(&sim),
        [Path::User],
        "the user, and not the old report"
    );
}

/// Locked, and this backend cannot tell in a check whether the phone is. Nothing ends before the
/// unlock.
#[test]
fn rt_04_17_no_end_on_a_locked_phone() {
    let (mut sim, command, _) = doubtful(|sim| sim.longest_us = None);
    let (sender, mut receiver) = backend_events(sim.session, command.control_epoch);
    let mut say = |sim: &mut Sim, kind| {
        sender.send(kind, sim.now);
        sim.observe(receiver.read());
    };
    say(&mut sim, BackendEventKind::DeviceLocked);
    sim.locked = None;
    let command_sequence = command.sequence;
    say(
        &mut sim,
        BackendEventKind::OperationEnded { command_sequence },
    );
    sim.run(10_000 * MS);
    assert!(is_closed(&sim, command));
    say(&mut sim, BackendEventKind::DeviceUnlocked);
    sim.run(2_000 * MS);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// With absolute positions, a check needs the metrics. Nothing ends before they are there.
#[test]
fn rt_04_17_no_end_without_the_metrics() {
    let mut sim = Sim::active_with(CoordinateMode::Absolute, |sim| sim.longest_us = None);
    let sequence = sim.lose_a_command();
    let metrics = sim.metrics.take();
    sim.report_end(sim.control_epoch(), sequence);
    sim.run(5_000 * MS);
    assert_eq!(ended(&sim), []);
    assert!(sim.state.doubt().is_some());
    sim.metrics = metrics;
    sim.run(2_000 * MS);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// The same release always fails. Nobody asks for another one after the two repetitions.
#[test]
fn rt_04_17_the_release_after_the_report_fails() {
    let mut sim = ready(|sim| sim.longest_us = None);
    sim.auto.release = false;
    let sequence = sim.dispatch(None, key(true));
    sim.report_end(sim.control_epoch(), sequence);
    sim.finish(sequence, Delivery::Unknown);
    every_release_fails(&mut sim);
    sim.auto.release = true;
    sim.run(HOUR);
    assert_eq!(ended(&sim), []);
    assert!(sim.state.release_owner().is_some());
    assert!(!sim.state.recovery().expect("a doubt").hears_end);
}

/// A link that failed, or a session that stops, has no path A. The release that runs began before
/// the report, so it ends nothing there either (KI-38).
#[test]
fn rt_04_17_a_dying_link_and_a_stop_need_a_later_release() {
    for is_stop in [false, true] {
        let mut sim = ready(|sim| sim.longest_us = None);
        sim.auto.release = false;
        sim.auto.disconnect = false;
        let sequence = sim.dispatch(None, key(true));
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            error: (!is_stop).then(|| ErrorKind::TransportLost.into()),
            longest_us: None,
        });
        if is_stop {
            sim.user(UserEvent::Stop);
        }
        sim.wait(100 * MS);
        sim.report_end(sim.control_epoch(), sequence);
        sim.answer_release(Ok(()));
        assert!(sim.state.release_owner().is_some(), "stop: {is_stop}");
        sim.answer_release(Ok(()));
        assert_eq!(sim.state.release_owner(), None, "stop: {is_stop}");
        assert_eq!(ended(&sim), []);
    }
}

/// A link that failed gets one last release. The report from before does not ask for another
/// one, which would only hold back the reconnect.
#[test]
fn rt_04_17_an_early_end_on_a_dead_link() {
    for is_reported in [false, true] {
        let mut sim = ready(|sim| sim.longest_us = None);
        let sequence = sim.dispatch(None, key(true));
        if is_reported {
            sim.report_end(sim.control_epoch(), sequence);
        }
        sim.auto.release = false;
        sim.clear();
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            error: Some(ErrorKind::TransportLost.into()),
            longest_us: None,
        });
        sim.wait(1_000 * MS);
        sim.answer_release(Err(ErrorKind::Timeout));
        assert_eq!((sim.releases(), disconnects(&sim)), (1, 1), "{is_reported}");
        assert_eq!(ended(&sim), []);
    }
}

/// `execute` never returned, the backend had reported the end, and the session is over. The next
/// session has another connection, so the report does not count there.
#[test]
fn rt_04_17_an_early_end_stays_with_its_session() {
    let mut sim = ready(|sim| sim.longest_us = None);
    let sequence = sim.dispatch(None, key(true));
    let epoch = sim.control_epoch();
    sim.report_end(epoch, sequence);
    sim.auto.release = false;
    sim.user(UserEvent::Stop);
    sim.wait(3_000 * MS);
    let command = sim.state.doubt().expect("nobody knows").command();
    sim.auto = Auto::ALL;
    sim.session += 1;
    sim.start(Some(target()));
    sim.go_live();
    look(&mut sim);
    sim.run(60_000 * MS);
    sim.report_end(sim.control_epoch(), sequence);
    sim.report_end(epoch, sequence);
    sim.run(60_000 * MS);
    assert!(is_closed(&sim, command));
    assert_eq!(ended(&sim), []);
    assert!(!sim.state.recovery().expect("a doubt").hears_end);
}

/// The number of a command that has not been sent yet says nothing about it.
#[test]
fn rt_04_17_a_report_from_before_the_command() {
    let mut sim = ready(|sim| sim.longest_us = None);
    let first = sim.dispatch(None, key(true));
    sim.finish(first, Delivery::BackendAcknowledged);
    sim.report_end(sim.control_epoch(), first + 1);
    sim.wait(MS);
    let second = sim.dispatch(None, key(false));
    assert_eq!(second, first + 1);
    sim.finish(second, Delivery::Unknown);
    sim.run(HOUR);
    assert_eq!(ended(&sim), []);
    assert!(sim.state.recovery().expect("a doubt").hears_end);
}

/// A good report stays good, whatever the backend says after it about this command or another
/// one while the command still runs.
#[test]
fn rt_04_17_a_good_report_stays_good() {
    for (wrong, lost_events) in [(0, 1), (1, 0), (1, 1)] {
        let mut sim = ready(|sim| sim.longest_us = None);
        let sequence = sim.dispatch(None, key(true));
        let epoch = sim.control_epoch();
        sim.report_end(epoch, sequence);
        let mut snapshot = sim.end_of(sim.session, epoch, sequence + wrong);
        snapshot.lost_events = lost_events;
        snapshot.last_sequence += lost_events;
        sim.observe(snapshot);
        sim.finish(sequence, Delivery::Unknown);
        sim.run(5_000 * MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{wrong} {lost_events}");
    }
}

/// The channel keeps the last report of an operation. What it replaced can have been the right
/// one, and nobody guesses that. If the right one comes later, it counts.
#[test]
fn rt_04_17_a_report_that_another_one_replaced() {
    let (mut sim, command, _) = doubtful(|sim| sim.longest_us = None);
    let mut snapshot = sim.end_of(sim.session, command.control_epoch, command.sequence + 1);
    snapshot.operation.new_events = 2;
    snapshot.last_sequence += 1;
    if let Some(event) = &mut snapshot.operation.latest {
        event.sequence += 1;
    }
    sim.observe(snapshot);
    sim.run(HOUR);
    assert!(is_closed(&sim, command));
    assert!(sim.state.recovery().expect("a doubt").hears_end);
    sim.report_end(command.control_epoch, command.sequence);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// The state promises no end that could not lead anywhere: the backend reports nothing, the link
/// has only its last release left, or the session ends.
#[test]
fn rt_04_17_no_promise_without_a_way_to_keep_it() {
    let hears_end = |sim: &Sim| sim.state.recovery().expect("a doubt").hears_end;
    let mut sim = ready(|sim| sim.reports_events = false);
    sim.lose_a_command();
    assert!(!hears_end(&sim), "no events");
    for is_dying in [false, true] {
        let mut sim = ready(|_| {});
        sim.auto.release = false;
        let sequence = sim.dispatch(None, key(true));
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            error: is_dying.then(|| ErrorKind::TransportLost.into()),
            longest_us: sim.longest_us,
        });
        assert_eq!(hears_end(&sim), !is_dying);
        sim.user(UserEvent::Stop);
        assert_eq!(disconnects(&sim), 0, "the release still runs");
        assert!(!hears_end(&sim), "the session ends");
    }
}

/// The unlock lets the release go out again, and in the same turn the backend reports the end. That
/// release has not begun yet, so it is the one after the end, and no other one follows.
#[test]
fn rt_04_17_an_unlock_and_the_end_in_one_turn_need_one_release() {
    let mut sim = ready(|_| {});
    sim.auto.release = false;
    let sequence = sim.lose_a_command();
    sim.answer_release(Err(ErrorKind::DeviceLocked));
    sim.wait(100 * MS);
    sim.clear();
    let (session_id, control_epoch) = (sim.session, sim.control_epoch());
    let (sender, mut receiver) = backend_events(session_id, control_epoch);
    sender.send(BackendEventKind::DeviceUnlocked, sim.now);
    let unlock = receiver.read();
    sender.send(
        BackendEventKind::OperationEnded {
            command_sequence: sequence,
        },
        sim.now,
    );
    let events = [unlock, receiver.read()].map(|snapshot| Event::Control {
        session_id,
        control_epoch,
        event: ControlEvent::Observed(Box::new(snapshot)),
    });
    sim.send_batch(events.into());
    assert_eq!(sim.releases(), 1);
    sim.auto.release = true;
    sim.answer_release(Ok(()));
    assert_eq!((sim.releases(), ended(&sim)), (1, vec![Path::ReportedEnd]));
}

/// Only the user can go on, and that needs another connection. So the reported end leads
/// nowhere, and the state does not promise it. What it is still good for is one more release.
#[test]
fn rt_04_17_no_promise_when_only_the_user_can_go_on() {
    type Change = fn(&mut Sim);
    let changes: [Change; 2] = [
        |sim| {
            let event = news(sim, BackendEventKind::AuthorizationLost);
            sim.send(event);
            sim.answer_release(Ok(()));
        },
        |sim| {
            sim.answer_release(Err(ErrorKind::PermissionDenied));
        },
    ];
    for change in changes {
        let mut sim = ready(|sim| sim.longest_us = None);
        sim.auto.release = false;
        let sequence = sim.lose_a_command();
        let epoch = sim.control_epoch();
        assert!(sim.state.recovery().expect("a doubt").hears_end);
        change(&mut sim);
        sim.auto.release = true;
        let status = sim.state.recovery().expect("a doubt");
        assert!(!status.hears_end, "{:?}", sim.view().control.state);
        assert_eq!(disconnects(&sim), 0, "the link stays for the last release");
        let before = sim.releases();
        sim.report_end(epoch, sequence);
        assert_eq!(sim.releases(), before + 1);
        sim.run(60_000 * MS);
        assert_eq!(disconnects(&sim), 1);
        assert_eq!(ended(&sim), []);
    }
}

/// The end counts only on the connection on which the command ran, also for the same phone.
#[test]
fn rt_04_17_a_new_connection_cannot_report_the_old_end() {
    let (mut sim, command, _) = doubtful(|_| {});
    lose_the_link(&mut sim);
    sim.run(5_000 * MS);
    let epoch = sim.control_epoch();
    assert!(epoch > command.control_epoch);
    sim.report_end(epoch, command.sequence);
    sim.report_end(command.control_epoch, command.sequence);
    sim.run(5_000 * MS);
    assert!(is_closed(&sim, command));
}

/// A release that began before the end does not count, whatever it says and whenever it answers.
/// The next attempt has the same ID and waits for the first one.
#[test]
fn rt_04_17_the_release_begins_after_the_end() {
    for first in [Ok(()), Err(ErrorKind::Transient), Err(ErrorKind::Timeout)] {
        for ends_first in [false, true] {
            let mut sim = ready(|_| {});
            sim.auto.release = false;
            sim.auto.read_state = false;
            let sequence = sim.dispatch(None, key(true));
            let epoch = sim.control_epoch();
            sim.clear();
            sim.finish(sequence, Delivery::Unknown);
            let (_, id, attempt) = sim.release();
            if ends_first {
                sim.report_end(epoch, sequence);
                assert_eq!(sim.releases(), 1, "never two at the same time");
                sim.finish_cleanup(epoch, id, attempt, first);
            } else {
                sim.finish_cleanup(epoch, id, attempt, first);
                assert_eq!(sim.releases(), 1);
                sim.report_end(epoch, sequence);
            }
            let context = format!("{first:?} {ends_first}");
            assert_eq!(sim.releases(), 2, "{context}");
            assert_eq!(sim.release(), (epoch, id, attempt + 1), "{context}");
            // The first attempt says it again.
            let stale = sim.state.counters().stale;
            sim.finish_cleanup(epoch, id, attempt, Ok(()));
            assert_eq!(sim.state.counters().stale, stale + 1);
            let reads = sim.count(|effect| matches!(effect, Effect::ReadState { .. }));
            assert_eq!(ended(&sim), [], "{context}");
            sim.answer_release(Ok(()));
            assert_eq!(ended(&sim), [], "{context}: no check yet");
            let again = sim.count(|effect| matches!(effect, Effect::ReadState { .. }));
            assert_eq!(again, reads + 1);
            sim.answer_state(Ok(()));
            assert_eq!(ended(&sim), [Path::ReportedEnd], "{context}");
            assert!(sim.is_open());
        }
    }
}

/// A check that began before the release has ended proves nothing about what it left.
#[test]
fn rt_04_17_the_check_begins_after_the_release() {
    let (mut sim, command, _) = doubtful(|_| {});
    sim.auto.release = false;
    sim.auto.read_state = false;
    sim.report_end(command.control_epoch, command.sequence);
    sim.wait(10 * MS);
    let before = sim.now;
    sim.wait(10 * MS);
    sim.answer_release(Ok(()));
    let request_id = sim.state_request();
    sim.wait(10 * MS);
    let reading = Box::new(sim.state_reading());
    // The backend was called too early.
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us: before,
        result: Ok(reading),
    });
    assert!(is_closed(&sim, command));
    assert_eq!(ended(&sim), []);
    sim.auto.read_state = true;
    sim.run(2_000 * MS);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// In the same turn as the result, in every order, and as often as the backend likes.
#[test]
fn rt_04_17_the_end_can_come_in_the_same_turn_and_twice() {
    for order in 0..6 {
        let mut sim = ready(|_| {});
        let sequence = sim.dispatch(None, key(true));
        let epoch = sim.control_epoch();
        let session_id = sim.session;
        sim.clear();
        let control = |event| Event::Control {
            session_id,
            control_epoch: epoch,
            event,
        };
        let ends = [(); 2].map(|()| sim.end_of(session_id, epoch, sequence));
        let ends = ends.map(|snapshot| control(ControlEvent::Observed(Box::new(snapshot))));
        let result = control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            error: None,
            longest_us: None,
        });
        let mut events = Vec::from(ends);
        events.insert(order % 3, result);
        if order >= 3 {
            events.push(Event::Tick);
        }
        sim.send_batch(events);
        sim.run(10 * MS);
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{order}");
        // The call begins after this turn, and so after the report.
        assert_eq!(sim.releases(), 1, "{order}");
        // The backend repeats it for as long as it wants.
        for _ in 0..100 {
            sim.report_end(epoch, sequence);
        }
        assert_eq!(sim.releases(), 1, "{order}");
        assert!(sim.is_open());
    }
}

/// Path B: with the evidence on both connections, the doubt ends on the new one. Without it, the
/// connection stays, and only time passes.
#[test]
fn rt_04_18_only_verified_isolation_rebuilds() {
    for (isolation, rebuilds) in [(VERIFIED, true), (OperationIsolation::NotGuaranteed, false)] {
        let (mut sim, command, _) = doubtful(|sim| {
            sim.isolation = isolation;
            sim.longest_us = None;
        });
        sim.clear();
        sim.run(PATH_A_US);
        assert_eq!(disconnects(&sim), usize::from(rebuilds), "{isolation:?}");
        sim.run(1_000 * MS);
        assert_eq!(sim.connects(), usize::from(rebuilds), "{isolation:?}");
        if rebuilds {
            assert_eq!(ended(&sim), [Path::Isolation]);
            assert!(sim.control_epoch() > command.control_epoch);
            assert_eq!(sim.releases(), 1, "the cleanup of the new connection");
            assert!(sim.is_open(), "{:?}", sim.causes());
        } else {
            sim.run(HOUR);
            assert!(is_closed(&sim, command));
            assert_eq!(sim.connects(), 0);
            assert_eq!(
                sim.ways().0,
                Some(Way::Unavailable(Obstacle::LimitUnknown)),
                "path C is not available either"
            );
        }
    }
}

/// Both connections need the evidence, whatever the other one says.
#[test]
fn rt_04_18_one_connection_without_isolation_is_enough_to_keep_the_doubt() {
    // The old one has none. The user retries, and the new one claims it.
    let (mut sim, command, _) = doubtful(|_| {});
    sim.isolation = VERIFIED;
    sim.user(UserEvent::RetryControl);
    sim.run(1_000 * MS);
    sim.confirm();
    sim.run(1_000 * MS);
    assert!(sim.control_epoch() > command.control_epoch);
    assert!(is_closed(&sim, command));
    // The new one has none.
    let (mut sim, command, _) = doubtful(|sim| sim.isolation = VERIFIED);
    sim.isolation = OperationIsolation::NotGuaranteed;
    sim.clear();
    sim.run(PATH_A_US + 1_000 * MS);
    assert_eq!(sim.connects(), 1);
    sim.confirm();
    sim.run(1_000 * MS);
    assert!(is_closed(&sim, command));
    assert!(sim.question().is_none(), "the limit has not passed");
    sim.run(LIMIT);
    assert!(sim.question().is_some(), "path C is left");
}

/// Too early, about an old doubt, and with a release or a check that fails.
#[test]
fn rt_04_19_a_confirmation_alone_opens_nothing() {
    // Too early: there is no question, so an answer to anything is refused.
    let (mut sim, command, since_us) = doubtful(|_| {});
    let forged = RecoveryQuestion::for_test(
        1,
        sim.session,
        (sim.stream_epoch(), sim.control_epoch()),
        Some(AskedOperation {
            command,
            backend: BackendKind::Mock,
        }),
        None,
    );
    sim.run(LIMIT - 1 - (sim.now - since_us));
    sim.clear();
    let stale = sim.state.counters().stale;
    sim.send(confirmation(forged));
    assert_eq!(sim.state.counters().stale, stale + 1);
    assert_eq!(sim.releases(), 0);
    assert!(is_closed(&sim, command));

    // The question about the first doubt does not fit the second one.
    let (mut sim, old) = asked(|_| {});
    sim.answer_recovery(old, YES, NO);
    assert_eq!(ended(&sim), [Path::User]);
    assert!(sim.is_open());
    let sequence = sim.lose_a_command();
    sim.run(LIMIT);
    let new = sim.question().expect("a new question");
    assert_ne!(new.request_id(), old.request_id());
    sim.clear();
    sim.send(confirmation(old));
    assert_eq!(sim.releases(), 0);
    assert_eq!(sim.question(), Some(new), "it stays");
    let left = sim.state.doubt().expect("the second one").command();
    assert_eq!(left.sequence, sequence);

    // The answer is right, and what has to follow it fails.
    for fails_at_the_release in [true, false] {
        let (mut sim, question) = asked(|_| {});
        let command = question.operation().expect("a command").command;
        sim.auto.release = false;
        sim.auto.read_state = false;
        sim.clear();
        sim.answer_recovery(question, YES, NO);
        if fails_at_the_release {
            sim.answer_release(Err(ErrorKind::Transient));
        } else {
            sim.answer_release(Ok(()));
            sim.answer_state(Err(ErrorKind::Transient));
        }
        assert!(is_closed(&sim, command), "{fails_at_the_release}");
        assert_eq!(ended(&sim), []);
        // The answer is used up.
        sim.auto = Auto::ALL;
        sim.send(confirmation(question));
        sim.run(10_000 * MS);
        assert!(is_closed(&sim, command), "{fails_at_the_release}");
        assert_eq!(ended(&sim), []);
    }
}

/// Nobody answers for an hour. Nothing is charged, and the picture goes on.
#[test]
fn rt_04_20_the_question_waits_for_an_hour() {
    let (mut sim, question) = asked(|_| {});
    let stream = sim.stream_epoch();
    let epoch = sim.control_epoch();
    let status = sim.state.retry_status(Subsystem::Control);
    sim.clear();
    sim.run(HOUR);
    assert_eq!(sim.question(), Some(question), "the same one");
    assert_eq!(
        (sim.connects(), disconnects(&sim), sim.releases()),
        (0, 0, 0)
    );
    let quiet = sim.log.iter().filter(|(_, effect)| {
        !matches!(effect, Effect::ReadState { .. } | Effect::SendProbe { .. })
    });
    assert_eq!(quiet.count(), 0, "only checks and probes");
    assert_eq!(sim.state.retry_status(Subsystem::Control), status);
    assert_eq!((sim.stream_epoch(), sim.control_epoch()), (stream, epoch));
    let view = sim.view();
    assert_eq!(view.state, SessionState::Degraded);
    assert_eq!(view.control.state, ControlState::Recovering);
    assert_eq!(
        view.control.recovery,
        Some(RecoveryReason::UnknownOperation)
    );
    assert!(!sim.is_open());
    sim.answer_recovery(question, YES, NO);
    assert!(sim.is_open(), "it is still good for an answer");
}

/// After a switch, nobody but the user can end the doubt, whatever the new backend proves.
#[test]
fn rt_04_21_a_switch_leaves_only_the_user() {
    for second in [other_target(), second_target()] {
        let (mut sim, command, _) = doubtful(|sim| sim.isolation = VERIFIED);
        sim.user(UserEvent::SelectControl(second));
        sim.run(500 * MS);
        look(&mut sim);
        sim.run(PATH_A_US);
        assert!(is_closed(&sim, command));
        // The end can only come from the connection that is gone.
        sim.report_end(sim.control_epoch(), command.sequence);
        sim.report_end(command.control_epoch, command.sequence);
        assert_eq!(ended(&sim), []);
        assert!(sim.question().is_none(), "the limit has not passed");
        sim.run(LIMIT);
        assert_eq!(sim.connects(), 2, "no rebuild: the start and the switch");
        assert_eq!(ended(&sim), []);
        let question = sim.question().expect("path C");
        let operation = question.operation().expect("about the old command");
        assert_eq!(operation.command, command);
        assert_eq!(operation.backend, BackendKind::Mock, "of the old backend");
        sim.answer_recovery(question, YES, NO);
        assert_eq!(ended(&sim), [Path::User]);
        assert!(sim.is_open(), "{:?}", sim.causes());
    }
}

// --- ADR-0012: the pending release --------------------------------------------------------

fn mock(device: Option<u64>) -> ControlTarget {
    ControlTarget {
        device: device.map(DeviceHandle::new),
        ..target()
    }
}

/// Back to the first backend, whose release works.
#[test]
fn ro_02_its_own_backend_ends_it() {
    let (mut sim, owner) = owing(other_target());
    sim.auto.release = false;
    sim.user(UserEvent::SelectControl(target()));
    assert_eq!(
        sim.release().0,
        sim.control_epoch(),
        "the other one had nothing to do"
    );
    assert_eq!(sim.state.release_owner(), Some(owner));
    sim.answer_release(Ok(()));
    assert_eq!(sim.state.release_owner(), None);
    sim.auto.release = true;
    look(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.reports(Report::ReleaseConfirmed), 0, "nobody was asked");
}

/// The link breaks with a pressed button. The next one of the same backend releases it.
#[test]
fn ro_03_a_new_epoch_of_the_same_backend_ends_it() {
    for device in [Some(1), None] {
        let mut sim = ready(|_| {});
        sim.user(UserEvent::SelectControl(mock(device)));
        look(&mut sim);
        sim.perform(Some(1), button(true));
        sim.auto.release = false;
        lose_the_link(&mut sim);
        let owner = sim.state.release_owner().expect("the button is down");
        sim.run(5_000 * MS);
        assert!(sim.control_epoch() > owner.control_epoch);
        assert_eq!(sim.state.release_owner(), Some(owner));
        sim.answer_release(Ok(()));
        assert_eq!(
            sim.state.release_owner(),
            None,
            "{device:?}: the same selection"
        );
    }
}

/// The kind of the backend is not enough. A phone that nobody identified is never the same one.
#[test]
fn ro_04_another_phone_does_not_end_it() {
    let pairs = [
        (Some(1), Some(2)),
        (Some(1), None),
        (None, Some(1)),
        (None, None),
    ];
    for (first, second) in pairs {
        let mut sim = ready(|_| {});
        if first.is_none() {
            sim.user(UserEvent::SelectControl(mock(None)));
            look(&mut sim);
        }
        sim.perform(Some(1), button(true));
        let owner = if first == second {
            // The same choice again is no choice, so the user goes over another one.
            let owner = leave(&mut sim, other_target());
            sim.user(UserEvent::SelectControl(mock(second)));
            owner
        } else {
            leave(&mut sim, mock(second))
        };
        look(&mut sim);
        assert_eq!(
            sim.state.release_owner(),
            Some(owner),
            "{first:?} {second:?}"
        );
        assert_eq!(
            sim.causes(),
            [ClosingCause::ReleasePending].into_iter().collect()
        );
        let release = sim.question().expect("a question").release();
        assert_eq!(release.expect("about the release").owner, owner);
    }
}

/// Two sessions, and in both the user chooses a phone before anything is connected. Nobody
/// identified either phone, so only the number of the choice tells them apart.
#[test]
fn ro_04_a_choice_before_the_first_connection_is_a_new_one() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    let mut owner = None;
    for _ in 0..2 {
        sim.start(None);
        sim.user(UserEvent::SelectControl(mock(None)));
        sim.go_live();
        look(&mut sim);
        assert_eq!(sim.is_open(), owner.is_none(), "{:?}", sim.causes());
        assert_eq!(sim.state.release_owner(), owner);
        if owner.is_none() {
            sim.perform(Some(1), button(true));
            sim.auto.release = false;
        }
        sim.clear();
        sim.user(UserEvent::Stop);
        sim.run(3_000 * MS);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        // The second session has cleaned up, and still leaves what the first one owes.
        assert_eq!(sim.reports(Report::ReleaseUnconfirmed), 1);
        owner = sim.state.release_owner();
        assert!(owner.is_some());
        sim.auto = Auto::ALL;
        sim.session += 1;
    }
}

/// From A to B, to C and back, with failures on the way. There is one entry, and it is A's.
#[test]
fn ro_05_one_entry_whatever_the_user_chooses() {
    let mut sim = ready(|_| {});
    sim.perform(Some(1), button(true));
    let owner = leave(&mut sim, other_target());
    assert_eq!(owner.backend, BackendKind::Mock);
    for next in [second_target(), mock(Some(3)), mock(None), other_target()] {
        look(&mut sim);
        assert!(!sim.is_open());
        assert_eq!(leave(&mut sim, next), owner);
    }
    sim.user(UserEvent::SelectControl(target()));
    look(&mut sim);
    assert_eq!(sim.state.release_owner(), None);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// The old backend gets its time for the release first.
#[test]
fn ro_06_a_switch_while_the_release_runs() {
    for (result, stays) in [
        (Ok(()), false),
        (Err(ErrorKind::Transient), true),
        (Err(ErrorKind::Timeout), true),
    ] {
        let mut sim = ready(|_| {});
        sim.perform(Some(1), button(true));
        sim.auto.release = false;
        sim.clear();
        // Something else closes input, and the switch comes in the middle of its release.
        sim.pipeline(PipelineHealth::Impaired);
        sim.run(1_100 * MS);
        assert_eq!(sim.releases(), 1, "after the grace time");
        let owner = sim.state.release_owner().expect("the button is down");
        let old = sim.control_epoch();
        sim.user(UserEvent::SelectControl(other_target()));
        assert_eq!((sim.releases(), disconnects(&sim)), (1, 0), "it goes on");
        sim.answer_release(result);
        assert_eq!(disconnects(&sim), 1);
        assert!(sim.control_epoch() > old);
        sim.answer_release(Ok(()));
        let left = stays.then_some(owner);
        assert_eq!(sim.state.release_owner(), left, "{result:?}");
    }
}

/// A doubt and a pending release of the same backend, after a switch. Every order and every
/// answer. Input opens only after both.
#[test]
fn ro_07_the_doubt_and_the_release_end_separately() {
    let left = |sim: &Sim| {
        (
            sim.state.doubt().is_some(),
            sim.state.release_owner().is_some(),
        )
    };
    // One answer to both parts.
    let (mut sim, question) = in_doubt_and_owing();
    sim.answer_recovery(question, YES, YES);
    assert_eq!(left(&sim), (false, false));
    assert!(sim.is_open(), "{:?}", sim.causes());
    // One part, then the other. Each has its own question then.
    for doubt_first in [true, false] {
        let (mut sim, question) = in_doubt_and_owing();
        let (yes, no) = if doubt_first { (YES, NO) } else { (NO, YES) };
        sim.answer_recovery(question, yes, no);
        assert_eq!(left(&sim), (!doubt_first, doubt_first));
        assert!(!sim.is_open(), "one of them is left");
        let rest = sim.question().expect("about the other one");
        assert_eq!(rest.operation().is_some(), !doubt_first);
        assert_eq!(rest.release().is_some(), doubt_first);
        sim.answer_recovery(rest, no, yes);
        assert_eq!(left(&sim), (false, false));
        assert!(sim.is_open(), "{:?}", sim.causes());
    }
    // One half of each part is not one whole answer.
    let (mut sim, question) = in_doubt_and_owing();
    let phone = Statements {
        is_affected_phone: true,
        has_stopped: false,
    };
    let stopped = Statements {
        is_affected_phone: false,
        has_stopped: true,
    };
    let ignored = sim.state.counters().ignored;
    sim.answer_recovery(question, phone, stopped);
    sim.answer_recovery(question, stopped, phone);
    assert_eq!(sim.state.counters().ignored, ignored + 2);
    assert_eq!((left(&sim), sim.question()), ((true, true), Some(question)));
    // The first backend releases its part. That says nothing about the operation.
    sim.user(UserEvent::SelectControl(target()));
    look(&mut sim);
    assert_eq!(left(&sim), (true, false));
    assert!(!sim.is_open());
}

/// The old backend is gone for good. The user looks at its phone.
#[test]
fn ro_08_the_user_ends_it_with_a_later_release_and_a_check() {
    let (mut sim, owner) = owing(other_target());
    let question = sim.question().expect("nothing has to be waited for");
    assert!(question.operation().is_none(), "no doubt is invented");
    sim.auto.release = false;
    sim.auto.read_state = false;
    sim.clear();
    sim.answer_recovery(question, NO, YES);
    assert_eq!(sim.releases(), 1, "a new one");
    assert_eq!(sim.state.release_owner(), Some(owner));
    sim.answer_release(Ok(()));
    assert_eq!(sim.state.release_owner(), Some(owner), "no check yet");
    sim.answer_state(Ok(()));
    assert_eq!(sim.state.release_owner(), None);
    assert_eq!(sim.reports(Report::ReleaseConfirmed), 1);
    assert_eq!(ended(&sim), []);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// For another release, for another connection, and used twice.
#[test]
fn ro_09_another_confirmation_counts_for_nothing() {
    let (mut sim, owner) = owing(other_target());
    let question = sim.question().expect("a question");
    let asked = question.release().expect("about the release");
    let epochs = (sim.stream_epoch(), sim.control_epoch());
    let build = |id, session, epochs, release| {
        RecoveryQuestion::for_test(id, session, epochs, None, Some(release))
    };
    let id = question.request_id();
    let session = sim.session;
    assert_eq!(build(id, session, epochs, asked), question);
    let other = |backend, control_epoch, selection| AskedRelease {
        owner: ReleaseOwner {
            backend,
            control_epoch,
        },
        selection,
    };
    let (backend, epoch, selection) = (owner.backend, owner.control_epoch, asked.selection);
    let wrong = [
        build(
            id,
            session,
            epochs,
            other(BackendKind::Wda, epoch, selection),
        ),
        build(id, session, epochs, other(backend, epoch + 1, selection)),
        build(id, session, epochs, other(backend, epoch, selection + 1)),
        build(id, session, (epochs.0, epochs.1 - 1), asked),
        build(id, session, (epochs.0 + 1, epochs.1), asked),
        build(id, session - 1, epochs, asked),
        build(id - 1, session, epochs, asked),
        build(id + 1, session, epochs, asked),
    ];
    sim.clear();
    let stale = sim.state.counters().stale;
    let count = wrong.len() as u64;
    for question in wrong {
        sim.send(confirmation(question));
    }
    assert_eq!(sim.state.counters().stale, stale + count);
    assert_eq!((sim.releases(), sim.question()), (0, Some(question)));
    sim.auto.read_state = false;
    sim.send(confirmation(question));
    assert_eq!(sim.releases(), 1);
    // Used twice, while the first one still works.
    sim.send(confirmation(question));
    assert_eq!(sim.state.counters().stale, stale + count + 1);
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.state.release_owner(), Some(owner));
}

/// It outlives the session, whatever the next one controls.
#[test]
fn ro_10_a_new_session_does_not_end_it() {
    let mut sim = ready(|_| {});
    sim.perform(Some(1), button(true));
    let owner = {
        sim.auto.release = false;
        sim.user(UserEvent::Stop);
        sim.state.release_owner().expect("the button is down")
    };
    sim.answer_release(Err(ErrorKind::Transient));
    sim.auto.release = true;
    sim.run(2_500 * MS);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(sim.ways().1, Some(Way::Unavailable(Obstacle::NoSession)));
    for (next, ends) in [
        (None, false),
        (Some(other_target()), false),
        (Some(target()), true),
    ] {
        sim.session += 1;
        sim.start(next);
        sim.go_live();
        if next.is_some() {
            look(&mut sim);
        } else {
            assert_eq!(sim.ways().1, Some(Way::Unavailable(Obstacle::NoControl)));
        }
        assert_eq!(
            sim.state.release_owner(),
            (!ends).then_some(owner),
            "{next:?}"
        );
        assert_eq!(sim.is_open(), ends);
        sim.user(UserEvent::Stop);
        sim.run(2_500 * MS);
    }
}

/// A connection that has pressed nothing owes nothing, also if its own cleanup fails.
#[test]
fn ro_11_a_failed_first_cleanup_owes_nothing() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.start(Some(target()));
    sim.go_live();
    sim.answer_release(Err(ErrorKind::Transient));
    assert!(sim.has(ClosingCause::ReleasePending));
    assert_eq!(sim.state.release_owner(), None);
    sim.user(UserEvent::SelectControl(other_target()));
    let first = sim.control_epoch();
    assert_eq!(
        sim.release().0,
        first,
        "the new connection cleans up for itself"
    );
    assert_eq!(sim.state.release_owner(), None);
    sim.answer_release(Ok(()));
    sim.verify(support::ALL_VERIFIED);
    look(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.question(), None);
}

/// Neither the state nor the question shows which phone it is.
#[test]
fn ro_12_uc_17_nothing_prints_a_device_or_a_content() {
    let device = 918_273_645;
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.session = 0x00C0_FFEE_C0FF_EE00;
    sim.longest_us = Some(LIMIT);
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(mock(Some(device))));
    sim.go_live();
    sim.confirm();
    sim.auto.release = false;
    let sequence = sim.dispatch(None, key(true));
    sim.finish(sequence, Delivery::Unknown);
    sim.answer_release(Err(ErrorKind::Transient));
    leave(&mut sim, other_target());
    look(&mut sim);
    sim.run(LIMIT);
    let question = sim.question().expect("a question");
    assert!(question.operation().is_some() && question.release().is_some());
    let answer = RecoveryConfirmation::new(question, YES, YES);
    let asked = Effect::AskRecovery(question);
    let taken = Effect::WithdrawRecovery {
        session_id: sim.session,
        request_id: question.request_id(),
    };
    let outputs = [
        format!("{question:?} {question:#?}"),
        format!("{answer:?} {answer:#?}"),
        format!("{asked:?}"),
        format!("{:?}", Event::RecoveryConfirmed(Box::new(answer))),
        format!("{:?}", sim.state.recovery()),
        format!("{:?} {:?}", sim.state.release_owner(), sim.state.doubt()),
    ];
    for output in outputs {
        for secret in ["918273645", "36bb8a2d", "Key", "Page"] {
            assert!(!output.contains(secret), "{secret} appears in {output}");
        }
    }
    assert!(!format!("{:?}", sim.state).contains("918273645"));
    let session = sim.session.to_string();
    assert!(!format!("{question:?} {asked:?}").contains(&session));
    // The number of a session names no phone and no person. An effect needs it.
    assert!(format!("{taken:?}").contains("WithdrawRecovery"));
}

// --- ADR-0013: the user ends the doubt ---------------------------------------------------

/// Without any one condition, nobody is asked, and the state says which one it is.
#[test]
fn uc_01_every_condition_is_needed() {
    type Change = fn(&mut Sim);
    let cases: [(&str, Change, Obstacle); 10] = [
        ("the link is gone", lose_the_link, Obstacle::NotConnected),
        (
            "nothing is controlled",
            |sim| {
                sim.user(UserEvent::Stop);
                sim.run(3_000 * MS);
                sim.session += 1;
                sim.start(None);
                sim.go_live();
            },
            Obstacle::NoControl,
        ),
        (
            "no session",
            |sim| {
                sim.user(UserEvent::Stop);
                sim.run(3_000 * MS);
            },
            Obstacle::NoSession,
        ),
        (
            "locked",
            |sim| {
                sim.locked = Some(true);
                sim.run(2_000 * MS);
            },
            Obstacle::Locked,
        ),
        (
            "no authorization",
            |sim| {
                sim.auto.read_state = false;
                sim.run(1_000 * MS);
                sim.answer_state(Err(ErrorKind::AuthExpired));
            },
            Obstacle::NeedsUser,
        ),
        (
            "no picture",
            |sim| {
                sim.stream(StreamEvent::TransportClosed);
            },
            Obstacle::NoPicture,
        ),
        (
            "another sender",
            |sim| {
                sim.stream(StreamEvent::TransportClosed);
                sim.reconnect_stream(None);
                sim.run(200 * MS);
            },
            Obstacle::TargetUnconfirmed,
        ),
        (
            "a release runs",
            |sim| {
                sim.auto.release = false;
                let question = sim.question().expect("a question");
                sim.answer_recovery(question, YES, NO);
                sim.confirm(); // That takes the answer back, and the release still runs.
            },
            Obstacle::Checking,
        ),
        (
            "a check runs",
            |sim| {
                sim.auto.read_state = false;
                let question = sim.question().expect("a question");
                sim.answer_recovery(question, YES, NO);
                sim.confirm(); // The release has worked, and its check is missing.
            },
            Obstacle::Checking,
        ),
        (
            "nothing is known any more",
            |sim| {
                let state = std::mem::take(&mut sim.state);
                sim.state = state.with_remaining(TestCounter::RequestId, 0);
                sim.run(2_000 * MS);
            },
            Obstacle::NeedsUser,
        ),
    ];
    for (name, change, obstacle) in cases {
        let (mut sim, question) = asked(|_| {});
        change(&mut sim);
        assert_eq!(sim.question(), None, "{name}");
        assert_eq!(sim.ways().0, Some(Way::Unavailable(obstacle)), "{name}");
        assert!(!sim.is_open());
        // The old answer is worth nothing.
        sim.clear();
        sim.send(confirmation(question));
        assert_eq!((sim.releases(), ended(&sim)), (0, vec![]), "{name}");
        assert!(sim.state.doubt().is_some(), "{name}");
    }
    let (sim, ..) = doubtful(|_| {});
    let waits = Way::Unavailable(Obstacle::WaitsForEnd);
    assert_eq!((sim.question(), sim.ways().0), (None, Some(waits)));
}

/// The user confirms a phone for one connection and one picture. After either of them is another
/// one, that confirmation no longer allows the question (condition 5): the phone at the other end
/// can be another one than the phone of the command. The gate keeps its own rule and needs none.
#[test]
fn uc_01_the_target_is_confirmed_for_this_connection_and_this_picture() {
    type Change = fn(&mut Sim);
    let cases: [(&str, Change, (u64, u64)); 5] = [
        ("another connection", lose_the_link, (0, 1)),
        (
            "a retry by the user",
            |sim| {
                sim.user(UserEvent::RetryControl);
            },
            (0, 1),
        ),
        (
            "another picture of the same phone",
            |sim| {
                sim.stream(StreamEvent::TransportClosed);
                sim.reconnect_stream(Some(SameDeviceProof::for_test()));
            },
            (1, 0),
        ),
        (
            "both, the picture first",
            |sim| {
                sim.stream(StreamEvent::TransportClosed);
                sim.reconnect_stream(Some(SameDeviceProof::for_test()));
                lose_the_link(sim);
            },
            (1, 1),
        ),
        (
            "both, the connection first",
            |sim| {
                lose_the_link(sim);
                sim.run(5_000 * MS);
                sim.stream(StreamEvent::TransportClosed);
                sim.reconnect_stream(Some(SameDeviceProof::for_test()));
            },
            (1, 1),
        ),
    ];
    // An operation, a release, and both.
    for left in 0..3 {
        for (name, change, moved) in cases {
            if left == 1 && name == "a retry by the user" {
                continue; // The connection works, so there is nothing to try again.
            }
            let name = format!("{name}, {left}");
            let mut sim = match left {
                0 => asked(|_| {}).0,
                1 => owing(other_target()).0,
                _ => in_doubt_and_owing().0,
            };
            let old = sim.question().expect("a question");
            let is_about = (old.operation().is_some(), old.release().is_some());
            assert_eq!(is_about, (left != 1, left != 0), "{name}");
            let before = (sim.stream_epoch(), sim.control_epoch());
            sim.clear();
            change(&mut sim);
            sim.run(5_000 * MS);
            sim.frame();
            sim.run(MS);
            let now = (sim.stream_epoch(), sim.control_epoch());
            assert_eq!(now, (before.0 + moved.0, before.1 + moved.1), "{name}");
            let is_ready = sim.view().control.state == ControlState::Ready;
            assert_eq!(is_ready, !is_about.0, "{name}: connected again");
            assert!(!sim.is_open(), "{name}");
            // Everything else is there, and time does not help.
            sim.run(600_000 * MS);
            assert_eq!(sim.question(), None, "{name}");
            let needs_a_look = Some(Way::Unavailable(Obstacle::TargetUnconfirmed));
            let expected = (
                needs_a_look.filter(|_| is_about.0),
                needs_a_look.filter(|_| is_about.1),
            );
            assert_eq!(sim.ways(), expected, "{name}");
            assert!(!sim.has(ClosingCause::TargetUnconfirmed), "{name}");
            sim.clear();
            sim.send(confirmation(old));
            assert_eq!((sim.releases(), ended(&sim)), (0, vec![]), "{name}");
            // The same question again, with a number of its own.
            sim.confirm();
            let new = sim.question().unwrap_or_else(|| panic!("{name}"));
            assert!(new.request_id() > old.request_id(), "{name}");
            assert_eq!(new.operation(), old.operation(), "{name}");
            assert_eq!(new.release(), old.release(), "{name}");
            sim.answer_recovery(new, YES, YES);
            assert!(sim.state.doubt().is_none(), "{name}");
            assert_eq!(sim.state.release_owner(), None, "{name}");
        }
    }
}

/// The backend that pressed is connected again, and its release has failed twice.
fn own_release_failed() -> Sim {
    let mut sim = ready(|_| {});
    sim.auto.release = false;
    let sequence = sim.dispatch(None, key(true));
    sim.finish(sequence, Delivery::Unknown);
    sim.answer_release(Err(ErrorKind::Transient));
    lose_the_link(&mut sim);
    sim.run(5_000 * MS);
    sim.answer_release(Err(ErrorKind::Transient));
    sim.run(LIMIT);
    assert_eq!(sim.control_epoch(), 2);
    sim
}

/// The release of the same backend needs no word of the user. So the state does not ask for a look
/// at the phone that would not help, also after a reconnect.
#[test]
fn uc_01_a_look_at_the_phone_is_no_reason_for_its_own_release() {
    let mut sim = own_release_failed();
    let needs_a_look = Way::Unavailable(Obstacle::TargetUnconfirmed);
    let has_failed = Way::Unavailable(Obstacle::ReleaseFailed);
    assert_eq!(sim.ways(), (Some(needs_a_look), Some(has_failed)));
    sim.confirm();
    assert_eq!(sim.ways(), (Some(Way::Offered), Some(has_failed)));
    // The same for a picture.
    sim.stream(StreamEvent::TransportClosed);
    let needs_a_picture = Way::Unavailable(Obstacle::NoPicture);
    assert_eq!(sim.ways(), (Some(needs_a_picture), Some(has_failed)));
}

/// If something else stands in the way of its own release, the state says what it is.
#[test]
fn uc_01_its_own_release_names_what_stands_in_the_way() {
    type Change = fn(&mut Sim);
    let cases: [(&str, Change, Obstacle); 3] = [
        (
            "the link is gone",
            |sim| {
                sim.auto.connect = false;
                lose_the_link(sim);
            },
            Obstacle::NotConnected,
        ),
        (
            "locked",
            |sim| {
                sim.locked = Some(true);
                sim.run(2_000 * MS);
            },
            Obstacle::Locked,
        ),
        (
            "no authorization",
            |sim| {
                sim.auto.read_state = false;
                sim.run(1_000 * MS);
                sim.answer_state(Err(ErrorKind::AuthExpired));
            },
            Obstacle::NeedsUser,
        ),
    ];
    for (name, change, obstacle) in cases {
        let mut sim = own_release_failed();
        change(&mut sim);
        let expected = Some(Way::Unavailable(obstacle));
        assert_eq!(sim.ways(), (expected, expected), "{name}");
        assert!(sim.state.release_owner().is_some(), "{name}");
    }
}

/// Exactly at the limit is late enough. One microsecond before is not.
#[test]
fn uc_02_the_limit_of_the_backend() {
    for limit in [0, PATH_A_US - 1, PATH_A_US, PATH_A_US + 1, LIMIT, HOUR] {
        let (mut sim, _, since_us) = doubtful(|sim| sim.longest_us = Some(limit));
        let at_us = since_us + limit.max(PATH_A_US);
        // The evidence goes on until close to the limit.
        let near = (at_us - since_us) / (200 * MS) * (200 * MS);
        sim.run(near.saturating_sub(200 * MS));
        sim.prove(1);
        sim.wait(at_us - 1 - sim.now);
        assert_eq!(sim.question(), None, "{limit}");
        let early = if limit > PATH_A_US {
            Obstacle::TooEarly
        } else {
            Obstacle::WaitsForEnd // That comes first, whatever the backend says.
        };
        assert_eq!(sim.ways().0, Some(Way::Unavailable(early)), "{limit}");
        sim.wait(1);
        assert_eq!(sim.now, at_us);
        assert_eq!(sim.ways().0, Some(Way::Offered), "{limit}");
        assert!(sim.question().is_some());
        assert_eq!(
            sim.log
                .iter()
                .filter(|(_, e)| matches!(e, Effect::AskRecovery(_)))
                .count(),
            1
        );
    }
}

/// Without a limit, or with one that no clock can show, nobody is ever asked.
#[test]
fn uc_03_without_a_limit_nobody_is_asked() {
    for limit in [None, Some(u64::MAX), Some(u64::MAX - 1_000_000)] {
        let (mut sim, command, _) = doubtful(|sim| sim.longest_us = limit);
        sim.run(PATH_A_US);
        for _ in 0..10 {
            assert_eq!(sim.ways().0, Some(Way::Unavailable(Obstacle::LimitUnknown)));
            assert_eq!(sim.question(), None);
            assert!(is_closed(&sim, command));
            sim.run(HOUR / 10);
        }
        // The other ways are still there.
        sim.report_end(command.control_epoch, command.sequence);
        assert_eq!(ended(&sim), [Path::ReportedEnd]);
        assert!(sim.is_open());
    }
}

/// The session ends before the backend has answered. So it never says how long the command can
/// still act, and nobody may take zero or the limit of another command for it.
#[test]
fn uc_03_a_command_without_an_answer_has_no_limit() {
    let mut sim = ready(|_| {});
    sim.dispatch(None, key(true));
    sim.user(UserEvent::Stop);
    sim.run(3_000 * MS);
    let command = sim.state.doubt().expect("no answer came").command();
    sim.session += 1;
    sim.start(Some(target()));
    sim.go_live();
    look(&mut sim);
    assert_eq!(sim.view().control.state, ControlState::Recovering);
    for _ in 0..10 {
        let obstacle = Way::Unavailable(Obstacle::LimitUnknown);
        assert_eq!(sim.ways().0, Some(obstacle));
        assert!(sim.question().is_none() && is_closed(&sim, command));
        sim.run(HOUR / 10);
    }
}

/// Half an answer is none, and it does not use the question up.
#[test]
fn uc_04_both_statements_are_needed() {
    let (mut sim, question) = asked(|_| {});
    sim.clear();
    let ignored = sim.state.counters().ignored;
    let before = &sim.state.recovery();
    for (count, (is_affected_phone, has_stopped)) in
        (1..).zip([(false, false), (true, false), (false, true)])
    {
        let half = Statements {
            is_affected_phone,
            has_stopped,
        };
        // Nothing is asked about a release, so what the user says about one counts for nothing.
        sim.answer_recovery(question, half, YES);
        assert_eq!(sim.state.counters().ignored, ignored + count);
        assert_eq!((sim.releases(), &sim.state.recovery()), (0, before));
    }
    assert_eq!(Statements::default(), NO, "no box is ticked in advance");
    sim.answer_recovery(question, YES, NO);
    assert_eq!(ended(&sim), [Path::User]);
}

#[test]
fn uc_05_an_answer_counts_once() {
    let (mut sim, question) = asked(|_| {});
    sim.clear();
    let stale = sim.state.counters().stale;
    // Both in one turn.
    sim.send_batch(vec![confirmation(question), confirmation(question)]);
    assert_eq!(sim.state.counters().stale, stale + 1);
    assert_eq!((sim.releases(), ended(&sim).len()), (1, 1));
    // The window has closed it already.
    let withdrawn = |effect: &Effect| matches!(effect, Effect::WithdrawRecovery { .. });
    assert_eq!(sim.count(withdrawn), 0);
    // And later, when input is open.
    assert!(sim.is_open());
    sim.send(confirmation(question));
    assert_eq!(sim.state.counters().stale, stale + 2);
    assert!(sim.is_open());
    assert_eq!(sim.releases(), 1);
}

#[test]
fn uc_06_every_part_of_the_question_is_compared() {
    let (mut sim, question) = asked(|_| {});
    let id = question.request_id();
    let session = sim.session;
    let epochs = (sim.stream_epoch(), sim.control_epoch());
    let operation = question.operation().expect("a command");
    let build = |id, session, epochs, operation| {
        RecoveryQuestion::for_test(id, session, epochs, Some(operation), None)
    };
    assert_eq!(build(id, session, epochs, operation), question);
    let command = |change: fn(&mut CommandIdentity)| {
        let mut other = operation;
        change(&mut other.command);
        other
    };
    let wda = AskedOperation {
        backend: BackendKind::Wda,
        ..operation
    };
    let wrong = [
        build(id + 1, session, epochs, operation),
        build(id - 1, session, epochs, operation),
        build(id, session + 1, epochs, operation),
        build(id, session, (epochs.0 + 1, epochs.1), operation),
        build(id, session, (epochs.0, epochs.1 + 1), operation),
        build(id, session, epochs, command(|it| it.session_id += 1)),
        build(id, session, epochs, command(|it| it.control_epoch += 1)),
        build(id, session, epochs, command(|it| it.sequence += 1)),
        build(id, session, epochs, wda),
        RecoveryQuestion::for_test(id, session, epochs, None, None),
        RecoveryQuestion::for_test(
            id,
            session,
            epochs,
            Some(operation),
            Some(AskedRelease {
                owner: ReleaseOwner {
                    backend: BackendKind::Mock,
                    control_epoch: epochs.1,
                },
                selection: 1,
            }),
        ),
    ];
    sim.clear();
    for (count, wrong) in (1..).zip(wrong) {
        let stale = sim.state.counters().stale;
        sim.send(confirmation(wrong));
        assert_eq!(sim.state.counters().stale, stale + 1, "{count}");
        assert_eq!(sim.question(), Some(question), "{count}");
        assert_eq!(sim.releases(), 0, "{count}");
    }
    sim.send(confirmation(question));
    assert_eq!(ended(&sim), [Path::User]);
}

/// Something changes between the question and the answer. There is a new question then.
#[test]
fn uc_07_a_change_takes_the_question_back() {
    type Change = fn(&mut Sim);
    let cases: [(&str, Change); 6] = [
        ("a new connection", |sim| {
            lose_the_link(sim);
            sim.run(5_000 * MS);
            look(sim);
        }),
        ("a retry by the user", |sim| {
            sim.user(UserEvent::RetryControl);
            sim.run(5_000 * MS);
            look(sim);
        }),
        ("another backend", |sim| {
            sim.user(UserEvent::SelectControl(other_target()));
            sim.run(MS);
            look(sim);
        }),
        ("a new session", |sim| {
            sim.user(UserEvent::Stop);
            sim.run(3_000 * MS);
            sim.session += 1;
            sim.start(Some(target()));
            sim.go_live();
            look(sim);
        }),
        ("a new stream", |sim| {
            sim.stream(StreamEvent::TransportClosed);
            sim.reconnect_stream(None);
            sim.run(MS);
            look(sim);
        }),
        ("the target confirmed again", |sim| sim.confirm()),
    ];
    for (name, change) in cases {
        let (mut sim, old) = asked(|_| {});
        let command = old.operation().expect("a command").command;
        sim.clear();
        change(&mut sim);
        assert_eq!(withdrawn(&sim)[0], old.request_id(), "{name}");
        let new = sim
            .question()
            .unwrap_or_else(|| panic!("{name}: {:?}", sim.ways()));
        assert!(new.request_id() > old.request_id(), "{name}");
        assert_eq!(
            new.operation(),
            old.operation(),
            "{name}: about the same command"
        );
        sim.clear();
        let stale = sim.state.counters().stale;
        sim.send(confirmation(old));
        assert_eq!(sim.state.counters().stale, stale + 1, "{name}");
        assert_eq!((sim.releases(), sim.question()), (0, Some(new)), "{name}");
        assert!(is_closed(&sim, command), "{name}");
        sim.send(confirmation(new));
        assert_eq!(ended(&sim), [Path::User], "{name}");
        assert!(sim.is_open(), "{name}: {:?}", sim.causes());
    }
}

/// Something that the question needed was gone for a moment, after the answer and before its
/// release has worked. The user has said nothing about the time since, so the answer is worth
/// nothing, also if everything looks as before.
#[test]
fn uc_07_the_answer_ends_with_what_the_question_needed() {
    for is_lock in [true, false] {
        let (mut sim, question) = asked(|_| {});
        let command = question.operation().expect("a command").command;
        sim.auto.release = false;
        sim.answer_recovery(question, YES, NO);
        if is_lock {
            let (session_id, control_epoch) = (sim.session, sim.control_epoch());
            let (sender, mut receiver) = backend_events(session_id, control_epoch);
            for kind in [
                BackendEventKind::DeviceLocked,
                BackendEventKind::DeviceUnlocked,
            ] {
                sender.send(kind, sim.now);
                sim.observe(receiver.read());
                sim.wait(MS);
            }
        } else {
            sim.stream(StreamEvent::TransportClosed);
            sim.reconnect_stream(Some(SameDeviceProof::for_test()));
        }
        sim.auto.release = true;
        sim.answer_release(Ok(()));
        sim.run(1_500 * MS);
        assert!(is_closed(&sim, command), "lock: {is_lock}");
        assert_eq!(ended(&sim), [], "lock: {is_lock}");
        if !is_lock {
            // The picture is a new one, so the user looks at the phone again (condition 5).
            assert_eq!(sim.question(), None);
            sim.confirm();
        }
        let next = sim.question().expect("everything is there again");
        assert!(next.request_id() > question.request_id());
        sim.confirm_recovery();
        sim.run(100 * MS);
        assert_eq!(ended(&sim), [Path::User], "lock: {is_lock}");
    }
}

/// The same, if no new receiver starts. The numbers of the stream and of control stay as they were
/// then, so the confirmed target alone does not show that the picture is gone.
#[test]
fn uc_07_the_answer_ends_with_the_picture_also_without_a_new_receiver() {
    let (mut sim, question) = asked(|_| {});
    let command = question.operation().expect("a command").command;
    sim.auto.release = false;
    sim.answer_recovery(question, YES, NO);
    let epochs = (sim.stream_epoch(), sim.control_epoch());
    sim.stream(StreamEvent::Fatal);
    sim.auto.release = true;
    sim.answer_release(Ok(()));
    sim.run(1_500 * MS);
    assert_eq!((sim.stream_epoch(), sim.control_epoch()), epochs);
    assert!(is_closed(&sim, command));
    assert_eq!(ended(&sim), []);
    let no_picture = Some(Way::Unavailable(Obstacle::NoPicture));
    assert_eq!((sim.ways().0, sim.question()), (no_picture, None));
}

/// The limit passes, and the same turn takes away what the question needs. No window gets a
/// question that is over already.
#[test]
fn uc_07_no_question_in_the_middle_of_a_turn() {
    let (mut sim, _, since_us) = doubtful(|_| {});
    sim.run(LIMIT - 200 * MS);
    sim.prove(1);
    let session_id = sim.session;
    let stream_epoch = sim.stream_epoch();
    sim.now = since_us + LIMIT;
    sim.clear();
    sim.send_batch(vec![
        Event::Ui {
            session_id,
            event: UiEvent::DpiChanged(support::dpi(120)),
        },
        Event::Stream {
            session_id,
            stream_epoch,
            event: StreamEvent::TransportClosed,
        },
    ]);
    let asks = |effect: &Effect| matches!(effect, Effect::AskRecovery(_));
    assert_eq!((sim.count(asks), withdrawn(&sim)), (0, vec![]));
    let no_picture = Some(Way::Unavailable(Obstacle::NoPicture));
    assert_eq!(sim.ways().0, no_picture);
}

/// An answer that nobody could give yet: the question goes out in the same turn.
#[test]
fn uc_07_nobody_answers_a_question_that_no_window_showed() {
    let (mut sim, old) = asked(|_| {});
    let id = old.request_id();
    let command = old.operation().expect("a command").command;
    let build = |id| {
        let epochs = (sim.stream_epoch(), sim.control_epoch());
        RecoveryQuestion::for_test(id, sim.session, epochs, old.operation(), None)
    };
    // The next numbers are easy to guess.
    let guesses = (1..=3).map(|next| confirmation(build(id + next)));
    let confirmed = Event::TargetConfirmed(TargetConfirmation::for_test(
        sim.session,
        sim.stream_epoch(),
        sim.control_epoch(),
    ));
    let mut events = vec![confirmed];
    events.extend(guesses);
    sim.clear();
    let stale = sim.state.counters().stale;
    sim.send_batch(events);
    assert_eq!(sim.state.counters().stale, stale + 3);
    assert_eq!((sim.releases(), ended(&sim)), (0, vec![]));
    assert!(is_closed(&sim, command));
    assert_eq!(sim.question().expect("the new one").request_id(), id + 1);
}

/// The answer to an old doubt comes when another one exists.
#[test]
fn uc_08_the_answer_to_an_older_doubt() {
    let (mut sim, old) = asked(|_| {});
    let command = old.operation().expect("a command").command;
    // Another path is faster than the user.
    sim.report_end(command.control_epoch, command.sequence);
    assert!(sim.is_open());
    let sequence = sim.lose_a_command();
    let stale = sim.state.counters().stale;
    sim.clear();
    sim.send(confirmation(old));
    sim.run(LIMIT);
    let new = sim.question().expect("a new one");
    assert_eq!(
        new.operation().expect("a command").command.sequence,
        sequence
    );
    sim.send(confirmation(old));
    assert_eq!(sim.state.counters().stale, stale + 2);
    assert_eq!((sim.releases(), ended(&sim)), (0, vec![]));
    assert!(sim.state.doubt().is_some());
}

/// The whole path in a later session. Input opens only when nothing else keeps it closed.
#[test]
fn uc_09_a_later_session() {
    let (mut sim, command, _) = doubtful(|_| {});
    sim.user(UserEvent::Stop);
    sim.run(3_000 * MS);
    sim.session += 1;
    sim.start(Some(target()));
    sim.go_live();
    sim.run(LIMIT);
    assert_eq!(sim.question(), None);
    let missing = Way::Unavailable(Obstacle::TargetUnconfirmed);
    assert_eq!(
        sim.ways().0,
        Some(missing),
        "the phone in view may be another one"
    );
    look(&mut sim);
    let question = sim.question().expect("now");
    assert_eq!(question.operation().expect("a command").command, command);
    assert_ne!(command.session_id, sim.session);
    sim.auto.read_state = false;
    sim.answer_recovery(question, YES, NO);
    // Something else closes input before the end.
    sim.ui(UiEvent::AreaChanged(None));
    sim.answer_state(Ok(()));
    assert_eq!(ended(&sim), [Path::User]);
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert_eq!(
        sim.causes(),
        [ClosingCause::GeometryPending].into_iter().collect()
    );
    sim.auto.read_state = true;
    sim.ui(UiEvent::AreaChanged(Some(support::area(800.0, 1200.0))));
    look(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// Every step after the answer can fail. The answer is used up then, and another one is needed.
#[test]
fn uc_10_a_step_after_the_answer_fails() {
    type Answer = fn(&mut Sim);
    let steps: [(&str, Answer); 6] = [
        ("the release", |sim| {
            sim.answer_release(Err(ErrorKind::Transient));
        }),
        ("the release takes too long", |sim| {
            sim.answer_release(Err(ErrorKind::Timeout));
        }),
        ("the check", |sim| {
            sim.answer_release(Ok(()));
            sim.answer_state(Err(ErrorKind::Transient));
        }),
        ("the abilities", |sim| {
            sim.answer_release(Ok(()));
            sim.answer_state(Err(ErrorKind::CapabilityChanged));
        }),
        ("the metrics", |sim| {
            // An absolute backend cannot work without them.
            sim.answer_release(Ok(()));
            sim.metrics = None;
            sim.answer_state(Ok(()));
        }),
        ("the phone is locked", |sim| {
            sim.answer_release(Ok(()));
            sim.locked = Some(true);
            sim.answer_state(Ok(()));
        }),
    ];
    for (name, fail) in steps {
        let mut sim = Sim::active_with(CoordinateMode::Absolute, |sim| {
            sim.longest_us = Some(LIMIT);
        });
        sim.lose_a_command();
        let metrics = sim.metrics;
        sim.run(LIMIT);
        let question = sim.question().expect("a question");
        let command = question.operation().expect("a command").command;
        sim.auto.release = false;
        sim.auto.read_state = false;
        sim.clear();
        sim.answer_recovery(question, YES, NO);
        fail(&mut sim);
        // Only the metrics leave a link where everything else is in order.
        let is_asked = sim.question().is_some();
        assert_eq!(is_asked, name == "the metrics", "{:?}", sim.ways());
        assert!(is_closed(&sim, command), "{name}");
        assert_eq!(ended(&sim), [], "{name}");
        // Everything works again. That alone is not enough.
        sim.auto = Auto::ALL;
        sim.metrics = metrics;
        if sim.locked == Some(true) {
            sim.locked = Some(false);
            sim.send(news(&sim, BackendEventKind::DeviceUnlocked));
        }
        sim.run(10_000 * MS);
        sim.send(confirmation(question));
        assert!(is_closed(&sim, command), "{name}");
        if sim.question().is_none() {
            look(&mut sim); // The connection is a new one.
        }
        let new = sim
            .question()
            .unwrap_or_else(|| panic!("{name}: {:?}", sim.ways()));
        assert!(new.request_id() > question.request_id(), "{name}");
        assert_eq!(ended(&sim), [], "{name}");
        sim.answer_recovery(new, YES, NO);
        assert_eq!(ended(&sim), [Path::User], "{name}");
    }
}

/// The user said that nothing is pressed on the phone of the old backend. That ends the pending
/// release only after a new release and a good check, and any failure before that uses the answer
/// up. The words of the user alone, and a release alone, end nothing.
#[test]
fn uc_10_a_confirmed_release_ends_only_after_a_good_check() {
    type Fail = fn(&mut Sim);
    let steps: [(&str, Fail); 9] = [
        ("the release", |sim| {
            sim.answer_release(Err(ErrorKind::Transient));
        }),
        ("the release takes too long", |sim| {
            sim.answer_release(Err(ErrorKind::Timeout));
        }),
        ("the link before the release", lose_the_link),
        ("the check", |sim| {
            sim.answer_release(Ok(()));
            sim.answer_state(Err(ErrorKind::Transient));
        }),
        ("the abilities", |sim| {
            sim.answer_release(Ok(()));
            sim.answer_state(Err(ErrorKind::CapabilityChanged));
        }),
        ("the phone is locked", |sim| {
            sim.answer_release(Ok(()));
            sim.locked = Some(true);
            sim.answer_state(Ok(()));
        }),
        ("the link before the check", |sim| {
            sim.answer_release(Ok(()));
            lose_the_link(sim);
        }),
        ("the picture before the check", |sim| {
            sim.answer_release(Ok(()));
            sim.stream(StreamEvent::TransportClosed);
            sim.answer_state(Ok(()));
        }),
        ("another look at the phone before the check", |sim| {
            sim.answer_release(Ok(()));
            sim.confirm();
            sim.answer_state(Ok(()));
        }),
    ];
    let epochs = |sim: &Sim| (sim.stream_epoch(), sim.control_epoch());
    let mut on_the_same_link = Vec::new();
    for with_doubt in [false, true] {
        for (step, fail) in steps {
            let name = format!("{step}, {with_doubt}");
            let (mut sim, question) = if with_doubt {
                in_doubt_and_owing()
            } else {
                let (sim, _) = owing(other_target());
                let question = sim.question().expect("a question");
                (sim, question)
            };
            let owner = sim.state.release_owner().expect("something is owed");
            let assert_left = |sim: &Sim, when: &str| {
                assert_eq!(sim.state.release_owner(), Some(owner), "{name}, {when}");
                assert_eq!(sim.reports(Report::ReleaseConfirmed), 0, "{name}, {when}");
                assert_eq!(sim.state.doubt().is_some(), with_doubt, "{name}, {when}");
                assert!(!sim.is_open(), "{name}, {when}");
            };
            let before = epochs(&sim);
            sim.auto.release = false;
            sim.auto.read_state = false;
            sim.clear();
            sim.send(confirmation(question));
            assert_eq!(sim.releases(), 1, "{name}");
            assert_left(&sim, "after the answer");
            fail(&mut sim);
            assert_left(&sim, "after the failure");
            // Everything works again. That alone is not enough, and the old answer is used up.
            sim.auto = Auto::ALL;
            if sim.locked == Some(true) {
                sim.locked = Some(false);
                sim.send(news(&sim, BackendEventKind::DeviceUnlocked));
            }
            if sim.view().presentation.stream != StreamState::Live {
                sim.reconnect_stream(None);
            }
            sim.run(10_000 * MS);
            sim.send(confirmation(question));
            assert_left(&sim, "after everything works");
            // The same connection and the same picture: a new question comes by itself. If a new
            // look brought it, that would also hide an old answer that still counts.
            let is_same = epochs(&sim) == before;
            assert_eq!(sim.question().is_some(), is_same, "{name}");
            if is_same {
                on_the_same_link.push(name.clone());
            } else {
                look(&mut sim);
            }
            let new = sim.question();
            let new = new.unwrap_or_else(|| panic!("{name}: {:?}", sim.ways()));
            assert!(new.request_id() > question.request_id(), "{name}");
            sim.send(confirmation(new));
            assert_eq!(sim.state.release_owner(), None, "{name}");
            assert_eq!(sim.reports(Report::ReleaseConfirmed), 1, "{name}");
            assert!(sim.is_open(), "{name}: {:?}", sim.causes());
        }
    }
    // Without a doubt, a release that fails costs the connection. So does a loss.
    assert_eq!(on_the_same_link.len(), 8, "{on_the_same_link:?}");
}

/// Another check replaces the one that runs: an event was lost, or the abilities changed.
fn replace_the_check(sim: &mut Sim, by_abilities: bool) {
    let before = sim.last_state_request().1;
    let event = if by_abilities {
        sim.capabilities.capability_revision += 1;
        let capability_revision = sim.capabilities.capability_revision;
        news(
            sim,
            BackendEventKind::CapabilitiesChanged {
                capability_revision,
            },
        )
    } else {
        let mut snapshot = empty_snapshot();
        snapshot.lost_events = 1;
        snapshot.last_sequence = 1;
        Event::Control {
            session_id: sim.session,
            control_epoch: sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(snapshot)),
        }
    };
    sim.send(event);
    assert_ne!(sim.last_state_request().1, before, "another check");
}

/// The user has answered about a release, or about both. The release has worked, and the check
/// runs. Returns the question.
fn checking(with_doubt: bool, mode: CoordinateMode) -> (Sim, RecoveryQuestion) {
    let (mut sim, question) = if with_doubt {
        in_doubt_and_owing()
    } else {
        let (sim, _) = owing(other_target());
        let question = sim.question().expect("a question");
        (sim, question)
    };
    sim.capabilities.coordinate_mode = mode;
    if mode.accepts_absolute() {
        sim.metrics = Some(support::portrait());
        sim.orientation = Some(Orientation::Portrait);
    }
    sim.auto.read_state = false;
    sim.clear();
    sim.send(confirmation(question));
    assert_eq!(sim.releases(), 1);
    (sim, question)
}

/// So many pictures, one after each pause.
fn show(sim: &mut Sim, count: u32, pause_us: u64) {
    for _ in 0..count {
        sim.frame();
        sim.run(pause_us);
    }
}

/// The check that replaced the other one is good. Either everything is over now, or nothing is,
/// and the user is asked again.
fn next_check_is_good(sim: &mut Sim, question: RecoveryQuestion, still_counts: bool, name: &str) {
    let is_left = |sim: &Sim| {
        (
            sim.state.doubt().is_some(),
            sim.state.release_owner().is_some(),
        )
    };
    let before = is_left(sim);
    assert!(before.1, "{name}: too early");
    sim.wait(MS);
    sim.answer_state(Ok(()));
    let after = if still_counts { (false, false) } else { before };
    assert_eq!(is_left(sim), after, "{name}");
    sim.auto.read_state = true;
    show(sim, 5, 1_000 * MS);
    assert_eq!(sim.is_open(), still_counts, "{name}: {:?}", sim.causes());
    if !still_counts {
        let new = sim.question().expect("asked again");
        assert!(new.request_id() > question.request_id(), "{name}");
        sim.send(confirmation(new));
        assert_eq!(is_left(sim), (false, false), "{name}");
        show(sim, 5, 1_000 * MS);
        assert!(sim.is_open(), "{name}: {:?}", sim.causes());
    }
}

/// Changes a good reading of a check that began at this time.
type Spoil = fn(&mut StateReading, u64);

/// Everything that makes a check a bad one although the backend answered, and whether only a
/// backend with positions is concerned.
const SPOILS: [(&str, bool, Spoil); 7] = [
    ("no metrics", true, |reading, _| reading.metrics = None),
    ("late metrics", true, |reading, _| {
        reading.are_metrics_late = true
    }),
    ("metrics that cannot be", true, |reading, _| {
        reading.metrics.as_mut().expect("metrics").width_pt = 0.0;
    }),
    (
        "a report from before the check",
        false,
        |reading, began_us| {
            reading.health.observed_us = began_us - 1;
        },
    ),
    (
        "a report from after the limit",
        false,
        |reading, began_us| {
            reading.health.observed_us = began_us + 1_500 * MS + 1;
        },
    ),
    ("a report from the future", false, |reading, _| {
        reading.health.observed_us = u64::MAX;
    }),
    ("abilities that are too old", false, |reading, _| {
        reading.capabilities.capability_revision = 0;
    }),
];

/// After the release that follows the answer, news replace the check that runs, and its result
/// comes after that. If it is a bad one, it is a failure after the answer like any other: the
/// good check after it ends nothing (ADR-0013, point 4). If it is good, the answer still counts.
#[test]
fn uc_10_a_check_that_was_replaced_uses_the_answer_up_too() {
    type Case = (
        String,
        CoordinateMode,
        Option<ErrorKind>,
        Option<Spoil>,
        bool,
    );
    let errors = [
        ErrorKind::Transient,
        ErrorKind::Timeout,
        ErrorKind::Internal,
    ];
    let mut cases: Vec<Case> = Vec::new();
    for mode in [
        CoordinateMode::None,
        CoordinateMode::Relative,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
    ] {
        cases.push((format!("good, {mode:?}"), mode, None, None, true));
        for (name, needs_positions, spoil) in SPOILS {
            // Only a backend that knows nothing but positions cannot work without the metrics.
            let counts = needs_positions && mode != CoordinateMode::Absolute;
            if mode.accepts_absolute() || !needs_positions {
                cases.push((format!("{name}, {mode:?}"), mode, None, Some(spoil), counts));
            }
        }
    }
    for kind in errors {
        let mode = CoordinateMode::Relative;
        cases.push((format!("{kind:?}"), mode, Some(kind), None, false));
    }
    for by_abilities in [false, true] {
        for with_doubt in [false, true] {
            for (case, mode, error, spoil, still_counts) in &cases {
                let name = format!("{case}, {by_abilities}, {with_doubt}");
                let (mut sim, question) = checking(with_doubt, *mode);
                let (began_us, request_id) = sim.last_state_request();
                show(&mut sim, 4, 500 * MS);
                replace_the_check(&mut sim, by_abilities);
                let mut reading = sim.state_reading();
                reading.health.observed_us = began_us;
                if let Some(spoil) = spoil {
                    spoil(&mut reading, began_us);
                }
                let answer = |result| ControlEvent::StateRead {
                    request_id,
                    began_us,
                    result,
                };
                sim.control(answer(
                    error.map_or(Ok(Box::new(reading)), |kind| Err(kind.into())),
                ));
                if *still_counts {
                    // A check has one answer. Whatever comes after it is about nothing.
                    let stale = sim.state.counters().stale;
                    let mut late = sim.state_reading();
                    late.health.observed_us = 0;
                    sim.control(answer(Ok(Box::new(late))));
                    assert_eq!(sim.state.counters().stale, stale + 1, "{name}");
                }
                next_check_is_good(&mut sim, question, *still_counts, &name);
            }
        }
    }
}

/// The health report of a check with positions comes first. If it was no good one, the answer is
/// used up, also if news end the check before its metrics are there. Then nobody hears its end.
#[test]
fn uc_10_a_bad_report_uses_the_answer_up_before_the_check_ends() {
    let spoils = SPOILS
        .iter()
        .filter(|(_, needs_positions, _)| !needs_positions);
    let spoils = spoils.map(|(name, _, spoil)| (*name, Some(*spoil)));
    for (case, spoil) in spoils.chain([("good", None)]) {
        for is_replaced_first in [false, true] {
            for with_doubt in [false, true] {
                let name = format!("{case}, {is_replaced_first}, {with_doubt}");
                let (mut sim, question) = checking(with_doubt, CoordinateMode::Absolute);
                let (began_us, request_id) = sim.last_state_request();
                show(&mut sim, 4, 500 * MS);
                let mut reading = sim.state_reading();
                reading.health.observed_us = began_us;
                if let Some(spoil) = spoil {
                    spoil(&mut reading, began_us);
                }
                let report = ControlEvent::HealthChecked {
                    request_id,
                    began_us,
                    health: reading.health,
                    capability_revision: reading.capabilities.capability_revision,
                };
                if is_replaced_first {
                    replace_the_check(&mut sim, false);
                    sim.control(report);
                } else {
                    sim.control(report);
                    replace_the_check(&mut sim, false);
                }
                next_check_is_good(&mut sim, question, spoil.is_none(), &name);
            }
        }
    }
}

/// The abilities change while the check runs. If it still brings the old ones, it is no good check,
/// and neither is its first part. The user is asked once more.
#[test]
fn uc_10_abilities_from_before_the_change_use_the_answer_up() {
    for is_first_part in [false, true] {
        for with_doubt in [false, true] {
            let name = format!("{is_first_part}, {with_doubt}");
            let (mut sim, question) = checking(with_doubt, CoordinateMode::Relative);
            let (began_us, request_id) = sim.last_state_request();
            let reading = sim.state_reading();
            assert_eq!(reading.health.observed_us, began_us);
            replace_the_check(&mut sim, true);
            sim.control(if is_first_part {
                ControlEvent::HealthChecked {
                    request_id,
                    began_us,
                    health: reading.health,
                    capability_revision: reading.capabilities.capability_revision,
                }
            } else {
                ControlEvent::StateRead {
                    request_id,
                    began_us,
                    result: Ok(Box::new(reading)),
                }
            });
            next_check_is_good(&mut sim, question, false, &name);
        }
    }
}

/// Without an answer of the user, a good check that another one has replaced is about nothing.
#[test]
fn uc_10_without_an_answer_a_replaced_check_is_stale() {
    for by_abilities in [false, true] {
        let mut sim = ready(|_| {});
        sim.auto.read_state = false;
        sim.run(1_000 * MS);
        let (began_us, request_id) = sim.last_state_request();
        replace_the_check(&mut sim, by_abilities);
        assert!(sim.last_state_request().1 > request_id);
        let before = sim.state.clone();
        let mut reading = sim.state_reading();
        reading.health.observed_us = began_us;
        sim.control(ControlEvent::StateRead {
            request_id,
            began_us,
            result: Ok(Box::new(reading)),
        });
        assert_eq!(sim.state.counters().stale, before.counters().stale + 1);
        assert!(sim.state.same_core(&before), "{by_abilities}");
    }
}

/// A heartbeat runs when the user answers, and the release waits for the test. Returns when the
/// heartbeat began, and its number.
fn answered_during_a_heartbeat(with_doubt: bool) -> (Sim, RecoveryQuestion, u64, u64) {
    let (mut sim, question) = if with_doubt {
        in_doubt_and_owing()
    } else {
        let (sim, _) = owing(other_target());
        let question = sim.question().expect("a question");
        (sim, question)
    };
    sim.auto.read_state = false;
    let before = sim.last_state_request().1;
    sim.run(1_000 * MS);
    let (began_us, request_id) = sim.last_state_request();
    assert_ne!(request_id, before, "a heartbeat");
    sim.wait(MS);
    sim.auto.release = false;
    sim.send(confirmation(question));
    (sim, question, began_us, request_id)
}

/// A good check that began before the release ends nothing, whether the release still runs or has
/// already worked.
#[test]
fn uc_10_a_good_check_from_before_the_release_ends_nothing() {
    for with_doubt in [false, true] {
        for has_worked in [false, true] {
            let name = format!("{with_doubt}, {has_worked}");
            let (mut sim, question, began_us, request_id) = answered_during_a_heartbeat(with_doubt);
            let owner = sim.state.release_owner();
            assert!(owner.is_some(), "{name}");
            let mut reading = sim.state_reading();
            reading.health.observed_us = began_us;
            let good = ControlEvent::StateRead {
                request_id,
                began_us,
                result: Ok(Box::new(reading)),
            };
            sim.wait(MS);
            if has_worked {
                sim.answer_release(Ok(()));
                sim.control(good);
            } else {
                sim.control(good);
                assert_eq!(sim.state.release_owner(), owner, "{name}");
                sim.answer_release(Ok(()));
            }
            sim.auto.release = true;
            assert_eq!(sim.state.release_owner(), owner, "{name}");
            assert_eq!(sim.state.doubt().is_some(), with_doubt, "{name}");
            assert!(!sim.is_open(), "{name}");
            let is_new = sim.last_state_request().1 > request_id;
            assert!(is_new, "{name}: a check after the release");
            next_check_is_good(&mut sim, question, true, &name);
        }
    }
}

/// A check that began before the release says nothing about the time after it, whether its answer
/// comes while the release runs or after that.
#[test]
fn uc_10_a_check_from_before_the_release_uses_nothing_up() {
    let cases = [(false, false), (false, true), (true, false), (true, true)];
    for with_doubt in [false, true] {
        for (is_error, has_worked) in cases {
            let name = format!("{with_doubt}, {is_error}, {has_worked}");
            let (mut sim, question, began_us, request_id) = answered_during_a_heartbeat(with_doubt);
            sim.wait(MS);
            let mut reading = sim.state_reading();
            reading.health.observed_us = began_us - 1;
            let bad = ControlEvent::StateRead {
                request_id,
                began_us,
                result: if is_error {
                    Err(ErrorKind::Transient.into())
                } else {
                    Ok(Box::new(reading))
                },
            };
            if has_worked {
                sim.answer_release(Ok(()));
                assert_ne!(sim.last_state_request().1, request_id, "{name}: a new one");
                sim.control(bad);
            } else {
                sim.control(bad);
                sim.answer_release(Ok(()));
            }
            sim.auto.release = true;
            next_check_is_good(&mut sim, question, true, &name);
        }
    }
}

/// What the backend has proved stays true if a check fails, also if another one has replaced it.
#[test]
fn uc_10_a_check_that_was_replaced_takes_no_proof_away() {
    for path in [Path::ReportedEnd, Path::Isolation] {
        for error in [Some(ErrorKind::Transient), None] {
            let (mut sim, command, _) = doubtful(|sim| {
                if path == Path::Isolation {
                    sim.isolation = VERIFIED;
                }
            });
            sim.auto.read_state = false;
            let before = sim.last_state_request().1;
            if path == Path::ReportedEnd {
                let end = sim.end_of(command.session_id, command.control_epoch, command.sequence);
                sim.observe(end);
            } else {
                sim.run(PATH_A_US + 1_000 * MS);
            }
            let (began_us, request_id) = sim.last_state_request();
            assert_ne!(request_id, before, "{path:?}: a check after the release");
            sim.wait(MS);
            replace_the_check(&mut sim, path == Path::ReportedEnd);
            let mut reading = sim.state_reading();
            reading.health.observed_us = began_us - 1;
            let stale = sim.state.counters().stale;
            sim.control(ControlEvent::StateRead {
                request_id,
                began_us,
                result: error.map_or(Ok(Box::new(reading)), |kind| Err(kind.into())),
            });
            // An error is always news. Without an answer of the user, nothing else is.
            let expected = stale + u64::from(error.is_none());
            assert_eq!(sim.state.counters().stale, expected, "{path:?}, {error:?}");
            assert!(is_closed(&sim, command), "{path:?}: too early");
            sim.wait(MS);
            sim.answer_state(Ok(()));
            assert_eq!(ended(&sim), [path], "{error:?}");
        }
    }
}

/// The path is complete, and any other cause still keeps input closed.
#[test]
fn uc_11_every_other_cause_still_counts() {
    type Change = fn(&mut Sim);
    let cases: [(ClosingCause, Change); 3] = [
        (ClosingCause::GeometryPending, |sim| {
            sim.ui(UiEvent::AreaChanged(None));
        }),
        (ClosingCause::StreamStale, |sim| {
            sim.pipeline(PipelineHealth::Impaired);
        }),
        (ClosingCause::GeometryPending, |sim| {
            sim.auto.present = false;
            sim.set_picture(support::LANDSCAPE_FRAME);
        }),
    ];
    for (cause, change) in cases {
        let (mut sim, question) = asked(|_| {});
        sim.auto.read_state = false;
        sim.answer_recovery(question, YES, NO);
        change(&mut sim);
        sim.answer_state(Ok(()));
        assert_eq!(ended(&sim), [Path::User], "{cause:?}");
        assert!(
            sim.has(cause) && !sim.is_open(),
            "{cause:?}: {:?}",
            sim.causes()
        );
        assert!(!sim.has(ClosingCause::ControlUnavailable), "{cause:?}");
        sim.wait(1);
        let id = sim.submit(None, key(true));
        assert!(matches!(sim.refusal(id), Some(Refusal::GateClosed(_))));
    }
    // The other causes take the answer back, because the question needed the opposite: a lock, a
    // missing authorization and another phone (UC-01, UC-07). A pending release is RO-07.
}

/// The backend proves that the operation is over, and another phone may be in view by now. The end
/// of the doubt does not confirm it.
#[test]
fn uc_11_the_end_of_a_doubt_confirms_no_phone() {
    for path in [Path::ReportedEnd, Path::Isolation] {
        let (mut sim, command, _) = doubtful(|sim| {
            if path == Path::Isolation {
                sim.isolation = VERIFIED;
            }
        });
        sim.stream(StreamEvent::TransportClosed);
        sim.reconnect_stream(None);
        assert!(sim.has(ClosingCause::TargetUnconfirmed));
        if path == Path::ReportedEnd {
            sim.report_end(command.control_epoch, command.sequence);
        }
        sim.run(PATH_A_US + 1_000 * MS);
        assert_eq!(ended(&sim), [path]);
        let unconfirmed = [ClosingCause::TargetUnconfirmed].into_iter().collect();
        assert_eq!(sim.causes(), unconfirmed, "{path:?}");
        look(&mut sim);
        assert!(sim.is_open(), "{path:?}: {:?}", sim.causes());
    }
}

/// The result of the old command stays what it was, and it is never sent again.
#[test]
fn uc_14_the_result_stays_unknown() {
    for path in [Path::ReportedEnd, Path::Isolation, Path::User] {
        let mut sim = ready(|sim| {
            if path == Path::Isolation {
                sim.isolation = VERIFIED;
            }
        });
        sim.wait(1);
        let id = sim.submit(None, key(true));
        let outcome = sim.outcome(id).expect("sent at once");
        let CommandOutcome::Dispatched(command) = outcome else {
            panic!("{outcome:?}");
        };
        sim.finish(command.sequence, Delivery::Unknown);
        assert_eq!(sim.reports(Report::UnknownResult), 1);
        match path {
            Path::ReportedEnd => {
                sim.report_end(command.control_epoch, command.sequence);
            }
            Path::Isolation => sim.run(PATH_A_US + 1_000 * MS),
            _ => {
                sim.run(LIMIT);
                sim.confirm_recovery();
            }
        }
        assert_eq!(ended(&sim), [path]);
        assert!(sim.is_open());
        // The backend changes its mind. Nobody listens.
        let stale = sim.state.counters().stale;
        for delivery in [Delivery::BackendAcknowledged, Delivery::Unknown] {
            sim.send_control(
                command.control_epoch,
                ControlEvent::CommandFinished {
                    sequence: command.sequence,
                    delivery,
                    error: None,
                    longest_us: Some(LIMIT),
                },
            );
        }
        assert_eq!(sim.state.counters().stale, stale + 2, "{path:?}");
        assert_eq!(sim.outcome(id), Some(outcome), "{path:?}");
        assert!(sim.is_open() && sim.state.doubt().is_none());
        sim.run(60_000 * MS);
        assert_eq!(sim.sent.len(), 1, "{path:?}: sent once");
        assert_eq!(sim.reports(Report::UnknownResult), 1);
    }
}

/// The backend reports the end while the user still thinks.
#[test]
fn uc_15_a_reported_end_takes_the_question_back() {
    for with_an_answer in [false, true] {
        let (mut sim, question) = asked(|_| {});
        let command = question.operation().expect("a command").command;
        let snapshot = sim.end_of(command.session_id, command.control_epoch, command.sequence);
        let end = Event::Control {
            session_id: command.session_id,
            control_epoch: command.control_epoch,
            event: ControlEvent::Observed(Box::new(snapshot)),
        };
        sim.auto.release = false;
        sim.clear();
        let mut events = vec![end];
        if with_an_answer {
            events.push(confirmation(question));
        }
        sim.send_batch(events);
        assert_eq!(withdrawn(&sim), [question.request_id()]);
        assert_eq!(sim.releases(), 1, "one release for both");
        assert_eq!(sim.ways().0, Some(Way::InProgress(Path::ReportedEnd)));
        // The answer comes too late.
        let stale = sim.state.counters().stale;
        sim.send(confirmation(question));
        assert_eq!(sim.state.counters().stale, stale + 1);
        assert_eq!(sim.releases(), 1);
        sim.answer_release(Ok(()));
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{with_an_answer}");
        assert!(sim.is_open());
    }
}

/// The end is reported after the answer. Then it is the better evidence, and a release that
/// began before it does not count.
#[test]
fn uc_15_a_reported_end_after_the_answer() {
    let (mut sim, question) = asked(|_| {});
    let command = question.operation().expect("a command").command;
    sim.auto.release = false;
    sim.clear();
    sim.answer_recovery(question, YES, NO);
    let (_, id, attempt) = sim.release();
    sim.report_end(command.control_epoch, command.sequence);
    assert_eq!(sim.releases(), 1, "never two at the same time");
    sim.answer_release(Ok(()));
    assert_eq!(sim.releases(), 2);
    assert_eq!(sim.release(), (command.control_epoch, id, attempt + 1));
    assert_eq!(ended(&sim), []);
    sim.answer_release(Ok(()));
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
}

/// The user goes on without input, or ends the session. Neither is an answer.
#[test]
fn uc_16_the_user_need_not_answer() {
    let (mut sim, question) = asked(|_| {});
    let command = question.operation().expect("a command").command;
    sim.run(60_000 * MS);
    assert!(is_closed(&sim, command));
    assert_eq!(sim.view().state, SessionState::Degraded);
    let started = sim.now;
    sim.user(UserEvent::Stop);
    assert_eq!(sim.question(), None);
    assert_eq!(withdrawn(&sim).last(), Some(&question.request_id()));
    sim.send(confirmation(question));
    sim.wait(2_000 * MS);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert!(sim.now - started <= 2_000 * MS);
    assert!(sim.state.doubt().is_some());
    assert_eq!(ended(&sim), []);
}

/// Without a new number nobody can be asked, and nothing opens.
#[test]
fn uc_01_the_last_number_is_a_question_and_then_nothing() {
    let (mut sim, ..) = doubtful(|_| {});
    sim.run(LIMIT - 1_000 * MS);
    sim.auto.read_state = false;
    sim.run(500 * MS);
    let state = std::mem::take(&mut sim.state);
    sim.state = state.with_remaining(TestCounter::RequestId, 0);
    sim.run(HOUR);
    assert_eq!(sim.question(), None);
    assert_eq!(ended(&sim), []);
    assert!(!sim.is_open());
    assert_eq!(sim.ways().0, Some(Way::Unavailable(Obstacle::NeedsUser)));
}

/// Every counter ends somewhere on every path, before the evidence or after it. Whatever that
/// costs, input is closed as long as something is left.
#[test]
fn every_counter_can_end_on_every_path() {
    let counters = [
        TestCounter::StreamEpoch,
        TestCounter::ControlEpoch,
        TestCounter::GeometryEpoch,
        TestCounter::CleanupId,
        TestCounter::RequestId,
        TestCounter::ProbeId,
        TestCounter::Selection,
        TestCounter::Revision,
        TestCounter::Sequence,
    ];
    let (mut opened, mut closed) = (0, 0);
    for path in [Path::ReportedEnd, Path::Isolation, Path::User] {
        for counter in counters {
            for (remaining, is_late) in (0..4).flat_map(|n| [(n, false), (n, true)]) {
                let context = format!("{path:?} {counter:?} {remaining} {is_late}");
                let (mut sim, command, _) = doubtful(|sim| {
                    if path == Path::Isolation {
                        sim.isolation = VERIFIED;
                    }
                });
                let end = |sim: &mut Sim| {
                    let state = std::mem::take(&mut sim.state);
                    sim.state = state.with_remaining(counter, remaining);
                };
                if !is_late {
                    end(&mut sim);
                }
                match path {
                    Path::ReportedEnd => {
                        sim.auto.read_state = false;
                        sim.report_end(command.control_epoch, command.sequence);
                    }
                    Path::Isolation => {
                        sim.auto.read_state = false;
                        sim.run(PATH_A_US);
                    }
                    _ => {
                        sim.run(LIMIT);
                        sim.auto.read_state = false;
                        if sim.question().is_some() {
                            sim.confirm_recovery();
                        }
                    }
                }
                if is_late {
                    end(&mut sim);
                }
                sim.auto.read_state = true;
                sim.answer_state(Ok(()));
                sim.run(3_000 * MS);
                sim.user(UserEvent::RetryControl);
                sim.run(10_000 * MS);
                let is_left = sim.state.doubt().is_some() || sim.state.release_owner().is_some();
                assert!(!(is_left && sim.is_open()), "{context}");
                assert!(ended(&sim).len() <= 1, "{context}");
                assert_eq!(is_left, ended(&sim).is_empty(), "{context}");
                opened += u32::from(sim.is_open());
                closed += u32::from(is_left);
            }
        }
    }
    assert!(opened >= 100 && closed >= 20, "{opened} {closed}");
}

/// The clock ends while a command is in doubt. Nothing overflows, and nobody is asked too early.
#[test]
fn the_clock_can_end_on_every_path() {
    for isolation in [VERIFIED, NOT_GUARANTEED] {
        for left in [
            0,
            1,
            MS,
            PATH_A_US - 1,
            PATH_A_US,
            LIMIT - 1,
            LIMIT,
            LIMIT + 1,
        ] {
            // What the way to the unknown result needs.
            let way_us = ready(|_| {}).now - Sim::new(CoordinateMode::Relative).now;
            let mut sim = ready(|sim| {
                sim.now = u64::MAX - left - 1_500 * MS - way_us;
                sim.isolation = isolation;
            });
            let sequence = sim.dispatch(None, key(true));
            sim.run(u64::MAX - left - sim.now);
            sim.finish(sequence, Delivery::Unknown);
            let since_us = sim.state.doubt().expect("a doubt").since_us();
            assert_eq!(since_us, u64::MAX - left);
            // In the last microsecond itself, nothing is proven any more.
            sim.run(left.saturating_sub(1));
            let is_asked = isolation == NOT_GUARANTEED && left > LIMIT;
            assert_eq!(sim.question().is_some(), is_asked, "{isolation:?} {left}");
            let is_rebuilt = isolation == VERIFIED && left >= LIMIT - 1;
            assert_eq!(sim.is_open(), is_rebuilt, "{isolation:?} {left}");
            assert_eq!(!ended(&sim).is_empty(), is_rebuilt, "{isolation:?} {left}");
            sim.run(u64::MAX - sim.now);
            assert_eq!((sim.is_open(), sim.question()), (false, None));
        }
    }
}

// --- ADR-0028: no rebuild without isolation ----------------------------------------------

/// How often the state wants to be woken in one hour with a picture that goes on.
fn deadlines_in_an_hour(sim: &mut Sim) -> u32 {
    let mut count = 0;
    let end = sim.now + HOUR;
    let mut proof_at = sim.now;
    while sim.now < end {
        if sim.now >= proof_at {
            sim.prove(1);
            proof_at = sim.now + 200 * MS;
        }
        let next = next_deadline(&sim.state).expect("a heartbeat");
        assert!(next > sim.now, "no busy loop");
        count += u32::from(next <= proof_at);
        sim.wait(next.min(proof_at) - sim.now);
        assert_eq!(sim.view().presentation.stream, StreamState::Live);
    }
    count
}

/// At the end of the 2,000 ms nothing happens, and nothing wakes the actor for it later.
#[test]
fn a28_01_the_time_alone_ends_no_connection() {
    let (mut sim, command, since_us) = doubtful(|sim| sim.longest_us = None);
    let status = sim.state.retry_status(Subsystem::Control);
    sim.run(PATH_A_US - 200 * MS);
    sim.prove(1);
    for at_us in [PATH_A_US - 1, PATH_A_US, PATH_A_US + 1] {
        sim.wait(since_us + at_us - sim.now);
        let expected = if at_us < PATH_A_US {
            Obstacle::WaitsForEnd
        } else {
            Obstacle::LimitUnknown
        };
        assert_eq!(sim.ways().0, Some(Way::Unavailable(expected)), "{at_us}");
        assert!(sim.state.recovery().expect("a doubt").hears_end);
    }
    sim.clear();
    // Only the heartbeat and the probes wake it, as without a doubt.
    let wakes = deadlines_in_an_hour(&mut sim);
    let usual = deadlines_in_an_hour(&mut ready(|_| {}));
    assert!(wakes <= usual + 10, "{wakes} against {usual}");
    assert_eq!(
        (sim.connects(), disconnects(&sim), sim.releases()),
        (0, 0, 0)
    );
    assert_eq!(sim.state.retry_status(Subsystem::Control), status);
    assert!(is_closed(&sim, command));
}

#[test]
fn a28_02_the_end_can_come_after_an_hour() {
    let (mut sim, command, _) = doubtful(|sim| sim.longest_us = None);
    sim.run(HOUR);
    assert!(sim.state.recovery().expect("a doubt").hears_end);
    sim.clear();
    sim.report_end(command.control_epoch, command.sequence);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
    assert_eq!((sim.releases(), sim.connects()), (1, 0));
    assert!(sim.is_open());
}

/// One rebuild, exactly at the limit, with one place in the window and one attempt.
#[test]
fn a28_03_one_rebuild_with_isolation() {
    let (mut sim, command, since_us) = doubtful(|sim| sim.isolation = VERIFIED);
    sim.run(PATH_A_US - 200 * MS);
    sim.prove(1);
    let before = sim.state.retry_status(Subsystem::Control).expect("control");
    sim.clear();
    sim.wait(since_us + PATH_A_US - 1 - sim.now);
    assert_eq!(disconnects(&sim), 0);
    assert_eq!(sim.ways().0, Some(Way::Unavailable(Obstacle::WaitsForEnd)));
    sim.wait(1);
    assert_eq!(disconnects(&sim), 1);
    assert_eq!(sim.ways().0, Some(Way::InProgress(Path::Isolation)));
    assert!(!sim.state.recovery().expect("a doubt").hears_end);
    sim.wait(1);
    assert_eq!(disconnects(&sim), 1);
    sim.run(2_000 * MS);
    assert_eq!(
        (disconnects(&sim), sim.connects(), sim.releases()),
        (1, 1, 1)
    );
    let after = sim.state.retry_status(Subsystem::Control).expect("control");
    assert_eq!(after.automatic_starts, before.automatic_starts + 1);
    assert!(after.used_attempts <= before.used_attempts + 1);
    assert_eq!(ended(&sim), [Path::Isolation]);
    assert_eq!(sim.control_epoch(), command.control_epoch + 1);
    // It is over. No second one follows.
    sim.run(60_000 * MS);
    assert_eq!((disconnects(&sim), sim.connects()), (1, 1));
}

/// The rebuild has one place in the window of five, like any other automatic start. With two of
/// them, the last attempt of the cycle would have to wait for a minute.
#[test]
fn a28_03_a_rebuild_takes_one_place_in_the_window() {
    let (mut sim, ..) = doubtful(|sim| sim.isolation = VERIFIED);
    sim.auto.connect = false;
    sim.clear();
    let mut starts = Vec::new();
    while starts.len() < 5 {
        let connects = sim.connects();
        while sim.connects() == connects {
            sim.run(MS);
        }
        starts.push(sim.now);
        sim.control(connect_failed(ErrorKind::Transient));
    }
    assert!(starts[4] - starts[0] < 30_000 * MS, "{starts:?}");
    let status = sim.state.retry_status(Subsystem::Control).expect("control");
    assert_eq!((status.cycle, status.automatic_starts), (2, 5));
}

/// One charge for each rebuild, on top of what the budget has lost already (D4).
#[test]
fn a28_03_every_rebuild_is_charged_once() {
    let mut sim = ready(|sim| sim.isolation = VERIFIED);
    let status = |sim: &Sim| sim.state.retry_status(Subsystem::Control).expect("control");
    lose_the_link(&mut sim);
    for used in 1..=4 {
        sim.run(PATH_A_US + 8_000 * MS);
        assert!(sim.is_open(), "{used}: {:?}", sim.causes());
        let found = status(&sim);
        assert_eq!((found.used_attempts, found.is_trying), (used, false));
        assert_eq!(found.automatic_starts, u64::from(used));
        sim.lose_a_command();
    }
}

/// The last automatic attempt has brought this connection. Isolation ends no doubt then, because
/// nothing would connect again. So the connection stays, and it can still report the end.
#[test]
fn a28_03_no_rebuild_without_an_attempt_that_is_left() {
    let mut sim = ready(|sim| sim.isolation = VERIFIED);
    sim.auto.connect = false;
    lose_the_link(&mut sim);
    let used = |sim: &Sim| {
        let status = sim.state.retry_status(Subsystem::Control).expect("control");
        (status.cycle, status.used_attempts)
    };
    while used(&sim) != (2, 4) {
        let connects = sim.connects();
        while sim.connects() == connects {
            sim.run(MS);
        }
        sim.control(connect_failed(ErrorKind::Transient));
    }
    sim.auto.connect = true;
    let connects = sim.connects();
    while sim.connects() == connects || !sim.is_open() {
        sim.run(MS);
    }
    assert_eq!(used(&sim), (2, 5), "the last one");
    let sequence = sim.lose_a_command();
    let epoch = sim.control_epoch();
    sim.clear();
    sim.run(PATH_A_US + 1_000 * MS);
    assert_eq!((disconnects(&sim), sim.connects()), (0, 0));
    let needs_user = Some(Way::Unavailable(Obstacle::NeedsUser));
    assert_eq!(sim.ways().0, needs_user);
    assert!(sim.state.recovery().expect("a doubt").hears_end);
    sim.report_end(epoch, sequence);
    assert_eq!(ended(&sim), [Path::ReportedEnd]);
    assert!(sim.is_open());
}

/// An end that is known at the limit is better than a rebuild.
#[test]
fn a28_04_the_end_around_the_limit() {
    for (offset, path) in [
        (-1, Path::ReportedEnd),
        (0, Path::ReportedEnd),
        (1, Path::Isolation),
    ] {
        let (mut sim, command, since_us) = doubtful(|sim| sim.isolation = VERIFIED);
        sim.run(PATH_A_US - 200 * MS);
        sim.prove(1);
        let at_us = (since_us + PATH_A_US)
            .checked_add_signed(offset)
            .expect("a time");
        // The end is in the same turn as the time.
        let wait_us = if offset > 0 {
            at_us - sim.now
        } else {
            at_us - 1 - sim.now
        };
        sim.wait(wait_us);
        sim.now = at_us;
        let (epoch, sequence) = (command.control_epoch, command.sequence);
        let snapshot = sim.end_of(sim.session, epoch, sequence);
        let end = Event::Control {
            session_id: sim.session,
            control_epoch: epoch,
            event: ControlEvent::Observed(Box::new(snapshot)),
        };
        sim.send_batch(vec![Event::Tick, end]);
        sim.run(2_000 * MS);
        assert_eq!(ended(&sim), [path], "{offset}");
        let rebuilds = usize::from(path == Path::Isolation);
        assert_eq!(disconnects(&sim), rebuilds, "{offset}");
        assert_eq!(sim.connects(), 1 + rebuilds, "{offset}");
        assert!(sim.is_open());
    }
}

/// A real loss has its own reconnect. The limit adds no second one.
#[test]
fn a28_05_a_real_loss_reconnects_once() {
    for isolation in [VERIFIED, OperationIsolation::NotGuaranteed] {
        for lost_after in [
            100 * MS,
            PATH_A_US - 1,
            PATH_A_US,
            PATH_A_US + 1,
            PATH_A_US + 100 * MS,
        ] {
            let (mut sim, command, since_us) = doubtful(|sim| sim.isolation = isolation);
            sim.clear();
            let elapsed = sim.now - since_us;
            sim.run((lost_after - elapsed) / (200 * MS) * (200 * MS));
            sim.wait(since_us + lost_after - sim.now);
            lose_the_link(&mut sim);
            sim.run(20_000 * MS);
            assert_eq!(sim.connects(), 1, "{isolation:?} {lost_after}");
            assert!(disconnects(&sim) <= 1);
            assert_eq!(sim.control_epoch(), command.control_epoch + 1);
            if isolation == VERIFIED {
                assert_eq!(ended(&sim), [Path::Isolation]);
            } else {
                assert!(is_closed(&sim, command));
            }
        }
    }
}

/// Whatever ends the control or the session goes before the rebuild.
#[test]
fn a28_06_a_stop_a_lock_and_a_lost_authorization_go_first() {
    let kinds = [
        None,
        Some(BackendEventKind::AuthorizationLost),
        Some(BackendEventKind::DeviceLocked),
    ];
    for kind in kinds {
        for tick_first in [true, false] {
            let (mut sim, _, since_us) = doubtful(|sim| sim.isolation = VERIFIED);
            sim.run(PATH_A_US - 200 * MS);
            sim.prove(1);
            sim.wait(since_us + PATH_A_US - 1 - sim.now);
            sim.now += 1;
            sim.clear();
            let event = match kind {
                None => Event::User {
                    session_id: sim.session,
                    event: UserEvent::Stop,
                },
                Some(kind) => news(&sim, kind),
            };
            let mut events = vec![Event::Tick, event];
            if !tick_first {
                events.reverse();
            }
            sim.locked = kind.map(|kind| kind == BackendEventKind::DeviceLocked);
            sim.send_batch(events);
            sim.run(5_000 * MS);
            assert_eq!(sim.connects(), 0, "{kind:?} {tick_first}");
            assert_eq!(ended(&sim), []);
            assert!(sim.state.doubt().is_some());
        }
    }
}

/// A retry gives up the connection that could still report the end. The state says so before.
#[test]
fn a28_07_a_retry_loses_the_evidence() {
    let (mut sim, command, _) = doubtful(|_| {});
    let status = sim.state.recovery().expect("a doubt");
    assert!(status.hears_end, "a retry would lose this");
    sim.user(UserEvent::RetryControl);
    sim.run(1_000 * MS);
    look(&mut sim);
    assert!(sim.control_epoch() > command.control_epoch);
    let status = sim.state.recovery().expect("the doubt stays");
    assert!(!status.hears_end);
    sim.report_end(command.control_epoch, command.sequence);
    sim.report_end(sim.control_epoch(), command.sequence);
    assert!(is_closed(&sim, command));
}

/// Nothing is left but to say why, to show the picture and to stop in time.
#[test]
fn a28_08_no_way_out_and_the_picture_goes_on() {
    let (mut sim, command, _) = doubtful(|sim| sim.longest_us = None);
    sim.run(HOUR);
    assert_eq!(sim.ways().0, Some(Way::Unavailable(Obstacle::LimitUnknown)));
    assert_eq!(sim.view().presentation.stream, StreamState::Live);
    assert_eq!(sim.view().state, SessionState::Degraded);
    sim.auto = Auto::NONE;
    let started = sim.now;
    sim.user(UserEvent::Stop);
    sim.wait(2_000 * MS);
    assert_eq!(sim.now - started, 2_000 * MS);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(
        sim.state.doubt().map(|doubt| doubt.command()),
        Some(command)
    );
}

// --- P1B-2: what had to wait for this step -----------------------------------------------

/// The doubt comes from an old session. No command of the new one is accepted, by the queue or
/// past it.
#[test]
fn p1b2_d4_04_no_command_while_a_doubt_exists() {
    let (mut sim, ..) = doubtful(|_| {});
    sim.user(UserEvent::Stop);
    sim.run(3_000 * MS);
    sim.session += 1;
    sim.start(Some(target()));
    sim.go_live();
    look(&mut sim);
    let sent = sim.sent.len();
    for command in [
        tap(),
        key(true),
        key(false),
        button(true),
        motion(),
        scroll(None),
    ] {
        assert!(sim.accepts(Some(7), command.clone()).is_err());
        let id = sim.submit(Some(7), command);
        assert!(sim.refusal(id).is_some());
        sim.run(500 * MS);
    }
    assert_eq!((sim.sent.len(), sim.queue_len()), (sent, 0));
}

/// Path B in a later session, with each condition missing once.
#[test]
fn p1b2_d4_06_path_b_in_a_later_session() {
    type Change = fn(&mut Sim);
    let nothing: Change = |_| {};
    let old = OperationIsolation::NotGuaranteed;
    let cases: [(
        &str,
        OperationIsolation,
        OperationIsolation,
        ControlTarget,
        Change,
        bool,
    ); 6] = [
        ("complete", VERIFIED, VERIFIED, target(), nothing, true),
        (
            "the old one is not isolated",
            old,
            VERIFIED,
            target(),
            nothing,
            false,
        ),
        (
            "the new one is not isolated",
            VERIFIED,
            old,
            target(),
            nothing,
            false,
        ),
        (
            "another phone",
            VERIFIED,
            VERIFIED,
            mock(Some(2)),
            nothing,
            false,
        ),
        (
            "no identified phone",
            VERIFIED,
            VERIFIED,
            mock(None),
            nothing,
            false,
        ),
        (
            "another backend",
            VERIFIED,
            VERIFIED,
            second_target(),
            nothing,
            false,
        ),
    ];
    for (name, first, second, next, change, ends) in cases {
        let (mut sim, command, _) = doubtful(|sim| {
            sim.isolation = first;
            sim.longest_us = None;
        });
        sim.user(UserEvent::Stop);
        sim.run(3_000 * MS);
        sim.session += 1;
        sim.isolation = second;
        sim.auto.release = false;
        change(&mut sim);
        sim.start(Some(next));
        sim.go_live();
        sim.confirm();
        assert!(sim.state.doubt().is_some(), "{name}: no release yet");
        sim.auto.release = true;
        sim.auto.read_state = false;
        sim.answer_release(Ok(()));
        assert!(sim.state.doubt().is_some(), "{name}: no check yet");
        sim.auto.read_state = true;
        sim.answer_state(Ok(()));
        look(&mut sim);
        sim.run(10_000 * MS);
        if ends {
            assert_eq!(ended(&sim), [Path::Isolation], "{name}");
            assert!(sim.is_open(), "{name}: {:?}", sim.causes());
        } else {
            assert_eq!(ended(&sim), [], "{name}");
            assert!(is_closed(&sim, command), "{name}");
        }
        assert_eq!(sim.connects(), 2, "{name}: one for each session");
    }
}

/// The first release fails in doubt. With isolation, the rebuild starts once and counts once.
/// Without it, nothing starts.
#[test]
fn p1b2_p08_04_only_the_rebuild_starts() {
    for (isolation, rebuilds) in [(VERIFIED, 1), (OperationIsolation::NotGuaranteed, 0)] {
        for kind in [
            ErrorKind::Transient,
            ErrorKind::Timeout,
            ErrorKind::Internal,
        ] {
            let mut sim = ready(|sim| sim.isolation = isolation);
            sim.auto.release = false;
            let sequence = sim.dispatch(None, key(true));
            let before = sim.state.retry_status(Subsystem::Control).expect("control");
            sim.clear();
            sim.finish(sequence, Delivery::Unknown);
            let since_us = sim.now;
            sim.answer_release(Err(kind));
            sim.run(PATH_A_US - 200 * MS);
            sim.prove(1);
            sim.wait(since_us + PATH_A_US - 1 - sim.now);
            assert_eq!((sim.connects(), disconnects(&sim)), (0, 0), "{kind:?}");
            sim.auto.release = true;
            sim.run(60_000 * MS);
            assert_eq!(
                (sim.connects(), disconnects(&sim)),
                (rebuilds, rebuilds),
                "{kind:?}"
            );
            let after = sim.state.retry_status(Subsystem::Control).expect("control");
            let count = rebuilds as u64;
            assert_eq!(
                after.automatic_starts,
                before.automatic_starts + count,
                "{kind:?}"
            );
            assert_eq!(sim.state.doubt().is_none(), rebuilds == 1);
            assert_eq!(sim.state.release_owner().is_none(), rebuilds == 1);
        }
    }
}
