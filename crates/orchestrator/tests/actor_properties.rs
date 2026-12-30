//! Property tests of the actor: 100,000 random cases each, with a fixed seed.
//!
//! A case is up to 12 random steps of a user, a phone, a receiver and a clock around the
//! real actor (`World`). The judge reads what happened around the actor, and checks **all** rules in every case. The sixteen tests differ in what they send most, and
//! each one proves that it met what it is about.
//!
//! `proptest` shrinks a failure to a small case and stores its seed next to this file.
//! Commit that file together with the fix. `ACTOR_SEED` and `ACTOR_CASES` choose other seeds
//! and counts.

#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;
mod support;
#[path = "support/world.rs"]
mod world;

use std::cell::Cell;

use proptest::collection::vec;
use proptest::prelude::*;
use world::{step, Focus, News, Step, Tally, What, World};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B34;
const MAX_STEPS: usize = 12;

fn setting<T: std::str::FromStr>(name: &str, normal: T) -> T {
    std::env::var(name).map_or(normal, |value| {
        value.parse().ok().expect("a decimal number")
    })
}

fn play(steps: &[Step]) -> Result<(World, Tally), TestCaseError> {
    let mut world = World::new();
    world.play(steps);
    world.drain();
    match world.judge() {
        Ok(tally) => Ok((world, tally)),
        Err(error) => Err(TestCaseError::fail(format!("{error}\n{}", world.story()))),
    }
}

fn check(
    name: &str,
    focus: Focus,
    more: impl Fn(&[Step], &World) -> Result<(), TestCaseError>,
) -> Tally {
    let sum = Cell::new(Tally::default());
    runner::check(
        file!(),
        setting("ACTOR_SEED", SEED),
        name,
        setting("ACTOR_CASES", CASES),
        vec(step(focus), 1..=MAX_STEPS),
        |steps| {
            let (world, tally) = play(&steps)?;
            more(&steps, &world)?;
            sum.set(sum.get().add(tally));
            Ok(())
        },
    );
    println!("  {:?}", sum.get());
    sum.get()
}

/// Something is met often enough that the property means something. The number belongs to
/// 100,000 cases. Fewer cases scatter more, so half of their share is enough.
fn often(times: u64, least: u64) {
    let cases = setting("ACTOR_CASES", CASES);
    let share = least * u64::from(cases) / u64::from(CASES);
    let least = if cases < CASES { share / 2 } else { share };
    assert!(times >= least, "{times} times, and not {least}");
}

fn nothing(_: &[Step], _: &World) -> Result<(), TestCaseError> {
    Ok(())
}

/// Calls overlap only if something else is wanted while a call runs.
#[test]
fn p1_at_most_one_call_with_a_side_effect() {
    let focus = Focus {
        hidden: 6,
        stuck: 3,
        ..Focus::ALL
    };
    let tally = check("P1", focus, nothing);
    often(tally.executed, 50_000);
    often(tally.releases, 50_000);
    often(tally.closings_while_running, 2_000);
}

#[test]
fn p2_a_command_is_executed_once_at_most() {
    let focus = Focus {
        commands: 16,
        bursts: 0,
        hidden: 6,
        ..Focus::ALL
    };
    let tally = check("P2", focus, nothing);
    often(tally.executed, 80_000);
}

#[test]
fn p3_nothing_is_sent_after_an_unknown_command() {
    let focus = Focus {
        commands: 12,
        stuck: 6,
        stops: false,
        ..Focus::ALL
    };
    let tally = check("P3", focus, nothing);
    often(tally.unknown, 10_000);
}

/// The news are hidden in the moment in which the command ends.
#[test]
fn p4_a_finished_command_keeps_the_word_of_the_backend() {
    let focus = Focus {
        commands: 12,
        bursts: 0,
        hidden: 12,
        ..Focus::ALL
    };
    let tally = check("P4", focus, nothing);
    often(tally.answered, 50_000);
    often(tally.closings_while_running, 2_000);
}

#[test]
fn p5_a_dropped_future_is_unknown() {
    let focus = Focus {
        commands: 12,
        stuck: 8,
        hidden: 8,
        ..Focus::ALL
    };
    let tally = check("P5", focus, nothing);
    often(tally.dropped, 10_000);
    often(tally.not_sent, 300);
}

#[test]
fn p6_a_later_reason_never_extends_the_grace_time() {
    let focus = Focus {
        commands: 16,
        bursts: 0,
        news: 8,
        stuck: 12,
        late: 0,
        ..Focus::ALL
    };
    let tally = check("P6", focus, nothing);
    often(tally.grace_ends, 1_000);
    often(tally.shortened, 500);
}

#[test]
fn p7_a_release_never_runs_next_to_a_command() {
    let focus = Focus {
        commands: 16,
        news: 8,
        stuck: 6,
        time: 12,
        ..Focus::ALL
    };
    let tally = check("P7", focus, nothing);
    often(tally.closings_while_running, 3_000);
    often(tally.releases, 50_000);
}

