//! How much one call of `reduce_batch` can do. `docs/phase-1b3-s3-design.md` derives the
//! limits; this looks for a batch that breaks them.
//!
//! The search is adversarial. From a random state, it builds every event that fits, and it
//! keeps each change of the batch that gives more effects.

#[path = "support/random.rs"]
mod random;
#[path = "support/runner.rs"]
mod runner;
mod support;

use std::cell::Cell;

use mirrorbridge_contracts::{BackendEventKind, CoordinateMode, Delivery, ErrorKind};
use mirrorbridge_orchestrator::{
    next_deadline, reduce, reduce_batch, Effect, Event, PipelineHealth, State, Subsystem,
    MAX_BATCH_EFFECTS, MAX_BATCH_EVENTS, MAX_EFFECTS, MAX_QUEUED,
};
use proptest::prelude::*;
use random::{mode, step, Step, World};
use runner::check;
use support::{tap, Auto, Sim, MS};

const SEED: u64 = 0x4D42_0B34;

/// `BOUNDS_FACTOR` makes the search longer.
fn cases(count: u32) -> u32 {
    let factor = std::env::var("BOUNDS_FACTOR").ok();
    count * factor.and_then(|text| text.parse().ok()).unwrap_or(1)
}

/// Every kind of event, as often as the inbox and the actor can hold it.
fn steps() -> Vec<Step> {
    let mut steps = vec![
        Step::Finish(Delivery::Unknown),
        Step::Stop,
        Step::Report(BackendEventKind::DeviceLocked),
        Step::Report(BackendEventKind::Disconnected),
        Step::Report(BackendEventKind::GeometryChanged),
        Step::LoseEvents,
        Step::TransportClosed,
        Step::Fatal,
        Step::ReceiverStopped,
        Step::FramesMissing,
        Step::Sender { proof: true },
        Step::Sender { proof: false },
        Step::Pipeline(PipelineHealth::Impaired),
        Step::Pipeline(PipelineHealth::Healthy),
        Step::Periodic,
        Step::SendProbe,
        Step::Area(Some(500)),
        Step::Area(Some(900)),
        Step::Area(None),
        Step::Dpi(96),
        Step::Dpi(144),
        Step::Present(0),
        Step::Select { other: true },
        Step::Select { other: false },
        Step::Retry,
        Step::Reauthorize,
        Step::Confirm,
        Step::Attempt(Subsystem::Stream),
        Step::Attempt(Subsystem::Control),
        Step::Connected,
        Step::ConnectFailed(ErrorKind::Transient),
        Step::ConnectFailed(ErrorKind::InvalidArgument),
        Step::AnswerState(Ok(())),
        Step::AnswerState(Err(ErrorKind::DeviceLocked)),
        Step::AnswerGeometry,
        Step::AnswerRelease(Ok(())),
        Step::AnswerRelease(Err(ErrorKind::Timeout)),
        Step::Disconnected,
        Step::Records(true),
        Step::Records(false),
        Step::Versions(true),
        Step::Versions(false),
    ];
    for age in 0..4 {
        steps.push(Step::AnswerProbe(age));
        steps.push(Step::Frame);
        steps.push(Step::Turn);
    }
    steps
}

/// The events that these steps would send in this state, each for itself.
fn pool(world: &Sim) -> Vec<Event> {
    let mut events = Vec::new();
    for step in steps() {
        let mut other = World::around(world.clone());
        other.sim.auto = Auto::NONE;
        other.sim.history.clear();
        other.apply(step);
        events.extend(other.sim.history.pop_front());
    }
    events
}

fn effects(state: &State, batch: &[Event], now_us: u64) -> Vec<Effect> {
    reduce_batch(state, batch.iter().cloned(), now_us).effects
}

