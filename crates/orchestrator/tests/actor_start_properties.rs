//! CR-52 for random schedules: what the backend sees of `connect()` and `disconnect()`, whatever
//! happens and however long it takes. 100,000 cases for each property, with a fixed seed.
//!
//! The real actor and the real executor run in virtual time with the mock. The two judges in this
//! file read only the record of the calls and what the test did. They ask the state nothing, and
//! they use no code and no constant of the product. No evidence about a device.
//!
//! `RETRY_CASES` and `RETRY_SEED` change the number of cases and the seed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[path = "support/judge.rs"]
mod judge;
#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;
mod support;

use judge::factor;
use mirrorbridge_contracts::{Clock, ControlError, CoordinateMode, ErrorKind};
use mirrorbridge_control::mock::{Fault, MockScript, VirtualClock};
use mirrorbridge_orchestrator::{
    Effect, Event, SenderAppearance, StreamEvent, Subsystem, UserEvent,
};
use proptest::prelude::*;
use proptest::sample::select;
use rig::{Mark, Method, Note, Point, Rig, Shared};
use runner::Counts;
use support::{capabilities, other_target, target, MS};

const S: u64 = 1_000 * MS;
/// The limits of ADR-0014 and ADR-0024 and the two time limits, written down again.
const CONNECT: u64 = 5 * S;
const DISCONNECT: u64 = 800 * MS;
const WINDOW: u64 = 60 * S;
const COOLDOWN: u64 = 30 * S;
const PACE: u64 = 30 * S;
const LOCK_PAUSE: u64 = 300 * S;
const BASES: [u64; 5] = [500, 1_000, 2_000, 4_000, 8_000];
const NEVER: u64 = u64::MAX;
const LOCKED: ErrorKind = ErrorKind::DeviceLocked;

type Verdict = Result<(), TestCaseError>;

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(TestCaseError::fail(format!($($text)+)));
        }
    };
}

// --- What the backend does ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// It never answers.
    Hangs,
    Fails {
        kind: ErrorKind,
        hint_ms: Option<u64>,
        after_us: u64,
    },
    /// It connects, and the locked phone refuses the first release.
    Refuses,
    /// It works, and then the link is gone.
    Works { lasts_us: u64 },
}

/// Where the thread of the actor sleeps before a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The state has asked for the connection.
    Decision,
    /// The application prepares the call.
    Preparing,
    /// The actor has looked at the clock for the last time before the call.
    Look,
}

/// One `connect()` and what belongs to it.
#[derive(Debug, Clone, Copy)]
struct Call {
    outcome: Outcome,
    /// How long the `disconnect()` after it takes. [`NEVER`]: it does not return.
    closes_us: u64,
    late: Option<(Place, u64)>,
}

impl Call {
    /// Whatever comes after the script.
    const LAST: Self = Self {
        outcome: Outcome::Fails {
            kind: ErrorKind::Transient,
            hint_ms: None,
            after_us: MS,
        },
        closes_us: MS,
        late: None,
    };
}

/// From now on the backend follows the script, and the thread is late where the script says so.
fn follow(rig: &Rig, calls: Vec<Call>) {
    let clock = rig.clock.clone();
    let mut number = 0;
    let mut starts = 0;
    let hook = move |point: Point, shared: &Shared| {
        let call = calls.get(number).copied().unwrap_or(Call::LAST);
        let sleep = |place| match call.late {
            Some((own, us)) if own == place => clock.advance_by(us),
            _ => {}
        };
        match point {
            Point::Transitioned => {
                let stage = shared.lock().expect("no panic");
                let status = stage.state.retry_status(Subsystem::Control);
                let now = status.map_or(0, |status| status.automatic_starts);
                drop(stage);
                if std::mem::replace(&mut starts, now) < now {
                    sleep(Place::Decision);
                }
            }
            Point::Preparing => sleep(Place::Preparing),
            Point::Calling => sleep(Place::Look),
            Point::Called(Method::Connect) => {
                number += 1;
                begin(call, shared, &clock);
            }
            _ => {}
        }
    };
    rig.stage().hook = Some(Box::new(hook));
}

fn begin(call: Call, shared: &Shared, clock: &VirtualClock) {
    let mut stage = shared.lock().expect("no panic");
    stage.planned.clear();
    stage.planned_us = MS;
    stage.stuck.connect = false;
    stage.stuck.disconnect = call.closes_us == NEVER;
    stage.disconnect_us = if call.closes_us == NEVER {
        0
    } else {
        call.closes_us
    };
    match call.outcome {
        Outcome::Hangs => stage.stuck.connect = true,
        Outcome::Fails {
            kind,
            hint_ms,
            after_us,
        } => {
            let error = ControlError {
                retry_after_ms: hint_ms,
                ..ControlError::not_sent(kind)
            };
            stage.planned.push((Method::Connect, Err(error)));
            stage.planned_us = after_us;
        }
        Outcome::Refuses => {
            let error = ControlError::not_sent(LOCKED);
            stage.planned.push((Method::Release, Err(error)));
        }
        Outcome::Works { lasts_us } => {
            let phone = stage.phones.last().expect("a backend").clone();
            let at_us = clock.now_us() + lasts_us;
            clock.schedule(at_us, move |_| phone.inject(Fault::Disconnect));
        }
    }
}

// --- What it saw -------------------------------------------------------------------------------

/// A call of the backend with its place in the journal.
#[derive(Debug, Clone, Copy)]
struct Seen {
    method: Method,
    index: usize,
    called: u64,
    /// Its end, also in the journal, and whether it answered. `None`: it still runs.
    end: Option<(usize, u64, Mark)>,
    failed: bool,
    /// What a check said about the lock.
    locked: Option<bool>,
}

impl Seen {
    fn ended(&self) -> u64 {
        self.end.map_or(NEVER, |(_, at, _)| at)
    }

    fn was_dropped(&self) -> bool {
        self.end.is_some_and(|(.., mark)| mark == Mark::Dropped)
    }

