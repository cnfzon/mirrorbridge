//! CR-56 and ADR-0032: the check that completes path A may fail twice in a row.
//!
//! Only for this one check: the original connection, a valid report of the end, and a release
//! after it that worked. Everything else that has to prove something still ends the connection
//! with its first failure (ADR-0016, point 4).
//!
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CommandIdentity, ControlError, ControlState, CoordinateMode, Delivery,
    ErrorKind, OperationIsolation,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::{Answer, CommandScript, Fault, RemoteBehavior};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, Obstacle, Path, Report, Subsystem, UserEvent, Way,
    PATH_A_US,
};
use rig::{Method, Rig};
use support::{empty_snapshot, key, other_target, Auto, Sim, MS};

const S: u64 = 1_000 * MS;
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];
/// The errors after which the next check can be a good one.
const PASSING: [ErrorKind; 3] = [
    ErrorKind::Transient,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
];

// --- Helpers ---------------------------------------------------------------------------------

/// The end of the operation in doubt is reported, the release after it has worked, and the check
/// that would end the doubt runs.
fn checking(mode: CoordinateMode, change: impl FnOnce(&mut Sim)) -> (Sim, CommandIdentity) {
    let (mut sim, command) = doubtful(mode, change);
    sim.auto.read_state = false;
    sim.clear();
    sim.report_end(command.control_epoch, command.sequence);
    assert_eq!((sim.releases(), checks(&sim)), (1, 1), "a release, a check");
    (sim, command)
}

/// Nobody knows whether a key went down. The first release has worked, and no limit is declared.
fn doubtful(mode: CoordinateMode, change: impl FnOnce(&mut Sim)) -> (Sim, CommandIdentity) {
    let mut sim = Sim::active_with(mode, change);
    let sequence = sim.lose_a_command();
    let command = CommandIdentity {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        sequence,
    };
    sim.run(200 * MS);
    (sim, command)
}

fn checks(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::ReadState { .. }))
}

fn disconnects(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::Disconnect { .. }))
}

fn ended(sim: &Sim) -> Vec<Path> {
    let paths = sim.log.iter().filter_map(|(_, effect)| match effect {
        Effect::Report(Report::DoubtEnded(path)) => Some(*path),
        _ => None,
    });
    paths.collect()
}

fn failures(sim: &Sim) -> u8 {
    sim.state.failed_checks().expect("a connection")
}

fn used(sim: &Sim) -> (u8, u64) {
    let status = sim.state.retry_status(Subsystem::Control).expect("control");
    (status.used_attempts, status.automatic_starts)
}

/// Waits for the next check, which is due 1,000 ms after the start of the last one.
fn next_check(sim: &mut Sim) {
    let (before_us, old) = sim.last_state_request();
    sim.run(before_us + S - sim.now);
    let (at_us, new) = sim.last_state_request();
    assert!(new > old && at_us == before_us + S, "one check in a second");
}

/// The original connection, and the evidence on it, are still there.
fn keeps_path_a(sim: &Sim, command: CommandIdentity, context: &str) {
    let doubt = sim.state.doubt().expect("nothing has ended it");
    assert_eq!(doubt.command(), command, "{context}");
    assert_eq!(sim.control_epoch(), command.control_epoch, "{context}");
    assert_eq!(disconnects(sim), 0, "{context}");
    assert!(!sim.reconnects(Subsystem::Control), "{context}");
    let way = Some(Way::InProgress(Path::ReportedEnd));
    assert_eq!(sim.ways().0, way, "{context}");
    assert!(!sim.is_open(), "{context}");
}

/// The doubt ended on path A, and the old command was never sent again.
fn came_through(sim: &Sim, sent: usize, context: &str) {
    assert_eq!(ended(sim), [Path::ReportedEnd], "{context}");
    assert!(sim.state.doubt().is_none(), "{context}");
    assert!(sim.is_open(), "{context}: {:?}", sim.causes());
    assert_eq!(sim.sent.len(), sent, "{context}: nothing is sent again");
}

// --- One, two and three failures ----------------------------------------------------------------

