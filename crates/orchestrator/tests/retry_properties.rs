//! Properties P1 to P20 of the retry budget and of the two schedules (S5), 100,000 random
//! cases each, with a fixed seed.
//!
//! Two independent checks run beside each other. The judges of `support/judge.rs` calculate
//! the time of every start again, in every transition. The functions in this file look only at
//! what the transitions showed, and each one states one property.
//!
//! `RETRY_CASES` and `RETRY_SEED` change the number of cases and the seed.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/runner.rs"]
mod runner;
mod support;

use judge::{factor, Fact, StreamFact};
use line::{Act, Close, End, Error, Line, Look, Moment, Seen, Try};
use mirrorbridge_contracts::{Delivery, ErrorKind};
use mirrorbridge_orchestrator::{
    next_deadline, reduce, reduce_batch, ControlEvent, Event, State, StreamEvent, Subsystem,
};
use proptest::prelude::*;
use proptest::sample::select;
use runner::Counts;
use support::{connect_failed, MS};

const S: u64 = 1_000 * MS;
const SEED: u64 = 0x4D42_0B35;

/// A quarter of the cases has a late actor, and not every property looks at them. With so many
/// percent more cases, each property still has all of its own.
const LATE: i32 = 40;

fn check<T: std::fmt::Debug, S: Strategy<Value = T>>(
    name: &'static str,
    extra: i32,
    strategy: impl Fn() -> S + Sync,
    test: impl Fn(T, &Counts) -> Result<(), TestCaseError> + Sync,
    least: &[(&'static str, u64)],
) {
    runner::check_in_parts(file!(), name, extra, strategy, test, least);
}

/// Everything that a case decides.
#[derive(Debug, Clone)]
struct Case {
    seed: u64,
    tries: Vec<Try>,
    looks: Vec<Look>,
    acts: Vec<(u64, Act)>,
    reports_events: bool,
    /// The thread is late between the decision and the call of `connect`, by at most this.
    call_us: u64,
    disconnect_us: u64,
    /// The later releases of each connection, and what comes while one of them fails.
    release_us: u64,
    later: Vec<Result<(), Error>>,
    crossing: Vec<Act>,
    /// The actor wakes up late, by less than this, and finds everything at once.
    late_us: u64,
    lasts_us: u64,
}

fn duration() -> impl Strategy<Value = u64> {
    prop_oneof![
        6 => 0..200 * MS,
        4 => 200 * MS..6 * S,
        2 => select(vec![S, 5 * S, 29_999 * MS, 30 * S, 30_001 * MS, 31 * S]),
        1 => 6 * S..40 * S,
    ]
}

fn hint() -> impl Strategy<Value = Option<u64>> {
    prop_oneof![
        6 => Just(None),
        1 => select(vec![0, 1, 499, 501, 30_000, 60_001, 299_999, 300_000, 300_001, u64::MAX]).prop_map(Some),
        1 => (0..40_000_u64).prop_map(Some),
    ]
}

/// Errors after which another attempt follows, and now and then one after which none does.
fn error(locks: u32) -> impl Strategy<Value = Error> {
    let again = vec![
        ErrorKind::TransportLost,
        ErrorKind::Timeout,
        ErrorKind::Transient,
        ErrorKind::Internal,
        ErrorKind::Cancelled,
    ];
    let ends = vec![
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::HardwareUnsupported,
        ErrorKind::ProtocolMismatch,
    ];
    let kind = prop_oneof![
        30 => select(again),
        locks => Just(ErrorKind::DeviceLocked),
        1 => select(ends),
    ];
    (kind, hint()).prop_map(|(kind, hint_ms)| Error { kind, hint_ms })
}

fn one_try(locks: u32) -> impl Strategy<Value = Try> {
    let release = prop_oneof![5 => Just(Ok(())), 1 => error(locks).prop_map(Err)];
    let end = prop_oneof![
        1 => Just(End::Never),
        6 => Just(End::Reported),
        2 => error(0).prop_map(End::Check),
        1 => select(vec![ErrorKind::Timeout, ErrorKind::Transient]).prop_map(End::Checks),
    ];
    let works = (
        release,
        prop::bool::weighted(f64::from(locks) / 60.0),
        duration(),
        end,
    );
    let works = works.prop_map(|(release, is_locked, lasts_us, end)| Try::Works {
        release,
        is_locked,
        lasts_us,
        end,
    });
    let after = prop_oneof![4 => Just(MS), 1 => 0..5 * S];
    let fails = (error(locks), after).prop_map(|(error, after_us)| Try::Fails { error, after_us });
    prop_oneof![3 => fails, 2 => works]
}

fn one_look() -> impl Strategy<Value = Look> {
    let close = select(vec![
        Close::Reported,
        Close::Reported,
        Close::Silent,
        Close::Never,
    ]);
    prop_oneof![
        1 => Just(Look::Nobody),
        2 => prop::option::of(duration()).prop_map(|closes_us| Look::NoPicture { closes_us }),
        6 => (select(vec![0, MS, S, 4_999_999, 5 * S, 5_000_001]), duration(), close)
            .prop_map(|(after_us, lasts_us, close)| Look::Shows { after_us, lasts_us, close }),
        1 => (duration()).prop_map(|lasts_us| Look::Shows { after_us: MS, lasts_us, close: Close::Fatal }),
    ]
}

fn one_act() -> impl Strategy<Value = Act> {
    prop_oneof![
        4 => Just(Act::Retry),
        2 => Just(Act::Authorize),
        1 => (0..3_u8).prop_map(Act::Select),
        1 => Just(Act::Stop),
        3 => Just(Act::Lock),
        5 => Just(Act::Unlock),
        1 => (0..2 * S).prop_map(Act::LateUnlock),
        3 => Just(Act::RetryWithAnswer),
        2 => Just(Act::LoseEvents),
        1 => Just(Act::AuthorizationLost),
        3 => Just(Act::Call),
        2 => select(vec![Delivery::BackendAcknowledged, Delivery::Unknown, Delivery::NotSent])
            .prop_map(Act::Tap),
        2 => Just(Act::Release),
        1 => select(vec![3 * S, 7 * S, 40 * S]).prop_map(Act::Sleep),
    ]
}

/// Mostly the side of control. The stream has shown a picture and then ended for good, or it
/// goes on beside it.
fn control_case(locks: u32) -> impl Strategy<Value = Case> {
    let first_look = prop_oneof![
        5 => Just(Look::Shows { after_us: MS, lasts_us: MS, close: Close::Fatal }),
        1 => Just(Look::GOOD),
    ];
    (
        any::<u64>(),
        prop::collection::vec(one_try(locks), 1..16),
        first_look.prop_map(|look| vec![look]),
        prop::collection::vec((0..150 * S, one_act()), 0..5),
        prop::bool::weighted(0.7),
        select(vec![0, 20 * MS, 799 * MS]),
        Just(150 * S),
    )
        .prop_map(case)
}

/// A phone that stays locked and refuses, with other things now and then.
fn locked_case() -> impl Strategy<Value = Case> {
    let refuses = (hint(), 0..3 * S).prop_map(|(hint_ms, after_us)| {
        let error = Error {
            kind: ErrorKind::DeviceLocked,
            hint_ms,
        };
        Try::Fails { error, after_us }
    });
    let quick = Just(Try::fails(ErrorKind::DeviceLocked));
    let one = prop_oneof![40 => quick, 2 => refuses, 1 => one_try(30)];
    (
        any::<u64>(),
        prop::collection::vec(one, 12..16),
        Just(vec![Look::Shows {
            after_us: MS,
            lasts_us: MS,
            close: Close::Fatal,
        }]),
        prop::collection::vec((0..330 * S, one_act()), 0..2),
        prop::bool::weighted(0.7),
        Just(MS),
        Just(400 * S),
    )
        .prop_map(case)
}

/// The stream works, and the user taps before and after connections end.
fn command_case() -> impl Strategy<Value = Case> {
    let result = select(vec![
        Delivery::BackendAcknowledged,
        Delivery::BackendAcknowledged,
        Delivery::Unknown,
    ]);
    let tap = (S..20 * S, result.prop_map(Act::Tap));
    let other = (S..20 * S, one_act());
    let lasts = (S..8 * S).prop_map(Try::lasts);
    (
        any::<u64>(),
        prop::collection::vec(prop_oneof![2 => lasts, 1 => one_try(4)], 1..5),
        Just(vec![Look::GOOD]),
        prop::collection::vec(prop_oneof![4 => tap, 1 => other], 1..8),
        prop::bool::weighted(0.7),
        select(vec![0, 20 * MS, 799 * MS]),
        Just(25 * S),
    )
        .prop_map(case)
}

fn any_control_case() -> impl Strategy<Value = Case> {
    with_crossings(prop_oneof![
        7 => control_case(8),
        1 => locked_case(),
        4 => command_case(),
        2 => release_case(),
    ])
}

/// The stream works, and one release after the other is needed while input is open.
fn release_case() -> impl Strategy<Value = Case> {
    let act = prop_oneof![5 => Just(Act::Release), 1 => one_act()];
    let lasts = prop_oneof![
        3 => Just(Try::GOOD),
        1 => (S..8 * S).prop_map(Try::lasts),
        1 => one_try(8),
    ];
    (
        any::<u64>(),
        prop::collection::vec(lasts, 1..8),
        Just(vec![Look::GOOD]),
        prop::collection::vec((S..80 * S, act), 1..8),
        prop::bool::weighted(0.7),
        select(vec![0, 20 * MS, 799 * MS]),
        Just(100 * S),
    )
        .prop_map(case)
}

/// The phone locks while a release runs, and the release fails. Most of the time the phone is
/// unlocked later, and it can lock again (ADR-0031).
fn waiting_case() -> impl Strategy<Value = Case> {
    let passing = select(vec![
        ErrorKind::Timeout,
        ErrorKind::Transient,
        ErrorKind::Cancelled,
    ]);
    let passing = (passing, hint()).prop_map(|(kind, hint_ms)| Error { kind, hint_ms });
    let fails = prop_oneof![8 => passing, 1 => error(4)];
    let act = prop_oneof![
        5 => Just(Act::Unlock),
        2 => Just(Act::Lock),
        1 => Just(Act::LoseEvents),
        1 => (0..2 * S).prop_map(Act::LateUnlock),
        2 => one_act(),
    ];
    // The last ones come first.
    let crossing = select(vec![Act::Lock, Act::Lock, Act::Unlock, Act::LoseEvents]);
    let crossing = prop::collection::vec(crossing, 0..4);
    (
        (any::<u64>(), prop::bool::weighted(0.9), S..3 * S),
        prop::collection::vec(one_try(8), 0..4),
        prop::collection::vec((3 * S..80 * S, act), 1..6),
        prop::collection::vec(fails, 1..6),
        crossing,
        (select(vec![MS, 900 * MS]), lateness(), late_call()),
    )
        .prop_map(|(start, tries, mut acts, later, mut crossing, times)| {
            let (seed, reports_events, loses_us) = start;
            acts.push((loses_us, Act::Release));
            crossing.push(Act::Lock);
            let tries = [vec![Try::GOOD], tries].concat();
            let parts = (
                seed,
                tries,
                vec![Look::GOOD],
                acts,
                reports_events,
                MS,
                100 * S,
            );
            let (release_us, late_us, call_us) = times;
            Case {
                release_us,
                later: later.into_iter().map(Err).collect(),
                crossing,
                late_us,
                call_us,
                ..case(parts)
            }
        })
}

/// Short connections around one that fills the budget again, so that the window counts.
fn window_case() -> impl Strategy<Value = Case> {
    let quick = || prop::collection::vec((0..300 * MS).prop_map(Look::lasts), 2..5);
    let looks = (quick(), 30 * S..33 * S, quick());
    let looks = looks.prop_map(|(mut looks, lasts_us, more)| {
        looks.push(Look::lasts(lasts_us));
        looks.extend(more);
        looks
    });
    (
        any::<u64>(),
        Just(Vec::new()),
        looks,
        Just(Vec::new()),
        Just(true),
        Just(0),
        Just(90 * S),
    )
        .prop_map(case)
}

fn any_stream_case() -> impl Strategy<Value = Case> {
    let cases = prop_oneof![9 => stream_case(), 1 => window_case()];
    (cases, lateness(), late_call()).prop_map(|(case, late_us, call_us)| Case {
        late_us,
        call_us,
        ..case
    })
}

/// The picture can stand still, and the phone can be silent for a moment.
fn stream_act() -> impl Strategy<Value = Act> {
    prop_oneof![
        4 => Just(Act::Call),
        1 => select(vec![999 * MS, S, 1_500 * MS]).prop_map(Act::Blur),
        1 => (500 * MS..2_100 * MS).prop_map(Act::Silence),
    ]
}

fn stream_case() -> impl Strategy<Value = Case> {
    (
        any::<u64>(),
        Just(Vec::new()),
        prop::collection::vec(one_look(), 1..10),
        prop::collection::vec((0..60 * S, stream_act()), 0..4),
        Just(true),
        Just(0),
        Just(60 * S),
    )
        .prop_map(case)
}

type Parts = (u64, Vec<Try>, Vec<Look>, Vec<(u64, Act)>, bool, u64, u64);

/// Releases of a connection that works are refused, and something comes while they run.
fn refusals() -> impl Strategy<Value = (u64, Vec<Result<(), Error>>, Vec<Act>)> {
    let later = prop_oneof![2 => Just(Ok(())), 1 => error(60).prop_map(Err)];
    let crossing = select(vec![
        Act::Unlock,
        Act::LateUnlock(MS / 2),
        Act::LateUnlock(500 * MS),
        Act::LoseEvents,
        Act::LoseEvents,
        Act::Break,
        Act::Lock,
        Act::Retry,
        Act::Select(1),
    ]);
    let some = (
        select(vec![MS, 900 * MS]),
        prop::collection::vec(later, 1..5),
        prop::collection::vec(crossing, 0..6),
    );
    prop_oneof![2 => Just((MS, Vec::new(), Vec::new())), 1 => some]
}

fn lateness() -> impl Strategy<Value = u64> {
    prop_oneof![3 => Just(0), 1 => select(vec![3 * MS, 200 * MS, 2 * S])]
}

fn late_call() -> impl Strategy<Value = u64> {
    prop_oneof![3 => Just(0), 1 => select(vec![4, 800 * MS, 6 * S])]
}

fn with_crossings(cases: impl Strategy<Value = Case>) -> impl Strategy<Value = Case> {
    (cases, refusals(), lateness(), late_call()).prop_map(
        |(case, (release_us, later, crossing), late_us, call_us)| Case {
            release_us,
            later,
            crossing,
            late_us,
            call_us,
            ..case
        },
    )
}

fn case(parts: Parts) -> Case {
    let (seed, tries, looks, acts, reports_events, disconnect_us, lasts_us) = parts;
    Case {
        seed,
        tries,
        looks,
        acts,
        reports_events,
        call_us: 0,
        disconnect_us,
        release_us: MS,
        later: Vec::new(),
        crossing: Vec::new(),
        late_us: 0,
        lasts_us,
    }
}

fn line(case: &Case, records: bool) -> Line {
    let mut line = Line::new(case.seed, case.tries.clone(), case.looks.clone());
    line.reports_events = case.reports_events;
    if !case.reports_events {
        line.control.without_events();
    }
    line.call_us = case.call_us;
    line.disconnect_us = case.disconnect_us;
    line.release_us = case.release_us;
    line.later.clone_from(&case.later);
    line.crossing.clone_from(&case.crossing);
    line.late_us = case.late_us;
    line.moments = Some(Vec::new());
    line.tape = records.then(Vec::new);
    line.start();
    for (at_us, act) in &case.acts {
        line.act(*at_us, *act);
    }
    line
}

fn play(case: &Case) -> Result<Line, TestCaseError> {
    let mut line = line(case, false);
    line.run(case.lasts_us).map_err(TestCaseError::fail)?;
    Ok(line)
}

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(TestCaseError::fail(format!($($text)+)));
        }
    };
}

