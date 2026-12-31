//! The three ways out of a doubt and the end of a pending release with the real actor, the real
//! executor and the mock, in virtual time (ADR-0004 point 5, ADR-0012, ADR-0013, ADR-0028).
//!
//! `Rig::check` asks an independent judge (`support/past.rs`), which knows what the phones
//! really did. The same contracts on the reducer alone are in `recovery.rs`.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, BackendKind, CommandIdentity, ControlCommand, ControlError,
    ControlState, CoordinateMode, Delivery, ErrorKind, InputGate, OperationIsolation,
    SessionLifecycle, SessionState, StreamState,
};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockScript, Outcome, RemoteBehavior, TraceStep,
};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlTarget, DeviceHandle, Effect, Obstacle, Path, PipelineHealth,
    RecoveryQuestion, Refusal, ReleaseOwner, Report, StreamEvent, Subsystem, UserEvent, Way,
    PATH_A_US,
};
use rig::{Mark, Method, Note, Point, Rig, Shared};
use std::time::Duration;
use support::{button, capabilities, key, other_target, target, MS, NO, SESSION, YES};

const S: u64 = 1_000 * MS;
const HOUR: u64 = 3_600 * S;
const LIMIT: u64 = 5 * S;
const VERIFIED: OperationIsolation = OperationIsolation::Verified;
const NOT_GUARANTEED: OperationIsolation = OperationIsolation::NotGuaranteed;
/// A key waits so long for its answer, and then nobody knows.
const TIMEOUT: u64 = 1_500 * MS;

/// The first command of the first connection.
const FIRST: CommandIdentity = CommandIdentity {
    session_id: SESSION,
    control_epoch: 1,
    sequence: 1,
};

/// The phone does it, and the answer is lost.
const LOST: CommandScript = CommandScript {
    dispatch_delay_us: 0,
    submit_delay_us: 0,
    remote: RemoteBehavior::Execute,
    answer: Answer::Lost,
};

/// The phone begins so late that nobody waits any more. The backend reports the end then.
fn late(begins_us: u64) -> CommandScript {
    CommandScript {
        remote: RemoteBehavior::ExecuteAfterUs(begins_us),
        ..CommandScript::default()
    }
}

/// Input is open. The backend declares a limit, and the first command behaves like this.
fn open(first: CommandScript, change: impl FnOnce(&mut MockScript)) -> Rig {
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.longest_operation = Some(Duration::from_micros(LIMIT));
        script.commands.insert(FIRST, first);
        change(script);
    });
    rig.is_strict = true; // Whoever sleeps with something to do has lost a wakeup.
    rig.clear();
    rig
}