/// One or two failures in a row change nothing but the count. The next good check ends the doubt.
#[test]
fn two_failed_checks_in_a_row_keep_path_a() {
    for mode in MODES {
        for kind in PASSING {
            for count in 1..=2_u8 {
                let context = format!("{mode:?} {kind:?} {count}");
                let (mut sim, command) = checking(mode, |_| {});
                let (sent, budget) = (sim.sent.len(), used(&sim));
                for failed in 1..=count {
                    sim.wait(20 * MS);
                    sim.answer_state(Err(kind));
                    assert_eq!(failures(&sim), failed, "{context}");
                    keeps_path_a(&sim, command, &context);
                    next_check(&mut sim);
                }
                assert_eq!(sim.releases(), 1, "{context}: this release is enough");
                assert_eq!(checks(&sim), 1 + usize::from(count), "{context}");
                sim.answer_state(Ok(()));
                sim.auto = Auto::ALL;
                sim.run(200 * MS);
                came_through(&sim, sent, &context);
                assert_eq!(failures(&sim), 0, "{context}");
                assert_eq!(used(&sim), budget, "{context}: nothing is charged");
            }
        }
    }
}

/// The third one ends the connection as for every heartbeat, and with it path A. The doubt stays.
#[test]
fn the_third_failed_check_in_a_row_ends_the_connection() {
    for mode in MODES {
        for kind in PASSING {
            let context = format!("{mode:?} {kind:?}");
            let (mut sim, command) = checking(mode, |_| {});
            sim.answer_state(Err(kind));
            next_check(&mut sim);
            sim.answer_state(Err(kind));
            next_check(&mut sim);
            keeps_path_a(&sim, command, &context);
            sim.answer_state(Err(kind));
            assert!(sim.reconnects(Subsystem::Control), "{context}");
            assert_eq!(disconnects(&sim), 1, "{context}");
            sim.auto = Auto::ALL;
            sim.run(60 * S);
            assert!(sim.control_epoch() > command.control_epoch, "{context}");
            assert_eq!(sim.state.automatic_starts(Subsystem::Control), 1);
            let doubt = sim.state.doubt().map(|doubt| doubt.command());
            assert_eq!(doubt, Some(command), "{context}: a new link proves nothing");
            assert_eq!(ended(&sim), [], "{context}");
            assert!(!sim.is_open(), "{context}");
        }
    }
}

/// The check after a failed one still has to prove the same. So an error that says more than "not
/// now" ends the connection at once, and a heartbeat would not do that.
#[test]
fn the_check_after_a_failed_one_is_still_a_proof() {
    let (mut sim, command) = checking(CoordinateMode::Relative, |_| {});
    sim.answer_state(Err(ErrorKind::Transient));
    next_check(&mut sim);
    keeps_path_a(&sim, command, "one failure");
    sim.answer_state(Err(ErrorKind::Internal));
    assert!(sim.reconnects(Subsystem::Control), "the second one");
    assert!(sim.state.doubt().is_some());
}

/// No check is asked for while the release after the report runs, however long that takes. So
/// every check that counts here began after that release.
#[test]
fn no_check_runs_beside_the_release() {
    let (mut sim, command) = doubtful(CoordinateMode::Relative, |_| {});
    sim.auto.release = false;
    sim.auto.read_state = false;
    sim.clear();
    sim.report_end(command.control_epoch, command.sequence);
    sim.run(20 * S);
    assert_eq!((sim.releases(), checks(&sim)), (1, 0));
    keeps_path_a(&sim, command, "the release runs");
    sim.answer_release(Ok(()));
    assert_eq!(checks(&sim), 1);
}

/// The count is the one of the heartbeat, so the failures before the report belong to it.
#[test]
fn failures_from_before_the_report_count_too() {
    let (mut sim, command) = doubtful(CoordinateMode::Relative, |_| {});
    sim.auto.read_state = false;
    sim.clear();
    sim.run(S);
    for failed in 1..=2 {
        sim.answer_state(Err(ErrorKind::Timeout));
        assert_eq!(failures(&sim), failed);
        next_check(&mut sim);
    }
    // The check that runs now began before the release, so a new one replaces it.
    sim.report_end(command.control_epoch, command.sequence);
    keeps_path_a(&sim, command, "two before");
    sim.answer_state(Err(ErrorKind::Timeout));
    assert!(sim.reconnects(Subsystem::Control), "the third in a row");
}

/// A good report that cannot end the doubt yet still starts the count again.
#[test]
fn a_good_report_starts_the_count_again() {
    let (mut sim, command) = checking(CoordinateMode::Absolute, |_| {});
    let sent = sim.sent.len();
    for round in 0..4 {
        for _ in 0..2 {
            sim.answer_state(Err(ErrorKind::Timeout));
            next_check(&mut sim);
        }
        keeps_path_a(&sim, command, &format!("round {round}"));
        // The health is good, and the metrics that this mode needs are missing.
        let metrics = sim.metrics.take();
        sim.answer_state(Ok(()));
        sim.metrics = metrics;
        assert_eq!(failures(&sim), 0, "round {round}");
        keeps_path_a(&sim, command, &format!("good in round {round}"));
        next_check(&mut sim);
    }
    sim.answer_state(Ok(()));
    sim.auto = Auto::ALL;
    sim.run(200 * MS);
    came_through(&sim, sent, "intermittent");
}

