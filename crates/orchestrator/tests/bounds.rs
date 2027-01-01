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
    next_deadline, reduce, reduce_batch, ControlEvent, Effect, Event, GeometryReading, PartState,
    PipelineHealth, PipelineReport, ReadRefusal, Report, State, StateReading, StreamEvent,
    Subsystem, UserEvent, MAX_BATCH_EFFECTS, MAX_BATCH_EVENTS, MAX_EFFECTS, MAX_QUEUED,
};
use proptest::prelude::*;
use random::{any_step, mode, step, Step, World};
use runner::check;
use support::{other_target, tap, target, Auto, Sim, E1_ON_REQUEST, ERROR_KINDS, MS};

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
    let most_more = Cell::new(0);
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
            let alone = pool.iter().map(|event| {
                let event = std::slice::from_ref(event);
                effects(&sim.state, event, now).len()
            });
            let more = best.saturating_sub(alone.max().unwrap_or(0));
            most.set(most.get().max(best));
            most_more.set(most_more.get().max(more));
            prop_assert!(best <= MAX_BATCH_EFFECTS);
            Ok(())
        },
    );
    println!("most effects: {}, {} more", most.get(), most_more.get());
    // Repeated choices of a target made up to 21 effects, until only the last one connected.
    assert!(most_more.get() >= 3, "a batch does more than its events");
}

/// Every choice but the last one is history when the batch ends. Each of them would be a link
/// that opens only to be closed.
#[test]
fn only_the_last_choice_of_a_batch_connects() {
    for others in [0, 1, 6] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.auto = Auto::NONE;
        // The first time the old backend has to release first, and the second time it does not.
        for is_connected in [true, false] {
            let (last, first) = if is_connected {
                (other_target(), target())
            } else {
                (target(), other_target())
            };
            let choices = (0..2 * others + 1).map(|i| if i % 2 == 0 { last } else { first });
            let events = choices.map(|target| Event::User {
                session_id: sim.session,
                event: UserEvent::SelectControl(target),
            });
            let events = events.collect();
            sim.clear();
            sim.send_batch(events);
            if is_connected {
                let (epoch, cleanup_id, attempt) = sim.release();
                sim.finish_cleanup(epoch, cleanup_id, attempt, Ok(()));
            }
            assert_eq!(sim.connects(), 0, "{others}: the old link closes first");
            sim.control(ControlEvent::Disconnected);
            let connects = sim.log.iter().filter_map(|(_, effect)| match effect {
                Effect::Connect { target, .. } => Some(*target),
                _ => None,
            });
            assert_eq!(connects.collect::<Vec<_>>(), [last], "{others}");
        }
    }
}

