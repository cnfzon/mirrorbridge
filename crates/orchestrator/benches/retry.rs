//! CPU time of the retries (step S5). Run it with
//! `cargo bench -p mirrorbridge-orchestrator --bench retry`.
//!
//! The method and the limits are those of `reducer.rs`: pure computation on the machine that
//! runs it, no I/O, no actor and no phone. Every transition comes from a story of the test
//! world, and the bench checks that it does what its name says.

// The world of the tests uses all of these, and a bench only a part.
#[path = "../tests/support/judge.rs"]
mod judge;
#[path = "../tests/support/line.rs"]
mod line;
#[path = "../tests/support/plan.rs"]
mod plan;
#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;
use std::time::Instant;

use line::{End, Line, Look, Taped, Try};
use mirrorbridge_contracts::{ErrorKind, SessionLifecycle};
use mirrorbridge_orchestrator::{
    next_deadline, reduce_batch, ControlEvent, Effect, Event, RetryStatus, State, StreamEvent,
    Subsystem, UserEvent,
};
use plan::{hinted, LOCKED, LOST, S};
use support::MS;

const SAMPLES: usize = 200_000;
const GROUP: u32 = 100;

fn print(name: &str, mut samples: Vec<f64>) {
    samples.sort_by(f64::total_cmp);
    let at = |share: f64| samples[((samples.len() - 1) as f64 * share).round() as usize];
    println!(
        "| {name} | {:.0} | {:.0} | {:.0} | {:.0} | {} |",
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
        samples.len()
    );
}

/// One transition of a story.
struct Step {
    before: State,
    events: Vec<Event>,
    now: u64,
    after: State,
    effects: Vec<Effect>,
}

impl Step {
    fn new(before: &State, events: Vec<Event>, now: u64) -> Self {
        let result = reduce_batch(before, events.clone(), now);
        Self {
            before: before.clone(),
            events,
            now,
            after: result.next,
            effects: result.effects,
        }
    }

    /// What comes right after this transition.
    fn then(&self, events: Vec<Event>, after_us: u64) -> Self {
        Self::new(&self.after, events, self.now + after_us)
    }

    fn time(&self, name: &str, holds: impl Fn(&Self) -> bool) {
        assert!(holds(self), "{name}: {:?} {:?}", self.events, self.effects);
        let run = || {
            let events = black_box(self.events.clone());
            let started = Instant::now();
            let result = reduce_batch(black_box(&self.before), events, self.now);
            let elapsed = started.elapsed();
            black_box(result);
            elapsed.as_nanos() as f64
        };
        for _ in 0..SAMPLES / 20 {
            run(); // Warm-up.
        }
        print(name, (0..SAMPLES).map(|_| run()).collect());
    }

    fn connects(&self) -> bool {
        let connect = |effect: &Effect| matches!(effect, Effect::Connect { .. });
        self.effects.iter().any(connect)
    }

    fn control(&self) -> (RetryStatus, RetryStatus) {
        let of = |state: &State| state.retry_status(Subsystem::Control).expect("a session");
        (of(&self.before), of(&self.after))
    }

    fn plans(&self) -> bool {
        let (before, after) = self.control();
        before.next_start_us.is_none() && after.next_start_us.is_some() && !self.connects()
    }
}

/// Everything that the reducer got in this story, and the state before it.
struct Story {
    first: State,
    tape: Vec<Taped>,
}

impl Story {
    fn new(tries: Vec<Try>, looks: Vec<Look>, lasts_us: u64) -> Self {
        let mut line = Line::new(plan::SEED, tries, looks);
        let first = line.state().clone();
        line.tape = Some(Vec::new());
        line.start();
        plan::run(&mut line, lasts_us);
        let tape = line.tape.take().expect("a tape");
        Self { first, tape }
    }

    fn of_control(tries: Vec<Try>) -> Self {
        Self::new(tries, vec![Look::GOOD], 120 * S)
    }

    /// The transition number `count` with this property, beginning with 1.
    fn find(&self, count: usize, holds: impl Fn(&Step) -> bool) -> Step {
        let mut state = self.first.clone();
        let mut left = count;
        for (now, events, _) in &self.tape {
            let is_session = state.retry_status(Subsystem::Control).is_some();
            let step = Step::new(&state, events.clone(), *now);
            if is_session && holds(&step) {
                left -= 1;
                if left == 0 {
                    return step;
                }
            }
            state = step.after;
        }
        panic!("the story has no such moment");
    }
}

fn is_control(event: &Event, what: fn(&ControlEvent) -> bool) -> bool {
    matches!(event, Event::Control { event, .. } if what(event))
}

fn has(step: &Step, what: fn(&ControlEvent) -> bool) -> bool {
    step.events.iter().any(|event| is_control(event, what))
}

fn failed(step: &Step) -> bool {
    has(step, |event| {
        matches!(event, ControlEvent::ConnectFailed { .. })
    })
}