// --- Which failures -------------------------------------------------------------------------------

/// Any other error still ends the proof at once, and none of them ends the doubt.
#[test]
fn every_other_error_ends_the_proof_at_once() {
    for kind in support::ERROR_KINDS {
        if PASSING.contains(&kind) || kind == ErrorKind::DeviceLocked {
            continue;
        }
        let (mut sim, command) = checking(CoordinateMode::Relative, |_| {});
        sim.answer_state(Err(kind));
        let doubt = sim.state.doubt().map(|doubt| doubt.command());
        assert_eq!(doubt, Some(command), "{kind:?}");
        if kind == ErrorKind::CapabilityChanged {
            // Not proven yet, as before (ADR-0016).
            keeps_path_a(&sim, command, "abilities");
            continue;
        }
        let needs_user = matches!(
            sim.view().control.state,
            ControlState::Unauthorized | ControlState::Unsupported | ControlState::Failed
        );
        assert!(
            sim.reconnects(Subsystem::Control) || needs_user,
            "{kind:?}: {:?}",
            sim.view().control
        );
    }
}

/// A report that is not from this check, or from older abilities, is a failed check like any other.
#[test]
fn a_report_from_another_time_is_one_failure() {
    for (past_us, future_us) in [(1, 0), (0, 1)] {
        let (mut sim, command) = checking(CoordinateMode::Both, |_| {});
        let sent = sim.sent.len();
        sim.wait(10 * MS);
        let (began_us, request_id) = sim.last_state_request();
        let mut reading = sim.state_reading();
        reading.health.observed_us = match past_us {
            0 => sim.now + future_us,
            _ => began_us - past_us,
        };
        sim.control(ControlEvent::StateRead {
            request_id,
            began_us,
            result: Ok(Box::new(reading)),
        });
        assert_eq!(failures(&sim), 1);
        keeps_path_a(&sim, command, "an old report");
        next_check(&mut sim);
        sim.answer_state(Ok(()));
        sim.auto = Auto::ALL;
        sim.run(200 * MS);
        came_through(&sim, sent, "after an old report");
    }
}

// --- What the exception does not cover --------------------------------------------------------------

/// The release after the report has not worked yet, so there is nothing that one more check could
/// complete.
#[test]
fn without_the_release_the_first_failure_still_ends_the_proof() {
    let (mut sim, command) = doubtful(CoordinateMode::Relative, |_| {});
    sim.auto.release = false;
    sim.auto.read_state = false;
    sim.report_end(command.control_epoch, command.sequence);
    sim.answer_release(Err(ErrorKind::Transient));
    sim.run(2 * S);
    sim.answer_state(Err(ErrorKind::Transient));
    assert!(sim.reconnects(Subsystem::Control));
    assert!(sim.state.doubt().is_some());
}

/// A new connection that should prove the isolation (path B) is not the original one.
#[test]
fn a_rebuilt_connection_has_no_second_try() {
    let (mut sim, command) = doubtful(CoordinateMode::Relative, |sim| {
        sim.isolation = OperationIsolation::Verified;
    });
    sim.auto.read_state = false;
    sim.clear();
    sim.run(PATH_A_US + S);
    assert!(sim.control_epoch() > command.control_epoch);
    assert_eq!(sim.ways().0, Some(Way::InProgress(Path::Isolation)));
    sim.answer_state(Err(ErrorKind::Transient));
    assert!(sim.reconnects(Subsystem::Control));
    assert!(sim.state.doubt().is_some());
}

/// Path C: what the user said is used up by the first check that fails, as before.
#[test]
fn an_answer_of_the_user_has_no_second_try() {
    let (mut sim, _) = doubtful(CoordinateMode::Relative, |sim| {
        sim.longest_us = Some(3 * S);
    });
    sim.run(4 * S);
    let question = sim.question().expect("the limit has passed");
    sim.auto.read_state = false;
    sim.confirm_recovery();
    assert_eq!(sim.ways().0, Some(Way::InProgress(Path::User)));
    sim.answer_state(Err(ErrorKind::Transient));
    assert!(sim.reconnects(Subsystem::Control));
    sim.auto = Auto::ALL;
    sim.run(30 * S);
    sim.confirm();
    sim.run(S);
    assert_eq!(ended(&sim), []);
    let next = sim.question().expect("asked again");
    assert_ne!(next.request_id(), question.request_id());
}

