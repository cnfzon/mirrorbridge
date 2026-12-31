//! Property tests for what the external review of step S3 asked for: 100,000 random cases
//! each, with a fixed seed.
//!
//! The world is the one of `actor_properties.rs`, with what it does not do: commands fail
//! with every kind of error, the backend loses events, the process sleeps inside the actor,
//! and news arrive while a command waits for its start. All rules are checked in every case,
//! the ones of this file and the ones of the world. No rule uses code of the reducer or the
//! actor.
//!
//! `HARDENING_SEED` and `HARDENING_CASES` choose other seeds and counts.

#[path = "support/random.rs"]
mod random;
#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;
mod support;
#[path = "support/world.rs"]
mod world;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use mirrorbridge_contracts::{
    BackendEventKind, CommandIdentity, ControlError, Delivery, ErrorKind,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    next_deadline, reduce, Effect, Event, Refusal, State, StreamEvent, UserEvent,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use random::any_step;
use rig::{Deed, Failure, Mark, Method, Note, Point, Stage};
use support::{other_target, target, Sim, ERROR_KINDS, MS};
use world::{news, step, During, Focus, News, Step, What, World};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B35;
const ACTS: std::ops::RangeInclusive<usize> = 3..=12;

/// D4, ADR-0002, point 6.
const RECENT: u64 = 250 * MS;
/// The ruling on CR-17: four deferrals, and the fifth look decides.
const MOST_DEFERRALS: usize = 4;
/// The limit of one poll.
const MOST_TURNS: usize = 8;
const GRACE: u64 = 500 * MS;

fn setting<T: std::str::FromStr>(name: &str, normal: T) -> T {
    std::env::var(name).map_or(normal, |value| {
        value.parse().ok().expect("a decimal number")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    World(Step),
    /// The next command fails.
    Fail(ErrorKind, Delivery),
    /// The running command fails now. If no command runs, the next one does.
    FailNow(ErrorKind, Delivery),
    /// A command waits behind a running one, and that one fails.
    FailBefore(What, ErrorKind, Delivery),
    /// Something else ends the authorization first, and then the running command fails, at
    /// the same moment or within its grace time.
    FailAfter(News, u64, ErrorKind, Delivery),
    /// The channel of the backend had no room.
    LoseEvents,
    /// Something is new at each of these looks at the clock, one bit each, while a command
    /// is on its way.
    Noise(u64, What),
    /// The process sleeps at the n-th place inside the actor, while a command is on its way.
    Sleep(u8, u64, What),
    /// How long an answer to a probe takes, in milliseconds. `None`: no answer.
    Answers(Option<u64>),
    /// The user chooses another backend.
    Leave,
    /// The user asks to try again, whatever happens.
    Retry,
}

#[derive(Debug, Clone, Copy)]
struct Weights {
    world: Focus,
    base: u32,
    fail: u32,
    lose: u32,
    noise: u32,
    sleep: u32,
    answers: u32,
    leave: u32,
    retry: u32,
}

impl Weights {
    const ALL: Self = Self {
        world: Focus::ALL,
        base: 12,
        fail: 6,
        lose: 1,
        noise: 1,
        sleep: 1,
        answers: 1,
        leave: 1,
        retry: 1,
    };
}

fn act(weights: Weights) -> impl Strategy<Value = Act> {
    let kind = || select(ERROR_KINDS.to_vec());
    let delivery = || {
        select(vec![
            Delivery::NotSent,
            Delivery::Submitted,
            Delivery::BackendAcknowledged,
            Delivery::BackendAcknowledged,
            Delivery::Unknown,
        ])
    };
    let what = || select(vec![What::Tap, What::Press, What::KeyDown(4), What::Scroll]);
    let news = select(vec![
        News::Capabilities,
        News::Geometry,
        News::Dpi,
        News::Lost,
        News::Impaired,
        News::Lock,
        News::Authorization,
        News::Stop,
    ]);
    let waits = select(vec![0, 0, 20 * MS, 200 * MS, 499 * MS]);
    let sleeps = select(vec![MS, 100 * MS, 249 * MS, 250 * MS, 251 * MS, 2_000 * MS]);
    let answers = select(vec![None, Some(1), Some(20), Some(200), Some(260)]);
    let mut all = vec![
        (
            weights.base,
            step(weights.world).prop_map(Act::World).boxed(),
        ),
        (
            weights.fail,
            (kind(), delivery())
                .prop_map(|(k, d)| Act::Fail(k, d))
                .boxed(),
        ),
        (
            weights.fail,
            (kind(), delivery())
                .prop_map(|(k, d)| Act::FailNow(k, d))
                .boxed(),
        ),
        (
            weights.fail,
            (what(), kind(), delivery())
                .prop_map(|(what, k, d)| Act::FailBefore(what, k, d))
                .boxed(),
        ),
        (
            weights.fail,
            (news, waits, kind(), delivery())
                .prop_map(|(news, wait, k, d)| Act::FailAfter(news, wait, k, d))
                .boxed(),
        ),
        (weights.lose, Just(Act::LoseEvents).boxed()),
        (
            weights.noise,
            (
                prop_oneof![Just(u64::MAX), any::<u64>(), (0..64_u64)],
                what(),
            )
                .prop_map(|(bits, what)| Act::Noise(bits, what))
                .boxed(),
        ),
        (
            weights.sleep,
            (0..14_u8, sleeps, what())
                .prop_map(|(at, time, what)| Act::Sleep(at, time, what))
                .boxed(),
        ),
        (weights.answers, answers.prop_map(Act::Answers).boxed()),
        (weights.leave, Just(Act::Leave).boxed()),
        (weights.retry, Just(Act::Retry).boxed()),
    ];
    all.retain(|(weight, _)| *weight > 0);
    proptest::strategy::Union::new_weighted(all)
}

fn error(kind: ErrorKind, delivery: Delivery) -> ControlError {
    ControlError {
        kind,
        delivery,
        retry_after_ms: None,
        diagnostic_code: "SYN-001",
    }
}

#[derive(Debug, Default)]
struct User {
    /// The session in which the user chose the other backend last.
    other: Option<u128>,
    /// Requests to try again that started a connection.
    retries: u64,
}

fn close(world: &World) {
    world.rig.note(Deed::Closing {
        at_once: true,
        in_the_gap: false,
    });
}

/// Long enough for a probe, its answer and the start.
fn on_its_way(world: &mut World, what: What) {
    world.apply(Step::Command(what));
    world.apply(Step::Wait(30 * MS));
}

fn apply(world: &mut World, user: &mut User, act: Act) {
    match act {
        Act::World(step) => world.apply(step),
        Act::Fail(kind, delivery) => {
            world.rig.stage().errors.push_back(error(kind, delivery));
        }
        Act::FailNow(kind, delivery) => {
            world.rig.stage().fails_with = Some(error(kind, delivery));
            world.apply(Step::News(News::Finish));
        }
        Act::FailBefore(what, kind, delivery) => {
            world.apply(Step::Manual(true));
            world.apply(Step::Command(What::Press));
            world.apply(Step::Wait(20 * MS));
            world.apply(Step::Command(what));
            world.rig.settle();
            apply(world, user, Act::FailNow(kind, delivery));
        }
        Act::FailAfter(news, wait, kind, delivery) => {
            world.apply(Step::Manual(true));
            world.apply(Step::Command(What::Press));
            world.apply(Step::Wait(20 * MS));
            world.apply(Step::News(news));
            if wait > 0 {
                world.apply(Step::Wait(wait));
            }
            apply(world, user, Act::FailNow(kind, delivery));
        }
        Act::LoseEvents => {
            if world.rig.is_live() {
                close(world);
                world.rig.fault(Fault::EventsLost(1));
            }
        }
        Act::Noise(bits, what) => {
            let outbox = world.rig.outbox.clone();
            let session_id = world.rig.session;
            let mut look = 0;
            world.rig.stage().hook = Some(Box::new(move |point, shared| {
                if point != Point::Clock || look >= 64 {
                    return;
                }
                let epoch = shared.lock().expect("no panic").state.stream_epoch();
                if let Some(stream_epoch) = epoch.filter(|_| bits >> look & 1 == 1) {
                    // No layout is older than this one, so the news has no consequence.
                    let event = StreamEvent::GeometryRevised { revision: 0 };
                    let event = Event::Stream {
                        session_id,
                        stream_epoch,
                        event,
                    };
                    outbox.send(event).expect("room");
                }
                look += 1;
            }));
            on_its_way(world, what);
        }
        Act::Sleep(places, time, what) => {
            world.sleep_inside(places, time);
            on_its_way(world, what);
        }
        Act::Answers(latency) => {
            world.rig.stage().probe_latency = latency.map(|latency| latency * MS);
        }
        Act::Leave => {
            if world.rig.is_live() {
                // Always another one than now, or nothing would change.
                let session = world.rig.session;
                let was_other = user.other == Some(session);
                user.other = (!was_other).then_some(session);
                let next = if was_other { target() } else { other_target() };
                close(world);
                world.rig.user(UserEvent::SelectControl(next));
            }
        }
        Act::Retry => {
            if world.rig.is_live() {
                // Nothing else happens in this moment, and a late timer hides no limit.
                world.rig.poll_once();
                world.rig.settle();
                let hook = world.rig.stage().hook.take();
                let index = world.rig.stage().journal.len();
                world.rig.user(UserEvent::RetryControl);
                world.rig.settle();
                let mut stage = world.rig.stage();
                stage.hook = hook;
                // Reading something again costs nothing.
                let is_read = |method| matches!(method, Method::Health | Method::Metrics);
                let cut = stage.journal[index..].iter().find(|(_, note)| {
                    matches!(note, Note::Call(method, Mark::Dropped) if !is_read(*method))
                });
                assert!(cut.is_none(), "the user cut a call that runs: {cut:?}");
                let connects = |note: &Note| *note == Note::Call(Method::Connect, Mark::Called);
                let is_new = stage.journal[index..].iter().any(|(_, n)| connects(n));
                user.retries += u64::from(is_new);
            }
        }
    }
}

// --- The judge ----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    starts: u64,
    /// New effects whose evidence was at least 200 ms old, but recent.
    late_starts: u64,
    refused_as_old: u64,
    failures: u64,
    /// A command failed in a way that forbids the next one.
    forbidden: u64,
    /// Such a backend was used again after the right proof.
    allowed_again: u64,
    unknown_failures: u64,
    failures_while_closed: u64,
    failures_in_a_crowd: u64,
    deferred: u64,
    unsettled: u64,
    long_polls: u64,
    retries: u64,
}

impl Tally {
    fn add(self, b: Self) -> Self {
        Self {
            starts: self.starts + b.starts,
            late_starts: self.late_starts + b.late_starts,
            refused_as_old: self.refused_as_old + b.refused_as_old,
            failures: self.failures + b.failures,
            forbidden: self.forbidden + b.forbidden,
            allowed_again: self.allowed_again + b.allowed_again,
            unknown_failures: self.unknown_failures + b.unknown_failures,
            failures_while_closed: self.failures_while_closed + b.failures_while_closed,
            failures_in_a_crowd: self.failures_in_a_crowd + b.failures_in_a_crowd,
            deferred: self.deferred + b.deferred,
            unsettled: self.unsettled + b.unsettled,
            long_polls: self.long_polls + b.long_polls,
            retries: self.retries + b.retries,
        }
    }
}

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(format!($($text)+));
        }
    };
}