fn main() {
    println!("| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |");
    println!("|---|---|---|---|---|---|");
    waiting();
    failures();
    limits();
    health();
    batches();
    a_day();

    println!();
    println!("State: {} bytes", size_of::<State>());
    println!("Event: {} bytes", size_of::<Event>());
    println!("Effect: {} bytes", size_of::<Effect>());
    println!("RetryStatus: {} bytes", size_of::<RetryStatus>());
}

/// A plan exists and is not due.
fn waiting() {
    let story = Story::of_control(vec![Try::fails(LOST); 2]);
    let planned = story.find(1, |step| failed(step) && step.plans());
    let tick = planned.then(vec![Event::Tick], MS);
    tick.time("Nothing is due while a start waits", |step| {
        step.effects.is_empty() && step.control().0 == step.control().1
    });
    let state = &planned.after;
    let samples = (0..SAMPLES / 10).map(|_| {
        let started = Instant::now();
        for _ in 0..GROUP {
            black_box(next_deadline(black_box(state)));
        }
        started.elapsed().as_nanos() as f64 / f64::from(GROUP)
    });
    print(
        "Next deadline while a start waits (groups of 100)",
        samples.collect(),
    );
    let shown = |step: &Step| {
        let message = |event: &Event| {
            matches!(
                event,
                Event::Stream {
                    event: StreamEvent::PeriodicMessage { .. },
                    ..
                }
            )
        };
        step.events.iter().any(message)
    };
    let looks = vec![Look::GOOD];
    let slow = vec![Try::Fails {
        error: hinted(LOST, 60_000),
        after_us: MS,
    }];
    let story = Story::new(slow, looks, 20 * S);
    let news = story.find(3, |step| {
        shown(step) && step.control().0.next_start_us.is_some()
    });
    news.time("Evidence of the stream while a start waits", |step| {
        !step.after.same_core(&step.before) && step.effects.is_empty()
    });
}

fn failures() {
    let story = Story::of_control(vec![Try::fails(LOST); 2]);
    let planned = story.find(1, |step| failed(step) && step.plans());
    planned.time("A failure plans the next start", Step::plans);
    let twice = planned.then(planned.events.clone(), 1);
    twice.time("The same failure comes again", |step| {
        step.effects.is_empty() && step.control().0 == step.control().1
    });
    let start = story.find(1, |step| {
        step.connects() && step.control().1.automatic_starts == 1
    });
    start.time("An automatic start", Step::connects);
    let stale = start.then(planned.events.clone(), 1);
    stale.time("A failure of an older connection", |step| {
        step.after.same_core(&step.before)
    });
    let user = Event::User {
        session_id: line_session(&planned),
        event: UserEvent::RetryControl,
    };
    let retry = planned.then(vec![user], MS);
    retry.time("The user retries while a start waits", Step::connects);

    let hint = Try::Fails {
        error: hinted(LOST, 60_000),
        after_us: MS,
    };
    let hinted = Story::of_control(vec![hint]).find(1, failed);
    hinted.time("A failure with a hint of 60 s", |step| {
        step.control().1.next_start_us >= Some(step.now + 60 * S)
    });
    let refused = Story::of_control(vec![Try::fails(LOCKED); 3]).find(2, failed);
    refused.time("The locked phone refuses for the second time", |step| {
        let (_, after) = step.control();
        after.refusals == 2 && after.next_start_us > Some(step.now + 29 * S)
    });
}

fn line_session(step: &Step) -> u128 {
    let session = step.events.iter().find_map(|event| match event {
        Event::Control { session_id, .. } | Event::Stream { session_id, .. } => Some(*session_id),
        _ => None,
    });
    session.expect("an event of a session")
}

fn limits() {
    let story = Story::of_control(vec![Try::fails(LOST); 9]);
    // The first start belongs to the user, and five automatic ones follow.
    let last = story.find(6, failed);
    last.time(
        "The last failure of the cycle begins the cooldown",
        |step| step.control().1.next_start_us >= Some(step.now + 30 * S),
    );
    let start = story.find(1, |step| step.connects() && step.control().1.cycle == 2);
    start.time("The first start after the cooldown", Step::connects);

    // Four quick ends, then one that works for 31 s and fills the budget, and quick ends again.
    let mut looks = vec![Look::lasts(0); 4];
    looks.push(Look::lasts(31 * S));
    looks.extend([Look::lasts(0); 3]);
    let story = Story::new(Vec::new(), looks, 300 * S);
    let full = story.find(1, |step| {
        let of = |state: &State| state.retry_status(Subsystem::Stream).expect("a session");
        let (before, after) = (of(&step.before), of(&step.after));
        let is_plan = before.next_start_us.is_none();
        is_plan && after.next_start_us > Some(step.now + 9_600 * MS)
    });
    full.time("A failure with a full window", |step| {
        let after = step.after.retry_status(Subsystem::Stream);
        after.is_some_and(|status| status.next_start_us.is_some())
    });
}