type Verdict = Result<(), TestCaseError>;

/// Whether this start is not one of the user or of a new session.
struct Asked(bool);

impl Asked {
    const fn new() -> Self {
        Self(true)
    }

    /// An automatic start of control happens in this moment.
    fn is_automatic(&mut self, moment: &Moment) -> bool {
        self.0 |= moment.fact.is_some_and(|fact| fact.is_of_user());
        moment.connects.is_some() && !std::mem::replace(&mut self.0, false)
    }
}

const fn is_final(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::AuthExpired
            | ErrorKind::PermissionDenied
            | ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
            | ErrorKind::UnsupportedOperation
    )
}

/// The proofs of one connection, counted again from the reports.
#[derive(Default)]
struct Proofs {
    first: Option<u64>,
    last: u64,
    has_released: bool,
}

impl Proofs {
    /// Whether this moment ends 30 s of proven health.
    fn is_healthy(&mut self, moment: &Moment) -> bool {
        match moment.fact {
            Some(Fact::Released(Ok(()))) => self.has_released = true,
            Some(Fact::Checked(Ok(at_us))) if self.has_released => {
                if at_us > self.last + 5 * S || self.first.is_none() {
                    self.first = Some(at_us);
                }
                self.last = at_us;
                return self.first.is_some_and(|first| at_us - first >= 30 * S);
            }
            Some(Fact::Checked(Err(_)) | Fact::Released(Err(_)) | Fact::Gone) => self.first = None,
            _ => {}
        }
        if moment.connects.is_some() || moment.disconnects.is_some() {
            *self = Self::default();
        }
        false
    }
}

