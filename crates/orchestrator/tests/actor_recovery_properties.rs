//! Properties of the recovery with the real actor, the real executor and the mock (step S6):
//! 100,000 random cases each, with a fixed seed.
//!
//! A1: whatever happens and in which order, the independent judge of `support/past.rs` agrees.
//! It knows the calls of the backends, the words of the user and what the phones really did. No
//! command is sent twice, none in doubt, and no call overlaps another one. A2: a model of a few
//! lines foretells the path of every doubt, and how many connections it costs, from the times of
//! the evidence alone. The times lie around the limits, to the microsecond, and often at the
//! same one.
//!
//! `RETRY_CASES` and `RETRY_SEED` change the number of cases and the seed.

#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;
mod support;

use std::time::Duration;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, CommandIdentity, ControlError, CoordinateMode, Delivery,
    ErrorKind, OperationIsolation,
};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockScript, Outcome, RemoteBehavior, TraceStep,
};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, Path, RecoveryQuestion, Subsystem, UserEvent, PATH_A_US,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use rig::past::Fact;
use rig::{Mark, Method, Note, Rig};
use runner::{check_in_parts, Counts};
use support::{
    button, capabilities, key, other_target, second_target, target, MS, NO, SESSION, YES,
};

const S: u64 = 1_000 * MS;
const TIMEOUT: u64 = 1_500 * MS;
/// What the mock needs for each way.
const LATENCY_US: u64 = MS;

const FIRST: CommandIdentity = CommandIdentity {
    session_id: SESSION,
    control_epoch: 1,
    sequence: 1,
};