    fn worked(&self) -> bool {
        self.end.is_some() && !self.was_dropped() && !self.failed
    }
}

/// The calls in their order. Two never overlap, and [`Rig::check`] proves it.
fn seen(journal: &[(u64, Note)]) -> Vec<Seen> {
    let mut all: Vec<Seen> = Vec::new();
    for (index, (at, note)) in journal.iter().enumerate() {
        match note {
            Note::Call(method, Mark::Called) => all.push(Seen {
                method: *method,
                index,
                called: *at,
                end: None,
                failed: false,
                locked: None,
            }),
            Note::Call(_, mark) => {
                let last = all.last_mut().expect("a call");
                last.end = Some((index, *at, *mark));
            }
            Note::Failed(_) => all.last_mut().expect("a call").failed = true,
            Note::Locked(locked) => all.last_mut().expect("a call").locked = *locked,
            _ => {}
        }
    }
    all
}

fn receivers(rig: &Rig) -> Vec<u64> {
    let stage = rig.stage();
    let starts = stage.performed.iter();
    let starts = starts.filter(|(_, effect)| matches!(effect, Effect::StartReceiver { .. }));
    starts.map(|(at, _)| *at).collect()
}

/// How long the clean-up took, against the first delay and the limit.
fn count_closing(counts: &Counts, lasts: u64, delay: u64, was_dropped: bool) {
    counts.count("a fast clean-up", lasts < delay && !was_dropped);
    counts.count("a slow clean-up", lasts >= delay && !was_dropped);
    counts.count("a clean-up out of time", was_dropped);
}

// --- Strategies --------------------------------------------------------------------------------

fn closes_us() -> impl Strategy<Value = u64> {
    prop_oneof![
        2 => 0..400 * MS,
        4 => 400 * MS..DISCONNECT,
        2 => select(vec![DISCONNECT - 1, DISCONNECT, DISCONNECT + 1, 3_600 * S]),
        2 => Just(NEVER),
    ]
}

fn late() -> impl Strategy<Value = Option<(Place, u64)>> {
    let place = select(vec![Place::Decision, Place::Look]);
    let us = prop_oneof![Just(1), 2..400 * MS, S..3 * S];
    prop_oneof![5 => Just(None), 1 => (place, us).prop_map(Some)]
}

fn fails(kinds: Vec<ErrorKind>) -> impl Strategy<Value = Outcome> {
    let hint = prop_oneof![
        6 => Just(None),
        1 => select(vec![0, 700, 30_001, 60_001, 299_999, 300_000, 300_001]).prop_map(Some),
    ];
    let after = prop_oneof![3 => Just(MS), 1 => 2..CONNECT - 4 * S, 1 => S..CONNECT];
    (select(kinds), hint, after).prop_map(|(kind, hint_ms, after_us)| Outcome::Fails {
        kind,
        hint_ms,
        after_us,
    })
}

fn call(outcome: impl Strategy<Value = Outcome>) -> impl Strategy<Value = Call> {
    (outcome, closes_us(), late()).prop_map(|(outcome, closes_us, late)| Call {
        outcome,
        closes_us,
        late,
    })
}

/// `locks`: how often the phone refuses, against 20 others.
fn outcome(locks: u32, hangs: u32) -> impl Strategy<Value = Outcome> {
    let again = vec![
        ErrorKind::TransportLost,
        ErrorKind::Transient,
        ErrorKind::Internal,
        ErrorKind::Timeout, // Of the backend itself.
    ];
    let ends = vec![ErrorKind::AuthExpired, ErrorKind::HardwareUnsupported];
    prop_oneof![
        hangs => Just(Outcome::Hangs),
        12 => fails(again),
        locks => fails(vec![LOCKED]),
        locks => Just(Outcome::Refuses),
        3 => (100 * MS..20 * S).prop_map(|lasts_us| Outcome::Works { lasts_us }),
        1 => (37 * S..42 * S).prop_map(|lasts_us| Outcome::Works { lasts_us }),
        1 => fails(ends).prop_map(|end| end),
    ]
}

fn calls() -> impl Strategy<Value = Vec<Call>> {
    let row = |first: BoxedStrategy<Outcome>, locks, hangs| {
        let rest = prop::collection::vec(call(outcome(locks, hangs)), 0..14);
        (call(first), rest).prop_map(|(first, mut rest)| {
            rest.insert(0, first);
            rest
        })
    };
    prop_oneof![
        // The first connection hangs, which costs nothing, and the others fail or are refused.
        4 => row(Just(Outcome::Hangs).boxed(), 1, 2),
        2 => row(Just(Outcome::Hangs).boxed(), 60, 1),
        2 => row(outcome(4, 6).boxed(), 4, 6),
        1 => row(outcome(60, 6).boxed(), 60, 6),
    ]
}

// --- To the microsecond ------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Quiet {
    seed: u64,
    calls: Vec<Call>,
    reports_events: bool,
    /// When the stream has a sender and when it closes again, for one receiver after the other.
    stream: Vec<(u64, u64)>,
}

fn quiet_case() -> impl Strategy<Value = Quiet> {
    quiet(calls())
}

fn quiet(calls: impl Strategy<Value = Vec<Call>>) -> impl Strategy<Value = Quiet> {
    let stream = prop::collection::vec((0..20 * S, 1..5 * S), 0..5);
    (any::<u64>(), calls, any::<bool>(), stream).prop_map(
        |(seed, calls, reports_events, stream)| {
            let calls = calls.into_iter().map(|call| {
                let outcome = match call.outcome {
                    // Without events only a check finds the end, and with them control waits
                    // for the unlock.
                    Outcome::Works { .. } if !reports_events => Outcome::Refuses,
                    Outcome::Refuses if reports_events => Outcome::Hangs,
                    outcome => outcome,
                };
                Call { outcome, ..call }
            });
            Quiet {
                seed,
                calls: calls.collect(),
                reports_events,
                stream,
            }
        },
    )
}