/// P1. At most five automatic starts of the receiver follow each other without 30 s of a
/// working picture, whatever happens.
fn p1_budget_of_the_stream(moments: &[Moment], counts: &Counts) -> Verdict {
    let (mut run, mut is_running) = (0, false);
    let mut sender_us = None;
    for moment in moments {
        match moment.stream_fact {
            Some(StreamFact::Sender) => sender_us = sender_us.or(Some(moment.at_us)),
            Some(StreamFact::Evidence | StreamFact::Picture(_))
                if sender_us.is_some_and(|at_us| moment.at_us >= at_us + 30 * S) =>
            {
                counts.count("P1: a stream worked for 30 s", run > 0);
                run = 0;
            }
            _ => {}
        }
        if moment.receives.is_some() {
            sender_us = None;
            let status = moment.stream.expect("a session");
            // Only what the status counts is an automatic start. The judge checks the count.
            let is_automatic = status.is_trying;
            run += u32::from(is_automatic && is_running);
            is_running = true;
            rule!(run <= 5, "P1: start {run} at {}", moment.at_us);
            counts.count("P1: the fifth attempt", run == 5);
        }
    }
    Ok(())
}

/// P2. At most ten automatic attempts of control that the phone did not refuse follow each
/// other without a word of the user or 30 s of proven health.
fn p2_budget_of_control(moments: &[Moment], counts: &Counts) -> Verdict {
    let (mut run, mut is_open) = (0_u32, false);
    let (mut asked, mut proofs) = (Asked::new(), Proofs::default());
    for moment in moments {
        let is_healthy = proofs.is_healthy(moment);
        match moment.fact {
            // What the old connection still answers is of no interest any more.
            Some(fact) if fact.is_of_user() => (run, is_open) = (0, false),
            Some(
                Fact::ConnectFailed(ErrorKind::DeviceLocked, _)
                | Fact::Released(Err((ErrorKind::DeviceLocked, _))),
            ) => run -= u32::from(std::mem::take(&mut is_open)),
            // The backend was not called, so it was no attempt.
            Some(Fact::Withheld) => run -= u32::from(std::mem::take(&mut is_open)),
            Some(Fact::Checked(_) | Fact::ConnectFailed(..) | Fact::Released(Err(_))) => {
                is_open = false;
            }
            _ => {}
        }
        if is_healthy && !moment.is_locked {
            run = 0;
        }
        is_open &= moment.disconnects.is_none();
        if asked.is_automatic(moment) {
            run += 1;
            is_open = true;
            rule!(run <= 10, "P2: attempt {run} at {}", moment.at_us);
            counts.count("P2: the tenth attempt", run == 10);
        } else if moment.connects.is_some() {
            is_open = false;
        }
    }
    Ok(())
}

/// P3. No 60 s hold more than five automatic starts of one side. A start that is exactly 60 s
/// old does not count. Each start counts from the call of the backend or of the application
/// (CR-52).
fn p3_window(moments: &[Moment], counts: &Counts) -> Verdict {
    let mut asked = Asked::new();
    let (mut control, mut stream) = (Vec::new(), Vec::new());
    let (mut is_late, mut is_late_stream) = (Vec::new(), Vec::new());
    let mut is_running = false;
    for moment in moments {
        if moment.fact.is_some_and(|fact| fact.is_of_user()) {
            control.clear();
            is_late.clear();
        }
        if asked.is_automatic(moment) {
            // Without a call, no place is taken.
            if let Some(called_us) = moment.called_us {
                is_late.push(called_us > moment.at_us);
                control.push(called_us);
            }
        }
        if moment.receives.is_some() {
            if is_running && moment.stream.is_some_and(|status| status.is_trying) {
                let called_us = moment.received_us.unwrap_or(moment.at_us);
                is_late_stream.push(called_us > moment.at_us);
                stream.push(called_us);
            }
            is_running = true;
        }
        for starts in [&control, &stream] {
            let recent = starts.iter().filter(|at| **at + 60 * S > moment.at_us);
            rule!(recent.count() <= 5, "P3: a sixth start at {}", moment.at_us);
        }
    }
    for (what, starts, is_late) in [
        (
            "P3: the window counted from a late call",
            &control,
            &is_late,
        ),
        (
            "P3: the window counted from a late receiver",
            &stream,
            &is_late_stream,
        ),
    ] {
        let mut six = starts.windows(6).zip(is_late);
        let decided = six.any(|(six, is_late)| *is_late && six[5] < six[0] + 61 * S);
        counts.count(what, decided);
    }
    for starts in [control, stream] {
        let full = starts.windows(6).any(|six| six[5] < six[0] + 61 * S);
        counts.count("P3: the window held a start back", full);
    }
    Ok(())
}

/// P4. After the fifth failure of the first cycle, nothing starts for 30 s. If that failure is a
/// refused release and control waits for a reported unlock, the cycle ends only with that wait. The
/// failure is still the refusal.
fn p4_cooldown(moments: &[Moment], counts: &Counts) -> Verdict {
    let (mut asked, mut rests_from, mut cycle) = (Asked::new(), None, 1);
    let mut refused_at = None;
    for moment in moments {
        let is_automatic = asked.is_automatic(moment);
        if let Some(from) = rests_from.filter(|_| moment.connects.is_some()) {
            rule!(
                !is_automatic || moment.at_us >= from + 30 * S,
                "P4: a start at {} after a cooldown from {from}",
                moment.at_us
            );
            counts.count("P4: a cooldown ended with a start", is_automatic);
            rests_from = None;
        }
        match moment.fact {
            Some(Fact::Released(Err((ErrorKind::DeviceLocked, _)))) => {
                refused_at = Some(moment.at_us);
            }
            _ if moment.connects.is_some() => refused_at = None,
            _ => {}
        }
        let now = moment.control.map_or(1, |status| status.cycle);
        if now > cycle {
            rests_from = refused_at.or(Some(moment.at_us));
            let waited = refused_at.is_some_and(|at_us| at_us < moment.at_us);
            counts.count("P4: the cooldown counted from a refusal", waited);
        }
        cycle = now;
    }
    Ok(())
}

/// P7 and P8. One transition starts at most one thing on each side, only what was planned, only
/// when its time has come, and it counts once.
fn p7_p8_one_request_one_start(moments: &[Moment], counts: &Counts) -> Verdict {
    let (mut asked, mut epoch, mut receiver) = (Asked::new(), 0, 0);
    for pair in moments.windows(2) {
        let (before, after) = (&pair[0], &pair[1]);
        let at_us = after.at_us;
        rule!(after.connect_count <= 1, "P8: two connections at {at_us}");
        rule!(after.receive_count <= 1, "P8: two receivers at {at_us}");
        let is_automatic = asked.is_automatic(after);
        if let Some(new) = after.connects {
            rule!(new > epoch, "P8: epoch {new} after {epoch}");
            epoch = new;
        }
        if let Some(new) = after.receives {
            rule!(new > receiver, "P8: receiver {new} after {receiver}");
            receiver = new;
        }
        // A start of control that never became a call was none.
        let is_withheld = after.fact == Some(Fact::Withheld);
        let sides = [
            (before.control, after.control, is_automatic, is_withheld),
            (
                before.stream,
                after.stream,
                after.receives.is_some() && after.stream.is_some_and(|status| status.is_trying),
                false,
            ),
        ];
        for (old, new, is_start, is_withheld) in sides {
            let (Some(old), Some(new)) = (old, new) else {
                continue;
            };
            rule!(
                new.automatic_starts + u64::from(is_withheld)
                    == old.automatic_starts + u64::from(is_start),
                "P7: {old:?}, {new:?} at {at_us}"
            );
            if is_start {
                let is_due = old.next_start_us.is_some_and(|due_us| due_us <= at_us);
                // The delay can be over when the failure is noticed. An event can end a wait.
                let is_news = after.fact.is_some() || after.stream_fact.is_some();
                rule!(
                    is_due || is_news || old.next_start_us.is_none(),
                    "P8: a start at {at_us}, planned {old:?}"
                );
                rule!(new.next_start_us.is_none(), "P7: another plan at {at_us}");
                counts.count("P8: a planned start came", is_due);
            }
            counts.count("P7: a start without a call was none", is_withheld);
            let is_repeated = old.next_start_us.is_some()
                && old.next_start_us == new.next_start_us
                && (after.fact.is_some() || after.stream_fact.is_some());
            counts.count("P7: an event met a plan and left it", is_repeated);
        }
    }
    Ok(())
}