/// Nobody knows whether the key went down. Returns the moment when that began.
fn doubtful(first: CommandScript, change: impl FnOnce(&mut MockScript)) -> (Rig, u64) {
    let mut rig = open(first, change);
    let id = rig.begin(None, key(true));
    assert_eq!(rig.identity(id), Some(FIRST));
    rig.run(TIMEOUT + 10 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    let since_us = rig.state().doubt().expect("a doubt").since_us();
    assert!(!rig.is_open());
    (rig, since_us)
}

/// The next backend works in the same way.
fn prepare(rig: &Rig, change: impl FnOnce(&mut MockScript)) {
    let mut script = MockScript {
        capabilities: capabilities(CoordinateMode::Relative),
        longest_operation: Some(Duration::from_micros(LIMIT)),
        ..MockScript::default()
    };
    change(&mut script);
    rig.stage().scripts.push_back(script);
}

/// The user looks at the new connection and confirms its phone, with a new picture.
fn look(rig: &mut Rig) {
    rig.run(MS);
    rig.confirm();
    rig.frame();
    rig.run(300 * MS);
}

fn in_doubt(rig: &Rig) -> Option<CommandIdentity> {
    rig.state().doubt().map(|doubt| doubt.command())
}

fn is_closed(rig: &Rig) -> bool {
    in_doubt(rig) == Some(FIRST) && !rig.is_open() && ended(rig).is_empty()
}

fn ended(rig: &Rig) -> Vec<Path> {
    let stage = rig.stage();
    let paths = stage
        .performed
        .iter()
        .filter_map(|(_, effect)| match effect {
            Effect::Report(Report::DoubtEnded(path)) => Some(*path),
            _ => None,
        });
    paths.collect()
}

fn ways(rig: &Rig) -> (Option<Way>, Option<Way>) {
    let status = rig.state().recovery();
    status.map_or((None, None), |status| (status.doubt, status.release))
}

fn owner(rig: &Rig) -> Option<ReleaseOwner> {
    rig.state().release_owner()
}

fn starts(rig: &Rig) -> u64 {
    let status = rig.state().retry_status(Subsystem::Control);
    status.expect("control").automatic_starts
}

fn done(rig: &Rig) {
    rig.check();
    rig.check_replay();
}

/// Input works again, with a new command that the phone carries out once.
fn works(rig: &mut Rig) {
    assert!(
        rig.is_open(),
        "{:?}\n{}",
        rig.state().closing_causes(),
        rig.story()
    );
    let before = rig.executions();
    let id = rig.begin(None, key(true));
    rig.run(50 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert_eq!(rig.executions(), before + 1);
}

fn mock(device: Option<u64>) -> ControlTarget {
    ControlTarget {
        device: device.map(DeviceHandle::new),
        ..target()
    }
}

// --- ADR-0004, point 5 -------------------------------------------------------------------

/// A key every 100 ms, from the unknown result to the end of each path.
#[test]
fn rt_04_04_no_command_in_doubt_reaches_a_backend() {
    for path in [Path::ReportedEnd, Path::Isolation, Path::User] {
        let first = if path == Path::ReportedEnd {
            late(1_900 * MS)
        } else {
            LOST
        };
        let (mut rig, _) = doubtful(first, |script| {
            if path == Path::Isolation {
                script.isolation = VERIFIED;
            }
        });
        let before = rig.executions();
        let mut refused = 0;
        while !rig.is_open() {
            let id = rig.give(None, key(true));
            assert!(matches!(rig.refusal(id), Some(Refusal::GateClosed(_))));
            refused += 1;
            rig.run(100 * MS);
            if let Some(question) = rig.question() {
                rig.answer_recovery(question, YES, NO);
            }
            assert!(refused < 100, "{path:?}: {:?}", ways(&rig));
        }
        assert_eq!(ended(&rig), [path]);
        assert!(refused >= 3, "{path:?}: {refused}");
        rig.run(S);
        assert_eq!(
            rig.executions(),
            before,
            "{path:?}: nothing waited for the end"
        );
        works(&mut rig);
        done(&rig);
    }
}

#[test]
fn rt_04_05_nothing_of_this_ends_a_doubt() {
    let (mut rig, _) = doubtful(LOST, |script| script.longest_operation = None);
    rig.run(PATH_A_US);
    assert!(rig.calls(Method::Release) >= 1 && rig.phone().pressed() == 0);
    assert!(is_closed(&rig), "a release and 2,000 ms");
    rig.run(60 * S);
    assert!(rig.calls(Method::Health) >= 50);
    assert!(is_closed(&rig), "good checks");
    rig.fault(Fault::Disconnect);
    rig.run(5 * S);
    look(&mut rig);
    assert_eq!(rig.calls(Method::Connect), 1);
    assert!(is_closed(&rig), "a reconnect without isolation");
    rig.user(UserEvent::RetryControl);
    rig.run(5 * S);
    look(&mut rig);
    assert_eq!(rig.calls(Method::Connect), 2);
    assert!(is_closed(&rig), "a retry by the user");
    rig.fault(Fault::DeviceLocked);
    rig.run(2 * S);
    rig.fault(Fault::DeviceUnlocked);
    rig.run(2 * S);
    assert!(is_closed(&rig), "a lock and an unlock");
    rig.user(UserEvent::Stop);
    rig.run(3 * S);
    rig.session += 1;
    rig.input_id = 0;
    rig.start();
    rig.go_live();
    rig.run(S);
    look(&mut rig);
    assert!(is_closed(&rig), "a new session");
    let causes = rig.state().closing_causes().expect("a session");
    assert_eq!(
        causes,
        [ClosingCause::ControlUnavailable].into_iter().collect()
    );
    done(&rig);
}

/// The whole order of a timeout, up to the recovery.
#[test]
fn rt_04_06_close_discard_record_release_recover() {
    let mut rig = open(late(1_700 * MS), |_| {});
    let running = rig.begin(None, key(true));
    let waits = rig.give(None, key(false));
    assert_eq!(rig.outcome(waits), None);
    rig.run(3 * S);
    assert_eq!(rig.delivery(running), Some(Delivery::Unknown));
    works(&mut rig);
    done(&rig);
    let stage = rig.stage();
    let after = |from: usize, name: &str, find: &dyn Fn(&Note) -> bool| {
        let mut rest = stage.journal[from..].iter();
        from + rest.position(|(_, note)| find(note)).expect(name)
    };
    let called = |method| move |note: &Note| *note == Note::Call(method, Mark::Called);
    let begin = after(0, "sent", &called(Method::Execute(FIRST)));
    let heard = after(
        begin,
        "heard",
        &|note| matches!(note, Note::Heard(command, Delivery::Unknown, _) if *command == FIRST),
    );
    let closed = after(begin, "closed", &|note| *note == Note::Gate(false));
    let discarded = after(
        begin,
        "discarded",
        &|note| matches!(note, Note::Result(input, None) if input.input_id == waits),
    );
    let release = after(begin, "released", &called(Method::Release));
    for (step, name) in [(closed, "close"), (discarded, "discard"), (heard, "record")] {
        assert!(step < release, "{name} before the release");
    }
    let ended = after(release, "ended", &|note| *note == Note::OperationEnded);
    let again = after(ended, "released again", &called(Method::Release));
    let cleaned = after(again, "clean", &|note| {
        matches!(note, Note::Cleaned(_, 2, true))
    });
    let check = after(cleaned, "checked", &called(Method::Health));
    let opened = after(closed, "opened", &|note| *note == Note::Gate(true));
    assert!(opened > check, "nothing opens before the last step");
}

/// Other commands, an old connection, and then the right one.
#[test]
fn rt_04_17_only_the_right_end_counts() {
    let (mut rig, _) = doubtful(LOST, |_| {});
    rig.run(500 * MS);
    let releases = rig.calls(Method::Release);
    for command_sequence in [0, 2, 3, u64::MAX] {
        rig.fault(Fault::OperationEnded { command_sequence });
        rig.run(50 * MS);
    }
    for (session_id, control_epoch) in [(SESSION, 0), (SESSION, 2), (SESSION - 1, 1)] {
        rig.fault(Fault::StaleCallback(BackendEvent {
            session_id,
            control_epoch,
            sequence: 1,
            observed_us: rig.now(),
            kind: BackendEventKind::OperationEnded {
                command_sequence: 1,
            },
        }));
        rig.run(50 * MS);
    }
    assert_eq!(rig.calls(Method::Release), releases);
    assert!(is_closed(&rig));
    let at_us = rig.now();
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.run(50 * MS);
    assert_eq!(ended(&rig), [Path::ReportedEnd]);
    let last = *rig
        .times(|method| method == Method::Release, Mark::Called)
        .last()
        .expect("one more");
    assert!(last >= at_us);
    assert_eq!(rig.calls(Method::Release), releases + 1);
    // Again and again, and nothing follows.
    for _ in 0..50 {
        rig.fault(Fault::OperationEnded {
            command_sequence: 1,
        });
        rig.run(MS);
    }
    assert_eq!(rig.calls(Method::Release), releases + 1);
    works(&mut rig);
    done(&rig);
}

/// The key goes down while the first release runs, after it, or after it has failed. No release
/// overlaps another one, and nothing stays pressed.
#[test]
fn rt_04_17_nothing_stays_pressed_after_the_end() {
    for first in [
        Outcome::Succeed,
        Outcome::SucceedAfterUs(400 * MS),
        Outcome::Fail(ErrorKind::Transient),
        Outcome::Hang,
    ] {
        for begins_us in [1_501 * MS, 1_700 * MS, 2_300 * MS, 4 * S] {
            let mut rig = open(late(begins_us), |script| {
                script.cleanups = [Outcome::Succeed, first].into();
            });
            rig.begin(None, key(true));
            rig.run(begins_us - 100 * MS);
            let context = format!("{first:?} {begins_us}");
            assert!(ended(&rig).is_empty(), "{context}");
            rig.run(2 * S);
            assert_eq!(ended(&rig), [Path::ReportedEnd], "{context}");
            assert_eq!(rig.phone().pressed(), 0, "{context}");
            assert_eq!(rig.calls(Method::Release), 2, "{context}");
            assert_eq!(rig.calls(Method::Connect), 0, "{context}");
            works(&mut rig);
            done(&rig);
        }
    }
}

/// The two halves of the contract, with the calls of the backend.
#[test]
fn rt_04_18_only_isolation_rebuilds() {
    for isolation in [VERIFIED, NOT_GUARANTEED] {
        // The old operation is still on its way when the time ends.
        let (mut rig, since_us) = doubtful(late(20 * S), |script| {
            script.isolation = isolation;
            script.longest_operation = None;
        });
        rig.run_until(since_us + 5 * S);
        if isolation == VERIFIED {
            assert_eq!(rig.calls(Method::Connect), 1);
            assert_eq!(ended(&rig), [Path::Isolation]);
            rig.run(20 * S);
            let aborted = rig.stage().phones[0].trace();
            let aborted = aborted.iter().any(|e| e.step == TraceStep::RemoteAborted);
            assert!(aborted, "the phone never carries it out");
        } else {
            assert_eq!(rig.calls(Method::Connect), 0);
            assert_eq!(rig.calls(Method::Disconnect), 0);
            assert!(is_closed(&rig));
            rig.run(20 * S);
            assert_eq!(ended(&rig), [Path::ReportedEnd], "late, on the same link");
        }
        works(&mut rig);
        done(&rig);
    }
}

/// Too early, then with a step that fails after it, and then a good one.
#[test]
fn rt_04_19_uc_10_what_follows_the_answer_can_fail() {
    let errors = [
        ErrorKind::Transient,
        ErrorKind::Timeout,
        ErrorKind::Internal,
    ];
    for method in [Method::Release, Method::Health] {
        for kind in errors {
            let (mut rig, since_us) = doubtful(LOST, |_| {});
            rig.run_until(since_us + LIMIT - 1);
            assert_eq!(rig.question(), None, "too early");
            rig.run(1);
            let question = rig.question().expect("the limit has passed");
            let error = ControlError::new(kind, Delivery::NotSent);
            rig.stage().planned.push((method, Err(error)));
            let releases = rig.calls(Method::Release);
            rig.answer_recovery(question, YES, NO);
            rig.run(500 * MS);
            let context = format!("{method:?} {kind:?}");
            assert_eq!(rig.calls(Method::Release), releases + 1, "{context}");
            assert!(is_closed(&rig), "{context}");
            // Used up. The old answer does nothing, whatever works now.
            rig.answer_recovery(question, YES, NO);
            rig.run(10 * S);
            assert!(is_closed(&rig), "{context}");
            if rig.question().is_none() {
                look(&mut rig);
            }
            let new = rig
                .question()
                .unwrap_or_else(|| panic!("{context}: {:?}", ways(&rig)));
            assert!(new.request_id() > question.request_id());
            rig.answer_recovery(new, YES, NO);
            rig.run(100 * MS);
            assert_eq!(ended(&rig), [Path::User], "{context}");
            works(&mut rig);
            done(&rig);
        }
    }
}

/// What the user confirmed, and then the first check after the release is replaced by another one
/// and was a bad one: its report is old, or the metrics fail in the turn in which the news come.
/// The good one after it does not make up for that (ADR-0013, point 4).
#[test]
fn uc_10_a_check_that_was_replaced_was_no_good_one() {
    for mode in [CoordinateMode::Relative, CoordinateMode::Absolute] {
        let is_absolute = mode == CoordinateMode::Absolute;
        for (is_old, no_metrics) in [(false, false), (true, false), (false, is_absolute)] {
            let context = format!("{mode:?}, old: {is_old}, no metrics: {no_metrics}");
            let mut rig = Rig::active(mode, |script| {
                script.longest_operation = Some(Duration::from_micros(LIMIT));
                script.commands.insert(FIRST, LOST);
            });
            rig.begin(None, key(true));
            rig.run(TIMEOUT + LIMIT + 10 * MS);
            let question = rig.question().expect("the limit has passed");
            let calls = |rig: &Rig| (rig.calls(Method::Health), rig.calls(Method::Metrics));
            let before = calls(&rig);
            rig.stage().asks_first = true; // The answer waits for the thread.
            if is_absolute {
                rig.stage().metrics_us = 50 * MS;
            } else {
                rig.stage().health_us = 50 * MS;
            }
            if is_old {
                rig.stage().made_us.push_back(0);
            }
            if no_metrics {
                rig.stage().metrics_fail = Some(Err(ErrorKind::Transient));
            }
            rig.answer_recovery(question, YES, NO);
            let is_running = |rig: &Rig| {
                let (health, metrics) = calls(rig);
                health > before.0 && (!is_absolute || metrics > before.1)
            };
            while !is_running(&rig) {
                rig.run(100);
            }
            assert_eq!(calls(&rig).0, before.0 + 1, "{context}");
            rig.run(30 * MS);
            assert!(is_closed(&rig), "{context}: it still runs");
            if no_metrics {
                // The thread wakes up late and finds both.
                rig.fault(Fault::EventsLost(1));
                rig.stall(30 * MS);
            } else {
                rig.fault(Fault::EventsLost(1));
            }
            rig.run(MS);
            {
                let mut stage = rig.stage();
                stage.metrics_fail = None;
                (stage.metrics_us, stage.health_us) = (0, 0);
            }
            rig.run(500 * MS);
            assert!(calls(&rig).0 > before.0 + 1, "{context}: another check");
            let is_good = !is_old && !no_metrics;
            assert_eq!(in_doubt(&rig).is_none(), is_good, "{context}");
            assert_eq!(ended(&rig).len(), usize::from(is_good), "{context}");
            for _ in 0..5 {
                rig.frame();
                rig.run(S);
            }
            assert_eq!(rig.is_open(), is_good, "{context}");
            if !is_good {
                let new = rig.question().expect("asked again");
                assert!(new.request_id() > question.request_id(), "{context}");
                rig.answer_recovery(new, YES, NO);
                rig.run(200 * MS);
                assert_eq!(ended(&rig), [Path::User], "{context}");
            }
            done(&rig);
        }
    }
}

/// Events are lost while the check after the answer runs, so another check replaces it. If the
/// first one fails, the answer is used up, although the second one is good (ADR-0013, point 4).
#[test]
fn uc_10_a_check_that_was_replaced_fails() {
    for (fails, with_doubt) in [(false, true), (true, true), (false, false), (true, false)] {
        let context = format!("fails: {fails}, with a doubt: {with_doubt}");
        let mut rig = if with_doubt {
            let (mut rig, since_us) = doubtful(LOST, |_| {});
            rig.run_until(since_us + LIMIT);
            rig
        } else {
            owing(other_target()).0
        };
        let is_left = |rig: &Rig| in_doubt(rig).is_some() || owner(rig).is_some();
        let question = rig.question().expect("a question");
        let checks = rig.calls(Method::Health);
        let error = ControlError::new(ErrorKind::Transient, Delivery::NotSent);
        if fails {
            rig.stage().planned.push((Method::Health, Err(error)));
        }
        rig.answer_recovery(question, YES, YES);
        // Exactly until the check runs.
        while rig.calls(Method::Health) == checks {
            rig.run(100);
        }
        assert_eq!(rig.calls(Method::Health), checks + 1, "{context}");
        assert!(is_left(&rig), "{context}: it still runs");
        rig.fault(Fault::EventsLost(1));
        rig.run(200 * MS);
        assert_eq!(rig.calls(Method::Health), checks + 2, "{context}");
        assert_eq!(is_left(&rig), fails, "{context}");
        for _ in 0..5 {
            rig.frame();
            rig.run(S);
        }
        assert_eq!(rig.is_open(), !fails, "{context}");
        if fails {
            let new = rig.question().expect("asked again");
            assert!(new.request_id() > question.request_id(), "{context}");
            rig.answer_recovery(new, YES, YES);
            rig.run(100 * MS);
            assert!(!is_left(&rig), "{context}");
        }
        works(&mut rig);
        done(&rig);
    }
}

/// Nobody answers for an hour.
#[test]
fn rt_04_20_uc_12_the_question_waits_for_an_hour() {
    let (mut rig, since_us) = doubtful(LOST, |_| {});
    rig.run_until(since_us + LIMIT);
    let question = rig.question().expect("the limit has passed");
    let before = starts(&rig);
    rig.run(HOUR);
    assert_eq!(rig.question(), Some(question), "the same one");
    assert_eq!(
        rig.calls(Method::Connect) + rig.calls(Method::Disconnect),
        0
    );
    assert_eq!(rig.calls(Method::Release), 1, "only the one of the timeout");
    assert_eq!(starts(&rig), before);
    let view = rig.state().snapshot().expect("a session");
    assert_eq!(view.state, SessionState::Degraded);
    assert_eq!(view.control.state, ControlState::Recovering);
    assert_eq!(view.presentation.stream, StreamState::Live);
    let is_stream = |effect: &Effect| {
        matches!(
            effect,
            Effect::StartReceiver { .. }
                | Effect::StopReceiver { .. }
                | Effect::RebuildDecoder { .. }
        )
    };
    assert!(!rig.stage().performed.iter().any(|(_, e)| is_stream(e)));
    assert!(is_closed(&rig));
    rig.answer_recovery(question, YES, NO);
    rig.run(100 * MS);
    works(&mut rig);
    done(&rig);
}

/// The new backend is good, and it proves everything about itself.
#[test]
fn rt_04_21_a_switch_leaves_only_the_user() {
    let (mut rig, since_us) = doubtful(late(4 * S), |script| script.isolation = VERIFIED);
    prepare(&rig, |script| script.isolation = VERIFIED);
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(S);
    look(&mut rig);
    rig.run(S);
    assert!(is_closed(&rig));
    assert_eq!(rig.question(), None, "too early");
    rig.run_until(since_us + LIMIT + S);
    assert!(is_closed(&rig));
    assert_eq!(rig.calls(Method::Connect), 1, "only the switch");
    let question = rig.question().expect("only the user is left");
    let operation = question.operation().expect("about the command");
    assert_eq!(
        (operation.command, operation.backend),
        (FIRST, BackendKind::Mock)
    );
    assert!(question.release().is_none(), "the old backend released it");
    rig.answer_recovery(question, YES, NO);
    rig.run(100 * MS);
    assert_eq!(ended(&rig), [Path::User]);
    works(&mut rig);
    done(&rig);
}

// --- ADR-0012: the pending release -------------------------------------------------------

/// The user holds a button. Every release of this connection ends like this, after the one with
/// which it began.
fn holding(cleanups: &[Outcome]) -> Rig {
    let mut rig = open(CommandScript::default(), |script| {
        script.cleanups = [&[Outcome::Succeed], cleanups].concat().into();
    });
    let id = rig.begin(Some(1), button(true));
    rig.run(10 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert_eq!(rig.phone().pressed(), 1);
    rig
}

/// The user leaves a backend that cannot release the button.
fn owing(second: ControlTarget) -> (Rig, ReleaseOwner) {
    let mut rig = holding(&[Outcome::Hang; 4]);
    prepare(&rig, |_| {});
    rig.user(UserEvent::SelectControl(second));
    rig.run(2 * S);
    look(&mut rig);
    let owner = owner(&rig).expect("nobody released it");
    assert_eq!((owner.backend, owner.control_epoch), (BackendKind::Mock, 1));
    let causes = rig.state().closing_causes().expect("a session");
    assert_eq!(causes, [ClosingCause::ReleasePending].into_iter().collect());
    assert_eq!(rig.stage().phones[0].pressed(), 1, "and it is still down");
    (rig, owner)
}

/// KI-18 with a real button. The new backend works, and input stays closed.
#[test]
fn ro_01_another_backend_does_not_end_it() {
    let (mut rig, owner) = owing(other_target());
    let releases = rig.calls(Method::Release);
    assert!(releases >= 2, "one of each");
    rig.run(60 * S);
    assert_eq!(self::owner(&rig), Some(owner));
    assert!(!rig.is_open());
    let id = rig.give(None, key(true));
    assert!(matches!(
        rig.refusal(id),
        Some(Refusal::GateClosed(InputGate::ReleasePending))
    ));
    done(&rig);
}

#[test]
fn ro_02_ro_04_ro_05_only_its_own_origin_ends_it() {
    let (mut rig, owner) = owing(other_target());
    // The same kind of backend for another phone, for none that is known, and its own again.
    for (next, ends) in [
        (mock(Some(2)), false),
        (mock(None), false),
        (other_target(), false),
        (target(), true),
    ] {
        prepare(&rig, |_| {});
        rig.user(UserEvent::SelectControl(next));
        rig.run(S);
        look(&mut rig);
        assert_eq!(self::owner(&rig), (!ends).then_some(owner), "{next:?}");
        assert_eq!(rig.is_open(), ends, "{next:?}");
    }
    works(&mut rig);
    done(&rig);
}

/// The link breaks, and the next one of the same backend releases the button.
#[test]
fn ro_03_the_next_connection_of_the_same_backend_ends_it() {
    let mut rig = holding(&[]);
    rig.stage().planned.push((
        Method::Connect,
        Err(ControlError::not_sent(ErrorKind::Transient)),
    ));
    rig.fault(Fault::Disconnect);
    rig.run(700 * MS);
    let owner = owner(&rig).expect("the button is down");
    assert_eq!(owner.control_epoch, 1);
    rig.run(5 * S);
    assert!(rig.calls(Method::Connect) >= 2, "the first one failed");
    assert_eq!(self::owner(&rig), None);
    look(&mut rig);
    works(&mut rig);
    done(&rig);
}

/// The switch comes while the release runs. The old backend gets its time, and its answer counts.
#[test]
fn ro_06_a_switch_while_the_release_runs() {
    for (result, stays) in [
        (Outcome::SucceedAfterUs(600 * MS), false),
        (Outcome::Fail(ErrorKind::Transient), true),
        (Outcome::Hang, true),
    ] {
        let mut rig = holding(&[result, Outcome::Hang, Outcome::Hang]);
        prepare(&rig, |_| {});
        rig.fault(Fault::DeviceLocked); // Input closes at once, and the release begins.
        rig.settle();
        assert_eq!(rig.calls(Method::Release), 1);
        rig.user(UserEvent::SelectControl(other_target()));
        rig.settle();
        assert_eq!(rig.calls(Method::Connect), 0, "not yet");
        rig.run(3 * S);
        assert_eq!(rig.calls(Method::Connect), 1);
        assert_eq!(owner(&rig).is_some(), stays, "{result:?}");
        assert_eq!(rig.stage().phones[0].pressed(), usize::from(stays));
        done(&rig);
    }
}

/// A doubt and a pending release of the old backend. Each has its own end.
#[test]
fn ro_07_the_doubt_and_the_release_end_separately() {
    for order in 0..3 {
        let (mut rig, since_us) = doubtful(LOST, |script| {
            script.cleanups = [Outcome::Succeed]
                .into_iter()
                .chain([Outcome::Hang; 4])
                .collect();
        });
        prepare(&rig, |_| {});
        rig.user(UserEvent::SelectControl(other_target()));
        rig.run(2 * S);
        look(&mut rig);
        let alone = rig.question().expect("about the release");
        assert!(alone.operation().is_none() && alone.release().is_some());
        rig.run_until(since_us + LIMIT);
        let both = rig.question().expect("about both");
        assert!(both.operation().is_some() && both.release().is_some());
        // The first question is not open any more.
        rig.answer_recovery(alone, YES, YES);
        rig.run(100 * MS);
        assert!(in_doubt(&rig).is_some() && owner(&rig).is_some());
        let (first, second) = [(YES, YES), (YES, NO), (NO, YES)][order];
        rig.answer_recovery(both, first, second);
        rig.run(100 * MS);
        assert_eq!(in_doubt(&rig).is_none(), first == YES);
        assert_eq!(owner(&rig).is_none(), second == YES);
        assert_eq!(rig.is_open(), order == 0);
        if order > 0 {
            rig.confirm_recovery();
            rig.run(100 * MS);
        }
        works(&mut rig);
        done(&rig);
    }
}

/// The user lets go on the phone itself and says so. Then the current connection cleans up again.
#[test]
fn ro_08_ro_09_the_user_ends_it_once() {
    let (mut rig, owner) = owing(other_target());
    let question = rig.question().expect("nothing has to be waited for");
    assert_eq!(question.release().map(|release| release.owner), Some(owner));
    assert!(question.operation().is_none(), "no doubt is invented");
    let (releases, checks) = (rig.calls(Method::Release), rig.calls(Method::Health));
    // Twice at the same time.
    rig.answer_recovery(question, NO, YES);
    rig.answer_recovery(question, NO, YES);
    rig.run(50 * MS);
    assert_eq!(self::owner(&rig), None);
    assert_eq!(rig.reports(Report::ReleaseConfirmed), 1);
    assert_eq!(rig.calls(Method::Release), releases + 1);
    assert_eq!(rig.calls(Method::Health), checks + 1);
    assert!(ended(&rig).is_empty());
    works(&mut rig);
    done(&rig);
}

/// The process still knows it in the next session.
#[test]
fn ro_10_a_new_session_does_not_end_it() {
    let mut rig = holding(&[Outcome::Hang; 4]);
    rig.user(UserEvent::Stop);
    rig.run(3 * S);
    assert!(!rig.is_live());
    let owner = owner(&rig).expect("nobody released it");
    rig.session += 1;
    rig.input_id = 0;
    rig.start();
    // The user chooses another backend before the first one is ready.
    prepare(&rig, |_| {});
    rig.user(UserEvent::SelectControl(other_target()));
    rig.go_live();
    rig.run(S);
    look(&mut rig);
    assert_eq!(rig.calls(Method::Connect), 1);
    assert_eq!(self::owner(&rig), Some(owner));
    assert!(!rig.is_open());
    done(&rig);
}

/// Nothing was pressed on the connection whose first release fails.
#[test]
fn ro_11_a_failed_first_cleanup_owes_nothing() {
    let mut rig = Rig::new(CoordinateMode::Relative, |script| {
        script.cleanups = [Outcome::Hang; 4].into();
    });
    rig.start();
    rig.go_live();
    rig.run(1_500 * MS);
    assert!(rig.has(ClosingCause::ReleasePending));
    assert_eq!(owner(&rig), None);
    prepare(&rig, |_| {});
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(2 * S);
    look(&mut rig);
    assert!(!rig.has(ClosingCause::ReleasePending));
    assert_eq!((owner(&rig), rig.question()), (None, None));
    done(&rig);
}

/// The process slept while the backend reported the end. No event is lost.
#[test]
fn rt_04_17_an_end_that_waited_still_counts() {
    for slept_us in [999 * MS, 1_000 * MS, 1_001 * MS, 60 * S] {
        let (mut rig, _) = doubtful(LOST, |script| script.longest_operation = None);
        rig.run(100 * MS);
        rig.fault(Fault::OperationEnded {
            command_sequence: 1,
        }); // Nobody polls the actor before it wakes up.
        rig.stall(slept_us);
        rig.go_live();
        rig.run(2 * S);
        assert_eq!(ended(&rig), [Path::ReportedEnd], "{slept_us}");
        look(&mut rig); // The picture and perhaps the connection are new.
        works(&mut rig);
        done(&rig);
    }
}

/// The backend reports the end while `execute` still waits for the answer that is lost.
#[test]
fn rt_04_17_an_end_before_the_unknown_result_counts() {
    for before_us in [1, MS, S] {
        let mut rig = open(LOST, |script| script.longest_operation = None);
        let id = rig.begin(None, key(true));
        let start = rig.times(|method| matches!(method, Method::Execute(_)), Mark::Called)[0];
        rig.run_until(start + TIMEOUT - before_us);
        assert_eq!(in_doubt(&rig), None);
        rig.fault(Fault::OperationEnded {
            command_sequence: 1,
        });
        rig.run(S + 100 * MS);
        assert_eq!(rig.delivery(id), Some(Delivery::Unknown), "it stays so");
        assert_eq!(ended(&rig), [Path::ReportedEnd], "{before_us}");
        works(&mut rig);
        done(&rig);
    }
}

/// The first release begins after the report and works. So path A needs no second one, and it
/// does not matter that the next one would fail or hang.
#[test]
fn rt_04_17_the_release_after_the_report_is_enough() {
    for next in [Outcome::Fail(ErrorKind::Transient), Outcome::Hang] {
        let mut rig = open(LOST, |script| {
            script.longest_operation = None;
            script.cleanups = [Outcome::Succeed, Outcome::Succeed, next].into();
        });
        rig.begin(None, key(true));
        rig.run(100 * MS);
        rig.fault(Fault::OperationEnded {
            command_sequence: 1,
        });
        rig.run(TIMEOUT + S);
        assert_eq!(rig.calls(Method::Release), 1, "{next:?}");
        assert_eq!((owner(&rig), ended(&rig)), (None, vec![Path::ReportedEnd]));
        done(&rig);
    }
}

/// Input closes at 1,400 ms, so the release waits for the command. The thread sleeps, and one
/// turn hears the unknown result and the report. The second release would fail, but nobody needs
/// it.
#[test]
fn rt_04_17_a_release_that_waited_for_the_command() {
    let mut rig = open(LOST, |script| {
        script.longest_operation = None;
        let next = Outcome::Fail(ErrorKind::Transient);
        script.cleanups = [Outcome::Succeed, Outcome::Succeed, next].into();
    });
    rig.begin(None, key(true));
    rig.run(1_400 * MS);
    rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired));
    rig.run(MS);
    assert_eq!(rig.calls(Method::Release), 0, "it waits for the command");
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.stall(200 * MS);
    rig.run(S);
    assert_eq!(rig.calls(Method::Release), 1);
    assert_eq!((owner(&rig), ended(&rig)), (None, vec![Path::ReportedEnd]));
    done(&rig);
}

/// The state has decided to send the command, and before the call, the backend says that it is
/// over. So its word about this number is worth nothing, and nobody makes the call, also if
/// events were lost beside it.
#[test]
fn rt_04_17_a_report_between_the_decision_and_the_call() {
    for has_losses in [false, true] {
        a_report_before_the_call(has_losses);
    }
}

fn a_report_before_the_call(has_losses: bool) {
    let mut rig = open(late(5 * S), |script| script.longest_operation = None);
    let mut is_done = false;
    rig.stage().hook = Some(Box::new(move |point, shared: &Shared| {
        if point != Point::Transitioned || is_done {
            return;
        }
        let stage = shared.lock().expect("no panic");
        if !stage.dispatches.is_empty() {
            is_done = true;
            let phone = stage.phones.last().expect("a phone").clone();
            drop(stage);
            phone.inject(Fault::OperationEnded {
                command_sequence: 1,
            });
            if has_losses {
                phone.inject(Fault::EventsLost(1));
            }
        }
    }));
    let id = rig.begin(None, key(true));
    rig.stage().hook = None;
    rig.run(10 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::NotSent));
    // A loss closes input, so the state has taken the command back before anybody asked.
    let reason = (!has_losses).then_some(Refusal::Rejected(ErrorKind::InvalidSequence));
    assert_eq!(rig.withheld(id), reason);
    rig.run(TIMEOUT + 10 * S);
    assert_eq!((in_doubt(&rig), ended(&rig)), (None, vec![]));
    if has_losses {
        look(&mut rig); // Perhaps the phone was turned.
    }
    // The next one has another number.
    works(&mut rig);
    done(&rig);
}