const LASTS: u64 = 700 * S;

fn new_rig(reports_events: bool) -> Rig {
    let rig = Rig::new(CoordinateMode::Relative, |script| {
        script.reports_events = reports_events;
    });
    // A backend that did not return from `disconnect()` is replaced.
    let script = MockScript {
        capabilities: capabilities(CoordinateMode::Relative),
        reports_events,
        ..MockScript::default()
    };
    rig.stage().scripts.extend(vec![script; 40]);
    rig.stage().keeps_batches = false;
    rig
}

/// Control begins with the first picture. Then the stream ends, because probes only cost time.
fn begin_session(rig: &mut Rig, seed: u64, has_control: bool) {
    rig.send(Event::Start {
        session_id: rig.session,
        control: has_control.then(target),
        retry_seed: seed,
    });
    rig.settle();
    rig.go_live();
    rig.stream(StreamEvent::TransportClosed);
}

fn play(case: &Quiet, has_control: bool) -> Rig {
    let mut rig = new_rig(case.reports_events);
    follow(&rig, case.calls.clone());
    let begins = rig.now();
    begin_session(&mut rig, case.seed, has_control);
    let mut at = rig.now();
    for (after, lasts) in &case.stream {
        at += after;
        rig.run_until(at);
        rig.stream(StreamEvent::SenderConnected {
            support: rig.support,
            same_device: None,
            appearance: SenderAppearance::default(),
        });
        at += lasts;
        rig.run_until(at);
        rig.stream(StreamEvent::TransportClosed);
    }
    rig.run_until(begins + LASTS);
    rig.check();
    rig
}

/// What the text of the two ADRs says about the next start.
struct Plan {
    seed: u64,
    /// The calls of the automatic starts.
    starts: Vec<u64>,
    charged: usize,
    cycle: u32,
    refusals: u32,
    first_refusal: Option<u64>,
    /// For every call, the end of the five minutes at that time, if they ran.
    ends: Vec<Option<u64>>,
}

/// An attempt that failed.
#[derive(Debug, Clone, Copy)]
struct Failed {
    is_automatic: bool,
    called: u64,
    at: u64,
    /// From then on the backend has nothing to do.
    free: u64,
    kind: ErrorKind,
    hint_ms: Option<u64>,
}

impl Plan {
    /// Only the user goes on: after 11 refusals, or five minutes after the first one.
    fn is_paused(&self, at: u64) -> bool {
        self.refusals == 11 || self.first_refusal.is_some_and(|f| at >= f + LOCK_PAUSE)
    }

    /// When the next call has to come, if one has to.
    fn next(&mut self, failed: Failed, counts: &Counts) -> Option<u64> {
        let Failed {
            is_automatic,
            called,
            at: failed,
            free,
            kind,
            hint_ms,
        } = failed;
        let is_final = matches!(
            kind,
            ErrorKind::AuthExpired | ErrorKind::HardwareUnsupported
        );
        if is_final || hint_ms.is_some_and(|ms| ms > 300_000) {
            return None;
        }
        let mut pace = 0;
        if kind == LOCKED {
            self.refusals += 1;
            self.first_refusal.get_or_insert(failed);
            pace = called + PACE;
        } else {
            self.charged += usize::from(is_automatic);
        }
        let mut cooldown = 0;
        if self.is_paused(failed) {
            return None;
        }
        if self.charged == 5 {
            if self.cycle == 2 {
                return None;
            }
            (self.charged, self.cycle) = (0, 2);
            cooldown = failed + COOLDOWN;
        }
        let number = self.starts.len() as u64 + 1;
        let delay = BASES[self.charged] * factor(self.seed, b"CONTROL1", number);
        let fifth = self.starts.len().checked_sub(5);
        let window = fifth.map_or(0, |index| self.starts[index] + WINDOW);
        let hinted = hint_ms.map_or(0, |ms| failed + ms * MS);
        let limits = [failed + delay, cooldown, pace, window, hinted];
        let due = limits.into_iter().max().unwrap_or(0);
        counts.count("the window decided", window == due);
        counts.count("the pace of the lock decided", pace == due);
        counts.count("the clean-up decided", free > due);
        let at = due.max(free);
        (!self.is_paused(at)).then_some(at)
    }
}