/// The user has answered, and then the backend reports the end. From then on only the report
/// counts: no failure and no later good check brings the old answer back.
#[test]
fn the_report_replaces_the_answer_of_the_user_for_good() {
    for failed in 0..=2 {
        let (mut sim, command) = doubtful(CoordinateMode::Relative, |sim| {
            sim.longest_us = Some(3 * S);
        });
        sim.run(4 * S);
        sim.auto.read_state = false;
        sim.confirm_recovery();
        assert_eq!(sim.ways().0, Some(Way::InProgress(Path::User)));
        sim.report_end(command.control_epoch, command.sequence);
        keeps_path_a(&sim, command, "the report is better");
        for _ in 0..failed {
            sim.answer_state(Err(ErrorKind::Transient));
            keeps_path_a(&sim, command, "no question comes back");
            assert_eq!(sim.question(), None);
            next_check(&mut sim);
        }
        sim.answer_state(Ok(()));
        assert_eq!(ended(&sim), [Path::ReportedEnd], "{failed}");
        assert_eq!(sim.reports(Report::ReleaseConfirmed), 0);
    }
}

// --- What can come in between --------------------------------------------------------------------

/// News replace the check that runs. Its late failure counts once, and it ends nothing.
#[test]
fn a_replaced_check_counts_its_failure_once() {
    let (mut sim, command) = checking(CoordinateMode::Relative, |_| {});
    let sent = sim.sent.len();
    let (began_us, old) = sim.last_state_request();
    sim.wait(10 * MS);
    let (sender, mut events) = backend_events(sim.session, sim.control_epoch());
    let capability_revision = 2;
    sim.capabilities.capability_revision = capability_revision;
    sender.send(
        BackendEventKind::CapabilitiesChanged {
            capability_revision,
        },
        sim.now,
    );
    let mut snapshot = events.read();
    snapshot.last_sequence += 1; // The report of the end was the first one.
    sim.observe(snapshot);
    let (_, new) = sim.last_state_request();
    assert!(new > old);
    for _ in 0..2 {
        sim.control(ControlEvent::StateRead {
            request_id: old,
            began_us,
            result: Err(ErrorKind::Timeout.into()),
        });
        assert_eq!(failures(&sim), 1, "the second time it is no answer at all");
        keeps_path_a(&sim, command, "replaced");
    }
    sim.answer_state(Err(ErrorKind::Cancelled));
    assert_eq!(failures(&sim), 2);
    keeps_path_a(&sim, command, "the new one");
    next_check(&mut sim);
    sim.answer_state(Ok(()));
    sim.auto = Auto::ALL;
    sim.run(200 * MS);
    came_through(&sim, sent, "replaced");
}

/// The link ends between two checks, alone or in one turn with a failed or a good one. Then the
/// evidence is gone, and the doubt stays.
#[test]
fn a_lost_link_ends_path_a_as_before() {
    for result in [Ok(()), Err(ErrorKind::Timeout)] {
        let (mut sim, command) = checking(CoordinateMode::Relative, |_| {});
        sim.answer_state(Err(ErrorKind::Timeout));
        next_check(&mut sim);
        let mut gone = empty_snapshot();
        gone.closed = true;
        let (began_us, request_id) = sim.last_state_request();
        let reading = result.map(|()| Box::new(sim.state_reading()));
        let events = [
            ControlEvent::Observed(Box::new(gone)),
            ControlEvent::StateRead {
                request_id,
                began_us,
                result: reading.map_err(Into::into),
            },
        ];
        let events = events.map(|event| Event::Control {
            session_id: sim.session,
            control_epoch: sim.control_epoch(),
            event,
        });
        sim.send_batch(events.into());
        assert!(sim.reconnects(Subsystem::Control), "{result:?}");
        assert_eq!(ended(&sim), [], "{result:?}");
        sim.auto = Auto::ALL;
        sim.run(30 * S);
        assert!(sim.control_epoch() > command.control_epoch);
        assert!(sim.state.doubt().is_some(), "{result:?}");
    }
}