/// The newest moment for which the reducer had a proof of the transport, after each batch:
/// an answered probe counts from the time when it was sent, a frame from its arrival. Every
/// number here comes from the events alone.
fn evidence(stage: &Stage) -> Vec<Option<u64>> {
    let mut sent = HashMap::new();
    let mut newest = None;
    let mut last_frame = 0;
    let mut connection = None;
    let mut all = Vec::with_capacity(stage.batches.len());
    for (now, events) in &stage.batches {
        for event in events {
            let Event::Stream {
                stream_epoch,
                event,
                ..
            } = event
            else {
                continue;
            };
            // Neither another connection nor another phone inherits a proof.
            let is_new = matches!(event, StreamEvent::SenderConnected { .. });
            if connection.replace(*stream_epoch) != Some(*stream_epoch) || is_new {
                newest = None;
                last_frame = 0;
            }
            let proof = match event {
                StreamEvent::ProbeSent { probe_id, sent_us } => {
                    sent.insert((*stream_epoch, *probe_id), *sent_us);
                    None
                }
                StreamEvent::ProbeAnswered { probe_id } => {
                    sent.get(&(*stream_epoch, *probe_id)).copied()
                }
                // The same picture again proves nothing.
                StreamEvent::FramePresented(frame)
                    if frame.received_us <= *now && frame.frame_id > last_frame =>
                {
                    last_frame = frame.frame_id;
                    Some(frame.received_us)
                }
                _ => None,
            };
            newest = newest.max(proof);
        }
        all.push(newest);
    }
    all
}