/// P10. After an error that only the user can resolve, and after the last attempt, nothing
/// starts by itself. P11. After the end of the session nothing starts at all.
fn p10_p11_the_end_is_the_end(moments: &[Moment], counts: &Counts) -> Verdict {
    let (mut is_over, mut stream_over, mut is_stopped) = (false, false, false);
    // The user has chosen, and the new connection has not begun. Whatever the old one still says
    // is no reason against it.
    let mut is_leaving = false;
    for moment in moments {
        match moment.fact {
            Some(Fact::Stopped) => {
                is_stopped = true;
                counts.count("P11: the user stopped a session", true);
            }
            Some(fact) if fact.is_of_user() => {
                is_over = false;
                is_leaving = true;
            }
            Some(
                Fact::ConnectFailed(kind, _)
                | Fact::Checked(Err((kind, _)))
                | Fact::Released(Err((kind, _))),
            ) if is_final(kind) => {
                is_over |= !is_leaving;
                counts.count("P10: an error for the user", !is_leaving);
                counts.count("P10: an old error after the choice", is_leaving);
            }
            Some(Fact::AuthorizationLost) => is_over |= !is_leaving,
            _ => {}
        }
        stream_over |= moment.stream_fact == Some(StreamFact::Fatal);
        let starts = moment.connects.is_some() || moment.receives.is_some();
        rule!(!is_stopped || !starts, "P11: a start at {}", moment.at_us);
        rule!(
            !is_over || moment.connects.is_none(),
            "P10: control starts at {}",
            moment.at_us
        );
        rule!(
            !stream_over || moment.receives.is_none(),
            "P10: the stream starts at {}",
            moment.at_us
        );
        is_leaving &= moment.connects.is_none();
        is_over |= moment
            .control_state
            .is_some_and(|state| state == mirrorbridge_contracts::ControlState::Failed);
        stream_over |= moment
            .stream_state
            .is_some_and(|state| state == mirrorbridge_contracts::StreamState::Failed);
    }
    Ok(())
}

/// P12. No hint of the backend is cut short. One above 300 s waits for the user.
fn p12_hints(moments: &[Moment], counts: &Counts) -> Verdict {
    let mut asked = Asked::new();
    let mut from = None;
    for moment in moments {
        if moment.fact.is_some_and(|fact| fact.is_of_user()) {
            from = None;
        }
        let ends = match moment.fact {
            Some(Fact::ConnectFailed(_, hint)) => hint,
            Some(Fact::Checked(Err((ErrorKind::TransportLost, hint)))) => hint,
            _ => None,
        };
        if let Some(ms) = ends {
            let until = if ms > 300_000 {
                u64::MAX
            } else {
                moment.at_us + ms * MS
            };
            from = from.max(Some(until));
        }
        if asked.is_automatic(moment) {
            let from = from.take();
            rule!(
                from.is_none_or(|from| moment.at_us >= from),
                "P12: a start at {}, not before {from:?}",
                moment.at_us
            );
            let decided = from == Some(moment.at_us);
            counts.count("P12: a hint decided the time", decided);
        }
    }
    counts.count("P12: a hint waited for the user", from == Some(u64::MAX));
    Ok(())
}

/// P13. Only the user or 30 s of proven health fill the budget again, and never while the phone
/// is known to be locked. The cooldown is the only other thing that changes the count.
fn p13_only_proofs_fill_the_budget(moments: &[Moment], counts: &Counts) -> Verdict {
    let mut proofs = Proofs::default();
    let mut shown_us = None;
    for pair in moments.windows(2) {
        let (before, after) = (&pair[0], &pair[1]);
        let is_healthy = proofs.is_healthy(after);
        let is_of_user = after.fact.is_some_and(|fact| fact.is_of_user());
        if let (Some(old), Some(new)) = (before.control, after.control) {
            let is_less = (new.cycle, new.used_attempts) < (old.cycle, old.used_attempts);
            rule!(
                !is_less || is_of_user || (is_healthy && !after.is_locked),
                "P13: {old:?}, {new:?} at {}",
                after.at_us
            );
            counts.count("P13: health filled the budget", is_less && is_healthy);
            let is_kept = is_healthy && after.is_locked && old.used_attempts > 0;
            counts.count("P13: a locked phone did not", is_kept);
        }
        match after.stream_fact {
            Some(StreamFact::Picture(_)) => shown_us = shown_us.or(Some(after.at_us)),
            Some(StreamFact::Closed) => shown_us = None,
            _ => {}
        }
        if let (Some(old), Some(new)) = (before.stream, after.stream) {
            if new.used_attempts < old.used_attempts {
                let is_long = shown_us.is_some_and(|from| after.at_us >= from + 30 * S);
                rule!(is_long, "P13: the stream at {}", after.at_us);
                counts.count("P13: a picture filled the budget", true);
            }
        }
        if after.receives.is_some() {
            shown_us = None;
        }
    }
    Ok(())
}

/// P14. A refusal by the locked phone costs no attempt, but its start stays in the window. The
/// next start comes 30 s after the last one, and after 11 refusals or 5 minutes none does.
fn p14_refusals(moments: &[Moment], counts: &Counts) -> Verdict {
    let mut asked = Asked::new();
    let (mut began_us, mut refusals, mut first_us) = (None, 0, None);
    let (mut paced, mut unlocked_us, mut was_late) = (None, None, false);
    for pair in moments.windows(2) {
        let (before, after) = (&pair[0], &pair[1]);
        if after.fact.is_some_and(|fact| fact.is_of_user()) {
            (refusals, first_us, paced) = (0, None, None);
        }
        if let Some(Fact::Unlocked(at_us)) = after.fact {
            unlocked_us = unlocked_us.max(Some(at_us));
        }
        let is_automatic = asked.is_automatic(after);
        if is_automatic {
            rule!(
                paced.is_none_or(|until| after.at_us >= until),
                "P14: a start at {}, not before {paced:?}",
                after.at_us
            );
            rule!(refusals < 11, "P14: a start after {refusals} refusals");
            rule!(
                first_us.is_none_or(|first| after.at_us < first + 300 * S),
                "P14: a start at {} after five minutes",
                after.at_us
            );
        }
        if let Some(Fact::ConnectFailed(kind, _)) = after.fact {
            if kind == ErrorKind::DeviceLocked {
                refusals += 1;
                first_us = first_us.or(Some(after.at_us));
                // An unlock during the call can be the newer news. Then nobody has to wait.
                let is_unclear = unlocked_us >= began_us;
                paced = began_us
                    .filter(|_| !is_unclear)
                    .map(|at_us: u64| at_us + 30 * S);
                if let (Some(old), Some(new)) = (before.control, after.control) {
                    let kept = (old.used_attempts, old.cycle) == (new.used_attempts, new.cycle);
                    rule!(kept, "P14: {old:?}, {new:?} at {}", after.at_us);
                    rule!(
                        new.automatic_starts == old.automatic_starts,
                        "P14: a start came back at {}",
                        after.at_us
                    );
                    counts.count("P14: a refusal was free", old.used_attempts > 0);
                    counts.count("P14: the eleventh refusal", new.refusals == 11);
                }
            } else {
                paced = None;
            }
        } else if matches!(after.fact, Some(Fact::Connected)) {
            // What follows has its own rules, and the judge knows them.
            (refusals, first_us, paced) = (0, None, None);
        }
        if after.fact == Some(Fact::Withheld) {
            // Only the user goes on, and nothing was charged.
            let state = after.control_state;
            rule!(
                state == Some(mirrorbridge_contracts::ControlState::Failed),
                "P14: {state:?} at {}",
                after.at_us
            );
            if let (Some(old), Some(new)) = (before.control, after.control) {
                rule!(
                    (old.used_attempts, old.refusals) == (new.used_attempts, new.refusals)
                        && new.next_start_us.is_none()
                        && !new.is_trying,
                    "P14: {old:?}, {new:?} at {}",
                    after.at_us
                );
            }
        }
        if after.connects.is_some() {
            // The state cannot know better before it hears of the call.
            began_us = after.called_us.or(Some(after.at_us));
            counts.count(
                "P14: the pace counted from a late call",
                paced == Some(after.at_us) && was_late,
            );
            was_late = began_us > Some(after.at_us);
        }
    }
    Ok(())
}