/// What the phone does with the command that nobody hears of any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// It carries it out at once, and the answer is lost.
    Lost,
    /// So long after the backend has given up, it hears that the phone is done.
    Late(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deed {
    /// The backend reports the end, if the phone is done.
    End,
    /// The end of something else.
    WrongEnd(u8),
    /// The user answers the open question. A careful user looks at the phone first.
    Answer(bool, bool),
    /// The user answers a question that was open some time ago.
    OldAnswer,
    Offer,
    Disconnect,
    Retry,
    Switch(u8),
    Restart,
    Lock,
    Unlock,
    Look,
    /// The next health check fails.
    BadCheck,
    /// The process sleeps for so long.
    Stall(u64),
}

#[derive(Debug, Clone)]
struct Case {
    fate: Fate,
    is_isolated: bool,
    limit: Option<u64>,
    /// How the releases of the first connection end after the first one.
    releases: Vec<Outcome>,
    /// The user holds a button instead, and the release after it is the first of these.
    holds: bool,
    /// The times count from the call of the command and not from its unknown result, and they are
    /// shorter.
    is_early: bool,
    deeds: Vec<(u64, Deed)>,
}

fn time() -> impl Strategy<Value = u64> {
    let near = |at_us: u64| [at_us.saturating_sub(1), at_us, at_us + 1];
    let edges = [0, S, PATH_A_US, 3 * S, 5 * S].into_iter().flat_map(near);
    prop_oneof![
        2 => select(edges.collect::<Vec<_>>()),
        3 => 0..6 * S,
        1 => (0..60_u64).prop_map(|step| step * 100 * MS),
    ]
}

fn release() -> impl Strategy<Value = Outcome> {
    prop_oneof![
        4 => Just(Outcome::Succeed),
        2 => (1..999_u64).prop_map(|ms| Outcome::SucceedAfterUs(ms * MS)),
        2 => Just(Outcome::Fail(ErrorKind::Transient)),
        1 => Just(Outcome::Hang),
    ]
}

fn fate() -> impl Strategy<Value = Fate> {
    prop_oneof![1 => Just(Fate::Lost), 1 => time().prop_map(|at_us| Fate::Late(at_us.max(1)))]
}

fn limit() -> impl Strategy<Value = Option<u64>> {
    select(vec![
        Some(3 * S),
        Some(5 * S),
        Some(PATH_A_US),
        Some(0),
        None,
    ])
}

fn deed() -> impl Strategy<Value = Deed> {
    prop_oneof![
        2 => Just(Deed::End),
        2 => (0..4_u8).prop_map(Deed::WrongEnd),
        6 => (any::<bool>(), any::<bool>()).prop_map(|(a, b)| Deed::Answer(a || !b, b)),
        1 => Just(Deed::OldAnswer),
        3 => Just(Deed::Offer),
        2 => Just(Deed::Disconnect),
        1 => Just(Deed::Retry),
        3 => (0..3_u8).prop_map(Deed::Switch),
        1 => Just(Deed::Restart),
        1 => Just(Deed::Lock),
        1 => Just(Deed::Unlock),
        4 => Just(Deed::Look),
        1 => Just(Deed::BadCheck),
        1 => (1..2_500_u64).prop_map(|ms| Deed::Stall(ms * MS)),
    ]
}

fn chaos() -> impl Strategy<Value = Case> {
    let deeds = vec((time(), deed()), 2..9);
    let releases = vec(release(), 0..4);
    let rarely = || prop::bool::weighted(0.25);
    let first = (fate(), any::<bool>(), limit(), rarely(), rarely());
    (first, releases, deeds).prop_map(|(first, releases, mut deeds)| {
        let (fate, is_isolated, limit, holds, is_early) = first;
        if is_early {
            // Most of it happens while the command runs.
            deeds.iter_mut().for_each(|(at_us, _)| *at_us /= 4);
        }
        deeds.sort_by_key(|(at_us, _)| *at_us);
        Case {
            fate,
            is_isolated,
            limit,
            releases,
            holds,
            is_early,
            deeds,
        }
    })
}

const fn isolation_of(is_verified: bool) -> OperationIsolation {
    if is_verified {
        OperationIsolation::Verified
    } else {
        OperationIsolation::NotGuaranteed
    }
}

fn open(case: &Case) -> Rig {
    let first = match case.fate {
        Fate::Lost => CommandScript {
            answer: Answer::Lost,
            ..CommandScript::default()
        },
        Fate::Late(after_us) => CommandScript {
            remote: RemoteBehavior::ExecuteAfterUs(TIMEOUT + after_us - 2 * LATENCY_US),
            ..CommandScript::default()
        },
    };
    let rig = Rig::active(CoordinateMode::Relative, |script| {
        script.isolation = isolation_of(case.is_isolated);
        script.longest_operation = case.limit.map(Duration::from_micros);
        script.cleanups = std::iter::once(Outcome::Succeed)
            .chain(case.releases.iter().copied())
            .collect();
        if !case.holds {
            script.commands.insert(FIRST, first);
        }
    });
    rig.clear();
    rig
}

/// Whether the phone is done with everything of the past, so a careful user can say so.
fn is_done(rig: &Rig) -> bool {
    let first = rig.stage().phones[0].clone();
    let trace = first.trace();
    let mut own = trace.iter().filter(|entry| {
        let id = (entry.session_id, entry.control_epoch, entry.sequence);
        id == (SESSION, 1, Some(1))
    });
    own.any(|entry| {
        matches!(
            entry.step,
            TraceStep::RemoteExecuted | TraceStep::RemoteAborted
        )
    })
}

fn choice(number: u8) -> mirrorbridge_orchestrator::ControlTarget {
    [target(), other_target(), second_target()][usize::from(number % 3)]
}

/// Lets the picture go on and the user look at the phone.
fn look(rig: &mut Rig) {
    if rig.is_live() {
        rig.run(MS);
        rig.confirm_if_connected();
        rig.frame();
        rig.run(300 * MS);
    }
}

fn act(rig: &mut Rig, deed: Deed, case: &Case, old: &mut Vec<RecoveryQuestion>, counts: &Counts) {
    match deed {
        Deed::End => {
            // Only the phone knows, and only the first connection may say it.
            if is_done(rig) && !case.holds {
                rig.fault(Fault::OperationEnded {
                    command_sequence: 1,
                });
            }
        }
        Deed::WrongEnd(kind) => {
            let epoch = rig.state().control_epoch().unwrap_or(1);
            let (session_id, control_epoch, command_sequence) = match kind {
                0 => {
                    return rig.fault(Fault::OperationEnded {
                        command_sequence: 77,
                    })
                }
                1 => (SESSION, epoch + 1, 1),
                2 => (SESSION - 1, 1, 1),
                _ => (SESSION, 0, 1),
            };
            rig.fault(Fault::StaleCallback(BackendEvent {
                session_id,
                control_epoch,
                sequence: 1,
                observed_us: rig.now(),
                kind: BackendEventKind::OperationEnded { command_sequence },
            }));
            counts.count("wrong ends", true);
        }
        Deed::Answer(operation, release) => {
            let Some(question) = rig.question() else {
                return;
            };
            let say = |yes| if yes { YES } else { NO };
            let is_true = is_done(rig) || question.operation().is_none();
            rig.answer_recovery(question, say(operation && is_true), say(release));
            counts.count("answers", true);
            old.push(question);
        }
        Deed::OldAnswer => {
            old.extend(rig.question());
            if let Some(question) = old.first().filter(|_| is_done(rig)) {
                rig.answer_recovery(*question, YES, YES);
            }
        }
        Deed::Offer => {
            let is_lost = rig.state().doubt().is_some();
            if rig.submit(None, key(true)).is_ok() {
                counts.count("commands offered in doubt", is_lost);
            }
        }
        Deed::Disconnect => rig.fault(Fault::Disconnect),
        Deed::Retry => rig.user(UserEvent::RetryControl),
        Deed::Switch(number) => {
            let script = MockScript {
                capabilities: capabilities(CoordinateMode::Relative),
                isolation: isolation_of(case.is_isolated),
                longest_operation: case.limit.map(Duration::from_micros),
                ..MockScript::default()
            };
            rig.stage().scripts.push_back(script);
            rig.user(UserEvent::SelectControl(choice(number)));
        }
        Deed::Restart => {
            rig.user(UserEvent::Stop);
            rig.run(3 * S);
            rig.session += 1;
            rig.input_id = 0;
            rig.start();
            rig.go_live();
        }
        Deed::Lock => rig.fault(Fault::DeviceLocked),
        Deed::Unlock => rig.fault(Fault::DeviceUnlocked),
        Deed::Look => look(rig),
        Deed::BadCheck => {
            let error = ControlError::not_sent(ErrorKind::Transient);
            rig.stage().planned.push((Method::Health, Err(error)));
        }
        Deed::Stall(duration) => rig.stall(duration),
    }
}

/// Everything that happens at one time waits for the same turn of the actor.
fn play(rig: &mut Rig, since_us: u64, case: &Case, counts: &Counts) {
    let mut old = Vec::new();
    for (offset, deed) in &case.deeds {
        let at_us = since_us + offset;
        if at_us > rig.now() {
            rig.run_until(at_us - 1);
            rig.clock.advance_to(at_us);
        }
        act(rig, *deed, case, &mut old, counts);
    }
    rig.run(20 * MS);
}

#[test]
fn a1_the_judge_agrees_whatever_happens() {
    check_in_parts(
        file!(),
        "A1",
        0,
        chaos,
        |case, counts| {
            let mut rig = open(&case);
            let first = if case.holds { button(true) } else { key(true) };
            rig.begin(case.holds.then_some(1), first);
            let since_us = rig.now() + if case.holds { 10 * MS } else { TIMEOUT };
            let from_us = if case.is_early { rig.now() } else { since_us };
            play(&mut rig, from_us, &case, counts);
            // The user goes on for a while, and most of it ends well.
            rig.run(3 * S);
            look(&mut rig);
            if rig.question().is_some() && is_done(&rig) {
                rig.confirm_recovery();
                rig.run(50 * MS);
            }
            // The phone tells of an operation that it dropped only when it would have begun.
            if let (Fate::Late(after_us), false) = (case.fate, case.holds || is_done(&rig)) {
                rig.run_until((since_us + after_us + 100 * MS).max(rig.now()));
            }
            rig.check();
            let stage = rig.stage();
            let past = match stage.judge_past() {
                Ok(past) => past,
                Err(broken) => return Err(TestCaseError::fail(broken)),
            };
            for (what, path) in [
                ("doubts that ended by themselves (A)", Path::ReportedEnd),
                ("doubts that ended with a new link (B)", Path::Isolation),
                ("doubts that the user ended (C)", Path::User),
            ] {
                (0..past.count(path)).for_each(|_| counts.count(what, true));
            }
            counts.count("doubts that are left", past.doubt().is_some());
            let of = |fact| stage.past.iter().position(|entry| entry.fact == fact);
            let (reported, unknown) = (of(Fact::Reported(FIRST)), of(Fact::Unknown(FIRST)));
            let is_known = reported.is_some_and(|at| unknown.is_none_or(|unknown| at < unknown));
            counts.count("reports before the result is unknown", is_known);
            for owed in &past.owed {
                let path = owed.until.map(|(_, path)| path);
                counts.count("releases by their origin", path == Some(Path::Release));
                counts.count("releases that the user confirmed", path == Some(Path::User));
                counts.count("releases that are left", path.is_none());
            }
            // Every input has at most one result, and what was sent was sent once (`check`).
            let mut inputs: Vec<_> = stage.results.iter().map(|(_, r)| r.input).collect();
            let count = inputs.len();
            inputs.sort_by_key(|input| (input.session_id, input.input_id));
            inputs.dedup();
            prop_assert_eq!(inputs.len(), count);
            let is_sent = |outcome| matches!(outcome, CommandOutcome::Dispatched(_));
            let sent = stage
                .results
                .iter()
                .filter(|(_, r)| is_sent(r.outcome))
                .count();
            counts.count("commands sent after a doubt", sent > 1);
            Ok(())
        },
        &[
            ("answers", 3_000),
            ("wrong ends", 12_000),
            ("commands offered in doubt", 13_000),
            ("commands sent after a doubt", 6_500),
            ("doubts that ended by themselves (A)", 8_500),
            ("doubts that ended with a new link (B)", 12_000),
            ("doubts that the user ended (C)", 9_500),
            ("doubts that are left", 7_000),
            ("reports before the result is unknown", 750),
            ("releases by their origin", 50_000),
            ("releases that the user confirmed", 2_000),
            ("releases that are left", 900),
        ],
    );
}

/// The evidence about one doubt, and nothing else.
#[derive(Debug, Clone)]
struct Race {
    is_isolated: bool,
    limit: Option<u64>,
    release: Outcome,
    fate: Fate,
    answers: Vec<u64>,
}

fn race() -> impl Strategy<Value = Race> {
    let limits = select(vec![
        Some(3 * S),
        Some(PATH_A_US + 1),
        Some(PATH_A_US),
        Some(PATH_A_US - 1),
        None,
    ]);
    let near = |at_us: u64| [at_us.saturating_sub(1), at_us, at_us + 1, at_us + 2];
    let edges: Vec<u64> = [0, S, PATH_A_US, 3 * S]
        .into_iter()
        .flat_map(near)
        .collect();
    let at = move || prop_oneof![3 => select(edges.clone()), 1 => 0..4 * S];
    let fate =
        prop_oneof![1 => Just(Fate::Lost), 3 => at().prop_map(|at_us| Fate::Late(at_us.max(1)))];
    let answers = vec(at(), 0..4);
    (any::<bool>(), limits, release(), fate, answers).prop_map(
        |(is_isolated, limit, release, fate, mut answers)| {
            answers.sort_unstable();
            Race {
                is_isolated,
                limit,
                release,
                fate,
                answers,
            }
        },
    )
}

/// The paths that are possible, from the times alone. The backend knows at `end_us` that the phone
/// is done.
fn foretell(race: &Race, end_us: Option<u64>) -> Vec<Path> {
    if race.is_isolated {
        // From the end of the 2,000 ms on, the connection is gone.
        let is_in_time = end_us.is_some_and(|end_us| end_us <= PATH_A_US);
        return vec![if is_in_time {
            Path::ReportedEnd
        } else {
            Path::Isolation
        }];
    }
    // The user can answer what was on the window in an earlier turn.
    let asked_us = race.limit.map(|limit| limit.max(PATH_A_US));
    let answer_us = asked_us.and_then(|asked_us| {
        let mut answers = race.answers.iter();
        answers.find(|at_us| **at_us > asked_us).copied()
    });
    match (end_us, answer_us) {
        (None, None) => vec![],
        (Some(end_us), Some(answer_us)) if end_us > answer_us => {
            // The release and the check after the answer need 2 ms. An end that comes in between
            // is the better evidence.
            if end_us > answer_us + 2 * MS {
                vec![Path::User]
            } else {
                vec![Path::User, Path::ReportedEnd]
            }
        }
        (None, Some(_)) => vec![Path::User],
        (Some(_), _) => vec![Path::ReportedEnd],
    }
}

#[test]
fn a2_the_times_of_the_evidence_decide_the_path() {
    check_in_parts(
        file!(),
        "A2",
        0,
        race,
        |race, counts| {
            let case = Case {
                fate: race.fate,
                is_isolated: race.is_isolated,
                limit: race.limit,
                releases: vec![race.release],
                holds: false,
                is_early: false,
                deeds: Vec::new(),
            };
            let mut rig = open(&case);
            let id = rig.begin(None, key(true));
            rig.run(TIMEOUT - 100 * MS);
            // The first moment at which nobody knows the result any more.
            let mut since_us = None;
            while since_us.is_none() {
                rig.run(MS);
                since_us = rig.state().doubt().map(|doubt| doubt.since_us());
            }
            let since_us = since_us.expect("a doubt");
            let mut is_true = true;
            for offset in &race.answers {
                let at_us = since_us + offset;
                if at_us > rig.now() {
                    rig.run_until(at_us - 1);
                    rig.clock.advance_to(at_us);
                }
                if let Some(question) = rig.question() {
                    // The user need not be right here. Only the times count.
                    is_true &= is_done(&rig);
                    rig.answer_recovery(question, YES, NO);
                }
            }
            rig.run_until((since_us + 8 * S).max(rig.now()));
            rig.stage().is_untrue = !is_true;
            rig.check();
            let stage = rig.stage();
            let trace = stage.phones[0].trace();
            let end = trace
                .iter()
                .find(|entry| entry.sequence == Some(1) && entry.step == TraceStep::RemoteExecuted);
            let end_us = end
                .filter(|_| race.fate != Fate::Lost)
                .and_then(|end| (end.at_us + LATENCY_US).checked_sub(since_us));

            let past = stage.judge_past().map_err(TestCaseError::fail)?;
            let paths: Vec<Path> = past
                .doubts
                .iter()
                .filter_map(|doubt| doubt.until.map(|(_, path)| path))
                .collect();
            let possible = foretell(&race, end_us);
            match paths[..] {
                [] => prop_assert!(possible.is_empty(), "{:?}: nothing happened", possible),
                [path] => prop_assert!(possible.contains(&path), "{:?}: {:?}", possible, path),
                _ => prop_assert!(false, "one end for one doubt: {:?}", paths),
            }
            let called = |method| {
                let calls = stage.calls.iter();
                let own = calls.filter(|(_, own, mark)| (*own, *mark) == (method, Mark::Called));
                own.map(|(at_us, ..)| *at_us).collect::<Vec<_>>()
            };
            let is_rebuilt = paths == [Path::Isolation];
            let times = if is_rebuilt {
                vec![since_us + PATH_A_US]
            } else {
                vec![]
            };
            prop_assert_eq!(called(Method::Disconnect), times);
            prop_assert_eq!(called(Method::Connect).len(), usize::from(is_rebuilt));
            let status = stage
                .state
                .retry_status(Subsystem::Control)
                .expect("control");
            prop_assert_eq!(status.automatic_starts, u64::from(is_rebuilt));
            prop_assert_eq!(stage.phones[0].received().len(), 1, "never sent again");
            let heard = |(_, note): &(u64, Note)| {
                matches!(note, Note::Heard(command, delivery, _)
                    if (*command, *delivery) == (FIRST, Delivery::Unknown))
            };
            prop_assert_eq!(stage.journal.iter().filter(|it| heard(it)).count(), 1);
            drop(stage);
            prop_assert_eq!(rig.is_open(), !paths.is_empty());
            prop_assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
            for (what, path) in [
                ("A", Path::ReportedEnd),
                ("B", Path::Isolation),
                ("C", Path::User),
            ] {
                counts.count(what, paths == [path]);
            }
            counts.count("no way out", paths.is_empty());
            counts.count("too close to foretell", possible.len() > 1);
            let edge = |at_us: u64| {
                [PATH_A_US, 3 * S]
                    .iter()
                    .any(|edge| edge.abs_diff(at_us) <= 1)
            };
            counts.count("an end within 1 µs of a limit", end_us.is_some_and(edge));
            let is_same = end_us.is_some_and(|end_us| race.answers.contains(&end_us));
            counts.count("the end and an answer at the same time", is_same);
            Ok(())
        },
        &[
            ("A", 28_000),
            ("B", 14_000),
            ("C", 2_700),
            ("no way out", 4_300),
            ("too close to foretell", 200),
            ("an end within 1 µs of a limit", 7_500),
            ("the end and an answer at the same time", 1_600),
        ],
    );
}

/// One report of the end, and a process that sleeps.
#[derive(Debug, Clone)]
struct Report {
    is_isolated: bool,
    /// When the backend says it, counted from the moment when it gives up on the answer. The
    /// command has run long before.
    at_us: i64,
    is_among_losses: bool,
    /// The first release after the result works. This many fail after it, if there are as many.
    fails: usize,
    /// Nobody polls the actor from here on, for so long.
    sleep: Option<(i64, u64)>,
}

fn report() -> impl Strategy<Value = Report> {
    let edges = [0, PATH_A_US as i64];
    let near = edges
        .iter()
        .flat_map(|at_us| (-2..=2).map(move |by| at_us + by));
    let near: Vec<i64> = near.collect();
    let at = move || {
        prop_oneof![
            2 => select(near.clone()),
            2 => -1_400_i64 * MS as i64..4 * S as i64,
        ]
    };
    let lasts = prop_oneof![select(vec![S - 1, S, S + 1, 10 * S]), 1..4 * S,];
    let sleep = prop::option::weighted(0.6, (at(), lasts));
    let is_among_losses = prop::bool::weighted(0.1);
    let fails = prop_oneof![70 => Just(0_usize), 15 => Just(1), 5 => Just(2), 10 => Just(3)];
    (any::<bool>(), at(), is_among_losses, fails, sleep).prop_map(
        |(is_isolated, at_us, is_among_losses, fails, sleep)| Report {
            is_isolated,
            at_us,
            is_among_losses,
            fails,
            sleep,
        },
    )
}

/// The time goes on to this microsecond, whose turn has not begun yet. Nobody polls the actor
/// while the process sleeps.
fn sleep_until(rig: &mut Rig, at_us: u64, sleep: Option<(u64, u64)>) {
    let arrive = |rig: &mut Rig| {
        if at_us > rig.now() {
            rig.run_until(at_us - 1);
            rig.clock.advance_to(at_us);
        }
    };
    let Some((from_us, until_us)) = sleep.filter(|(from_us, _)| at_us > *from_us) else {
        return arrive(rig);
    };
    if rig.now() < from_us {
        rig.run_until(from_us);
    }
    if at_us < until_us {
        return rig.clock.advance_to(at_us);
    }
    if rig.now() < until_us {
        rig.clock.advance_to(until_us);
    }
    arrive(rig);
}

#[test]
fn a3_a_report_is_never_ignored() {
    check_in_parts(
        file!(),
        "A3",
        0,
        report,
        |report, counts| {
            let case = Case {
                fate: Fate::Lost,
                is_isolated: report.is_isolated,
                limit: None,
                releases: {
                    let fails = vec![Outcome::Fail(ErrorKind::Transient); report.fails];
                    [vec![Outcome::Succeed], fails].concat()
                },
                holds: false,
                is_early: false,
                deeds: Vec::new(),
            };
            let mut rig = open(&case);
            let id = rig.begin(None, key(true));
            let is_execute = |method| matches!(method, Method::Execute(_));
            let gives_up_us = rig.times(is_execute, Mark::Called)[0] + TIMEOUT;
            let at_us = gives_up_us
                .saturating_add_signed(report.at_us)
                .max(rig.now());
            let sleep = report.sleep.map(|(from, lasts)| {
                let from_us = gives_up_us.saturating_add_signed(from).max(rig.now());
                (from_us, from_us + lasts)
            });
            // When the actor sees what happens at this time.
            let seen = |at_us: u64| match sleep {
                Some((from_us, until_us)) if from_us < at_us && at_us < until_us => until_us,
                _ => at_us,
            };
            sleep_until(&mut rig, at_us, sleep);
            if report.is_among_losses {
                rig.fault(Fault::EventsLost(1));
            }
            rig.fault(Fault::OperationEnded {
                command_sequence: 1,
            });
            let until_us = sleep.map_or(0, |(_, until_us)| until_us);
            // Each failure can cost a heartbeat or a connection.
            let rest_us = if report.fails > 1 { 20 * S } else { 5 * S };
            sleep_until(
                &mut rig,
                at_us.max(until_us).max(gives_up_us) + rest_us,
                sleep,
            );
            rig.settle();
            // The stream had a rest too, and has perhaps begun again.
            for _ in 0..4 {
                if rig.has(ClosingCause::StreamStale) {
                    rig.go_live();
                    rig.run(S);
                }
            }
            look(&mut rig);
            rig.check();
            prop_assert_eq!(rig.delivery(id), Some(Delivery::Unknown));

            let stage = rig.stage();
            let past = stage.judge_past().map_err(TestCaseError::fail)?;
            prop_assert_eq!(past.doubts.len(), 1);
            let path = past.doubts[0].until.map(|(_, path)| path);
            // The actor can give up earlier, for example because the picture has stopped.
            let unknown = stage
                .past
                .iter()
                .find(|entry| entry.fact == Fact::Unknown(FIRST));
            let since_us = unknown.expect("a doubt").at;
            let rebuild_us = seen(since_us + PATH_A_US);
            let is_heard =
                !report.is_among_losses && (!report.is_isolated || seen(at_us) <= rebuild_us);
            // The first release begins after the result. If the report was there by then, path A
            // needs no other one, and it does not matter that the next ones would fail.
            let is_early = seen(at_us) <= since_us;
            let is_late = is_heard && !is_early;
            let fails = report.fails;
            let is_connect = |method| method == Method::Connect;
            // The first one, the one after the report, and the repetitions (ADR-0033).
            let doubt = &past.doubts[0];
            let until = doubt.until.map_or(stage.journal.len(), |(until, _)| until);
            let calls = stage.journal[doubt.since..until].iter();
            let calls = calls.filter_map(|(_, note)| match note {
                Note::Call(method, Mark::Called) => Some(*method),
                _ => None,
            });
            let on_the_original = calls.take_while(|method| !is_connect(*method));
            let on_the_original = on_the_original.filter(|method| *method == Method::Release);
            let on_the_original = on_the_original.count();
            let has_worked = on_the_original > fails + 1;
            let expected = if is_heard && (is_early || has_worked) {
                Some(Path::ReportedEnd)
            } else {
                report.is_isolated.then_some(Path::Isolation)
            };
            if path.is_none() {
                let status = stage.state.recovery().expect("a doubt");
                prop_assert!(!status.hears_end, "nothing else will come");
            }
            drop(stage);
            let connected = rig.times(is_connect, Mark::Called);
            // A sleep in the middle of a step can use up the limit of its call. The connection
            // is lost then, and nobody can foretell what is left. The judge has agreed. The first
            // check of a new connection is such a step too, and it begins after a random delay.
            let is_interrupted = sleep.is_some_and(|(from_us, _)| {
                let steps = [since_us, at_us, seen(at_us), rebuild_us];
                steps
                    .iter()
                    .chain(&connected)
                    .any(|at_us| (*at_us..=at_us + 10 * MS).contains(&from_us))
            });
            counts.count("a sleep in the middle of a step", is_interrupted);
            if is_interrupted {
                return Ok(());
            }
            prop_assert_eq!(path, expected);
            // If one release was enough, the next one belongs to something else, such as a
            // picture that had stopped, and then its failure costs a connection.
            let is_kept = fails > 0 && is_early && is_heard;
            if is_late {
                // Each good heartbeat allows one more, at most two, and path B goes first.
                let most = 2 + fails.min(2);
                prop_assert!((2..=most).contains(&on_the_original), "{on_the_original}");
                let rest_us = rebuild_us.saturating_sub(seen(at_us));
                let has_time = sleep.is_none() && rest_us > fails as u64 * (S + 100 * MS);
                if !report.is_isolated || has_time {
                    prop_assert_eq!(on_the_original, most, "nothing repeats it");
                }
            } else {
                prop_assert_eq!(on_the_original, 1, "nothing was reported");
            }
            // What has not failed yet fails on the new connections.
            let connects = if path == Some(Path::Isolation) {
                fails + 2 - on_the_original
            } else {
                0
            };
            let called = connected.len();
            prop_assert!(is_kept || called == connects, "{called}, not {connects}");
            let causes = rig.state().closing_causes();
            prop_assert!(rig.is_open() == path.is_some(), "{causes:?}");
            let waited_us = seen(at_us) - at_us;
            for (what, met) in [
                ("A", path == Some(Path::ReportedEnd)),
                ("B", path == Some(Path::Isolation)),
                ("reports before the result is unknown", at_us < since_us),
                ("one release is enough", is_kept),
                ("the release after the report fails", is_late && fails > 0),
                ("repeated", is_late && on_the_original == 3),
                ("repeated twice", is_late && on_the_original == 4),
                (
                    "nothing is left after two repetitions",
                    is_late && path.is_none(),
                ),
                (
                    "path B goes first",
                    is_late && path == Some(Path::Isolation),
                ),
                ("reports that nobody read for 1 s", waited_us >= S),
                ("reports among losses", report.is_among_losses),
                (
                    "reports in the turn of the rebuild",
                    seen(at_us) == rebuild_us,
                ),
                (
                    "the process sleeps through the limit",
                    rebuild_us > since_us + PATH_A_US,
                ),
            ] {
                counts.count(what, met);
            }
            Ok(())
        },
        &[
            ("A", 30_000),
            ("B", 6_000),
            ("a sleep in the middle of a step", 9_000),
            ("reports before the result is unknown", 10_000),
            ("one release is enough", 3_600),
            ("the release after the report fails", 6_000),
            ("repeated", 4_000),
            ("repeated twice", 3_000),
            ("nothing is left after two repetitions", 1_800),
            ("path B goes first", 2_800),
            ("reports that nobody read for 1 s", 3_300),
            ("reports among losses", 4_000),
            ("reports in the turn of the rebuild", 3_700),
            ("the process sleeps through the limit", 6_000),
        ],
    );
}