/// The user stops while the command runs, and the release takes 600 ms. It works, whether the
/// backend had reported the end before or not.
#[test]
fn rt_04_17_a_stop_after_the_report_owes_nothing() {
    for is_reported in [false, true] {
        let mut rig = open(LOST, |script| {
            let slow = Outcome::SucceedAfterUs(600 * MS);
            script.cleanups = [Outcome::Succeed, slow, slow].into();
        });
        rig.begin(None, key(true));
        rig.run(100 * MS);
        if is_reported {
            rig.fault(Fault::OperationEnded {
                command_sequence: 1,
            });
        }
        rig.run(100 * MS);
        rig.user(UserEvent::Stop);
        rig.run(3 * S);
        assert_eq!(rig.calls(Method::Release), 1, "{is_reported}");
        assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 0, "{is_reported}");
        assert_eq!(owner(&rig), None, "{is_reported}");
        assert_eq!(in_doubt(&rig), Some(FIRST), "only a check can end it");
        done(&rig);
    }
}

/// The backend reports the end of this command before it has got it.
#[test]
fn rt_04_17_a_report_from_before_the_command() {
    let mut rig = open(LOST, |script| script.longest_operation = None);
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.run(50 * MS);
    rig.begin(None, key(true));
    rig.run(TIMEOUT + 10 * S);
    assert!(is_closed(&rig));
    assert!(rig.state().recovery().expect("a doubt").hears_end);
    done(&rig);
}