/// P15. No command goes out twice. P16. A doubt stays, and keeps input closed. P17. Only a
/// release that worked ends the doubt about what is still pressed.
fn p15_p16_p17_commands(moments: &[Moment], counts: &Counts) -> Verdict {
    let mut last = 0;
    let mut starts = 0;
    for pair in moments.windows(2) {
        let (before, after) = (&pair[0], &pair[1]);
        starts += u32::from(after.connects.is_some());
        if let Some(made_us) = after.dispatches {
            rule!(made_us > last, "P15: the command of {made_us} again");
            last = made_us;
        }
        rule!(
            after.in_doubt || !before.in_doubt,
            "P16: a doubt ended at {}",
            after.at_us
        );
        rule!(!after.in_doubt || !after.is_open, "P16: open in doubt");
        counts.count(
            "P16: a reconnect in doubt",
            after.in_doubt && after.connects.is_some(),
        );
        let is_released = after.fact == Some(Fact::Released(Ok(())));
        let is_first = after.control.is_none() || before.control.is_none();
        rule!(
            after.owes_release || !before.owes_release || is_released || is_first,
            "P17: the release ended at {} with {:?}",
            after.at_us,
            after.fact
        );
        rule!(!after.owes_release || !after.is_open, "P17: open");
    }
    counts.count("P15: a command and a reconnect", last > 0 && starts > 1);
    counts.count("P17: a reconnect after a release", starts > 1);
    Ok(())
}

/// P18. After each transition, the next deadline is in the future, so nobody turns in circles.
fn p18_time_goes_on(moments: &[Moment], crowd: usize, counts: &Counts) -> Verdict {
    for moment in moments {
        rule!(
            moment.deadline_us.is_none_or(|at_us| at_us > moment.at_us),
            "P18: due again at {}",
            moment.at_us
        );
    }
    // Several events can come at one time, but not without end. After sleep, whatever happened
    // in the meantime comes at once, and a command takes five transitions. A late actor finds
    // the clicks of the meantime at once.
    let most = moments.chunk_by(|a, b| a.at_us == b.at_us);
    let most = most.map(<[Moment]>::len).max().unwrap_or(0);
    let limit = 12 + 5 * crowd;
    rule!(most <= limit, "P18: {most} transitions at one time");
    counts.count("P18: several at one time", most > 1);
    Ok(())
}

fn moments(line: &Line) -> &[Moment] {
    line.moments.as_deref().unwrap_or_default()
}

/// With several events in one transition, only the judges know which one did what.
fn some_properties(line: &Line, counts: &Counts) -> Verdict {
    let moments = moments(line);
    p3_window(moments, counts)?;
    p7_p8_one_request_one_start(moments, counts)?;
    p18_time_goes_on(moments, line.crowd, counts)?;
    counts.count("a late actor", true);
    Ok(())
}

fn count_what_happened(line: &Line, counts: &Counts) {
    for what in &line.met {
        counts.count(what, true);
    }
    counts.count("a gap between two reports", line.control.gaps > 0);
    counts.count("a hint for a planned start", line.control.late_hints > 0);
    counts.count("a release waited for the unlock", line.control.holds > 0);
    counts.count(
        "a release was repeated after the unlock",
        line.control.repeated > 0,
    );
    counts.count("a release was repeated twice", line.control.repeated > 1);
    counts.count("a long stall", line.stream.stalls > 0);
}

fn every_property(line: &Line, counts: &Counts) -> Verdict {
    count_what_happened(line, counts);
    if line.late_us > 0 {
        return some_properties(line, counts);
    }
    counts.count("all properties", true);
    let moments = moments(line);
    p1_budget_of_the_stream(moments, counts)?;
    p2_budget_of_control(moments, counts)?;
    p3_window(moments, counts)?;
    p4_cooldown(moments, counts)?;
    p7_p8_one_request_one_start(moments, counts)?;
    p10_p11_the_end_is_the_end(moments, counts)?;
    p12_hints(moments, counts)?;
    p13_only_proofs_fill_the_budget(moments, counts)?;
    p14_refusals(moments, counts)?;
    p15_p16_p17_commands(moments, counts)?;
    p18_time_goes_on(moments, line.crowd, counts)
}

#[test]
fn p2_p3_p4_p7_p8_p10_to_p18_control_keeps_its_budget() {
    let test = |case: Case, counts: &Counts| every_property(&play(&case)?, counts);
    let least = [
        ("P2: the tenth attempt", 1_000),
        ("P3: the window held a start back", 5_000),
        ("P3: the window counted from a late call", 700),
        ("P4: a cooldown ended with a start", 10_000),
        ("P7: an event met a plan and left it", 500_000),
        ("P7: a start without a call was none", 50),
        ("P8: a planned start came", 200_000),
        ("P10: an error for the user", 5_000),
        ("P11: the user stopped a session", 3_000),
        ("P12: a hint decided the time", 15_000),
        ("P12: a hint waited for the user", 3_000),
        ("P13: health filled the budget", 20_000),
        ("P13: a locked phone did not", 50_000),
        ("P14: a refusal was free", 10_000),
        ("P14: the eleventh refusal", 1_000),
        ("P14: the pace counted from a late call", 8_000),
        ("P15: a command and a reconnect", 10_000),
        ("P16: a reconnect in doubt", 5_000),
        ("P17: a reconnect after a release", 50_000),
        ("P18: several at one time", 50_000),
        ("all properties", 100_000),
        ("a batch: several facts", 15_000),
        ("a gap between two reports", 800),
        ("a hint for a planned start", 200),
        ("a late actor", 30_000),
        ("a click: with the answer of a check", 1_000),
        ("a later release: refused", 2_000),
        ("news of a link that closes", 3_000),
        ("a release that fails: a loss", 2_000),
        ("a release that fails: an unlock", 2_000),
        ("a release that fails: the link ends", 800),
        ("a release waited for the unlock", 150),
    ];
    check("control", LATE, any_control_case, test, &least);
}

/// The same properties for a release that fails on a locked phone. The judge knows when such a
/// release waits, what the wait costs, what allows the next attempt, and when that has to come.
#[test]
fn p21_a_release_that_waits_for_the_unlock_keeps_the_budget() {
    let test = |case: Case, counts: &Counts| every_property(&play(&case)?, counts);
    let least = [
        ("a release waited for the unlock", 50_000),
        ("a release was repeated after the unlock", 35_000),
        ("a release was repeated twice", 5_000),
    ];
    check("waiting", 0, waiting_case, test, &least);
}

#[test]
fn p1_p3_p7_p8_p10_p13_p18_the_stream_keeps_its_budget() {
    let test = |case: Case, counts: &Counts| every_property(&play(&case)?, counts);
    let least = [
        ("P1: a stream worked for 30 s", 25_000),
        ("P1: the fifth attempt", 1_000),
        ("P3: the window held a start back", 1_000),
        ("P3: the window counted from a late receiver", 1_000),
        ("P7: an event met a plan and left it", 100_000),
        ("P8: a planned start came", 50_000),
        ("P13: a picture filled the budget", 20_000),
        ("P18: several at one time", 50_000),
        ("all properties", 100_000),
        ("a batch: several facts", 15_000),
        ("a late actor", 30_000),
        ("a long stall", 4_000),
    ];
    check("stream", LATE, any_stream_case, test, &least);
}