#[test]
fn no_batch_has_more_effects_than_the_limit() {
    let most = Cell::new(0);
    let case = (
        mode(),
        prop::collection::vec(step(), 0..25),
        prop::sample::select(vec![0, 0, 1, 300 * MS, 2_000 * MS, 60_000 * MS]),
        prop::collection::vec(
            (any::<prop::sample::Index>(), any::<prop::sample::Index>()),
            120,
        ),
    );
    check(
        file!(),
        SEED,
        "B1 effects",
        cases(1_000),
        case,
        |(mode, steps, late, changes)| {
            let mut world = World::new(mode, true);
            world.play(&steps);
            let sim = &world.sim;
            let pool = pool(sim);
            let now = sim.now + late;
            let mut batch = pool.clone();
            let mut best = effects(&sim.state, &batch, now).len();
            for (place, choice) in &changes {
                let mut other = batch.clone();
                let event = choice.get(&pool).clone();
                // Out, in, or into another order within its kind.
                if other.len() < MAX_BATCH_EVENTS && place.index(3) != 0 {
                    other.insert(place.index(other.len() + 1), event);
                } else if !other.is_empty() {
                    other.remove(place.index(other.len()));
                }
                let count = effects(&sim.state, &other, now).len();
                if count >= best {
                    (batch, best) = (other, count);
                }
            }
            if most.get() < best {
                most.set(best);
            }
            prop_assert!(best <= MAX_BATCH_EFFECTS);
            Ok(())
        },
    );
    println!("most effects: {}", most.get());
    assert!(most.get() > MAX_EFFECTS, "the search finds large batches");
}

/// The number of moments that one very late call can hold.
#[test]
fn the_deadlines_of_a_state_end_without_events() {
    let most = Cell::new(0);
    let case = (mode(), prop::collection::vec(step(), 0..25), any::<bool>());
    check(
        file!(),
        SEED,
        "B2 deadlines",
        cases(20_000),
        case,
        |(mode, steps, is_full)| {
            let mut world = World::new(mode, true);
            world.play(&steps);
            if is_full {
                for _ in 0..MAX_QUEUED {
                    world.sim.now += 1;
                    world.sim.submit(None, tap());
                }
            }
            let mut state = world.sim.state.clone();
            let (mut moments, mut sum) = (0, 0);
            while let Some(at_us) = next_deadline(&state) {
                let result = reduce(&state, Event::Tick, at_us);
                state = result.next;
                sum += result.effects.len();
                moments += 1;
                prop_assert!(moments <= 200, "they do not end");
            }
            // One late call does all of it at once.
            let late = reduce(
                &world.sim.state,
                Event::Tick,
                world.sim.now + 3_600_000 * MS,
            );
            prop_assert!(late.effects.len() <= MAX_EFFECTS);
            prop_assert!(late.effects.len() <= sum);
            prop_assert!(next_deadline(&late.next).is_none());
            if most.get() < moments {
                most.set(moments);
            }
            Ok(())
        },
    );
    println!("most moments: {}", most.get());
    assert!(
        most.get() > MAX_QUEUED,
        "every waiting command can expire alone"
    );
}

#[test]
fn a_healthy_session_uses_few_effects() {
    let sim = Sim::active(CoordinateMode::Both);
    assert!(effects(&sim.state, &pool(&sim), sim.now).len() <= MAX_BATCH_EFFECTS);
}

/// The inbox keeps more health reports than anything else of the stream. The count in the
/// design record needs to know what one of them can cause.
#[test]
fn a_health_report_causes_few_effects() {
    let most = Cell::new(0);
    let case = (mode(), prop::collection::vec(step(), 0..25), step());
    check(
        file!(),
        SEED,
        "B3 health",
        cases(20_000),
        case,
        |(mode, steps, last)| {
            let mut world = World::new(mode, true);
            world.play(&steps);
            for health in [
                PipelineHealth::Healthy,
                PipelineHealth::Impaired,
                PipelineHealth::Unknown,
            ] {
                let mut other = World::around(world.sim.clone());
                other.sim.auto = Auto::NONE;
                other.apply(last);
                let state = reduce(&other.sim.state, Event::Tick, other.sim.now).next;
                other.sim.history.clear();
                other.apply(Step::Pipeline(health));
                let Some(event) = other.sim.history.pop_front() else {
                    continue;
                };
                let count = reduce(&state, event, other.sim.now).effects.len();
                most.set(most.get().max(count));
                prop_assert!(count <= 1, "{health:?}: {count}");
            }
            Ok(())
        },
    );
    println!("most effects of a health report: {}", most.get());
}