/// Two reports wait for the same turn, and the channel keeps the last one (ADR-0004, point 7).
#[test]
fn rt_04_17_a_report_that_another_one_replaced() {
    for is_right_last in [true, false] {
        let (mut rig, _) = doubtful(LOST, |script| script.longest_operation = None);
        let reports = if is_right_last { [7, 1] } else { [1, 7] };
        for command_sequence in reports {
            rig.fault(Fault::OperationEnded { command_sequence });
        }
        rig.run(60 * S);
        assert_eq!(rig.state().counters().lost, 0);
        if is_right_last {
            assert_eq!(ended(&rig), [Path::ReportedEnd]);
        } else {
            // Nothing shows that the right one was there.
            assert!(is_closed(&rig));
            assert!(rig.state().recovery().expect("a doubt").hears_end);
        }
        done(&rig);
    }
}

/// Without an authorization, only a new connection can go on. So the state does not promise that
/// the end still helps.
#[test]
fn rt_04_17_no_promise_without_an_authorization() {
    let (mut rig, _) = doubtful(LOST, |script| script.longest_operation = None);
    assert!(rig.state().recovery().expect("a doubt").hears_end);
    rig.fault(Fault::AuthenticationExpired);
    rig.run(10 * S);
    assert!(!rig.state().recovery().expect("a doubt").hears_end);
    let before = (rig.calls(Method::Release), rig.calls(Method::Disconnect));
    assert_eq!(before.1, 0, "the link stays for the last release");
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.run(10 * S);
    let after = (rig.calls(Method::Release), rig.calls(Method::Disconnect));
    assert_eq!(after, (before.0 + 1, 1));
    rig.fault(Fault::Reauthorized);
    rig.user(UserEvent::Reauthorized);
    rig.run(S);
    look(&mut rig);
    rig.run(60 * S);
    assert!(is_closed(&rig));
    done(&rig);
}