/// Every call comes in the microsecond in which the text wants it, and no other one comes. So no
/// limit is too short, and nobody waits longer than he has to.
fn every_call_is_on_time(case: &Quiet, rig: &Rig, counts: &Counts) -> Result<Plan, TestCaseError> {
    let calls = seen(&rig.stage().journal);
    let of = |method| move |seen: &&Seen| seen.method == method;
    let connects: Vec<_> = calls.iter().filter(of(Method::Connect)).collect();
    let mut plan = Plan {
        seed: case.seed,
        starts: Vec::new(),
        charged: 0,
        cycle: 1,
        refusals: 0,
        first_refusal: None,
        ends: Vec::new(),
    };
    rule!(!connects.is_empty(), "control never began");
    let mut due = Some(connects[0].called);
    for (index, connect) in connects.iter().enumerate() {
        plan.ends.push(plan.first_refusal.map(|at| at + LOCK_PAUSE));
        if calls
            .last()
            .is_some_and(|last| last.end.is_none() && last.index >= connect.index)
        {
            return Ok(plan); // The world ends while the backend is busy with it.
        }
        let call = case.calls.get(index).copied().unwrap_or(Call::LAST);
        let late = call
            .late
            .filter(|(place, _)| index > 0 || *place == Place::Look);
        let late_us = late.map_or(0, |(_, us)| us);
        if index > 0 {
            let expected = due.map(|at| at + late_us);
            rule!(
                expected == Some(connect.called),
                "call {index} at {}, expected at {expected:?}",
                connect.called
            );
            plan.starts.push(connect.called);
            counts.count("a late thread", late_us > 0);
        }
        // By their order, because two calls can have the same time.
        let until = connects
            .get(index + 1)
            .map_or(usize::MAX, |next| next.index);
        let own = |seen: &&&Seen| (connect.index..until).contains(&seen.index);
        let releases = calls.iter().filter(of(Method::Release));
        let release = releases.clone().find(|seen| own(&seen));
        let outcome = match call.outcome {
            // It was called so late that its time was over before.
            _ if connect.was_dropped() => Outcome::Hangs,
            outcome => outcome,
        };
        let (failed, kind, hint_ms) = match outcome {
            Outcome::Hangs => {
                // The time runs from the last look at the clock before the call.
                let before = late.filter(|(place, _)| *place == Place::Look);
                let ends = connect.called - before.map_or(0, |(_, us)| us) + CONNECT;
                let ends = ends.max(connect.called); // Its time can be over before it begins.
                rule!(
                    connect.was_dropped() && connect.ended() == ends,
                    "{connect:?}"
                );
                (ends, ErrorKind::Timeout, None)
            }
            Outcome::Fails { kind, hint_ms, .. } => (connect.ended(), kind, hint_ms),
            Outcome::Refuses => (release.map_or(NEVER, |seen| seen.ended()), LOCKED, None),
            Outcome::Works { lasts_us } => {
                (connect.called + lasts_us, ErrorKind::TransportLost, None)
            }
        };
        // Only what can be there is closed, once and at once.
        let closes = calls.iter().filter(of(Method::Disconnect));
        let closes: Vec<_> = closes.filter(|seen| own(&seen)).collect();
        let has_link =
            matches!(outcome, Outcome::Hangs | Outcome::Refuses) || kind == ErrorKind::Timeout;
        rule!(
            closes.len() == usize::from(has_link),
            "call {index}: {closes:?}"
        );
        let mut free = failed;
        if let Some(close) = closes.first() {
            rule!(close.called == failed, "{failed}: closed {close:?}");
            // The mock needs 1 ms more for a link that is really open.
            let needs = call
                .closes_us
                .saturating_add(MS * u64::from(outcome == Outcome::Refuses));
            let lasts = needs.min(DISCONNECT);
            rule!(close.ended() == failed + lasts, "{close:?} takes {lasts}");
            free = close.ended();
            let first_delay = BASES[0] * factor(case.seed, b"CONTROL1", 1);
            count_closing(counts, lasts, first_delay, close.was_dropped());
        }
        let mut attempt = Failed {
            is_automatic: index > 0,
            called: connect.called,
            at: failed,
            free,
            kind,
            hint_ms,
        };
        if let Outcome::Works { lasts_us } = outcome {
            // The first check has found that the phone is not locked.
            (plan.refusals, plan.first_refusal) = (0, None);
            if lasts_us > 36 * S {
                counts.count("a healthy span", plan.charged > 0 || plan.cycle > 1);
                (plan.charged, plan.cycle) = (0, 1);
                attempt.is_automatic = false; // It has paid already.
            }
        }
        due = plan.next(attempt, counts);
        // The actor looks at the clock before the call. If the thread has slept until the five
        // minutes are over, nobody makes the call (CR-54). What it sleeps after that look, nobody
        // can see (KI-40).
        let next = case.calls.get(index + 1).copied().unwrap_or(Call::LAST);
        if let (Some(at), Some((place, us))) = (due, next.late) {
            if plan.is_paused(at + us) {
                let is_seen = place != Place::Look;
                counts.count("a start came too late, and nobody called", is_seen);
                counts.count("nobody could see that it came too late", !is_seen);
                due = due.filter(|_| !is_seen);
            }
        }
        if due.is_none() {
            rule!(index + 1 == connects.len(), "a call after the last one");
            counts.count("control gave up", true);
        }
    }
    let end = rig.now();
    let missing = due.filter(|at| *at + 3 * S < end && *at < NEVER);
    rule!(missing.is_none(), "no call, expected at {missing:?}");
    for six in plan.starts.windows(6) {
        rule!(six[5] - six[0] >= WINDOW, "six calls in 60 s: {six:?}");
    }
    Ok(plan)
}

#[test]
fn every_call_comes_when_the_text_says() {
    let test = |case: Quiet, counts: &Counts| {
        let rig = play(&case, true);
        every_call_is_on_time(&case, &rig, counts)?;
        // The stream starts its receivers at the same times without any control.
        let is_late = case.calls.iter().any(|call| call.late.is_some());
        if !is_late && !case.stream.is_empty() {
            let alone = play(&case, false);
            rule!(receivers(&rig) == receivers(&alone), "the stream waits");
            counts.count("a stream beside it", receivers(&rig).len() > 1);
        }
        Ok(())
    };
    let least = [
        ("a fast clean-up", 45_000),
        ("a slow clean-up", 55_000),
        ("a clean-up out of time", 50_000),
        ("the clean-up decided", 25_000),
        ("the window decided", 85_000),
        ("the pace of the lock decided", 90_000),
        ("a late thread", 40_000),
        ("a healthy span", 2_500),
        ("control gave up", 50_000),
        ("a stream beside it", 13_000),
        ("a start came too late, and nobody called", 25),
        ("nobody could see that it came too late", 25),
    ];
    runner::check_in_parts(file!(), "on time", 0, quiet_case, test, &least);
}

// --- The end of the five minutes ---------------------------------------------------------------

/// A phone that stays locked for most of the calls. Before one of them the thread sleeps until the
/// five minutes are over, or almost.
#[derive(Debug, Clone)]
struct End {
    quiet: Quiet,
    /// Which of the calls that can be too late.
    chosen: usize,
    place: Place,
    /// When the thread wakes up, from the end of the five minutes on.
    wakes: i64,
}