/// One kind of effect, and how many of them one batch of the actor can cause. The design
/// record says why. Every reason needs the same rule: nothing in a batch can answer a request
/// that the same batch makes.
type Limit = (&'static str, usize, fn(&Effect) -> bool);

const LIMITS: [Limit; 18] = [
    ("DropCommand", 1, |e| matches!(e, Effect::DropCommand(_))),
    ("Release", 3, |e| matches!(e, Effect::Release { .. })),
    ("Disconnect", 3, |e| matches!(e, Effect::Disconnect { .. })),
    ("StopReceiver", 2, |e| {
        matches!(e, Effect::StopReceiver { .. })
    }),
    ("StartReceiver", 2, |e| {
        matches!(e, Effect::StartReceiver { .. })
    }),
    ("RebuildDecoder", 1, |e| {
        matches!(e, Effect::RebuildDecoder { .. })
    }),
    ("RebuildRenderer", 1, |e| {
        matches!(e, Effect::RebuildRenderer { .. })
    }),
    ("SendProbe", 3, |e| matches!(e, Effect::SendProbe { .. })),
    ("Connect", 2, |e| matches!(e, Effect::Connect { .. })),
    // One that is due or the first request of a turn, one after each of the two answers of a
    // check, and one after the snapshot of the channel.
    ("ReadState", 4, |e| matches!(e, Effect::ReadState { .. })),
    ("ReadGeometry or PresentGeometry", 4, |e| {
        matches!(e, Effect::ReadGeometry { .. } | Effect::PresentGeometry(_))
    }),
    ("Dispatch", 1, |e| matches!(e, Effect::Dispatch(_))),
    ("UnknownResult", 1, |e| {
        *e == Effect::Report(Report::UnknownResult)
    }),
    ("DeviceLocked", 3, |e| {
        *e == Effect::Report(Report::DeviceLocked)
    }),
    ("InternalDefect", 2, |e| {
        *e == Effect::Report(Report::InternalDefect)
    }),
    ("ReleaseUnconfirmed", 2, |e| {
        *e == Effect::Report(Report::ReleaseUnconfirmed)
    }),
    ("GeometryMismatch", 1, |e| {
        *e == Effect::Report(Report::GeometryMismatch)
    }),
    ("GeometryDelayed", 1, |e| {
        *e == Effect::Report(Report::GeometryDelayed)
    }),
];

/// All that the inbox, the channel and the calls can hold at once, in every variant that
/// matters. Whatever has the same number excludes each other, or has only that many places.
fn choices(world: &Sim) -> Vec<(u8, Event)> {
    const ANSWER: u8 = 1;
    const CHANNEL: u8 = 2;
    const TARGET: u8 = 3;
    const AREA: u8 = 4;
    const SCALING: u8 = 5;
    const FREE: u8 = 0;
    let mut choices = Vec::new();
    let mut add = |place: u8, step: Step| {
        let mut other = World::around(world.clone());
        other.sim.auto = Auto::NONE;
        other.sim.history.clear();
        other.apply(step);
        choices.extend(other.sim.history.pop_front().map(|event| (place, event)));
    };
    for step in steps() {
        let place = match step {
            Step::Finish(_)
            | Step::Connected
            | Step::ConnectFailed(_)
            | Step::AnswerState(_)
            | Step::AnswerGeometry
            | Step::AnswerRelease(_)
            | Step::Disconnected => ANSWER,
            Step::Report(_) | Step::LoseEvents => CHANNEL,
            Step::Select { .. } => TARGET,
            Step::Area(_) => AREA,
            Step::Dpi(_) => SCALING,
            _ => FREE,
        };
        add(place, step);
    }
    for kind in ERROR_KINDS {
        add(ANSWER, Step::Fail(Delivery::BackendAcknowledged, kind));
        add(ANSWER, Step::Fail(Delivery::Unknown, kind));
        add(ANSWER, Step::AnswerRelease(Err(kind)));
        add(ANSWER, Step::ConnectFailed(kind));
        add(ANSWER, Step::AnswerState(Err(kind)));
    }
    add(CHANNEL, Step::Report(BackendEventKind::AuthorizationLost));
    add(CHANNEL, Step::Report(BackendEventKind::DeviceUnlocked));
    add(FREE, Step::InputLost);
    choices.extend(checks(world).into_iter().map(|event| (ANSWER, event)));
    // The next session, and all that can already be there for it.
    let session_id = world.session + 1;
    let control = Some(support::target());
    choices.push((
        FREE,
        Event::Start {
            session_id,
            control,
            retry_seed: 0x4D42_0B35,
        },
    ));
    for event in [
        UserEvent::Stop,
        UserEvent::SelectControl(support::other_target()),
        UserEvent::SelectControl(support::target()),
        UserEvent::RetryControl,
        UserEvent::Reauthorized,
    ] {
        choices.push((FREE, Event::User { session_id, event }));
    }
    choices.push((FREE, Event::InputLost { session_id }));
    let mut other = world.clone();
    other.auto = Auto::NONE;
    other.keep_history = 1;
    other.history.clear();
    other.submit(None, tap());
    choices.extend(other.history.pop_front().map(|event| (FREE, event)));
    // The probe that the executor was asked for before.
    let requested = world.log.iter().rev().find_map(|(_, effect)| match effect {
        Effect::SendProbe { probe_id, .. } => Some(*probe_id),
        _ => None,
    });
    for sent_us in [world.now, world.now.saturating_sub(MS)] {
        choices.extend(requested.map(|probe_id| {
            let event = Event::Stream {
                session_id: world.session,
                stream_epoch: world.stream_epoch(),
                event: StreamEvent::ProbeSent { probe_id, sent_us },
            };
            (FREE, event)
        }));
    }
    choices
}

/// What a health check or a barrier can say apart from "all is well" and an error: each part of
/// it, in the half and in the whole answer.
fn checks(world: &Sim) -> Vec<Event> {
    type Change = fn(&mut StateReading);
    const CHANGES: [Change; 7] = [
        |_| {},
        |reading| reading.health.device_locked = Some(true),
        |reading| reading.health.connected = false,
        |reading| reading.health.authenticated = false,
        |reading| reading.health.observed_us = 0,
        |reading| reading.capabilities.capability_revision += 1,
        |reading| reading.metrics = None,
    ];
    let mut found = Vec::new();
    let asked = world
        .log
        .iter()
        .rev()
        .find_map(|(at_us, effect)| match effect {
            Effect::ReadState { request_id, .. } => Some((*at_us, *request_id)),
            _ => None,
        });
    for change in CHANGES {
        let Some((began_us, request_id)) = asked else {
            break;
        };
        let mut reading = world.state_reading();
        change(&mut reading);
        found.push(ControlEvent::HealthChecked {
            request_id,
            began_us,
            health: reading.health,
            capability_revision: reading.capabilities.capability_revision,
        });
        found.push(ControlEvent::StateRead {
            request_id,
            began_us,
            result: Ok(Box::new(reading)),
        });
    }
    let asked = world.log.iter().rev().find_map(|(_, effect)| match effect {
        Effect::ReadGeometry { request_id, .. } => Some(*request_id),
        _ => None,
    });
    for kind in [ErrorKind::DeviceLocked, ErrorKind::TransportLost] {
        found.extend(asked.map(|request_id| ControlEvent::GeometryRead {
            request_id,
            reading: GeometryReading {
                refusal: Some(ReadRefusal {
                    failure: kind.into(),
                    began_us: 0,
                }),
                ..GeometryReading::default()
            },
        }));
    }
    let wrap = |event| Event::Control {
        session_id: world.session,
        control_epoch: world.control_epoch(),
        event,
    };
    found.into_iter().map(wrap).collect()
}

/// How many choices with this number one batch can have. See `PER_SESSION` in `inbox.rs` and
/// `MAX_ANSWERS` in `actor.rs`. The third answer, a receiver that started late, has no effects.
fn room(place: u8) -> usize {
    match place {
        0 => usize::MAX,
        2 => 1,
        _ => 2,
    }
}

/// What random steps rarely reach.
#[derive(Debug, Clone, Copy)]
enum Scene {
    Any,
    /// A rebuild is due 500 ms later.
    BrokenDecoder,
    BrokenRenderer,
    /// The second reading of a barrier is missing, and it will not fit the picture.
    OtherShape,
}

impl Scene {
    fn set(self, world: &mut World) {
        let (decoder, renderer) = match self {
            Self::Any => return,
            Self::BrokenDecoder => (PartState::Failed, PartState::Working),
            Self::BrokenRenderer => (PartState::Working, PartState::Failed),
            Self::OtherShape => {
                world.recover();
                world.sim.metrics = Some(support::landscape());
                world.sim.auto.read_geometry = false;
                world.apply(Step::Area(Some(700)));
                world.sim.run(60 * MS);
                world.apply(Step::AnswerGeometry);
                return world.sim.run(10 * MS);
            }
        };
        let report = PipelineReport {
            decoder,
            renderer,
            ..PipelineReport::default()
        };
        world.sim.stream(StreamEvent::PipelineReported(report));
        // The rebuild comes after 2,000 ms, and only while the connection lives.
        world.sim.run(1_500 * MS);
    }
}

/// The counts of the design record hold for each kind alone, and their sum is the limit
/// that is derived there. The search tries to break one kind at a time. It proves no bound,
/// and it reaches only some of them.
#[test]
fn no_kind_of_effect_exceeds_its_derived_bound() {
    let most: [Cell<usize>; LIMITS.len()] = std::array::from_fn(|_| Cell::new(0));
    let most_of_all = Cell::new(0);
    let case = (
        mode(),
        any::<bool>(),
        prop::collection::vec(any_step(), 0..25),
        prop::sample::select(vec![
            Scene::Any,
            Scene::Any,
            Scene::Any,
            Scene::BrokenDecoder,
            Scene::BrokenRenderer,
            Scene::OtherShape,
        ]),
        prop::sample::select(vec![0, 0, 1, 300 * MS, 600 * MS, 2_000 * MS, 60_000 * MS]),
        0..LIMITS.len(),
        prop::collection::vec(
            (any::<prop::sample::Index>(), any::<prop::sample::Index>()),
            120,
        ),
    );
    check(
        file!(),
        SEED,
        "B4 effects of each kind",
        cases(10_000),
        case,
        |(mode, on_request, steps, scene, late, goal, changes)| {
            let mut world = World::new(mode, true);
            if on_request {
                world.sim.support = E1_ON_REQUEST;
                for step in [Step::TransportClosed, Step::Wait(2_000 * MS), Step::Recover] {
                    world.apply(step);
                }
            }
            world.play(&steps);
            scene.set(&mut world);
            let sim = &world.sim;
            let choices = choices(sim);
            let now = sim.now + late;
            let judge = |batch: &[usize]| {
                let batch: Vec<Event> = batch.iter().map(|i| choices[*i].1.clone()).collect();
                let effects = effects(&sim.state, &batch, now);
                for ((name, limit, is_one), most) in LIMITS.iter().zip(&most) {
                    let count = effects.iter().filter(|effect| is_one(effect)).count();
                    prop_assert!(count <= *limit, "{name}: {count} in {batch:#?}");
                    most.set(most.get().max(count));
                }
                most_of_all.set(most_of_all.get().max(effects.len()));
                let count = effects.iter().filter(|e| LIMITS[goal].2(e)).count();
                Ok((count, effects.len()))
            };
            let mut batch: Vec<usize> = Vec::new();
            let mut best = judge(&batch)?;
            for (place, choice) in &changes {
                let mut other = batch.clone();
                let choice = choice.index(choices.len());
                if let Some(old) = other.iter().position(|i| *i == choice) {
                    other.remove(old);
                } else {
                    let kind = choices[choice].0;
                    let is_same = |i: &usize| choices[*i].0 == kind;
                    if other.iter().filter(|i| is_same(i)).count() >= room(kind) {
                        let old = other.iter().position(is_same).expect("counted");
                        other.remove(old);
                    }
                    other.insert(place.index(other.len() + 1), choice);
                }
                let count = judge(&other)?;
                if count >= best {
                    (batch, best) = (other, count);
                }
            }
            Ok(())
        },
    );
    for ((name, limit, _), most) in LIMITS.iter().zip(&most) {
        println!("  {name}: at most {limit}, found {}", most.get());
        assert!(most.get() > 0, "the search never met {name}");
    }
    let sum: usize = LIMITS.iter().map(|(_, limit, _)| limit).sum();
    println!("  sum {sum}, found {}", most_of_all.get());
    assert_eq!(sum, 37);
    assert!(sum <= MAX_BATCH_EFFECTS);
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
            // The attempts that were due start now, and their own deadlines end too.
            let mut state = late.next;
            let mut left = 0;
            while let Some(at_us) = next_deadline(&state) {
                state = reduce(&state, Event::Tick, at_us).next;
                left += 1;
                prop_assert!(left <= moments, "they do not end");
            }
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