/// What has to happen before the next command, after an error of this kind (specification,
/// section 2.5, and ADR-0004). `None`: the kind says nothing about the next command.
fn proof_after(kind: ErrorKind) -> Option<&'static [Method]> {
    match kind {
        // Only a new connection has a chance.
        ErrorKind::AuthExpired
        | ErrorKind::TransportLost
        | ErrorKind::StaleSession
        | ErrorKind::PermissionDenied
        | ErrorKind::HardwareUnsupported
        | ErrorKind::ProtocolMismatch => Some(&[Method::Connect]),
        ErrorKind::DeviceLocked => Some(&[Method::Health]),
        // The same connection, after somebody asked about its state.
        ErrorKind::CapabilityChanged | ErrorKind::UnsupportedOperation | ErrorKind::Internal => {
            Some(&[Method::Health, Method::Connect])
        }
        ErrorKind::StaleGeometry => Some(&[Method::Metrics, Method::Connect]),
        ErrorKind::InvalidSequence => Some(&[Method::Release, Method::Connect]),
        ErrorKind::InvalidArgument
        | ErrorKind::Transient
        | ErrorKind::Timeout
        | ErrorKind::Cancelled => None,
    }
}

/// Whether one of these calls began within the notes and succeeded. For a lock, the phone
/// must also have been seen unlocked, on whatever connection.
fn is_proven(notes: &[(u64, Note)], methods: &[Method], is_lock: bool) -> bool {
    let mut begun = HashSet::new();
    let mut has_failed = false;
    let mut is_unlocked = false;
    notes.iter().any(|(_, note)| match note {
        Note::Call(method, Mark::Called) => {
            begun.insert(*method);
            (has_failed, is_unlocked) = (false, false);
            false
        }
        Note::Failed(_) => {
            has_failed = true;
            false
        }
        Note::Locked(locked) => {
            is_unlocked = *locked == Some(false);
            false
        }
        Note::Call(method, Mark::Returned) => {
            methods.contains(method)
                && begun.contains(method)
                && !has_failed
                && (!is_lock || is_unlocked)
        }
        _ => false,
    })
}