fn end_case() -> impl Strategy<Value = End> {
    let first = prop_oneof![1 => Just(Outcome::Hangs), 2 => outcome(60, 1)];
    let rest = prop::collection::vec(outcome(90, 1), 0..14);
    let one = |outcome| (Just(outcome), closes_us());
    let calls = (first, rest).prop_flat_map(move |(first, rest)| {
        let all: Vec<_> = std::iter::once(first).chain(rest).map(one).collect();
        all.prop_map(|all| {
            let calls = all.into_iter().map(|(outcome, closes_us)| Call {
                outcome,
                closes_us,
                late: None,
            });
            calls.collect()
        })
    });
    let wakes = prop_oneof![
        3 => -2..=2_i64,
        1 => -900_000..900_000_i64,
        1 => 0..3_600_000_000_i64,
    ];
    let place = select(vec![Place::Decision, Place::Preparing, Place::Look]);
    (quiet(calls), 0..12_usize, place, wakes).prop_map(|(quiet, chosen, place, wakes)| End {
        quiet: Quiet {
            stream: Vec::new(),
            ..quiet
        },
        chosen,
        place,
        wakes,
    })
}

/// The first run finds the calls and the end of the five minutes, and in the second one the thread
/// sleeps before one of them.
fn no_call_after_the_end(end: &End, counts: &Counts) -> Verdict {
    let mut case = end.quiet.clone();
    let quiet = Counts::default();
    let rig = play(&case, true);
    let plan = every_call_is_on_time(&case, &rig, &quiet)?;
    let connects = |rig: &Rig| -> Vec<u64> {
        let calls = seen(&rig.stage().journal);
        let calls = calls.iter().filter(|c| c.method == Method::Connect);
        calls.map(|c| c.called).collect()
    };
    let before = connects(&rig);
    let ends = plan.ends.iter().enumerate();
    let ends: Vec<_> = ends.filter_map(|(at, end)| Some((at, (*end)?))).collect();
    let Some((index, limit)) = ends.get(end.chosen % ends.len().max(1)).copied() else {
        return Ok(()); // Nobody refused, or only the last one.
    };
    let wakes = limit.saturating_add_signed(end.wakes);
    let Some(late_us) = wakes.checked_sub(before[index]).filter(|us| *us > 0) else {
        return Ok(()); // The call comes in the last moment anyway.
    };
    case.calls
        .resize(case.calls.len().max(index + 1), Call::LAST);
    case.calls[index].late = Some((end.place, late_us));
    let mut rig = play(&case, true);
    every_call_is_on_time(&case, &rig, &quiet)?;
    let after = connects(&rig);
    rule!(after[..index] == before[..index], "another past");
    let is_called = after.len() > index;
    if end.place == Place::Look {
        rule!(is_called && after[index] == wakes, "{after:?}, {wakes}");
        counts.count("only the last gap is left", end.wakes >= 0);
        return Ok(());
    }
    rule!(
        is_called == (end.wakes < 0),
        "{} calls, call {index} at {wakes}, the end at {limit}",
        after.len()
    );
    if is_called {
        rule!(after[index] == wakes, "{after:?}, {wakes}");
        counts.count("a call in the last microsecond", end.wakes == -1);
        return Ok(());
    }
    counts.count("no call at the end", end.wakes == 0);
    counts.count("no call after the end", end.wakes > 0);
    counts.count("not even the eleventh one", index == 10);
    // Only the user goes on, and for him nothing is too late.
    let status = rig.state().retry_status(Subsystem::Control);
    let is_planned = status.is_some_and(|status| status.next_start_us.is_some());
    rule!(!is_planned, "another start");
    rig.user(UserEvent::RetryControl);
    rig.settle();
    rule!(connects(&rig).len() == index + 1, "the user waits");
    Ok(())
}

/// CR-54, for whatever comes before the end.
#[test]
fn no_call_begins_at_the_end_or_later() {
    let least = [
        ("a call in the last microsecond", 1_000),
        ("no call at the end", 1_000),
        ("no call after the end", 1_000),
        ("not even the eleventh one", 1_000),
        ("only the last gap is left", 1_000),
    ];
    let test = |case: End, counts: &Counts| no_call_after_the_end(&case, counts);
    runner::check_in_parts(file!(), "the end", 0, end_case, test, &least);
}

// --- The receivers of the stream ---------------------------------------------------------------

/// What the phone does with one receiver, and how late the thread starts it.
#[derive(Debug, Clone, Copy)]
struct Receiver {
    /// The thread sleeps between the decision and the call of the application.
    late_us: u64,
    /// A sender connects first that shows nothing. After 5 s the receiver begins again, which is no
    /// automatic start, and the thread is so late for that one.
    begins_again: Option<u64>,
    /// So long after the first picture, the phone ends the stream.
    lasts_us: u64,
}

fn receiver_case() -> impl Strategy<Value = (u64, Vec<Receiver>)> {
    let late = prop_oneof![
        2 => Just(0),
        3 => 1..900 * MS,
        1 => 900 * MS..4 * S,
        1 => 5 * S + 1..7 * S, // The wait for the first picture has ended before.
    ];
    let lasts = prop_oneof![5 => 0..2 * S, 2 => 31 * S..33 * S];
    let again = prop_oneof![1 => Just(0), 2 => 1..4 * S];
    let again = prop::option::weighted(0.1, again);
    let one = (late, again, lasts).prop_map(|(late_us, begins_again, lasts_us)| Receiver {
        late_us,
        begins_again,
        lasts_us,
    });
    (any::<u64>(), prop::collection::vec(one, 6..14))
}