#[test]
fn p8_one_obligation_has_one_request() {
    let focus = Focus {
        news: 12,
        hidden: 4,
        time: 12,
        ..Focus::ALL
    };
    let tally = check("P8", focus, nothing);
    often(tally.cleanups, 50_000);
    often(tally.repeats, 100);
}

/// The same world without the old events does exactly the same.
#[test]
fn p9_old_results_change_nothing() {
    let focus = Focus {
        stale: 8,
        hidden: 0, // They count the places, and an old event adds some.
        late: 0,   // An old event wakes the actor too, so it can be less late.
        ..Focus::ALL
    };
    let met = Cell::new(0);
    let tally = check("P9", focus, |steps, world| {
        if !steps.contains(&Step::Stale) {
            return Ok(());
        }
        let mut other = World::new();
        other.ignores_stale = true;
        other.play(steps);
        other.drain();
        prop_assert_eq!(world.story(), other.story());
        met.set(met.get() + 1);
        Ok(())
    });
    often(met.get(), 50_000);
    often(tally.executed, 50_000);
}

/// Everything that arrives between two waits is one group. The order within it is turned
/// around, except for events that depend on each other.
#[test]
fn p10_the_order_within_a_batch_does_not_matter() {
    let met = Cell::new(0_u64);
    let crowded = Cell::new(0_u64);
    let news = || {
        // Each kind once. A phone without a link would report nothing more, and the second
        // of two equal events replaces the first.
        proptest::sample::subsequence(
            vec![
                News::Finish,
                News::Lock,
                News::Capabilities,
                News::Geometry,
                News::Dpi,
                News::Impaired,
                News::Lost,
                News::Stop,
            ],
            2..=5,
        )
    };
    runner::check(
        file!(),
        setting("ACTOR_SEED", SEED),
        "P10",
        setting("ACTOR_CASES", CASES),
        (
            proptest::sample::select(vec![What::Press, What::Tap, What::Long(700)]),
            news(),
            news(),
            any::<proptest::sample::Index>(),
            1..600_u64,
        ),
        |(what, first, second, turn, time)| {
            let run = |is_turned: bool| {
                let group = |news: &[News]| {
                    let mut group = news.to_vec();
                    if is_turned {
                        group.reverse();
                        let middle = turn.index(group.len());
                        group.rotate_left(middle);
                    }
                    group.into_iter().map(Step::News).collect::<Vec<_>>()
                };
                let mut steps = vec![Step::Manual(true), Step::Command(what)];
                steps.extend([Step::Wait(30 * support::MS), Step::Command(What::Tap)]);
                steps.extend(group(&first));
                steps.push(Step::Wait(time * support::MS));
                steps.extend(group(&second));
                play(&steps)
            };
            let ((a, tally), (b, _)) = (run(false)?, run(true)?);
            prop_assert_eq!(a.behavior(), b.behavior());
            prop_assert!(a.rig.state().same_core(&b.rig.state()));
            met.set(met.get() + tally.closings_while_running);
            crowded.set(crowded.get() + tally.crowded_batches);
            Ok(())
        },
    );
    often(met.get(), 100_000);
    println!("  {} running, {} crowded", met.get(), crowded.get());
    often(crowded.get(), 20_000);
}

#[test]
fn p11_no_command_starts_between_ready_events() {
    let focus = Focus {
        commands: 16,
        news: 12,
        hidden: 12,
        ..Focus::ALL
    };
    let tally = check("P11", focus, nothing);
    often(tally.closings_with_waiting, 20_000);
    often(tally.in_the_gap, 100);
}

#[test]
fn p12_every_command_has_one_end() {
    let focus = Focus {
        commands: 16,
        stuck: 6,
        hidden: 6,
        ..Focus::ALL
    };
    let tally = check("P12", focus, nothing);
    often(tally.executed, 100_000);
    often(tally.dropped, 5_000);
}

#[test]
fn p13_everything_stays_within_its_limit() {
    let focus = Focus {
        bursts: 8,
        news: 16,
        time: 3,
        ..Focus::ALL
    };
    let tally = check("P13", focus, nothing);
    often(tally.crowded_batches, 50_000);
    often(tally.refused, 100_000);
}

#[test]
fn p14_an_overflow_loses_no_release() {
    let focus = Focus {
        commands: 16,
        bursts: 10,
        recover: 4,
        ..Focus::ALL
    };
    let tally = check("P14", focus, nothing);
    often(tally.released, 50_000);
}

#[test]
fn p15_a_stop_ends_in_time() {
    let focus = Focus {
        news: 12,
        stuck: 8,
        late: 3,
        ..Focus::ALL
    };
    let tally = check("P15", focus, nothing);
    often(tally.stops, 10_000);
    often(tally.slow_stops, 2_000);
}