fn judge(world: &World) -> Result<Tally, String> {
    let stage = world.rig.stage();
    let mut tally = Tally::default();
    let evidence = evidence(&stage);

    // H1: the evidence is recent at the moment of the call.
    for start in &stage.starts {
        tally.starts += 1;
        if !start.is_new_effect {
            continue;
        }
        let newest = start.batches.checked_sub(1).and_then(|last| evidence[last]);
        let newest = newest.ok_or_else(|| format!("H1: {start:?} without evidence"))?;
        let age = start.at - newest;
        rule!(age < RECENT, "H1: {start:?} with evidence of {age} us");
        tally.late_starts += u64::from(age >= 200 * MS);
    }

    let answers: HashMap<_, _> = answers(&stage).collect();
    // The kind of an error reaches the reducer as the backend said it.
    for failure in &stage.failures {
        let said = answers.get(&failure.identity);
        rule!(
            said == Some(&(failure.delivery, Some(failure.kind))),
            "H3: {failure:?}, but the backend said {said:?}"
        );
    }
    for (identity, (_, kind)) in &answers {
        let is_heard = stage.failures.iter().any(|f| f.identity == *identity);
        let is_lost = kind.is_some() && !is_heard;
        rule!(!is_lost, "H3: nobody heard of {kind:?} of {identity:?}");
    }

    // H2: a backend that is known to be unfit gets nothing before the right proof.
    for failure in &stage.failures {
        tally.failures += 1;
        judge_failure(&stage, failure, &mut tally)?;
    }

    // H3: the reducer hears what the backend said, whatever the kind of the error is.
    let was_dropped = |identity| {
        let note = Note::Call(Method::Execute(identity), Mark::Dropped);
        stage.journal.iter().any(|(_, other)| *other == note)
    };
    let mut unknown = None;
    for (_, note) in &stage.journal {
        let Note::Heard(identity, delivery, _) = note else {
            continue;
        };
        // A call that was given up has no answer, and one that never began was not sent.
        let truth = match answers.get(identity) {
            _ if was_dropped(*identity) => Delivery::Unknown,
            Some((answer, _)) => *answer,
            None => Delivery::NotSent,
        };
        rule!(*delivery == truth, "H3: {delivery:?} instead of {truth:?}");
        if *delivery == Delivery::Unknown {
            unknown.get_or_insert(*identity);
        }
    }

    // H4: nothing but the recovery of S6 ends a doubt, and it stays about its first command.
    let past = stage
        .judge_past()
        .map_err(|broken| format!("H4: {broken}"))?;
    let doubt = stage.state.doubt().map(|doubt| doubt.command());
    rule!(doubt == past.doubt(), "H4: {doubt:?} instead of {past:?}");
    let first = past.doubts.first().map(|doubt| doubt.what);
    rule!(first == unknown, "H4: {first:?} instead of {unknown:?}");

    // H7: one start or one refusal for each dispatched command, after four deferrals at most.
    let starts: HashMap<_, _> = stage
        .starts
        .iter()
        .map(|s| (s.identity, s.batches))
        .collect();
    let mut refusals = HashMap::new();
    for (batches, identity, refusal) in &stage.refusals {
        rule!(
            refusals.insert(*identity, (*batches, *refusal)).is_none(),
            "H7: {identity:?} is refused twice"
        );
    }
    for (dispatched, identity) in &stage.dispatches {
        let (start, refusal) = (starts.get(identity), refusals.get(identity));
        rule!(
            start.is_none() || refusal.is_none(),
            "H7: {identity:?} started and was refused"
        );
        let decided = start.copied().or(refusal.map(|(batches, _)| *batches));
        let Some(decided) = decided else { continue };
        let deferrals = decided - dispatched;
        rule!(
            deferrals <= MOST_DEFERRALS,
            "H7: {identity:?} waited for {deferrals} turns"
        );
        tally.deferred += u64::from(deferrals > 0);
        if let Some((_, refusal)) = refusal {
            let is_unsettled = *refusal == Refusal::Unsettled;
            rule!(
                !is_unsettled || deferrals == MOST_DEFERRALS,
                "H7: {identity:?} gave up after {deferrals}"
            );
            tally.unsettled += u64::from(is_unsettled);
            tally.refused_as_old += u64::from(*refusal == Refusal::NoRecentEvidence);
        }
    }

    // H8: a poll ends.
    let turns = world.rig.most_turns;
    rule!(turns <= MOST_TURNS, "H8: {turns} turns in one poll");
    tally.long_polls += u64::from(turns == MOST_TURNS);
    Ok(tally)
}

type Answer = (Delivery, Option<ErrorKind>);