/// The number of the next start, and its delay in milliseconds.
type Delays = Vec<(u64, u64)>;

/// P5. The delay of the n-th start follows from the seed and from n alone, and it is between
/// 0.8 and 1.2 of its base. P6. Neither side changes the delays of the other one.
#[test]
fn p5_p6_the_jitter_is_deterministic_and_belongs_to_one_side() {
    const BASES: [u64; 5] = [500, 1_000, 2_000, 4_000, 8_000];
    /// The delays of both sides in milliseconds, with the number of the start that follows.
    /// Every attempt fails at once. A delay of zero is never seen, because the start is there.
    fn delays(seed: u64, control: usize, stream: usize) -> Result<[Delays; 2], TestCaseError> {
        let mut tries = vec![Try::lasts(0)];
        tries.extend(vec![Try::fails(ErrorKind::TransportLost); control]);
        // The phone comes and goes again without a picture.
        let look = Look::NoPicture {
            closes_us: Some(MS),
        };
        let mut looks = vec![look; stream];
        looks.push(Look::Shows {
            after_us: MS,
            lasts_us: 0,
            close: Close::Fatal,
        });
        let mut line = Line::new(seed, tries, looks);
        line.moments = Some(Vec::new());
        line.start();
        line.run(20 * S).map_err(TestCaseError::fail)?;
        let mut all = [Vec::new(), Vec::new()];
        for moment in moments(&line) {
            for (side, status) in [moment.control, moment.stream].into_iter().enumerate() {
                let Some(status) = status else { continue };
                let number = status.automatic_starts + 1;
                let is_new = all[side].last().is_none_or(|(last, _)| *last < number);
                if let Some(at_us) = status.next_start_us.filter(|_| is_new) {
                    all[side].push((number, (at_us - moment.at_us) / MS));
                }
            }
        }
        Ok(all)
    }
    let test = |(seed, control, stream): (u64, usize, usize), counts: &Counts| {
        let [first, second] = delays(seed, control, stream)?;
        let [alone, _] = delays(seed, control, 0)?;
        rule!(first == alone, "P6: {first:?} alone {alone:?}");
        let [_, alone] = delays(seed, 0, stream)?;
        rule!(second == alone, "P6: {second:?} alone {alone:?}");
        for (side, found) in [(b"CONTROL1", &first), (b"STREAM_1", &second)] {
            // ADR-0014: the first reconnect of the stream after a reported end comes at once.
            let is_free = |number| side == b"STREAM_1" && number == 1;
            for (number, found) in found.iter().filter(|(number, _)| *number <= 5) {
                rule!(!is_free(*number), "ADR-0014: the first one waits {found}");
                let base = BASES[usize::try_from(*number).expect("few") - 1];
                let expected = base * factor(seed, side, *number) / 1_000;
                rule!(*found == expected, "P5: {found}, not {expected}");
                rule!(
                    (base * 8 / 10..=base * 12 / 10).contains(found),
                    "P5: {found} for {base}"
                );
                counts.count("P5: a delay", true);
                counts.count("P5: a delay near its lower end", *found * 100 < base * 82);
                counts.count("P5: a delay near its upper end", *found * 100 > base * 118);
            }
        }
        counts.count(
            "P6: both sides failed",
            first.len() > 1 && !second.is_empty(),
        );
        Ok(())
    };
    let strategy = || (any::<u64>(), 0..4_usize, 0..4_usize);
    let least = [
        ("P5: a delay", 200_000),
        ("P5: a delay near its lower end", 5_000),
        ("P5: a delay near its upper end", 5_000),
        ("P6: both sides failed", 30_000),
    ];
    check("jitter", 0, strategy, test, &least);
}

/// P9. Nothing of an older connection, receiver or request moves a plan, and nothing of it
/// starts anything.
#[test]
fn p9_what_is_old_starts_nothing() {
    let test = |(mut case, looks_at): (Case, Vec<u64>), counts: &Counts| {
        case.lasts_us = 0;
        let mut line = play(&case)?;
        for after_us in looks_at {
            line.run(after_us).map_err(TestCaseError::fail)?;
            nothing_old_counts(line.state(), line.now, counts)?;
        }
        Ok(())
    };
    let times = || prop::collection::vec(0..20 * S, 1..6);
    let strategy = move || {
        let case = prop_oneof![control_case(8), stream_case(), command_case()];
        (case, times())
    };
    let least = [
        ("P9: something old met a plan", 50_000),
        ("P9: something old met an attempt", 1_000),
    ];
    check("old events", 0, strategy, test, &least);
}

fn nothing_old_counts(state: &State, now_us: u64, counts: &Counts) -> Verdict {
    let Some(view) = state.snapshot() else {
        return Ok(());
    };
    let session_id = view.session_id;
    let (control_epoch, stream_epoch) = (state.control_epoch(), state.stream_epoch());
    let loud = Error {
        kind: ErrorKind::TransportLost,
        hint_ms: Some(250_000),
    };
    let control = |control_epoch, event| Event::Control {
        session_id,
        control_epoch,
        event,
    };
    let mut old = Vec::new();
    if let Some(before) = control_epoch.and_then(|epoch| epoch.checked_sub(1)) {
        old.push(control(before, connect_failed(loud)));
        old.push(control(before, ControlEvent::Disconnected));
    }
    if let Some(epoch) = control_epoch {
        for epoch in [epoch, epoch.saturating_sub(1)] {
            old.push(control(
                epoch,
                ControlEvent::StateRead {
                    request_id: u64::MAX,
                    began_us: now_us,
                    result: Err(loud.into()),
                },
            ));
            old.push(control(
                epoch,
                ControlEvent::CleanupFinished {
                    cleanup_id: u64::MAX,
                    attempt: 1,
                    began_us: now_us,
                    result: Err(loud.into()),
                },
            ));
        }
    }
    if let Some(before) = stream_epoch.and_then(|epoch| epoch.checked_sub(1)) {
        for event in [
            StreamEvent::TransportClosed,
            StreamEvent::Fatal,
            StreamEvent::FramesMissing,
            StreamEvent::PeriodicMessage {
                received_us: now_us,
            },
        ] {
            old.push(Event::Stream {
                session_id,
                stream_epoch: before,
                event,
            });
        }
    }
    for subsystem in [Subsystem::Stream, Subsystem::Control] {
        old.push(Event::AttemptDue {
            session_id,
            subsystem,
            attempt_id: u64::MAX,
        });
        old.push(Event::AttemptDue {
            session_id: session_id + 1,
            subsystem,
            attempt_id: 1,
        });
    }
    let is_trying = |state: &State| {
        let status = state.retry_status(Subsystem::Control);
        status.is_some_and(|status| status.is_trying)
    };
    if let Some(epoch) = control_epoch.filter(|_| !is_trying(state)) {
        // It answered already, and says something else about the time of the call.
        old.push(control(
            epoch,
            ControlEvent::ConnectFailed {
                called_us: now_us,
                failure: loud.into(),
            },
        ));
    }
    let plans = |state: &State| {
        [Subsystem::Stream, Subsystem::Control].map(|side| state.retry_status(side))
    };
    let before = plans(state);
    for event in old {
        let name = format!("{event:?}");
        let after = reduce(state, event, now_us);
        rule!(plans(&after.next) == before, "P9: {name} at {now_us}");
        rule!(
            next_deadline(&after.next) == next_deadline(state),
            "P9: another deadline after {name} at {now_us}"
        );
        rule!(after.effects.is_empty(), "P9: effects of {name}");
        for status in before.into_iter().flatten() {
            counts.count(
                "P9: something old met a plan",
                status.next_start_us.is_some(),
            );
            counts.count("P9: something old met an attempt", status.is_trying);
        }
    }
    Ok(())
}