/// The same world twice, and the recorded input of the reducer without the actor.
#[test]
fn p16_the_same_input_and_time_replay_to_the_same_result() {
    let tally = check("P16", Focus::ALL, |steps, world| {
        let (again, _) = play(steps)?;
        prop_assert_eq!(world.story(), again.story());
        prop_assert!(world.rig.state() == again.rig.state());
        world.rig.check_replay();
        Ok(())
    });
    often(tally.executed, 50_000);
}

// --- Long runs ----------------------------------------------------------------------

/// What a long run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Run {
    tally: Tally,
    virtual_us: u64,
    processes: u32,
    longest_process_us: u64,
    trace: u64,
}

/// Plays all steps. After a doubt, the user repairs whatever they can. A new process begins only
/// if that does not end it. The judge reads the whole journal of every process.
fn long_run(name: &str, steps: Vec<Step>) -> Run {
    let mut run = Run {
        trace: 0xCBF2_9CE4_8422_2325,
        ..Run::default()
    };
    let mut world = World::new();
    let mut start = world.rig.now();
    let mut close = |world: &mut World, start: u64| {
        world.drain();
        let tally = world.judge();
        let tally =
            tally.unwrap_or_else(|error| panic!("{name}: {error}\n{}", world.last_lines(60)));
        run.tally = run.tally.add(tally);
        run.processes += 1;
        let time = world.rig.now() - start;
        run.virtual_us += time;
        run.longest_process_us = run.longest_process_us.max(time);
        for byte in world.story().bytes() {
            run.trace = (run.trace ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
    };
    for step in steps {
        world.apply(step);
        if world.rig.state().doubt().is_some() {
            world.apply(Step::Recover);
        }
        if world.rig.state().doubt().is_some() {
            close(&mut world, start);
            world = World::new();
            start = world.rig.now();
        }
    }
    close(&mut world, start);
    run
}

/// Nothing in these steps leaves a doubt on purpose, so a process lives long.
fn calm(steps: Vec<Step>) -> Vec<Step> {
    let calm = steps.into_iter().map(|step| match step {
        Step::Command(What::Long(_)) => Step::Command(What::Tap),
        Step::Burst(count, What::Long(_)) => Step::Burst(count, What::Tap),
        // Dropping a command would leave one.
        Step::Hidden(places, _) => Step::Hidden(places, News::Finish),
        step => step,
    });
    calm.collect()
}

const CALM: Focus = Focus {
    stuck: 0,
    late: 0,
    recover: 4,
    ..Focus::ALL
};

/// 16 sequences of 20,000 steps, half of them without a planned doubt.
#[test]
fn long_sequences_stay_correct_and_bounded() {
    let runs = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4_u64)
            .map(|thread| {
                scope.spawn(move || {
                    let runs = (0..4_u64).map(|index| {
                        let seed = SEED + 4 * thread + index;
                        let steps = if index % 2 == 0 {
                            runner::sample(seed, 20_000, &step(Focus::ALL))
                        } else {
                            calm(runner::sample(seed, 20_000, &step(CALM)))
                        };
                        long_run(&format!("seed {seed:#x}"), steps)
                    });
                    runs.collect::<Vec<_>>()
                })
            })
            .collect();
        let runs = threads.into_iter();
        let runs = runs.flat_map(|thread| thread.join().expect("no panic"));
        runs.collect::<Vec<_>>()
    });
    for run in &runs {
        println!(
            "{} processes, {} s, longest {} s, {:?}",
            run.processes,
            run.virtual_us / 1_000_000,
            run.longest_process_us / 1_000_000,
            run.tally
        );
    }
    assert_eq!(runs.len(), 16);
    let sum = |value: fn(&Run) -> u64| runs.iter().map(value).sum::<u64>();
    assert!(sum(|run| run.tally.executed) > 20_000);
    assert!(sum(|run| run.tally.dropped) > 400);
    let longest = runs.iter().map(|run| run.longest_process_us).max();
    assert!(longest > Some(600_000 * support::MS), "{longest:?}");
}

/// More than one hour of virtual time with every kind of fault, twice. The hash is the same
/// on Linux and Windows. A change of the actor, the reducer or the generator may change it
/// on purpose.
#[test]
fn an_hour_of_faults_replays_to_the_same_trace() {
    let play = || long_run("replay", runner::sample(SEED, 12_000, &step(Focus::ALL)));
    let (first, second) = std::thread::scope(|scope| {
        let other = scope.spawn(play);
        (play(), other.join().expect("no panic"))
    });
    println!("{first:?}, {:#x}", first.trace);
    assert_eq!(first, second);
    assert!(first.virtual_us >= 3_600_000 * support::MS);
    assert_eq!(first.trace, 0x8153_CCAD_5A11_FC3D, "{:#x}", first.trace);
}