fn answers(stage: &Stage) -> impl Iterator<Item = (CommandIdentity, Answer)> + '_ {
    stage.journal.iter().filter_map(|(_, note)| match note {
        Note::Answer(identity, delivery, kind) => Some((*identity, (*delivery, *kind))),
        _ => None,
    })
}

fn judge_failure(stage: &Stage, failure: &Failure, tally: &mut Tally) -> Result<(), String> {
    let before = &stage.journal[..failure.index];
    let is_open = before.iter().rev().find_map(|(_, note)| match note {
        Note::Gate(opens) => Some(*opens),
        _ => None,
    });
    tally.failures_while_closed += u64::from(is_open == Some(false));
    tally.failures_in_a_crowd += u64::from(failure.events > 1);
    tally.unknown_failures += u64::from(failure.delivery == Delivery::Unknown);

    let proof = proof_after(failure.kind);
    tally.forbidden += u64::from(proof.is_some());
    let next = stage
        .starts
        .iter()
        .find(|start| start.index >= failure.index);
    let Some(next) = next else { return Ok(()) };
    let between = &stage.journal[failure.index..next.index];
    if let Some(proof) = proof {
        rule!(
            is_proven(between, proof, failure.kind == ErrorKind::DeviceLocked),
            "H2: {next:?} after {failure:?} without {proof:?}"
        );
        tally.allowed_again += 1;
    }
    // Every picture up to now may be older than the change (section 3.10).
    let is_newer = |event: &Event| {
        matches!(event, Event::Stream { event: StreamEvent::FramePresented(frame), .. }
            if frame.received_us > failure.at)
    };
    let mut until = stage.batches.iter().take_while(|(at, _)| *at <= next.at);
    rule!(
        failure.kind != ErrorKind::StaleGeometry
            || until.any(|(_, events)| events.iter().any(is_newer)),
        "H2: {next:?} after {failure:?} without a new picture"
    );
    // The phone may have done a part of it.
    let was_handed_over = matches!(
        failure.delivery,
        Delivery::Submitted | Delivery::BackendAcknowledged
    );
    rule!(
        !was_handed_over || is_proven(between, &[Method::Release], false),
        "H2: {next:?} after {failure:?} without a release"
    );
    Ok(())
}

fn play(acts: impl IntoIterator<Item = (Act, During)>) -> Result<(World, Tally), TestCaseError> {
    let mut world = World::new();
    let mut user = User::default();
    for (act, during) in acts {
        if during != During::Nothing {
            world.during_the_question(during);
        }
        apply(&mut world, &mut user, act);
    }
    world.drain();
    let fail = |error, world: &World| {
        Err(TestCaseError::fail(format!(
            "{error}\n{}",
            world.last_lines(60)
        )))
    };
    if let Err(error) = world.judge() {
        return fail(error, &world);
    }
    match judge(&world) {
        Ok(tally) => {
            let retries = user.retries;
            Ok((world, Tally { retries, ..tally }))
        }
        Err(error) => fail(error, &world),
    }
}

fn check(
    name: &str,
    weights: Weights,
    more: impl Fn(&World) -> Result<u64, String>,
) -> (Tally, u64) {
    let calm = act(weights).prop_map(|act| (act, During::Nothing));
    check_all(name, calm, more)
}

fn check_all(
    name: &str,
    acts: impl Strategy<Value = (Act, During)>,
    more: impl Fn(&World) -> Result<u64, String>,
) -> (Tally, u64) {
    let sum = Cell::new((Tally::default(), 0));
    runner::check(
        file!(),
        setting("HARDENING_SEED", SEED),
        name,
        setting("HARDENING_CASES", CASES),
        vec(acts, ACTS),
        |acts| {
            let (world, tally) = play(acts)?;
            let met = more(&world).map_err(TestCaseError::fail)?;
            let (all, count) = sum.get();
            sum.set((all.add(tally), count + met));
            Ok(())
        },
    );
    println!("  {:?}, {}", sum.get().0, sum.get().1);
    sum.get()
}

/// The number belongs to 100,000 cases. Fewer cases scatter more.
fn often(times: u64, least: u64) {
    let cases = setting("HARDENING_CASES", CASES);
    let share = least * u64::from(cases) / u64::from(CASES);
    let least = if cases < CASES { share / 2 } else { share };
    assert!(times >= least, "{times} times, and not {least}");
}

fn nothing(_: &World) -> Result<u64, String> {
    Ok(0)
}

// --- The properties -----------------------------------------------------------------

/// Probes stop, answers are slow, and the process sleeps between any two steps of the actor.
#[test]
fn h1_the_evidence_is_recent_when_the_backend_is_called() {
    let weights = Weights {
        world: Focus {
            commands: 16,
            time: 8,
            late: 2,
            ..Focus::ALL
        },
        sleep: 16,
        answers: 4,
        fail: 1,
        ..Weights::ALL
    };
    let (tally, _) = check("H1", weights, nothing);
    often(tally.starts, 50_000);
    often(tally.late_starts, 500);
    often(tally.refused_as_old, 100);
}