/// P19. The stream starts its receivers at the same times, whatever control does. P20. The
/// same events at the same times give the same effects and the same state.
#[test]
fn p19_p20_the_sides_are_independent_and_a_replay_is_exact() {
    let strategy = || {
        let acts = prop::collection::vec((0..40 * S, one_act()), 0..4);
        let tries = prop::collection::vec(one_try(8), 1..8);
        (stream_case(), tries, acts).prop_map(|(mut case, tries, acts)| {
            // The end of the session ends both sides, and that is right.
            let acts = acts.into_iter().filter(|(_, act)| *act != Act::Stop);
            // A call and a picture before a command belong to the stream, and sleep to both.
            let is_of_control = |act: &Act| !matches!(act, Act::Call | Act::Tap(_) | Act::Sleep(_));
            let busy: Vec<_> = acts.filter(|(_, act)| is_of_control(act)).collect();
            case.lasts_us = 40 * S;
            (case, tries, busy)
        })
    };
    let test = |(quiet, tries, busy): (Case, Vec<Try>, Vec<(u64, Act)>), counts: &Counts| {
        let mut loud = quiet.clone();
        loud.tries = tries;
        loud.acts.extend(busy);
        let quiet = play(&quiet)?;
        let mut both = line(&loud, true);
        let mut again = Line::new(loud.seed, Vec::new(), Vec::new()).state().clone();
        both.run(loud.lasts_us).map_err(TestCaseError::fail)?;
        let receivers = |line: &Line| line.times(Seen::Receiver);
        rule!(
            receivers(&quiet) == receivers(&both),
            "P19: {:?}, {:?}",
            receivers(&quiet),
            receivers(&both)
        );
        let reconnects = both.times(Seen::Connect).len() > 1;
        counts.count(
            "P19: both sides reconnected",
            reconnects && receivers(&both).len() > 1,
        );
        for (at_us, events, effects) in both.tape.take().unwrap_or_default() {
            let next = reduce_batch(&again, events, at_us);
            rule!(next.effects == effects, "P20: other effects at {at_us}");
            again = next.next;
        }
        rule!(again == *both.state(), "P20: another state");
        counts.count("P20: a replay with a reconnect", reconnects);
        Ok(())
    };
    let least = [
        ("P19: both sides reconnected", 30_000),
        ("P20: a replay with a reconnect", 50_000),
    ];
    check("both sides", 0, strategy, test, &least);
}

// --- Long replays ---------------------------------------------------------------------

/// What a long run did.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Report {
    steps: u64,
    connections: usize,
    receivers: usize,
    /// The longest row of automatic starts of control without a new budget.
    worst_run: usize,
    resets: u32,
    trace: u64,
}

/// Plays it twice, side by side. Every transition is judged. The state has no history that
/// grows, and the bounds of its parts are in `bounds.rs`.
fn long(name: &str, line: impl Fn() -> Line + Sync, lasts_us: u64) -> Report {
    let play = || {
        let mut line = line();
        line.trace = Some(0xCBF2_9CE4_8422_2325);
        let result = line.run(lasts_us);
        result.unwrap_or_else(|error| panic!("{name}: {error}"));
        Report {
            steps: line.steps,
            connections: line.times(Seen::Connect).len(),
            receivers: line.times(Seen::Receiver).len(),
            worst_run: line.control.worst_run,
            resets: line.control.resets,
            trace: line.trace.unwrap_or_default(),
        }
    };
    let (first, second) = std::thread::scope(|scope| {
        let other = scope.spawn(play);
        (play(), other.join().expect("no panic"))
    });
    assert_eq!(first, second, "{name}: two runs differ");
    println!("{name}: {} s, {first:x?}", lasts_us / S);
    first
}

/// The user looks after the application from time to time.
fn with_retries(line: &mut Line, every_us: u64, lasts_us: u64) {
    for at_us in (every_us..lasts_us).step_by(usize::try_from(every_us).expect("64 bits")) {
        line.act(at_us, Act::Retry);
    }
}

/// A picture that goes on for hours and comes back after a few seconds.
fn faithful_looks(count: usize) -> Vec<Look> {
    let strategy = (60 * S..900 * S).prop_map(Look::lasts);
    runner::sample(SEED, count, &strategy)
}

#[test]
fn an_hour_of_mixed_faults() {
    const HOUR: u64 = 3_600 * S;
    let line = || {
        let tries = runner::sample(SEED, 2_000, &one_try(6));
        let mut line = Line::new(SEED, tries, faithful_looks(60));
        line.start();
        let acts = (
            0..HOUR,
            one_act().prop_filter("the end", |act| *act != Act::Stop),
        );
        for (at_us, act) in runner::sample(SEED, 400, &acts) {
            line.act(at_us, act);
        }
        with_retries(&mut line, 120 * S, HOUR);
        line
    };
    let report = long("an hour of faults", line, HOUR);
    assert!(report.connections > 200 && report.receivers > 5);
    // The same on Linux and Windows. A change of the rules may change it on purpose.
    assert_eq!(report.trace, 0xF891_F6C5_4D70_50B1, "{:#x}", report.trace);
}

/// The phone locks and refuses for hours. Without the user, control ends after 11 refusals.
/// With the user, every retry gets its own five minutes, and never more.
#[test]
fn eight_hours_of_a_phone_that_locks_again_and_again() {
    const LASTS: u64 = 8 * 3_600 * S;
    let refuses = Try::fails(ErrorKind::DeviceLocked);
    let alone = || {
        let mut line = Line::new(SEED, vec![refuses; 5_000], vec![Look::GOOD]);
        line.start();
        line
    };
    let report = long("eight hours locked", alone, LASTS);
    assert_eq!(
        report.connections, 11,
        "the first one and ten automatic ones"
    );
    let asked = || {
        // Now and then a connection works for a while, and the phone locks again.
        let one = prop_oneof![9 => Just(refuses), 1 => one_try(30)];
        let tries = runner::sample(SEED, 5_000, &one);
        let mut line = Line::new(SEED, tries, faithful_looks(200));
        line.start();
        with_retries(&mut line, 600 * S, LASTS);
        for (at_us, act) in runner::sample(
            SEED,
            400,
            &(
                0..LASTS,
                select(vec![Act::Lock, Act::Unlock, Act::LoseEvents]),
            ),
        ) {
            line.act(at_us, act);
        }
        line
    };
    let report = long("eight hours locked, with the user", asked, LASTS);
    assert!(report.connections > 400 && report.worst_run <= 110);
}

/// A whole day in which connections last between a minute and a quarter of an hour.
#[test]
fn a_whole_day() {
    const DAY: u64 = 24 * 3_600 * S;
    let line = || {
        let lasts = prop_oneof![3 => 31 * S..900 * S, 1 => 0..31 * S];
        let tries = runner::sample(SEED, 2_000, &lasts.prop_map(Try::lasts));
        let mut line = Line::new(SEED, tries, faithful_looks(400));
        line.start();
        line
    };
    let report = long("a day", line, DAY);
    assert!(report.connections > 200 && report.receivers > 100);
    assert!(report.resets > 1_000);
}

/// The transport of both sides fails as often as it can.
#[test]
fn many_failures_of_the_transport() {
    const LASTS: u64 = 4 * 3_600 * S;
    let line = || {
        let fails = select(vec![
            Try::fails(ErrorKind::TransportLost),
            Try::fails(ErrorKind::TransportLost),
            Try::lasts(0),
            Try::lasts(2 * S),
        ]);
        let tries = runner::sample(SEED, 20_000, &fails);
        // Pictures for 31 s fill the budget again.
        let looks = prop_oneof![2 => Just(Look::lasts(31 * S)), 1 => Just(Look::lasts(0))];
        let looks = runner::sample(SEED, 2_000, &looks);
        let mut line = Line::new(SEED, tries, looks);
        line.start();
        with_retries(&mut line, 100 * S, LASTS);
        line
    };
    let report = long("failures of the transport", line, LASTS);
    assert!(report.connections > 1_000);
}

/// The computer sleeps and wakes up. Whatever became due starts once and not more often.
#[test]
fn many_nights() {
    const LASTS: u64 = 12 * 3_600 * S;
    let line = || {
        let mut tries = runner::sample(SEED, 4_000, &one_try(6));
        for one in &mut tries {
            if let Try::Works { lasts_us, end, .. } = one {
                // Every connection ends some day.
                if *end == End::Never {
                    (*lasts_us, *end) = (600 * S, End::Reported);
                }
            }
        }
        let mut line = Line::new(SEED, tries, faithful_looks(400));
        line.start();
        let sleeps = prop_oneof![0..5 * S, 5 * S..100 * S, 100 * S..400 * S];
        for (at_us, us) in runner::sample(SEED, 80, &(0..LASTS, sleeps)) {
            line.act(at_us, Act::Sleep(us));
        }
        with_retries(&mut line, 200 * S, LASTS);
        line
    };
    let report = long("sleep", line, LASTS);
    assert!(report.connections > 50);
}