// --- ADR-0013: the user ends the doubt ---------------------------------------------------

/// The link breaks and comes back. The target and the picture are the same, and only the number of
/// the connection is new. The user looked at the phone before that, so nobody is asked about the
/// past until they look again (ADR-0013, condition 5).
#[test]
fn uc_01_a_new_connection_needs_a_new_look_at_the_phone() {
    let (mut rig, since_us) = doubtful(LOST, |_| {});
    prepare(&rig, |_| {});
    let epochs = |rig: &Rig| (rig.state().stream_epoch(), rig.state().control_epoch());
    assert_eq!(epochs(&rig), (Some(1), Some(1)));
    rig.run_until(since_us + LIMIT);
    let old = rig.question().expect("a question");
    rig.fault(Fault::Disconnect);
    rig.run(3 * S);
    assert_eq!(epochs(&rig), (Some(1), Some(2)));
    rig.frame();
    rig.run(3_600 * S);
    assert_eq!(rig.question(), None);
    let needs_a_look = Some(Way::Unavailable(Obstacle::TargetUnconfirmed));
    assert_eq!(ways(&rig).0, needs_a_look);
    // The gate keeps its own rule: it does not ask for this look.
    assert!(!rig.has(ClosingCause::TargetUnconfirmed));
    assert!(is_closed(&rig));
    rig.answer_recovery(old, YES, NO);
    rig.run(100 * MS);
    assert!(is_closed(&rig), "the old answer is worth nothing");
    look(&mut rig);
    rig.confirm_recovery();
    rig.run(100 * MS);
    assert_eq!(ended(&rig), [Path::User]);
    works(&mut rig);
    done(&rig);
}