/// A lock between the failures: the check after it cannot complete anything, and the one after the
/// unlock can. "Locked" is no failure of the connection.
#[test]
fn a_lock_between_the_failures() {
    let (mut sim, command) = checking(CoordinateMode::Relative, |_| {});
    let sent = sim.sent.len();
    sim.answer_state(Err(ErrorKind::Timeout));
    next_check(&mut sim);
    sim.locked = Some(true);
    sim.answer_state(Ok(()));
    assert!(sim.has(ClosingCause::DeviceLocked));
    assert_eq!(disconnects(&sim), 0);
    assert!(sim.state.doubt().is_some());
    next_check(&mut sim);
    sim.answer_state(Err(ErrorKind::DeviceLocked));
    assert_eq!(disconnects(&sim), 0);
    next_check(&mut sim);
    sim.locked = Some(false);
    let (sender, mut events) = backend_events(sim.session, sim.control_epoch());
    sim.wait(10 * MS);
    sender.send(BackendEventKind::DeviceUnlocked, sim.now);
    let mut snapshot = events.read();
    snapshot.last_sequence += 1;
    sim.observe(snapshot);
    sim.answer_state(Err(ErrorKind::Timeout));
    keeps_path_a(&sim, command, "after the unlock");
    next_check(&mut sim);
    sim.answer_state(Ok(()));
    sim.auto = Auto::ALL;
    sim.run(200 * MS);
    came_through(&sim, sent, "a lock in between");
}

/// Lost authorization, another target, and a retry by the user go first, also after a failure.
#[test]
fn whatever_goes_first_still_does() {
    for what in ["authorization", "target", "retry", "stop"] {
        let (mut sim, command) = checking(CoordinateMode::Relative, |_| {});
        sim.answer_state(Err(ErrorKind::Timeout));
        keeps_path_a(&sim, command, what);
        match what {
            "authorization" => {
                let (sender, mut events) = backend_events(sim.session, sim.control_epoch());
                sender.send(BackendEventKind::AuthorizationLost, sim.now);
                let mut snapshot = events.read();
                snapshot.last_sequence += 1;
                sim.observe(snapshot);
                assert_eq!(sim.view().control.state, ControlState::Unauthorized);
                // The user cannot answer for it either, because no limit is declared.
                let way = Some(Way::Unavailable(Obstacle::LimitUnknown));
                assert_eq!(sim.ways().0, way);
            }
            "target" => {
                sim.user(UserEvent::SelectControl(other_target()));
            }
            "retry" => {
                sim.user(UserEvent::RetryControl);
            }
            _ => {
                sim.user(UserEvent::Stop);
            }
        }
        sim.auto = Auto::ALL;
        sim.run(5 * S);
        let doubt = sim.state.doubt().map(|doubt| doubt.command());
        assert_eq!(doubt, Some(command), "{what}");
        assert_eq!(ended(&sim), [], "{what}");
    }
}

// --- The actor and the mock ------------------------------------------------------------------------

/// The same phone from the press to the next command: 0 to 3 checks get no answer, or none in
/// time.
#[test]
fn the_actor_counts_in_the_same_way() {
    const FIRST: CommandIdentity = CommandIdentity {
        session_id: support::SESSION,
        control_epoch: 1,
        sequence: 1,
    };
    for hangs in [false, true] {
        for count in 0..=3_usize {
            let context = format!("hangs: {hangs}, {count}");
            let mut rig = Rig::active(CoordinateMode::Both, |script| {
                let lost = CommandScript {
                    dispatch_delay_us: 0,
                    submit_delay_us: 0,
                    remote: RemoteBehavior::Execute,
                    answer: Answer::Lost,
                };
                script.commands.insert(FIRST, lost);
            });
            rig.is_strict = true;
            rig.clear();
            rig.begin(None, key(true));
            rig.run(2_000 * MS);
            assert_eq!(rig.phone().pressed(), 0, "the first release has worked");
            if hangs {
                rig.stage().stuck.health = count > 0;
            } else {
                let error = || Err(ControlError::new(ErrorKind::Cancelled, Delivery::NotSent));
                let planned = (0..count).map(|_| (Method::Health, error()));
                rig.stage().planned.extend(planned);
            }
            let epoch = rig.state().control_epoch();
            rig.fault(Fault::OperationEnded {
                command_sequence: 1,
            });
            if hangs && count > 0 {
                // Each one has 1,500 ms, and the next one begins at once.
                rig.run(count as u64 * 1_500 * MS - 100 * MS);
                rig.stage().stuck.health = false;
                rig.run(200 * MS);
            }
            rig.run(5 * S);
            let is_kept = rig.state().control_epoch() == epoch;
            assert_eq!(is_kept, count < 3, "{context}");
            assert_eq!(rig.state().doubt().is_none(), count < 3, "{context}");
            assert_eq!(rig.calls(Method::Connect), usize::from(count == 3));
            assert_eq!(rig.executions(), 1, "{context}: never again");
            rig.frame();
            rig.run(200 * MS);
            assert_eq!(rig.is_open(), count < 3, "{context}");
            rig.check();
        }
    }
}