/// Every receiver starts when the text wants it, later only by the sleep of the thread, and the
/// window counts from the call of the application.
fn every_receiver_is_on_time(seed: u64, plan: &[Receiver], counts: &Counts) -> Verdict {
    let mut rig = new_rig(true);
    let clock = rig.clock.clone();
    let next_sleep = Arc::new(AtomicU64::new(plan[0].late_us));
    let (sleep, mut epoch) = (Arc::clone(&next_sleep), None);
    rig.stage().hook = Some(Box::new(move |point, shared| {
        if point != Point::Transitioned {
            return;
        }
        let now = shared.lock().expect("no panic").state.stream_epoch();
        // Not for the first receiver of the session.
        if epoch
            .replace(now)
            .is_some_and(|was| was > Some(0) && was != now)
        {
            clock.advance_by(sleep.swap(0, Ordering::Relaxed));
        }
    }));
    begin_session(&mut rig, seed, false);
    let (mut failed, mut charged) = (rig.now(), 0);
    let mut starts: Vec<u64> = Vec::new();
    // With those that are no automatic starts.
    let mut all = receivers(&rig);
    let mut last_late = Vec::new();
    for (index, one) in plan.iter().enumerate() {
        let number = starts.len() as u64 + 1;
        // The phone reports every end, so the first start of a budget comes at once (ADR-0014).
        let delay = match charged {
            0 => 0,
            charged => BASES[charged] * factor(seed, b"STREAM_1", number),
        };
        let fifth = starts.len().checked_sub(5);
        let window = fifth.map_or(0, |index| starts[index] + WINDOW);
        let due = window.max(failed + delay);
        rig.run_until(due + one.late_us);
        rig.settle();
        starts.push(due + one.late_us);
        all.push(due + one.late_us);
        last_late.push(one.late_us);
        let found = receivers(&rig);
        rule!(found == all, "{found:?}, expected {all:?}");
        let decided = fifth.is_some_and(|index| last_late[index] > 0 && window == due);
        counts.count("the window counted from a late receiver", decided);
        charged += 1;
        if charged == 5 && one.late_us > 5 * S {
            break; // The last attempt was over before its receiver came.
        }
        if let Some(late_us) = one.begins_again {
            rig.stream(StreamEvent::SenderConnected {
                support: rig.support,
                same_device: None,
                appearance: SenderAppearance::default(),
            });
            rig.settle();
            next_sleep.store(late_us, Ordering::Relaxed);
            let begins = rig.now() + 5 * S + late_us;
            rig.run_until(begins);
            rig.settle();
            if charged == 5 {
                break; // Without a picture, the last attempt has failed too.
            }
            all.push(begins);
            let found = receivers(&rig);
            rule!(found == all, "again: {found:?}, expected {all:?}");
            let is_only_late = late_us > 0 && one.late_us == 0;
            counts.count("only the receiver that began again was late", is_only_late);
        }
        rig.go_live();
        rig.run(one.lasts_us);
        failed = rig.now();
        let next = plan.get(index + 1).map_or(0, |next| next.late_us);
        next_sleep.store(next, Ordering::Relaxed);
        rig.stream(StreamEvent::TransportClosed);
        rig.settle();
        if one.lasts_us > 30 * S {
            counts.count("a healthy stream", charged > 1);
            charged = 0;
        }
        if charged == 5 {
            break;
        }
    }
    if charged == 5 {
        rig.run(100 * S);
        rule!(receivers(&rig) == all, "one after the last");
        counts.count("the stream gave up", true);
    }
    for six in starts.windows(6) {
        rule!(six[5] - six[0] >= WINDOW, "six receivers in 60 s: {six:?}");
    }
    rig.check();
    Ok(())
}

/// CR-52 for the stream. Its evidence costs time, so there are 25,000 cases.
#[test]
fn every_receiver_comes_when_the_text_says() {
    let test = |(seed, plan): (u64, Vec<Receiver>), counts: &Counts| {
        every_receiver_is_on_time(seed, &plan, counts)
    };
    let least = [
        ("the window counted from a late receiver", 10_000),
        ("only the receiver that began again was late", 2_000),
        ("a healthy stream", 25_000),
        ("the stream gave up", 8_000),
    ];
    runner::check_in_parts(file!(), "receivers", -75, receiver_case, test, &least);
}

// --- Whatever comes between --------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Retry,
    Select,
    Authorize,
    /// The user stops, and the next session begins this long after the end.
    Stop(u64),
    Lock,
    Unlock,
    LoseEvents,
    AuthorizationLost,
    /// The link is gone.
    Break,
    /// Nobody polls the actor for so long.
    Stall(u64),
}

impl Act {
    const fn is_of_user(self) -> bool {
        matches!(
            self,
            Self::Retry | Self::Select | Self::Authorize | Self::Stop(_)
        )
    }
}

/// When something happens.
#[derive(Debug, Clone, Copy)]
enum When {
    After(u64),
    /// So long after the next call of this method, or after 40 s without one.
    Next(Method, u64),
}

#[derive(Debug, Clone)]
struct Loud {
    seed: u64,
    calls: Vec<Call>,
    acts: Vec<(When, Act)>,
    reports_events: bool,
    health_us: u64,
}

fn loud_case() -> impl Strategy<Value = Loud> {
    let when = prop_oneof![
        3 => (0..40 * S).prop_map(When::After),
        1 => Just(When::After(0)),
        4 => (0..900 * MS).prop_map(|us| When::Next(Method::Disconnect, us)),
        2 => (0..5_500 * MS).prop_map(|us| When::Next(Method::Connect, us)),
        2 => (0..30 * MS).prop_map(|us| When::Next(Method::Health, us)),
    ];
    let act = prop_oneof![
        4 => Just(Act::Retry),
        3 => Just(Act::Select),
        1 => Just(Act::Authorize),
        3 => prop_oneof![Just(0), 0..2 * S].prop_map(Act::Stop),
        3 => Just(Act::Lock),
        4 => Just(Act::Unlock),
        3 => Just(Act::LoseEvents),
        1 => Just(Act::AuthorizationLost),
        1 => Just(Act::Break),
        3 => prop_oneof![1..900 * MS, S..100 * S].prop_map(Act::Stall),
    ];
    let acts = prop::collection::vec((when, act), 1..9);
    let health = select(vec![0, 20 * MS, 300 * MS]);
    (any::<u64>(), calls(), acts, any::<bool>(), health).prop_map(
        |(seed, calls, acts, reports_events, health_us)| Loud {
            seed,
            calls,
            acts,
            reports_events,
            health_us,
        },
    )
}

