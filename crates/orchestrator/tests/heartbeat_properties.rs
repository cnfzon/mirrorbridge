//! Property tests of the heartbeat: 100,000 random cases each, with a fixed seed.
//!
//! A case is a mode, a kind of backend and up to 14 random steps around the real actor. Every
//! case is judged by **all** rules P1 to P15 of `support/pulse.rs`, and its input is replayed.
//! The tests differ in what they send most, and each one proves that it met its subject. P16
//! needs forged events that no backend can send, so it uses the reducer alone.
//!
//! `proptest` shrinks a failure and stores its seed next to this file. Commit that file with
//! the fix. `PULSE_SEED` and `PULSE_CASES` choose other seeds and counts.
//! A failure names the seed of its part.

#[path = "support/pulse.rs"]
mod pulse;
#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;
mod support;

use std::cell::Cell;

use mirrorbridge_contracts::{CoordinateMode, ErrorKind};
use mirrorbridge_orchestrator::{ControlEvent, Effect, Event, Subsystem};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use pulse::{step, Focus, Tally, World};
use support::{Sim, MS};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B40;
const MAX_STEPS: usize = 14;
/// The cases of one property are split between this many threads, each with its own seed.
const PARTS: u32 = 4;

fn setting<T: std::str::FromStr>(name: &str, normal: T) -> T {
    std::env::var(name).map_or(normal, |value| {
        value.parse().ok().expect("a decimal number")
    })
}