#[test]
fn h2_an_unfit_backend_gets_no_command_before_a_new_proof() {
    let weights = Weights {
        world: Focus {
            commands: 12,
            recover: 8,
            stuck: 0,
            ..Focus::ALL
        },
        // A few commands of the user now wait for a heartbeat, so there are fewer of them to
        // fail.
        fail: 7,
        ..Weights::ALL
    };
    let (tally, _) = check("H2", weights, nothing);
    often(tally.forbidden, 50_000);
    often(tally.allowed_again, 2_000);
}

#[test]
fn h3_an_error_never_replaces_the_delivery() {
    let weights = Weights {
        fail: 12,
        ..Weights::ALL
    };
    let pairs: RefCell<HashMap<String, u64>> = RefCell::default();
    let (tally, _) = check("H3", weights, |world| {
        for failure in &world.rig.stage().failures {
            let pair = format!("{:?}, {:?}", failure.kind, failure.delivery);
            *pairs.borrow_mut().entry(pair).or_insert(0) += 1;
        }
        Ok(0)
    });
    often(tally.failures, 50_000);
    often(tally.unknown_failures, 10_000);
    let pairs = pairs.into_inner();
    let rarest = pairs.values().min().copied().unwrap_or(0);
    println!("  {} pairs, the rarest {rarest} times", pairs.len());
    assert_eq!(pairs.len(), ERROR_KINDS.len() * 4, "not every pair was met");
    often(rarest, 200);
}

#[test]
fn h4_no_error_clears_an_unknown_result() {
    let weights = Weights {
        world: Focus {
            stuck: 4,
            recover: 4,
            ..Focus::ALL
        },
        ..Weights::ALL
    };
    let (tally, doubts) = check("H4", weights, |world| {
        Ok(u64::from(world.rig.state().doubt().is_some()))
    });
    often(tally.unknown_failures, 10_000);
    often(doubts, 20_000);
}

/// The same on the reducer alone, with wrong and late answers, new backends and new sessions.
#[test]
fn h4_a_doubt_survives_everything() {
    let after = Cell::new(0_u64);
    let errors = Cell::new(0_u64);
    let sessions = Cell::new(0_u64);
    let started = Cell::new(0_u64);
    let proven = Cell::new(0_u64);
    let case = (
        random::mode(),
        0..8_u8,
        select(ERROR_KINDS.to_vec()),
        vec(any_step(), 1..12),
        vec(any_step(), 1..20),
    );
    runner::check(
        file!(),
        setting("HARDENING_SEED", SEED),
        "H4, reducer",
        setting("HARDENING_CASES", CASES),
        case,
        |(mode, kind, error, before, later)| {
            let mut room = random::World::new(mode, true);
            room.apply(random::Step::Dispatch(kind));
            room.play(&before);
            room.apply(random::Step::Dispatch(kind));
            let session = room.sim.session;
            let stale = room.sim.state.counters().stale;
            let proofs = room.sim.ledger.ends;
            room.apply(random::Step::Fail(Delivery::Unknown, error));
            if room.sim.ledger.ends != proofs {
                // The backend had reported the end before, and `Sim` knows the proof.
                proven.set(proven.get() + 1);
                return Ok(());
            }
            let Some(first) = room.sim.state.doubt().map(|doubt| doubt.command()) else {
                // Only an answer that belongs to no command leaves no doubt.
                prop_assert!(room.sim.state.counters().stale > stale, "{error:?}");
                return Ok(());
            };
            started.set(started.get() + 1);
            for step in later {
                let proofs = room.sim.ledger.ends;
                room.apply(step);
                if room.sim.ledger.ends != proofs {
                    // S6: only with a proof that `Sim` finds in its own books.
                    proven.set(proven.get() + 1);
                    break;
                }
                let doubt = room.sim.state.doubt().map(|doubt| doubt.command());
                prop_assert_eq!(doubt, Some(first), "{:?}", step);
                prop_assert!(!room.sim.is_open(), "{step:?} opens the gate");
                let is_error = matches!(
                    step,
                    random::Step::Fail(..)
                        | random::Step::ConnectFailed(_)
                        | random::Step::AnswerState(Err(_))
                        | random::Step::AnswerRelease(Err(_))
                );
                after.set(after.get() + 1);
                errors.set(errors.get() + u64::from(is_error));
            }
            sessions.set(sessions.get() + u64::from(room.sim.session != session));
            Ok(())
        },
    );
    println!(
        "  {} doubts, {} proofs, {} steps, {} errors, {} new sessions",
        started.get(),
        proven.get(),
        after.get(),
        errors.get(),
        sessions.get()
    );
    often(started.get(), 20_000);
    often(after.get(), 200_000);
    often(errors.get(), 20_000);
    often(sessions.get(), 1_000);
}