fn health() {
    let works = Try::Works {
        release: Ok(()),
        is_locked: false,
        lasts_us: 0,
        end: End::Never,
    };
    let story = Story::of_control(vec![Try::fails(LOST), Try::fails(LOST), works]);
    let renews = |step: &Step| {
        let (before, after) = step.control();
        before.used_attempts == 2 && after.used_attempts == 0
    };
    let reset = story.find(1, renews);
    reset.time("The proof after 30 s renews the budget", renews);
}

/// Several failures at once, and a stop while the old link closes.
fn batches() {
    let dies = Try::Works {
        release: Ok(()),
        is_locked: false,
        lasts_us: 10 * S,
        end: End::Checks(ErrorKind::Timeout),
    };
    let story = Story::of_control(vec![dies]);
    let closes = |step: &Step| {
        let close = |effect: &Effect| matches!(effect, Effect::Disconnect { .. });
        step.effects.iter().any(close)
    };
    let closing = story.find(1, closes);
    closing.time("The old link closes", closes);
    let stop = Event::User {
        session_id: line_session(&closing),
        event: UserEvent::Stop,
    };
    let stop = closing.then(vec![stop], MS);
    stop.time("A stop while the old link closes", |step| {
        let view = step.after.snapshot().expect("a session");
        view.lifecycle != SessionLifecycle::Running && !step.connects()
    });

    // The third lost check, the release and `Disconnected`, in one batch.
    let mut sim = support::Sim::active(mirrorbridge_contracts::CoordinateMode::Both);
    let signals = three_signals(&mut sim);
    let three = Step::new(&sim.state, signals, sim.now);
    three.time("Heartbeat, release and `Disconnected` at once", |step| {
        let (before, after) = step.control();
        before.next_start_us.is_none() && after.next_start_us.is_some()
    });
}

/// Two checks have failed, the third one runs, and so does a release. All three end badly.
fn three_signals(sim: &mut support::Sim) -> Vec<Event> {
    let failed = |request_id, began_us| ControlEvent::StateRead {
        request_id,
        began_us,
        result: Err(ErrorKind::Timeout.into()),
    };
    sim.auto.read_state = false;
    let mut id = 0;
    for round in 0..3 {
        let before = sim.log.iter().filter(|(_, e)| is_check(e)).count();
        while sim.log.iter().filter(|(_, e)| is_check(e)).count() == before {
            sim.run(MS);
        }
        id = sim.state_request();
        if round < 2 {
            let now = sim.now;
            sim.control(failed(id, now));
        }
    }
    sim.auto.release = false;
    sim.clear();
    sim.ui(mirrorbridge_orchestrator::UiEvent::DpiChanged(
        support::dpi(144),
    ));
    let (control_epoch, cleanup_id, attempt) = sim.release();
    let (sender, mut channel) = mirrorbridge_control::backend_events(sim.session, control_epoch);
    sender.send(
        mirrorbridge_contracts::BackendEventKind::Disconnected,
        sim.now,
    );
    let signals = [
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us: sim.now,
            result: Err(ErrorKind::Timeout.into()),
        },
        failed(id, sim.now),
        ControlEvent::Observed(Box::new(channel.read())),
    ];
    let to_event = |event| Event::Control {
        session_id: sim.session,
        control_epoch,
        event,
    };
    signals.into_iter().map(to_event).collect()
}

fn is_check(effect: &Effect) -> bool {
    matches!(effect, Effect::ReadState { .. })
}

/// A day in which both sides lose their connection every few minutes.
fn a_day() {
    const DAY: u64 = 24 * 3_600 * S;
    let lasts = |n: u64| 20 * S + (n * 7_919) % 600 * S;
    let tries = (0..500).map(|n| Try::lasts(lasts(n))).collect();
    let looks = (0..500).map(|n| Look::lasts(lasts(n + 250))).collect();
    let story = Story::new(tries, looks, DAY);
    let events: usize = story.tape.iter().map(|(_, events, _)| events.len()).sum();
    let replay = || {
        let mut state = story.first.clone();
        for (now, events, _) in &story.tape {
            state = reduce_batch(&state, events.clone(), *now).next;
        }
        state
    };
    let last = replay();
    let starts = |side| last.retry_status(side).expect("a session").automatic_starts;
    assert!(starts(Subsystem::Control) > 100 && starts(Subsystem::Stream) > 100);
    let mut whole = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        let state = replay();
        whole.push(started.elapsed().as_nanos() as f64);
        assert!(state == last, "a replay must give the same state");
    }
    let count = story.tape.len() as f64;
    print(
        "Replay of a day, for each transition",
        whole.iter().map(|all| all / count).collect(),
    );
    whole.sort_by(f64::total_cmp);
    println!();
    println!(
        "A day: {} transitions, {events} events, {} starts of control, {} of the stream, {:.0} ms.",
        story.tape.len(),
        starts(Subsystem::Control),
        starts(Subsystem::Stream),
        whole[whole.len() / 2] / 1e6
    );
}