/// The limit that the backend declared for this command, one microsecond before, at it and
/// after.
#[test]
fn uc_02_the_declared_limit_to_the_microsecond() {
    for limit in [1, PATH_A_US - 1, PATH_A_US, PATH_A_US + 1, 7 * S] {
        let (mut rig, since_us) = doubtful(LOST, |script| {
            script.longest_operation = Some(Duration::from_micros(limit));
        });
        let at_us = since_us + limit.max(PATH_A_US);
        rig.run_until(at_us - 1);
        assert_eq!(rig.question(), None, "{limit}");
        rig.run(1);
        assert!(rig.question().is_some(), "{limit}: {:?}", ways(&rig));
        assert_eq!(rig.state().now_us(), at_us, "its own timer woke it");
        rig.confirm_recovery();
        rig.run(100 * MS);
        works(&mut rig);
        done(&rig);
    }
}

/// The limit belongs to this command, and it is read when the command starts (ADR-0013). What the
/// backend declares for another command, or later, does not count.
#[test]
fn uc_02_the_limit_of_this_command_at_its_dispatch() {
    const LONG: Duration = Duration::from_secs(9);
    let mut rig = open(LOST, |script| script.longest_operation = None);
    rig.stage().limit_of = Some(|command| {
        let is_key = matches!(command, ControlCommand::Key { .. });
        Some(if is_key { LONG } else { Duration::ZERO })
    });
    let id = rig.begin(None, key(true));
    rig.run(100 * MS);
    for later in [
        (|_| Some(Duration::ZERO)) as fn(&ControlCommand) -> Option<Duration>,
        |_| None,
    ] {
        rig.stage().limit_of = Some(later);
        rig.run(TIMEOUT / 3);
    }
    rig.run(TIMEOUT);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    let doubt = *rig.state().doubt().expect("a doubt");
    let at_us = doubt.since_us() + 9 * S;
    assert_eq!(doubt.limit_us(), Some(at_us));
    rig.run_until(at_us - 1);
    assert_eq!(rig.question(), None);
    rig.run(1);
    assert!(rig.question().is_some());
    done(&rig);
}

/// The backend is asked about the first key, and then its time is over. What the
/// backend said about it does not count for the next key, also if there is no answer for that.
#[test]
fn cr_55_the_limit_of_a_command_that_was_not_sent_belongs_to_nobody() {
    const OWN: [Option<Duration>; 3] = [None, Some(Duration::from_secs(9)), Some(Duration::MAX)];
    for own in OWN {
        let mut rig = open(CommandScript::default(), |script| {
            // The number of the first key is used up.
            let second = CommandIdentity {
                sequence: 2,
                ..FIRST
            };
            script.commands.insert(second, LOST);
        });
        rig.stage().limit_of = Some(|_| Some(Duration::from_secs(3)));
        let clock = rig.clock.clone();
        rig.stage().on_question = Some(Box::new(move |_, _| clock.advance_by(200 * MS)));
        let first = rig.begin(None, key(true));
        rig.stage().on_question = None;
        assert_eq!(rig.delivery(first), Some(Delivery::NotSent));
        assert_eq!((rig.executions(), in_doubt(&rig)), (0, None));
        rig.frame();
        rig.run(300 * MS);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.stage().limit_of = Some(match own {
            None => |_| None,
            Some(Duration::MAX) => |_| Some(Duration::MAX),
            Some(_) => |_| Some(Duration::from_secs(9)),
        });
        let second = rig.begin(None, key(true));
        rig.run(TIMEOUT + 10 * MS);
        assert_eq!(rig.delivery(second), Some(Delivery::Unknown));
        let doubt = *rig.state().doubt().expect("a doubt");
        let is_nine = own == Some(Duration::from_secs(9));
        let expected = is_nine.then(|| doubt.since_us() + 9 * S);
        assert_eq!(doubt.limit_us(), expected, "{own:?}");
        assert_eq!(rig.stage().questions, 2);
        done(&rig);
    }
}

/// A part of a microsecond is a whole one, so nobody is asked too early.
#[test]
fn uc_03_a_limit_is_rounded_up() {
    let limit = Duration::from_nanos(PATH_A_US * 1_000 + 1);
    let (mut rig, since_us) = doubtful(LOST, |script| script.longest_operation = Some(limit));
    rig.run_until(since_us + PATH_A_US);
    assert_eq!(rig.question(), None);
    rig.run(1);
    assert!(rig.question().is_some());
    done(&rig);
}

/// Two answers wait for one turn. The newest one counts, so the user can correct a mistake. If
/// it is about an older question, nothing is confirmed, and the user is still asked.
#[test]
fn uc_16_the_newest_of_two_answers_counts() {
    for is_old in [false, true] {
        let (mut rig, since_us) = doubtful(LOST, |_| {});
        rig.run_until(since_us + LIMIT);
        let old = rig.question().expect("a question");
        look(&mut rig);
        let new = rig.question().expect("a new question");
        assert_ne!(old, new);
        let (first, second) = if is_old { (new, old) } else { (old, new) };
        rig.answer_recovery(first, YES, NO);
        rig.answer_recovery(second, YES, NO);
        rig.run(100 * MS);
        let expected = if is_old { vec![] } else { vec![Path::User] };
        assert_eq!(ended(&rig), expected, "{is_old}");
        if is_old {
            assert_eq!(rig.question(), Some(new), "still open");
            rig.confirm_recovery();
            rig.run(100 * MS);
        }
        works(&mut rig);
        done(&rig);
    }
}