/// What the test did: how long the journal was, and when.
type Done = (usize, u64, Act);

fn run_until_next(rig: &mut Rig, method: Method) {
    let limit = rig.now() + 40 * S;
    let before = rig.calls(method);
    while rig.calls(method) == before {
        let Some(at) = rig.clock.next_timer_us().filter(|at| *at < limit) else {
            return rig.run_until(limit);
        };
        rig.run_until(at);
    }
}

fn play_loud(case: &Loud) -> Result<(Rig, Vec<Done>), TestCaseError> {
    let mut rig = new_rig(case.reports_events);
    rig.stage().health_us = case.health_us;
    rig.stage().asks_first = true;
    follow(&rig, case.calls.clone());
    begin_session(&mut rig, case.seed, true);
    let mut done = Vec::new();
    let mut others = 0;
    for (when, act) in &case.acts {
        match when {
            When::After(us) => rig.run(*us),
            When::Next(method, us) => {
                run_until_next(&mut rig, *method);
                rig.run(*us);
            }
        }
        let index = rig.stage().journal.len();
        done.push((index, rig.now(), *act));
        match act {
            Act::Retry => rig.user(UserEvent::RetryControl),
            Act::Select => {
                others += 1;
                let next = if others % 2 == 1 {
                    other_target()
                } else {
                    target()
                };
                rig.user(UserEvent::SelectControl(next));
            }
            Act::Authorize => rig.user(UserEvent::Reauthorized),
            Act::Stop(pause) => {
                rig.user(UserEvent::Stop);
                let limit = rig.now() + 10 * S;
                while rig.is_live() {
                    rule!(rig.now() < limit, "the session never ends");
                    rig.run(10 * MS);
                }
                rig.run(*pause);
                rig.session += 1;
                begin_session(&mut rig, case.seed, true);
            }
            Act::Lock => rig.fault(Fault::DeviceLocked),
            Act::Unlock => rig.fault(Fault::DeviceUnlocked),
            Act::LoseEvents => rig.fault(Fault::EventsLost(1)),
            Act::AuthorizationLost => rig.fault(Fault::AuthenticationExpired),
            Act::Break => rig.fault(Fault::Disconnect),
            Act::Stall(us) => rig.stall(*us),
        }
    }
    rig.run(120 * S);
    rig.check();
    Ok((rig, done))
}

/// The limits that hold for every record, whatever happened. An act of the user begins a new
/// budget, so the first call after one is his, also if the state could do nothing with it.
fn the_backend_is_left_in_peace(
    case: &Loud,
    journal: &[(u64, Note)],
    done: &[Done],
    counts: &Counts,
) -> Verdict {
    let calls = seen(journal);
    let connects: Vec<_> = calls
        .iter()
        .filter(|c| c.method == Method::Connect)
        .collect();
    let (mut starts, mut attempts, mut refusals) = (Vec::new(), 0, 0);
    let mut first_refusal = None;
    for (number, connect) in connects.iter().enumerate() {
        let call = case.calls.get(number).copied().unwrap_or(Call::LAST);
        let from = number.checked_sub(1).map_or(0, |last| connects[last].index);
        let mut acts = done.iter();
        let is_of_user = acts.any(|(index, _, act)| {
            act.is_of_user() && (from..=connect.index).contains(index) && number > 0
        });
        if number == 0 || is_of_user {
            starts.clear();
            (attempts, refusals) = (0, 0);
            first_refusal = None;
        } else {
            // What the thread sleeps after its last look at the clock, nobody can see (KI-40).
            let unseen = call.late.filter(|(place, _)| *place == Place::Look);
            let looked = connect.called - unseen.map_or(0, |(_, us)| us);
            rule!(
                first_refusal.is_none_or(|first| looked < first + LOCK_PAUSE),
                "a call at {looked}, first refused at {first_refusal:?}"
            );
            let is_long = first_refusal.is_some_and(|first| looked > first + LOCK_PAUSE / 2);
            counts.count("a long lock", is_long);
            starts.push(connect.called);
            attempts += 1;
            if let [.., first, _, _, _, _, last] = starts[..] {
                rule!(last - first >= WINDOW, "six calls in {}", last - first);
                counts.count("the window decided", last - first < WINDOW + MS);
            }
        }
        let until = connects
            .get(number + 1)
            .map_or(usize::MAX, |next| next.index);
        let own = |seen: &&Seen| connect.index < seen.index && seen.index < until;
        closes_once(case.seed, call, connect, &calls, until, counts)?;

        // The locked phone.
        let release = calls
            .iter()
            .filter(own)
            .find(|c| c.method == Method::Release);
        let is_refused = connect.end.is_some()
            && match call.outcome {
                Outcome::Fails { kind: LOCKED, .. } => connect.failed,
                Outcome::Refuses => release.is_some_and(|release| release.failed),
                _ => false,
            };
        if is_refused {
            refusals += 1;
            attempts -= i32::from(attempts > 0);
            // The phone can also accept the connection and refuse its first release.
            let refused = release.filter(|_| call.outcome == Outcome::Refuses);
            first_refusal = first_refusal.or(Some(refused.unwrap_or(connect).ended()));
            // The five minutes begin again after a wait for a reported unlock.
            if case.reports_events && call.outcome == Outcome::Refuses {
                first_refusal = None;
            }
        } else if connect.worked() {
            // What counts from here on is a rule of the other property.
            (attempts, refusals) = (0, 0);
            first_refusal = None;
        }
        rule!(attempts <= 10, "{attempts} attempts in a row");
        rule!(refusals <= 11, "{refusals} refusals in a row");
        let Some(next) = connects.get(number + 1).filter(|_| is_refused) else {
            continue;
        };
        let mut between = done
            .iter()
            .filter(|(index, ..)| (connect.index..=next.index).contains(index));
        if between.clone().any(|(.., act)| act.is_of_user()) {
            continue;
        }
        let is_reported = done.iter().any(|(index, at, act)| {
            *act == Act::Unlock && *at >= connect.called && *index <= next.index
        });
        let waited = next.called - connect.called;
        rule!(
            is_reported || waited >= PACE,
            "refused at {}, called at {}",
            connect.called,
            next.called
        );
        let is_paced = (PACE..PACE + 5 * S).contains(&waited);
        counts.count("a refusal, and 30 s", is_paced);
        counts.count("an unlock ended the wait", waited < PACE);
        let is_lost = between.any(|(.., act)| *act == Act::LoseEvents);
        counts.count("events were lost, and the 30 s stayed", is_paced && is_lost);
        // The user acted while a check ran that found the phone unlocked. It is void (ADR-0024).
        let mut acts = done.iter().rev();
        let act = acts.find(|(index, _, act)| act.is_of_user() && *index <= connect.index);
        let is_void = act.is_some_and(|(act, ..)| {
            let mut checks = calls.iter().filter(|c| c.locked == Some(false));
            checks.any(|c| c.index < *act && c.end.is_some_and(|(end, ..)| end >= *act))
        });
        counts.count("a void check, and the 30 s stayed", is_paced && is_void);
    }
    Ok(())
}