/// 16 sequences of at least 20,000 transitions in which everything goes wrong that can.
#[test]
fn sixteen_hostile_sequences() {
    let play = |number: u64| {
        let seed = SEED + (number << 40);
        let tries = runner::sample(seed, 10_000, &one_try(10));
        let looks = prop_oneof![1 => one_look(), 6 => (31 * S..60 * S).prop_map(Look::lasts)];
        let looks = runner::sample(seed, 3_000, &looks);
        let mut line = Line::new(seed, tries, looks);
        line.reports_events = number % 4 != 3;
        if !line.reports_events {
            line.control.without_events();
        }
        line.disconnect_us = [0, 20 * MS, 799 * MS][usize::try_from(number % 3).expect("small")];
        line.call_us = [0, 0, 800 * MS, 6 * S, 4][usize::try_from(number % 5).expect("small")];
        line.moments = Some(Vec::new());
        if number >= 8 {
            let result = prop_oneof![1 => Just(Ok(())), 1 => error(60).prop_map(Err)];
            let acts = select(vec![Act::Unlock, Act::LoseEvents, Act::Break, Act::Lock]);
            line.release_us = 900 * MS;
            line.later = runner::sample(seed, 2_000, &result);
            line.crossing = runner::sample(seed, 2_000, &acts);
        }
        if number >= 12 {
            line.late_us = [3 * MS, 200 * MS, 2 * S][usize::try_from(number % 3).expect("small")];
        }
        line.start();
        let act = (
            0..200 * S,
            one_act().prop_filter("the end", |act| *act != Act::Stop),
        );
        let mut rounds = 0;
        while line.steps < 20_000 {
            for (at_us, act) in runner::sample(seed + rounds, 40, &act) {
                line.act(at_us, act);
            }
            line.act(100 * S, Act::Retry);
            let result = line.run(200 * S);
            result.unwrap_or_else(|error| panic!("sequence {number}: {error}"));
            rounds += 1;
        }
        let counts = Counts::default();
        let result = every_property(&line, &counts);
        result.unwrap_or_else(|error| panic!("sequence {number}: {error}"));
        (line.steps, line.times(Seen::Connect).len(), line.now)
    };
    let all: Vec<_> = std::thread::scope(|scope| {
        let play = &play;
        let threads: Vec<_> = (0..4)
            .map(|part| scope.spawn(move || (0..4).map(|n| play(part * 4 + n)).collect::<Vec<_>>()))
            .collect();
        let runs = threads.into_iter();
        runs.flat_map(|thread| thread.join().expect("no panic"))
            .collect()
    });
    for (steps, connections, end_us) in &all {
        println!(
            "{steps} transitions, {connections} connections, {} s",
            end_us / S
        );
    }
    assert_eq!(all.len(), 16);
    assert!(all
        .iter()
        .all(|(steps, connections, _)| *steps >= 20_000 && *connections > 20));
}

/// The computer clicks six times while the actor is 2 s late. Each click has transitions of its
/// own, all at one time, and that is no circle. Another seed found it.
#[test]
fn p18_a_late_actor_finds_many_clicks() {
    let clicks = [
        3_953_254, 3_953_254, 4_253_611, 5_996_903, 5_926_398, 5_926_398,
    ];
    let tap = Act::Tap(Delivery::BackendAcknowledged);
    let works = Try::Works {
        release: Ok(()),
        is_locked: false,
        lasts_us: 5_922_397,
        end: End::Reported,
    };
    let shows = Look::Shows {
        after_us: MS,
        lasts_us: 0,
        close: Close::Never,
    };
    let acts = clicks.map(|at_us| (at_us, tap)).to_vec();
    let seed = 12_895_640_292_181_060_008;
    let case = case((seed, vec![works], vec![shows], acts, true, 0, 25 * S));
    let line = play(&Case {
        late_us: 2 * S,
        ..case
    });
    let line = line.expect("the judges agree");
    assert_eq!(line.crowd, 6);
    let verdict = p18_time_goes_on(moments(&line), line.crowd, &Counts::default());
    assert!(verdict.is_ok(), "{verdict:?}");
}

/// The stream was healthy for 30 s with the message that comes in one batch with its close. Without
/// the judge: `a_proof_and_a_close_in_one_batch_count_in_their_order`. Another seed found it.
#[test]
fn p13_a_late_actor_finds_the_last_proof_and_the_close() {
    let silent = |closes_us| Look::NoPicture { closes_us };
    let shows = |after_us, lasts_us, close| Look::Shows {
        after_us,
        lasts_us,
        close,
    };
    let looks = vec![
        silent(Some(0)),
        silent(None),
        shows(5 * S - 1, 0, Close::Reported),
        silent(None),
        shows(5 * S + 1, 0, Close::Never),
        shows(S, 30 * S - MS, Close::Reported),
    ];
    let acts = vec![(4_592_056, Act::Call), (24_954_254, Act::Call)];
    let seed = 12_736_002_385_303_561_737;
    let case = case((seed, Vec::new(), looks, acts, true, 0, 60 * S));
    let line = play(&Case {
        late_us: 200 * MS,
        ..case
    });
    let line = line.expect("the judges agree");
    assert!(line
        .met
        .contains("a batch: a proof of the stream and its close"));
    assert_eq!(line.stream.resets, 1);
}

/// The fifth failure is a release that the locked phone refused, and control waits for the unlock.
/// The cooldown counts from the refusal and not from the unlock 17.5 s later (ADR-0024), so the
/// window decides here. The property had counted from the unlock.
#[test]
fn p4_the_cooldown_counts_from_the_refused_release() {
    let mut tries = vec![Try::fails(ErrorKind::TransportLost); 5];
    tries.push(Try::GOOD);
    let acts = vec![(16_043_001, Act::Release), (33_518_804, Act::Unlock)];
    let line = play(&Case {
        later: vec![Err(ErrorKind::DeviceLocked.into())],
        ..case((0, tries, vec![Look::GOOD], acts, true, 0, 100 * S))
    });
    let line = line.expect("the judges agree");
    let at = |what: fn(Fact) -> bool| {
        let moment = moments(&line).iter().find(|m| m.fact.is_some_and(what));
        moment.expect("it happened").at_us
    };
    let refused = at(|fact| matches!(fact, Fact::Released(Err((ErrorKind::DeviceLocked, _)))));
    let unlocked = at(|fact| matches!(fact, Fact::Unlocked(_)));
    let starts = line.times(Seen::Connect);
    assert_eq!(starts.len(), 7);
    assert_eq!(starts[6], starts[1] + 60 * S);
    assert!((refused + 30 * S..unlocked + 30 * S).contains(&starts[6]));
    let verdict = p4_cooldown(moments(&line), &Counts::default());
    assert!(verdict.is_ok(), "{verdict:?}");
}

/// The user chooses another target in the batch with the final error of the old one. Another seed
/// found it. Without the judge:
/// `the_choice_of_the_user_survives_the_final_error_of_the_old_target`.
#[test]
fn p10_the_choice_stands_against_the_final_error_of_the_old_target() {
    let hinted = Try::Fails {
        error: Error {
            kind: ErrorKind::Transient,
            hint_ms: Some(25_947),
        },
        after_us: MS,
    };
    let lasts = |lasts_us| Try::Works {
        release: Ok(()),
        is_locked: false,
        lasts_us,
        end: End::Reported,
    };
    let tries = vec![
        Try::fails(ErrorKind::TransportLost),
        lasts(0),
        hinted,
        Try::fails(ErrorKind::DeviceLocked),
        lasts(206),
        Try::fails(ErrorKind::DeviceLocked),
        Try::fails(ErrorKind::TransportLost),
        Try::fails(ErrorKind::AuthExpired),
    ];
    let look = Look::Shows {
        after_us: MS,
        lasts_us: MS,
        close: Close::Fatal,
    };
    let acts = vec![(61_949_206, Act::Lock), (98_345_460, Act::Select(1))];
    let seed = 12_311_797_637_849_584_861;
    let line = play(&Case {
        later: vec![Ok(())],
        crossing: vec![Act::Unlock],
        late_us: 200 * MS,
        ..case((seed, tries, vec![look], acts, true, 0, 150 * S))
    });
    let line = line.expect("the judges agree");
    let chosen = moments(&line)
        .iter()
        .find(|m| m.fact == Some(Fact::Selected));
    assert!(chosen.is_some_and(|moment| moment.connects.is_some()));
}