/// No declared limit, one that no clock can show, and one below a microsecond.
#[test]
fn uc_03_a_missing_limit_is_no_limit_of_zero() {
    let cases = [
        (None, false),
        (Some(Duration::MAX), false),
        (Some(Duration::from_micros(u64::MAX)), false),
        (Some(Duration::ZERO), true),
        (Some(Duration::from_nanos(1)), true),
    ];
    for (limit, is_offered) in cases {
        let (mut rig, since_us) = doubtful(LOST, |script| script.longest_operation = limit);
        rig.run_until(since_us + PATH_A_US);
        rig.run(60 * S);
        assert_eq!(rig.question().is_some(), is_offered, "{limit:?}");
        if !is_offered {
            assert_eq!(ways(&rig).0, Some(Way::Unavailable(Obstacle::LimitUnknown)));
        }
        assert!(is_closed(&rig));
        done(&rig);
    }
}

/// The answer and something that makes it worthless wait for the same turn, in both orders.
#[test]
fn uc_07_the_answer_races_a_change() {
    type Change = fn(&mut Rig);
    let changes: [(&str, Change); 7] = [
        ("the link breaks", |rig| rig.fault(Fault::Disconnect)),
        ("another backend", |rig| {
            prepare(rig, |_| {});
            rig.user(UserEvent::SelectControl(other_target()));
        }),
        ("a retry", |rig| rig.user(UserEvent::RetryControl)),
        ("a stop", |rig| rig.user(UserEvent::Stop)),
        ("a lock", |rig| rig.fault(Fault::DeviceLocked)),
        ("no authorization", |rig| {
            rig.fault(Fault::AuthenticationExpired);
        }),
        ("the target again", |rig| rig.confirm()),
    ];
    for (name, change) in changes {
        for answer_first in [true, false] {
            let (mut rig, since_us) = doubtful(LOST, |_| {});
            rig.run_until(since_us + LIMIT);
            let question = rig.question().expect("the limit has passed");
            if answer_first {
                rig.answer_recovery(question, YES, NO);
                change(&mut rig);
            } else {
                change(&mut rig);
                rig.answer_recovery(question, YES, NO);
            }
            rig.run(4 * S);
            assert!(is_closed(&rig), "{name} {answer_first}");
            done(&rig);
        }
    }
}

/// The end and the answer wait for the same turn. The evidence of the phone is the better one,
/// and one release is enough.
#[test]
fn uc_15_the_answer_races_the_end() {
    for answer_first in [true, false] {
        let (mut rig, since_us) = doubtful(LOST, |_| {});
        rig.run_until(since_us + LIMIT);
        let question = rig.question().expect("the limit has passed");
        let releases = rig.calls(Method::Release);
        let end = Fault::OperationEnded {
            command_sequence: 1,
        };
        if answer_first {
            rig.answer_recovery(question, YES, NO);
            rig.fault(end);
        } else {
            rig.fault(end);
            rig.answer_recovery(question, YES, NO);
        }
        rig.run(100 * MS);
        assert_eq!(ended(&rig), [Path::ReportedEnd], "{answer_first}");
        assert_eq!(rig.calls(Method::Release), releases + 1, "{answer_first}");
        works(&mut rig);
        done(&rig);
    }
}

/// The user goes on without input and then stops, with an open question.
#[test]
fn uc_16_a08_the_user_need_not_answer() {
    for limit in [Some(Duration::from_micros(LIMIT)), None] {
        let (mut rig, since_us) = doubtful(LOST, |script| script.longest_operation = limit);
        rig.run_until(since_us + 60 * S);
        assert_eq!(rig.question().is_some(), limit.is_some());
        let view = rig.state().snapshot().expect("a session");
        assert_eq!(view.presentation.stream, StreamState::Live);
        // Even a backend that answers nothing any more cannot hold the session.
        rig.stage().stuck.release = true;
        rig.stage().stuck.disconnect = true;
        rig.user(UserEvent::Stop);
        rig.run(2 * S);
        let view = rig.state().snapshot().expect("a session");
        assert_eq!(view.lifecycle, SessionLifecycle::Stopped);
        assert_eq!((in_doubt(&rig), rig.question()), (Some(FIRST), None));
        done(&rig);
    }
}

/// The second phone is not the one of the question. The user sees that and says nothing.
#[test]
fn uc_04_half_an_answer_is_none() {
    let (mut rig, since_us) = doubtful(LOST, |_| {});
    rig.run_until(since_us + LIMIT);
    let question = rig.question().expect("the limit has passed");
    let releases = rig.calls(Method::Release);
    for (is_affected_phone, has_stopped) in [(false, false), (true, false), (false, true)] {
        let half = mirrorbridge_orchestrator::Statements {
            is_affected_phone,
            has_stopped,
        };
        rig.answer_recovery(question, half, YES);
        rig.run(S);
        assert_eq!(rig.question(), Some(question));
        assert_eq!(rig.calls(Method::Release), releases);
        assert!(is_closed(&rig));
    }
    done(&rig);
}

/// The metrics are needed too, if the backend works with positions.
#[test]
fn uc_10_an_absolute_backend_needs_its_metrics() {
    let mut rig = Rig::active(CoordinateMode::Absolute, |script| {
        script.longest_operation = Some(Duration::from_micros(LIMIT));
        script.commands.insert(FIRST, LOST);
    });
    rig.begin(None, key(true));
    rig.run(TIMEOUT + PATH_A_US + LIMIT);
    let question = rig.question().expect("the limit has passed");
    rig.stage().metrics_fail = Some(Err(ErrorKind::Transient));
    rig.answer_recovery(question, YES, NO);
    rig.run(3 * S);
    assert!(is_closed(&rig));
    rig.stage().metrics_fail = None;
    rig.run(3 * S);
    assert!(is_closed(&rig), "the answer was used");
    if rig.question().is_none() {
        look(&mut rig);
    }
    rig.confirm_recovery();
    rig.run(500 * MS);
    assert_eq!(ended(&rig), [Path::User]);
    done(&rig);
}

/// One question at a time, each with its own number, also over sessions and backends.
#[test]
fn uc_08_every_question_has_its_own_number() {
    let (mut rig, since_us) = doubtful(LOST, |_| {});
    rig.run_until(since_us + LIMIT);
    let mut seen: Vec<RecoveryQuestion> = vec![rig.question().expect("a question")];
    let mut next = |rig: &Rig| {
        let question = rig.question().expect("a new question");
        assert!(seen
            .iter()
            .all(|old| old.request_id() < question.request_id()));
        for old in &seen {
            rig.answer_recovery(*old, YES, YES);
        }
        seen.push(question);
    };
    rig.confirm();
    rig.run(100 * MS);
    next(&rig);
    rig.fault(Fault::Disconnect);
    rig.run(5 * S);
    look(&mut rig);
    next(&rig);
    prepare(&rig, |_| {});
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(S);
    look(&mut rig);
    next(&rig);
    rig.user(UserEvent::Stop);
    rig.run(3 * S);
    rig.session += 1;
    rig.input_id = 0;
    rig.start();
    rig.go_live();
    rig.run(S);
    look(&mut rig);
    next(&rig);
    rig.run(S);
    assert!(is_closed(&rig));
    done(&rig);
}

// --- ADR-0028: no rebuild without isolation ----------------------------------------------

/// Around the limit and for an hour after it: no call that would not have come anyway, and no
/// more turns than a healthy connection needs.
#[test]
fn a28_01_a28_02_waiting_costs_nothing() {
    let (mut rig, since_us) = doubtful(LOST, |script| script.longest_operation = None);
    let before = starts(&rig);
    for at_us in [PATH_A_US - 1, PATH_A_US, PATH_A_US + 1] {
        rig.run_until(since_us + at_us);
        assert_eq!(
            rig.calls(Method::Connect) + rig.calls(Method::Disconnect),
            0
        );
        assert!(rig.state().recovery().expect("a doubt").hears_end);
    }
    let turns = |rig: &mut Rig| {
        rig.clear();
        rig.run(HOUR);
        rig.stage().turns.len()
    };
    let waiting = turns(&mut rig);
    let usual = turns(&mut open(CommandScript::default(), |_| {}));
    assert!(
        waiting <= usual + usual / 100,
        "{waiting} turns against {usual}"
    );
    assert_eq!(
        rig.calls(Method::Connect) + rig.calls(Method::Disconnect),
        0
    );
    assert_eq!((rig.calls(Method::Release), starts(&rig)), (0, before));
    assert!(is_closed(&rig));
    // The link can still say it.
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.run(100 * MS);
    assert_eq!(ended(&rig), [Path::ReportedEnd]);
    works(&mut rig);
    done(&rig);
}