/// Without lateness, everything that cannot wait happens in the same microsecond.
#[test]
fn h6_a_critical_loss_ends_the_command_and_releases_at_once() {
    let weights = Weights {
        world: Focus {
            commands: 12,
            news: 10,
            hidden: 0,
            late: 0,
            bursts: 0,
            stuck: 2,
            ..Focus::ALL
        },
        lose: 6,
        leave: 3,
        sleep: 0,
        noise: 0,
        ..Weights::ALL
    };
    let (_, urgent) = check("H6", weights, |world| {
        let stage = world.rig.stage();
        let mut running = None;
        let mut is_open = true;
        let mut may_hold = false;
        let mut is_gone = false;
        let mut urgent = 0;
        for (index, (at, note)) in stage.journal.iter().enumerate() {
            let after = &stage.journal[index..];
            let is_critical = match note {
                Note::Test(Deed::Closing { at_once, .. }) => *at_once,
                Note::InputLost => may_hold,
                _ => false,
            };
            match note {
                Note::Call(Method::Execute(identity), mark) => {
                    running = (*mark == Mark::Called).then_some(*identity);
                }
                Note::Began(_, _, holds) => may_hold = *holds,
                Note::Gate(opens) => is_open = *opens,
                Note::Test(Deed::Gone) => is_gone = true,
                Note::Call(Method::Connect, Mark::Called) => is_gone = false,
                _ => {}
            }
            if !is_critical {
                continue;
            }
            if let Some(identity) = running {
                urgent += 1;
                let is_end = |(_, note): &&(u64, Note)| {
                    matches!(note, Note::Call(method, Mark::Dropped | Mark::Returned)
                        if *method == Method::Execute(identity))
                };
                let end = after.iter().find(is_end).map(|(at, _)| *at);
                rule!(
                    end == Some(*at),
                    "H6: {note:?} at {at}, but the end at {end:?}"
                );
            }
            if is_open {
                // Whatever ends the link in the same moment counts too.
                let mut now = after.iter().take_while(|(when, _)| when == at);
                let ends_now = now.any(|(_, note)| *note == Note::Test(Deed::Gone));
                let next = after.iter().find_map(|(at, note)| match note {
                    Note::Call(
                        method @ (Method::Release | Method::Connect | Method::Disconnect),
                        Mark::Called,
                    ) => Some((*at, *method)),
                    _ => None,
                });
                // A connection that is gone cannot release anything. Otherwise the release is
                // the next thing that happens, and nothing comes between.
                rule!(
                    is_gone || ends_now || next == Some((*at, Method::Release)),
                    "H6: {note:?} at {at}, then {next:?}"
                );
            }
        }
        Ok(urgent)
    });
    often(urgent, 20_000);
}

/// News come at every look, at some, or in the first ones only.
#[test]
fn h7_news_hold_back_a_command_four_times_at_most() {
    let weights = Weights {
        world: Focus {
            commands: 16,
            hidden: 0,
            ..Focus::ALL
        },
        noise: 10,
        fail: 1,
        ..Weights::ALL
    };
    let (tally, _) = check("H7", weights, nothing);
    often(tally.deferred, 20_000);
    often(tally.unsettled, 5_000);
}

#[test]
fn h8_every_poll_ends() {
    let weights = Weights {
        world: Focus {
            bursts: 4,
            news: 8,
            hidden: 0,
            ..Focus::ALL
        },
        noise: 10,
        ..Weights::ALL
    };
    let (tally, _) = check("H8", weights, nothing);
    often(tally.long_polls, 20_000);
}

/// The rule P8 of the world counts the requests. Here, most errors come while input is
/// closed already, or together with another reason.
#[test]
fn h9_an_error_never_asks_for_a_second_cleanup() {
    let weights = Weights {
        world: Focus {
            news: 12,
            hidden: 6,
            stuck: 4,
            ..Focus::ALL
        },
        fail: 10,
        lose: 3,
        retry: 24,
        ..Weights::ALL
    };
    let (tally, _) = check("H9", weights, nothing);
    often(tally.retries, 1_000);
    often(tally.failures_while_closed, 10_000);
    often(tally.failures_in_a_crowd, 5_000);
}

/// The rule P12 of the world: every command that was handed over has one end, and it is the
/// one that the backend reported.
#[test]
fn h10_a_completion_with_an_error_is_never_lost_in_a_batch() {
    let weights = Weights {
        world: Focus {
            commands: 12,
            hidden: 10,
            news: 8,
            ..Focus::ALL
        },
        fail: 10,
        lose: 3,
        leave: 3,
        ..Weights::ALL
    };
    let (tally, _) = check("H10", weights, nothing);
    often(tally.failures, 30_000);
    often(tally.failures_in_a_crowd, 5_000);
}

// --- The grace time, on the reducer alone -------------------------------------------

/// When the reducer gives up on the command, if nothing happens any more.
fn drop_time(state: &State, sequence: u64) -> Option<u64> {
    let mut state = state.clone();
    for _ in 0..300 {
        let at = next_deadline(&state)?;
        let result = reduce(&state, Event::Tick, at);
        if result.effects.iter().any(|e| drops(e, sequence)) {
            return Some(at);
        }
        state = result.next;
    }
    None
}