fn check(name: &str, focus: Focus) -> Tally {
    let cases = setting("PULSE_CASES", CASES);
    let mut sum = Tally::default();
    std::thread::scope(|scope| {
        let part = |part| {
            let name = format!("{name}, part {part}");
            scope.spawn(move || check_part(&name, focus, cases.div_ceil(PARTS), part))
        };
        let parts: Vec<_> = (0..PARTS).map(part).collect();
        for part in parts {
            match part.join() {
                Ok(tally) => sum.add(&tally),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    println!("  {name}: {sum:?}");
    sum
}

fn check_part(name: &str, focus: Focus, cases: u32, part: u32) -> Tally {
    let sum = Cell::new(Tally::default());
    let mode = select(vec![
        CoordinateMode::Relative,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
        CoordinateMode::Both,
    ]);
    runner::check(
        file!(),
        setting("PULSE_SEED", SEED) + (u64::from(part) << 32),
        name,
        cases,
        (mode, any::<bool>(), vec(step(focus), 1..=MAX_STEPS)),
        |(mode, reports_events, steps)| {
            let mut world = World::new(mode, reports_events);
            world.play(&steps);
            world.rig.check();
            world.rig.check_replay(); // P14
            let tally = world.judge();
            let tally =
                tally.map_err(|e| TestCaseError::fail(format!("{e}\n{}", world.story())))?;
            let mut all = sum.get();
            all.add(&tally);
            sum.set(all);
            Ok(())
        },
    );
    sum.get()
}

/// The number belongs to 100,000 cases. Fewer cases scatter more.
fn often(times: u64, least: u64) {
    let cases = setting("PULSE_CASES", CASES);
    let share = least * u64::from(cases) / u64::from(CASES);
    let least = if cases < CASES { share / 2 } else { share };
    assert!(times >= least, "{times} times, and not {least}");
}

/// P1, P4, P5, P11 and P12: commands and checks want the same backend.
#[test]
fn p1_p4_p5_p11_p12_checks_and_commands_share_one_backend() {
    let tally = check(
        "P1, P4, P5, P11, P12",
        Focus {
            waits: 4,
            commands: 5,
            streams: 5,
            costs: 4,
            failures: 2,
            changes: 1,
            ..Focus::NONE
        },
    );
    often(tally.interrupted, 50_000);
    often(tally.overdue, 5_000);
    often(tally.interruptions_after_failure, 1_000);
    often(tally.commands_after_failure, 10_000);
    often(tally.releases_instead, 1_000);
}

/// P2, P3, P8 and P9: health and metrics fail, and nothing else happens.
#[test]
fn p2_p3_p8_p9_only_health_counts_and_old_metrics_are_never_used() {
    let tally = check(
        "P2, P3, P8, P9",
        Focus {
            waits: 10,
            commands: 4,
            costs: 2,
            failures: 5,
            metrics: 6,
            recover: 2,
            ..Focus::NONE
        },
    );
    often(tally.failed, 50_000);
    often(tally.third_failures, 5_000);
    often(tally.good, 100_000);
    often(tally.metrics_lost, 10_000);
    often(tally.metrics_returned, 20_000);
    often(tally.aimed, 20_000);
}

/// P6, P7 and P10: reports, events and the user contradict each other.
#[test]
fn p6_p7_p10_bad_news_count_and_good_ones_have_to_be_newer() {
    let tally = check(
        "P6, P7, P10",
        Focus {
            waits: 6,
            commands: 4,
            costs: 5,
            metrics: 2,
            reports: 4,
            news: 4,
            during: 5,
            ends: 1,
            recover: 2,
            ..Focus::NONE
        },
    );
    often(tally.locks_from_checks, 10_000);
    often(tally.half_locks, 5_000);
    often(tally.proofs, 50_000);
    often(tally.useless, 1_000);
    often(tally.untimely, 5_000);
    often(tally.revisions, 5_000);
}

/// P13 and P15: commands end in doubt, the process sleeps, and timers are late.
#[test]
fn p13_p15_nothing_ends_a_doubt_and_every_poll_ends() {
    let tally = check(
        "P13, P15",
        Focus {
            waits: 6,
            commands: 6,
            streams: 1,
            costs: 2,
            failures: 1,
            metrics: 1,
            news: 2,
            changes: 1,
            during: 1,
            cuts: 3,
            ends: 1,
            sleeps: 3,
            recover: 2,
            ..Focus::NONE
        },
    );
    often(tally.doubts, 5_000);
    often(tally.good_in_doubt, 10_000);
}

// --- P16 --------------------------------------------------------------------------------

/// Whose answer the forged one claims to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    OtherSession,
    OldConnection,
    NextConnection,
    /// A check of this connection that has an answer already.
    AnsweredCheck,
    /// A check that nobody asked for yet.
    FutureCheck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Forged {
    Good,
    OtherMetrics,
    Locked,
    Unlocked,
    Disconnected,
    Error(ErrorKind),
    HalfLocked,
    HalfDisconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Wait(u64),
    /// Whether checks are answered from now on.
    Answers(bool),
    Fails,
    Lock(bool),
    Forge(Owner, Forged),
}

fn turn() -> impl Strategy<Value = Turn> {
    let waits = vec![1, 100 * MS, 999 * MS, 1_000 * MS, 1_500 * MS, 3_000 * MS];
    let owner = select(vec![
        Owner::OtherSession,
        Owner::OldConnection,
        Owner::NextConnection,
        Owner::AnsweredCheck,
        Owner::FutureCheck,
    ]);
    let forged = select(vec![
        Forged::Good,
        Forged::OtherMetrics,
        Forged::Locked,
        Forged::Unlocked,
        Forged::Disconnected,
        Forged::Error(ErrorKind::Transient),
        Forged::Error(ErrorKind::TransportLost),
        Forged::Error(ErrorKind::DeviceLocked),
        Forged::Error(ErrorKind::AuthExpired),
        Forged::HalfLocked,
        Forged::HalfDisconnected,
    ]);
    prop_oneof![
        3 => select(waits).prop_map(Turn::Wait),
        1 => any::<bool>().prop_map(Turn::Answers),
        1 => Just(Turn::Fails),
        1 => any::<bool>().prop_map(Turn::Lock),
        7 => (owner, forged).prop_map(|(owner, forged)| Turn::Forge(owner, forged)),
    ]
}

/// The request of the last check, if the state still waits for its answer.
fn open_check(sim: &Sim) -> Option<(u64, u64)> {
    let mut asked = sim.log.iter().rev();
    asked.find_map(|(at, effect)| match effect {
        Effect::ReadState { request_id, .. } => Some((*request_id, *at)),
        _ => None,
    })
}

fn forge(sim: &Sim, owner: Owner, forged: Forged, answered: Option<u64>) -> Option<Event> {
    let own = sim.control_epoch();
    let (session_id, control_epoch) = match owner {
        Owner::OtherSession => (sim.session + 1, own),
        Owner::OldConnection => (sim.session, own.checked_sub(1)?),
        Owner::NextConnection => (sim.session, own + 1),
        Owner::AnsweredCheck | Owner::FutureCheck => (sim.session, own),
    };
    let request_id = match owner {
        Owner::AnsweredCheck => answered?,
        Owner::FutureCheck => u64::MAX,
        _ => open_check(sim)?.0,
    };
    let mut reading = sim.state_reading();
    let mut error = None;
    match forged {
        Forged::Good => {}
        Forged::OtherMetrics => reading.metrics = Some(support::landscape()),
        Forged::Locked | Forged::HalfLocked => reading.health.device_locked = Some(true),
        Forged::Unlocked => reading.health.device_locked = Some(false),
        Forged::Disconnected | Forged::HalfDisconnected => reading.health.connected = false,
        Forged::Error(kind) => error = Some(kind),
    }
    // That the phone is locked counts from every check of this connection, also a second time.
    // It only closes input, and a newer check may not be able to tell (ADR-0003).
    let says_locked = match error {
        Some(kind) => kind == ErrorKind::DeviceLocked,
        None => reading.health.device_locked == Some(true),
    };
    if says_locked && owner == Owner::AnsweredCheck {
        return None;
    }
    let began_us = sim.now;
    let event = match forged {
        Forged::HalfLocked | Forged::HalfDisconnected => ControlEvent::HealthChecked {
            request_id,
            began_us,
            health: reading.health,
            capability_revision: reading.capabilities.capability_revision,
        },
        _ => ControlEvent::StateRead {
            request_id,
            began_us,
            result: error.map_or_else(|| Ok(Box::new(reading)), |kind| Err(kind.into())),
        },
    };
    Some(Event::Control {
        session_id,
        control_epoch,
        event,
    })
}

/// Two equal sessions, and only one of them hears the forged answers. They stay equal.
#[test]
fn p16_only_the_check_that_was_asked_for_can_answer() {
    let forgeries = Cell::new(0_u64);
    let answers = Cell::new(0_u64);
    let mode = select(vec![CoordinateMode::Relative, CoordinateMode::Both]);
    runner::check(
        file!(),
        setting("PULSE_SEED", SEED),
        "P16",
        setting("PULSE_CASES", CASES),
        (mode, vec(turn(), 1..=20)),
        |(mode, turns)| {
            let mut plain = Sim::active(mode);
            let mut answered = open_check(&plain).map(|(id, _)| id);
            let mut attacked = plain.clone();
            for turn in turns {
                if let Turn::Forge(owner, forged) = turn {
                    if let Some(event) = forge(&plain, owner, forged, answered) {
                        attacked.send(event);
                        plain.send(Event::Tick);
                        forgeries.set(forgeries.get() + 1);
                    }
                } else {
                    for sim in [&mut plain, &mut attacked] {
                        match turn {
                            Turn::Wait(time) => sim.wait(time),
                            Turn::Answers(is_answered) => sim.auto.read_state = is_answered,
                            Turn::Lock(is_locked) => sim.locked = Some(is_locked),
                            Turn::Fails if !sim.auto.read_state => {
                                if let Some((request_id, began_us)) = open_check(sim) {
                                    sim.control(ControlEvent::StateRead {
                                        request_id,
                                        began_us,
                                        result: Err(ErrorKind::Transient.into()),
                                    });
                                    answered = Some(request_id);
                                    answers.set(answers.get() + 1);
                                }
                            }
                            Turn::Fails | Turn::Forge(..) => {}
                        }
                    }
                }
                let seen = |sim: &Sim| {
                    (
                        sim.state.snapshot().map(|view| view.control),
                        sim.causes(),
                        sim.state.failed_checks(),
                        sim.state.needed_attempt(Subsystem::Control),
                        sim.state.geometry_epoch(),
                        sim.log.clone(),
                    )
                };
                prop_assert_eq!(seen(&plain), seen(&attacked), "after {:?}", turn);
            }
            Ok(())
        },
    );
    println!("  {} forged, {} answered", forgeries.get(), answers.get());
    often(forgeries.get(), 500_000);
    often(answers.get(), 5_000);
}