/// One disconnect at 2,000,000 µs, one connect by the scheduler, one place and one attempt.
#[test]
fn a28_03_one_rebuild_at_the_limit() {
    let (mut rig, since_us) = doubtful(LOST, |script| script.isolation = VERIFIED);
    let before = starts(&rig);
    rig.run_until(since_us + PATH_A_US - 1);
    assert_eq!(rig.calls(Method::Disconnect), 0);
    rig.run_until(since_us + PATH_A_US);
    let is_disconnect = |method| method == Method::Disconnect;
    assert_eq!(
        rig.times(is_disconnect, Mark::Called),
        [since_us + PATH_A_US]
    );
    rig.run(60 * S);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    assert_eq!(rig.calls(Method::Connect), 1);
    assert_eq!(starts(&rig), before + 1);
    assert_eq!(ended(&rig), [Path::Isolation]);
    works(&mut rig);
    done(&rig);
}

/// The phone is done one microsecond before the limit, at it, and after it.
#[test]
fn a28_04_the_end_around_the_limit() {
    for (offset, path) in [
        (-1_i64, Path::ReportedEnd),
        (0, Path::ReportedEnd),
        (1, Path::Isolation),
    ] {
        let (mut rig, since_us) = doubtful(LOST, |script| script.isolation = VERIFIED);
        let at_us = (since_us + PATH_A_US).checked_add_signed(offset);
        let at_us = at_us.expect("a time");
        // The clock moves first, so the timer and the end wait for the same turn.
        rig.run_until(at_us - 1);
        rig.clock.advance_to(at_us);
        rig.fault(Fault::OperationEnded {
            command_sequence: 1,
        });
        rig.run(3 * S);
        assert_eq!(ended(&rig), [path], "{offset}");
        let rebuilds = usize::from(path == Path::Isolation);
        assert_eq!(rig.calls(Method::Connect), rebuilds, "{offset}");
        assert_eq!(rig.calls(Method::Disconnect), rebuilds, "{offset}");
        works(&mut rig);
        done(&rig);
    }
}

/// A real loss before, at and after the limit has one reconnect.
#[test]
fn a28_05_a_real_loss_reconnects_once() {
    for isolation in [VERIFIED, NOT_GUARANTEED] {
        for at_us in [
            S,
            PATH_A_US - 1,
            PATH_A_US,
            PATH_A_US + 1,
            PATH_A_US + 100 * MS,
        ] {
            let (mut rig, since_us) = doubtful(LOST, |script| script.isolation = isolation);
            rig.run_until(since_us + at_us - 1);
            rig.clock.advance_to(since_us + at_us);
            rig.fault(Fault::Disconnect);
            rig.run(20 * S);
            assert_eq!(rig.calls(Method::Connect), 1, "{isolation:?} {at_us}");
            if isolation == VERIFIED {
                assert_eq!(ended(&rig), [Path::Isolation]);
            } else {
                assert!(is_closed(&rig));
            }
            done(&rig);
        }
    }
}

/// A stop, a lock and a lost authorization in the turn of the limit.
#[test]
fn a28_06_whatever_ends_control_goes_first() {
    type Change = fn(&Rig);
    let changes: [(&str, Change); 3] = [
        ("stop", |rig| rig.user(UserEvent::Stop)),
        ("lock", |rig| rig.fault(Fault::DeviceLocked)),
        ("authorization", |rig| {
            rig.fault(Fault::AuthenticationExpired)
        }),
    ];
    for (name, change) in changes {
        let (mut rig, since_us) = doubtful(LOST, |script| script.isolation = VERIFIED);
        rig.run_until(since_us + PATH_A_US - 1);
        rig.clock.advance_to(since_us + PATH_A_US);
        change(&rig);
        rig.run(10 * S);
        assert_eq!(rig.calls(Method::Connect), 0, "{name}");
        assert!(is_closed(&rig), "{name}");
        done(&rig);
    }
}

/// The user retries. The state had said that the old link could still tell.
#[test]
fn a28_07_a_retry_loses_the_evidence() {
    let (mut rig, _) = doubtful(late(4 * S), |script| script.longest_operation = None);
    assert!(rig.state().recovery().expect("a doubt").hears_end);
    rig.user(UserEvent::RetryControl);
    rig.run(500 * MS);
    look(&mut rig);
    assert!(!rig.state().recovery().expect("a doubt").hears_end);
    rig.run(10 * S);
    let old = rig.stage().phones[0].trace();
    let carried_out = old
        .iter()
        .any(|entry| entry.step == TraceStep::RemoteExecuted);
    assert!(carried_out, "the phone did it, and nobody hears of it");
    assert!(is_closed(&rig));
    done(&rig);
}

// --- P1B-2: what had to wait for this step -----------------------------------------------

/// Path B and path C in a later session.
#[test]
fn p1b2_d4_06_a_later_session_needs_the_whole_path() {
    for (first, second, path) in [
        (VERIFIED, VERIFIED, Path::Isolation),
        (VERIFIED, NOT_GUARANTEED, Path::User),
        (NOT_GUARANTEED, VERIFIED, Path::User),
        (NOT_GUARANTEED, NOT_GUARANTEED, Path::User),
    ] {
        let (mut rig, since_us) = doubtful(LOST, |script| script.isolation = first);
        rig.user(UserEvent::Stop);
        rig.run(3 * S);
        assert!(!rig.is_live());
        rig.stage().isolation_is = Some(second);
        // Its first check is not good, so the release alone is not enough.
        let error = ControlError::not_sent(ErrorKind::Transient);
        rig.stage().planned.push((Method::Health, Err(error)));
        rig.session += 1;
        rig.input_id = 0;
        rig.start();
        rig.go_live();
        assert!(is_closed(&rig));
        rig.run(20 * MS);
        assert!(
            is_closed(&rig),
            "the release has worked, and the check has not"
        );
        // P1B2-D4-04: no command of the new session.
        let id = rig.give(None, key(true));
        assert!(matches!(rig.refusal(id), Some(Refusal::GateClosed(_))));
        rig.run(4 * S);
        look(&mut rig);
        if path == Path::User {
            rig.run_until(since_us + LIMIT + 5 * S);
            assert!(is_closed(&rig));
            rig.confirm_recovery();
            rig.run(100 * MS);
        }
        assert_eq!(ended(&rig), [path], "{first:?} {second:?}");
        works(&mut rig);
        done(&rig);
    }
}

/// The first release fails in doubt.
#[test]
fn p1b2_p08_04_only_the_rebuild_starts() {
    for (isolation, rebuilds) in [(VERIFIED, 1), (NOT_GUARANTEED, 0)] {
        for result in [Outcome::Fail(ErrorKind::Transient), Outcome::Hang] {
            let (mut rig, since_us) = doubtful(LOST, |script| {
                script.isolation = isolation;
                script.cleanups = [Outcome::Succeed, result].into();
            });
            let before = starts(&rig);
            rig.run_until(since_us + PATH_A_US - 1);
            assert_eq!(rig.calls(Method::Disconnect), 0, "{result:?}");
            rig.run(60 * S);
            assert_eq!(
                rig.calls(Method::Connect),
                rebuilds,
                "{isolation:?} {result:?}"
            );
            assert_eq!(starts(&rig), before + rebuilds as u64);
            assert_eq!(in_doubt(&rig).is_none(), rebuilds == 1);
            assert_eq!(rig.executions(), 1, "never sent again");
            done(&rig);
        }
    }
}