/// A connection that was given up is closed at once and once. One that never was is not.
fn closes_once(
    seed: u64,
    call: Call,
    connect: &Seen,
    calls: &[Seen],
    until: usize,
    counts: &Counts,
) -> Verdict {
    let after = calls
        .iter()
        .filter(|c| connect.index < c.index && c.index < until);
    let closes: Vec<_> = after
        .clone()
        .filter(|c| c.method == Method::Disconnect)
        .collect();
    rule!(closes.len() <= 1, "closed again: {closes:?}");
    let is_timeout = |kind| kind == ErrorKind::Timeout;
    let may_hold = !matches!(call.outcome, Outcome::Fails { kind, .. } if !is_timeout(kind));
    rule!(
        !connect.failed || may_hold || closes.is_empty(),
        "closed without a link: {closes:?}"
    );
    if connect.was_dropped() {
        let next = after.clone().next();
        rule!(
            next.is_some_and(|next| next.method == Method::Disconnect),
            "a call that was given up at {} and then {next:?}",
            connect.ended()
        );
    }
    if let Some(close) = closes.first().filter(|close| close.end.is_some()) {
        let lasts = close.ended() - close.called;
        let first_delay = BASES[0] * factor(seed, b"CONTROL1", 1);
        count_closing(counts, lasts, first_delay, close.was_dropped());
    }
    Ok(())
}

/// After a stop nothing begins, and the session ends when the backend has nothing to do, whatever
/// the phone or the backend said about the link before.
fn a_stop_is_the_end(journal: &[(u64, Note)], done: &[Done], counts: &Counts) -> Verdict {
    let calls = seen(journal);
    let stops = done.iter().filter(|(.., act)| matches!(act, Act::Stop(_)));
    for (stopped, at, _) in stops {
        let ends = journal.iter().enumerate().skip(*stopped);
        let mut ends = ends.filter(|(_, (_, note))| matches!(note, Note::Ended(_)));
        let Some((ended, _)) = ends.next() else {
            return Err(TestCaseError::fail(format!(
                "no end after the stop at {at}"
            )));
        };
        for call in &calls {
            let ends = call.end.map_or(usize::MAX, |(index, ..)| index);
            let is_free = call.index > ended || ends < ended;
            rule!(
                is_free,
                "the session ended while the backend was busy: {call:?}"
            );
            let is_between = *stopped <= call.index && call.index < ended;
            rule!(
                !is_between || call.method != Method::Connect,
                "a connection after the stop at {at}"
            );
        }
        let closing = |c: &&Seen| c.method == Method::Disconnect;
        let mut closes = calls.iter().filter(closing);
        let is_during =
            closes.any(|c| c.index < *stopped && c.end.is_some_and(|e| e.0 >= *stopped));
        counts.count("a stop during a clean-up", is_during);
        let mut closes = calls.iter().filter(closing);
        let has_news = closes.any(|close| {
            let is_after = close.index >= *stopped && close.index < ended;
            is_after && close.was_dropped()
        });
        counts.count("a stop, and a clean-up out of time", has_news);
    }
    for (what, own) in [
        ("another target during a clean-up", Act::Select),
        ("a retry during a clean-up", Act::Retry),
    ] {
        for (index, ..) in done.iter().filter(|(.., act)| *act == own) {
            let mut closes = calls.iter().filter(|c| c.method == Method::Disconnect);
            let is_during =
                closes.any(|c| c.index < *index && c.end.is_some_and(|e| e.0 >= *index));
            counts.count(what, is_during);
        }
    }
    Ok(())
}

#[test]
fn the_limits_hold_whatever_happens() {
    let test = |case: Loud, counts: &Counts| {
        let (rig, done) = play_loud(&case)?;
        let stage = rig.stage();
        the_backend_is_left_in_peace(&case, &stage.journal, &done, counts)?;
        a_stop_is_the_end(&stage.journal, &done, counts)
    };
    let least = [
        ("a fast clean-up", 45_000),
        ("a slow clean-up", 55_000),
        ("a clean-up out of time", 50_000),
        ("a stop during a clean-up", 2_500),
        ("a stop, and a clean-up out of time", 2_000),
        ("another target during a clean-up", 2_500),
        ("a retry during a clean-up", 3_500),
        ("the window decided", 70_000),
        ("a refusal, and 30 s", 45_000),
        ("an unlock ended the wait", 1_000),
        ("events were lost, and the 30 s stayed", 5_000),
        ("a void check, and the 30 s stayed", 150),
        ("a long lock", 1_000),
    ];
    runner::check_in_parts(file!(), "whatever happens", 0, loud_case, test, &least);
}