fn drops(effect: &Effect, sequence: u64) -> bool {
    matches!(effect, Effect::DropCommand(identity) if identity.sequence == sequence)
}

/// Once input is closed, nothing gives the running command more time: no second reason, no
/// good news, and no reason that goes away.
#[test]
fn h5_the_end_of_the_grace_time_only_ever_comes_earlier() {
    let shorter = Cell::new(0_u64);
    let same = Cell::new(0_u64);
    // Reasons that leave the command some time come first more often than by chance.
    let gentle = select(vec![
        BackendEventKind::GeometryChanged,
        BackendEventKind::CapabilitiesChanged {
            capability_revision: 9,
        },
    ]);
    let next = prop_oneof![
        3 => any_step(),
        1 => gentle.prop_map(random::Step::Report),
        1 => select(vec![MS, 100 * MS, 400 * MS]).prop_map(random::Step::Wait),
    ];
    let case = (random::mode(), 0..8_u8, vec(next, 1..12));
    runner::check(
        file!(),
        setting("HARDENING_SEED", SEED),
        "H5",
        setting("HARDENING_CASES", CASES),
        case,
        |(mode, kind, steps)| {
            let mut room = random::World::new(mode, true);
            room.apply(random::Step::Dispatch(kind));
            let sequence = room.sim.sequence;
            if sequence == 0 {
                return Ok(());
            }
            room.sim.clear();
            let mut limit: Option<u64> = None;
            for step in steps {
                let step = match step {
                    // The command does not end by itself, and there is only one.
                    random::Step::Finish(_)
                    | random::Step::Fail(..)
                    | random::Step::Dispatch(_)
                    | random::Step::Replay(_) => continue,
                    // Every deadline is served on time, so that the times are exact.
                    random::Step::Jump(time) => random::Step::Wait(time),
                    step => step,
                };
                room.apply(step);
                let sim: &Sim = &room.sim;
                let end = sim.log.iter().find(|(_, effect)| drops(effect, sequence));
                if let Some((at, _)) = end {
                    if let Some(limit) = limit {
                        prop_assert!(*at <= limit, "{step:?}: {at} instead of {limit}");
                        shorter.set(shorter.get() + u64::from(*at < limit));
                    }
                    break;
                }
                if limit.is_none() && sim.is_open() {
                    continue;
                }
                let next = drop_time(&sim.state, sequence);
                let Some(next) = next else {
                    return Err(TestCaseError::fail(format!("{step:?}: no end")));
                };
                prop_assert!(next <= sim.now + GRACE, "{step:?}: {next} at {}", sim.now);
                if let Some(limit) = limit {
                    prop_assert!(next <= limit, "{step:?}: {next} instead of {limit}");
                    let count = if next < limit { &shorter } else { &same };
                    count.set(count.get() + 1);
                }
                limit = Some(next);
            }
            Ok(())
        },
    );
    println!("  {} shorter, {} the same", shorter.get(), same.get());
    often(shorter.get(), 500);
    often(same.get(), 20_000);
}

/// CR-55: before a command starts, code of the backend runs once more, and it takes its time.
/// Whatever happens then counts as if it had happened before the last look. The rules are the
/// ones of every other world: recent evidence (H1), a deadline that is not over, no start after
/// something closed input (P11), and one start or one refusal for each command (H7).
#[test]
fn h11_what_happens_during_the_question_comes_before_the_start() {
    let weights = Weights {
        world: Focus {
            commands: 16,
            time: 8,
            ..Focus::ALL
        },
        answers: 4,
        fail: 1,
        ..Weights::ALL
    };
    let times = || {
        select(vec![
            1,
            MS,
            30 * MS,
            100 * MS,
            199 * MS,
            200 * MS,
            249 * MS,
            2_000 * MS,
        ])
    };
    let during = prop_oneof![
        1 => Just(During::Nothing),
        2 => times().prop_map(During::Time),
        2 => news(true).prop_map(During::News),
        1 => (news(true), times()).prop_map(|(news, time)| During::Both(news, time)),
    ];
    let refused = Cell::new(0);
    let started = Cell::new(0);
    let acts = (act(weights), during);
    let (tally, disturbed) = check_all("H11", acts, |world| {
        let stage = world.rig.stage();
        refused.set(refused.get() + stage.refusals.len() as u64);
        started.set(started.get() + stage.starts.len() as u64);
        // Nobody asks twice, and nobody starts without having asked (`Stage::was_asked`).
        rule!(
            stage.questions <= stage.dispatches.len(),
            "H11: {} questions about {} commands",
            stage.questions,
            stage.dispatches.len()
        );
        Ok(world.disturbed.load(std::sync::atomic::Ordering::Relaxed))
    });
    println!("  {} started, {} refused", started.get(), refused.get());
    often(disturbed, 40_000);
    often(refused.get(), 15_000);
    often(started.get(), 15_000);
    often(tally.refused_as_old, 200);
    often(tally.late_starts, 500);
}
