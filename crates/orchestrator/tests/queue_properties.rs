//! Property tests of the command queue: 100,000 random cases each, with a fixed seed.
//!
//! A case is a random receiver, backend rate and coordinate mode, and up to 16 random
//! steps of a user, a phone, a network and a backend. `Desk` judges **every** transition
//! of every case against the rules P1 to P11, from its own books. The twelve tests
//! differ in what they send most, and each one proves that it met what it is about.
//! `docs/phase-1b3-s2-design.md` describes the generator and the judge.
//!
//! `proptest` shrinks a failure to a small case and stores its seed next to this file.
//! Commit that file together with the fix. `QUEUE_SEED` and `QUEUE_CASES` choose other
//! seeds and counts.

#[path = "support/desk.rs"]
mod desk;
#[path = "support/runner.rs"]
mod runner;
#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use desk::{step, Desk, Fault, Focus, Odd, Step, Tally, What, RATES, RECEIVERS};
use mirrorbridge_contracts::CoordinateMode;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use support::MS;

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B32;
const MAX_STEPS: usize = 16;

const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Both,
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
];

/// Mode, receiver and rate, as indices.
type Place = (usize, usize, usize);
type Case = (Place, Vec<Step>);

fn setting<T: std::str::FromStr>(name: &str, normal: T) -> T {
    std::env::var(name).map_or(normal, |value| {
        value.parse().ok().expect("a decimal number")
    })
}

fn place() -> impl Strategy<Value = Place> {
    (
        select(vec![0, 0, 0, 1, 2]),
        select(vec![0, 0, 1, 2, 3]),
        // Mostly the normal rate.
        prop_oneof![2 => Just(6), 1 => 0..RATES.len()],
    )
}

thread_local! {
    /// The start of a session is the same for every case of a place.
    static OPENED: RefCell<BTreeMap<Place, Desk>> = const { RefCell::new(BTreeMap::new()) };
}

fn open((mode, receiver, rate): Place) -> Desk {
    OPENED.with_borrow_mut(|opened| {
        opened
            .entry((mode, receiver, rate))
            .or_insert_with(|| Desk::new(MODES[mode], RECEIVERS[receiver], RATES[rate]))
            .clone()
    })
}

fn add(a: Tally, b: Tally) -> Tally {
    Tally {
        submitted: a.submitted.saturating_add(b.submitted),
        sent: a.sent.saturating_add(b.sent),
        longest_queue: a.longest_queue.max(b.longest_queue),
        refused_full: a.refused_full.saturating_add(b.refused_full),
        evicted: a.evicted.saturating_add(b.evicted),
        expired: a.expired.saturating_add(b.expired),
        sums: a.sums.saturating_add(b.sums),
        scroll_sums: a.scroll_sums.saturating_add(b.scroll_sums),
        newest: a.newest.saturating_add(b.newest),
        closed_with_waiting: a.closed_with_waiting.saturating_add(b.closed_with_waiting),
        ends_lost: a.ends_lost.saturating_add(b.ends_lost),
        ups_after_moves: a.ups_after_moves.saturating_add(b.ups_after_moves),
        waited_for_probe: a.waited_for_probe.saturating_add(b.waited_for_probe),
        no_evidence: a.no_evidence.saturating_add(b.no_evidence),
        at_full_rate: a.at_full_rate.saturating_add(b.at_full_rate),
        overtook: a.overtook.saturating_add(b.overtook),
        misses: a.misses.saturating_add(b.misses),
        cleanups: a.cleanups.saturating_add(b.cleanups),
        lost_modifiers: a.lost_modifiers.saturating_add(b.lost_modifiers),
        timeouts: a.timeouts.saturating_add(b.timeouts),
        grace_ends: a.grace_ends.saturating_add(b.grace_ends),
        urgent: a.urgent.saturating_add(b.urgent),
    }
}

fn case(focus: Focus) -> impl Strategy<Value = Case> {
    (place(), vec(step(focus), 1..=MAX_STEPS))
}

/// Plays random cases. The judge works after every step.
fn check(name: &str, focus: Focus) -> Tally {
    let sum = Cell::new(Tally::default());
    runner::check(
        file!(),
        setting("QUEUE_SEED", SEED),
        name,
        setting("QUEUE_CASES", CASES),
        case(focus),
        |(place, steps)| {
            let mut desk = open(place);
            if let Err(error) = desk.play(&steps) {
                let history = desk.history();
                return Err(TestCaseError::fail(format!("{error}\n{history}")));
            }
            sum.set(add(sum.get(), desk.tally));
            Ok(())
        },
    );
    let sum = sum.get();
    println!("  {sum:?}");
    sum
}

/// Something is met often enough that the property means something. The number belongs
/// to 100,000 cases.
fn often(times: u32, least: u32) {
    let cases = setting("QUEUE_CASES", CASES);
    assert!(u64::from(times) * u64::from(CASES) >= u64::from(least) * u64::from(cases));
}

/// P1. At most 64 commands and 64 KiB wait.
#[test]
fn p1_the_queue_stays_within_its_limits() {
    let tally = check(
        "P1",
        Focus {
            taps: 12,
            texts: 4,
            bursts: 12,
            slow_backend: 4,
            ..Focus::ALL
        },
    );
    assert_eq!(tally.longest_queue, 64);
    often(tally.refused_full, 1_000);
    often(tally.evicted, 50);
}

/// P2. Nothing is sent at or after its deadline.
#[test]
fn p2_no_expired_command_is_sent() {
    let tally = check(
        "P2",
        Focus {
            odd: 8,
            slow_backend: 4,
            ..Focus::ALL
        },
    );
    often(tally.expired, 10_000);
    often(tally.sent, 100_000);
}

/// P3. Nothing from before a closure or with old numbers is sent.
#[test]
fn p3_nothing_survives_a_closure() {
    let tally = check(
        "P3",
        Focus {
            faults: 4,
            odd: 4,
            slow_backend: 3,
            ..Focus::ALL
        },
    );
    often(tally.closed_with_waiting, 1_000);
    often(tally.sent, 50_000);
}

/// P4. Only neighbors with the same origin and meaning are merged.
#[test]
fn p4_nothing_is_merged_across_a_border() {
    let tally = check(
        "P4",
        Focus {
            free: 8,
            drags: 10,
            touches: 10,
            slow_backend: 3,
            ..Focus::ALL
        },
    );
    often(tally.sums, 10_000);
    often(tally.newest, 1_000);
    often(tally.scroll_sums, 1_000);
}

/// P5. A relative movement is the exact sum of its parts.
#[test]
fn p5_no_relative_movement_is_lost_in_a_sum() {
    let tally = check(
        "P5",
        Focus {
            free: 16,
            drags: 12,
            taps: 1,
            touches: 1,
            wheels: 1,
            ..Focus::ALL
        },
    );
    often(tally.sums, 50_000);
}

/// P6. The last position arrives before a finger or button goes up.
#[test]
fn p6_an_end_comes_after_the_last_position() {
    let tally = check(
        "P6",
        Focus {
            touches: 16,
            drags: 12,
            free: 1,
            wheels: 1,
            slow_backend: 3,
            ..Focus::ALL
        },
    );
    often(tally.newest, 10_000);
    often(tally.ups_after_moves, 10_000);
}

/// P7. A merged scroll keeps its sum, direction and position.
#[test]
fn p7_a_merged_scroll_means_the_same() {
    let tally = check(
        "P7",
        Focus {
            wheels: 24,
            free: 1,
            touches: 1,
            drags: 1,
            ..Focus::ALL
        },
    );
    often(tally.scroll_sums, 30_000);
}

/// P8. Every command has one result, and goes out at most once, in order.
#[test]
fn p8_every_command_has_one_result() {
    let tally = check(
        "P8",
        Focus {
            faults: 2,
            odd: 6,
            slow_backend: 3,
            ..Focus::ALL
        },
    );
    often(tally.submitted, 500_000);
}

/// P9. A command that waits for a probe keeps its deadline.
#[test]
fn p9_a_wait_for_evidence_moves_no_deadline() {
    let tally = check(
        "P9",
        Focus {
            taps: 12,
            probes: 8,
            ..Focus::ALL
        },
    );
    often(tally.waited_for_probe, 5_000);
    often(tally.expired, 1_000);
}

/// P10. Whatever stays pressed on the phone is released.
#[test]
fn p10_no_lost_end_leaves_something_pressed() {
    let tally = check(
        "P10",
        Focus {
            drags: 12,
            touches: 8,
            keys: 8,
            bursts: 8,
            odd: 6,
            slow_backend: 4,
            ..Focus::ALL
        },
    );
    often(tally.ends_lost, 5_000);
}

/// P11. No window of time has more dispatches than the rate allows.
#[test]
fn p11_the_rate_holds_in_every_window() {
    let tally = check(
        "P11",
        Focus {
            taps: 12,
            bursts: 8,
            ..Focus::ALL
        },
    );
    often(tally.at_full_rate, 10_000);
}

/// P12. The same events at the same times give the same results, effects and states.
/// A program that looks more often sees the same commands go out.
#[test]
fn p12_the_same_events_give_the_same_trace() {
    let sent = Cell::new(0_u32);
    runner::check(
        file!(),
        setting("QUEUE_SEED", SEED),
        "P12",
        setting("QUEUE_CASES", CASES),
        (case(Focus::ALL), 100..20 * MS),
        |((place, steps), looks_every)| {
            let (mut first, mut second) = (open(place), open(place));
            first.play(&steps)?;
            second.play(&steps)?;
            // This one looks at the clock although nothing is due.
            let mut third = open(place);
            third.looks_every = Some(looks_every);
            third.play(&steps)?;
            prop_assert_eq!(&first.model.sim.sent, &third.model.sim.sent);
            prop_assert_eq!(&first.model.sim.results, &third.model.sim.results);
            let (a, b) = (&first.model.sim, &second.model.sim);
            prop_assert_eq!(&a.state, &b.state);
            prop_assert_eq!(&a.results, &b.results);
            prop_assert_eq!(&a.sent, &b.sent);
            prop_assert_eq!(&a.log, &b.log);
            sent.set(sent.get().saturating_add(first.tally.sent));
            Ok(())
        },
    );
    often(sent.get(), 100_000);
}

// --- Long runs ----------------------------------------------------------------------

/// 16 sequences of 20,000 steps. The judge works after every step, and nothing grows.
#[test]
fn long_sequences_stay_correct_and_bounded() {
    let mut sum = Tally::default();
    let mut time = 0;
    for seed in 0..16_u64 {
        let place =
            [(0, 0, 6), (1, 1, 7), (2, 2, 4), (0, 3, 2)][usize::try_from(seed % 4).expect("small")];
        let steps = runner::sample(SEED + seed, 20_000, &step(Focus::ALL));
        let mut desk = open(place);
        let start = desk.model.now;
        for (index, step) in steps.into_iter().enumerate() {
            let result = desk.apply(step);
            if let Err(error) = result {
                let history = desk.history();
                panic!("seed {seed}, step {index}, {step:?}: {error}\n{history}");
            }
            if index % 50 == 0 {
                desk.tidy();
            }
            if desk.model.sim.state.doubt().is_some() {
                // Nothing ends a doubt before S6, so a new process begins.
                sum = add(sum, desk.tally);
                time += desk.model.now - start;
                desk = open(place);
            }
        }
        time += desk.model.now - start;
        sum = add(sum, desk.tally);
    }
    println!("{sum:?}, {} s of virtual time", time / (1_000 * MS));
    assert!(sum.sent > 20_000);
    assert!(sum.timeouts > 10 && sum.grace_ends > 10 && sum.urgent > 10);
}

/// More than one hour of virtual time, twice. The hash is the same on Linux and Windows.
/// A change of the reducer or of the generator may change it on purpose.
#[test]
fn an_hour_replays_to_the_same_trace() {
    let play = || {
        let mut desk = open((0, 0, 6));
        desk.trace = Some(0xCBF2_9CE4_8422_2325);
        let start = desk.model.now;
        let steps = runner::sample(SEED, 80_000, &step(Focus::ALL));
        // Nothing ends a doubt before S6, so this run has none.
        let steps = steps.into_iter().filter(|step| !leaves_doubt(*step));
        for (index, step) in steps.enumerate() {
            let result = desk.apply(step);
            result.unwrap_or_else(|error| panic!("step {index}, {step:?}: {error}"));
            if index % 50 == 0 {
                desk.tidy();
            }
        }
        (desk.model.now - start, desk.tally, desk.trace)
    };
    let first = play();
    assert_eq!(first, play());
    let (time, tally, trace) = first;
    println!("{} s, {tally:?}, {trace:#x?}", time / (1_000 * MS));
    assert!(time >= 3_600_000 * MS);
    assert_eq!(trace, Some(0xB3D4_F85E_5C31_8F0F), "{trace:#x?}");
}

fn leaves_doubt(step: Step) -> bool {
    matches!(
        step,
        Step::Finish(mirrorbridge_contracts::Delivery::Unknown)
    ) || matches!(
        step,
        Step::Fault(Fault::Disconnect | Fault::Select | Fault::Restart)
    )
}

/// A mouse with 1,000 Hz for one minute, with a fault about every second.
#[test]
fn a_fast_mouse_survives_every_fault() {
    let faults = [
        Fault::Lock,
        Fault::Dpi(144),
        Fault::Stall(1_500 * MS),
        Fault::Revise(2),
        Fault::Close,
        Fault::Cut,
        Fault::LoseAuthorization,
        Fault::Revise(6),
        Fault::Disconnect,
        Fault::Dpi(96),
        Fault::Select,
        Fault::Restart,
    ];
    let mut desk = open((0, 0, 6));
    for second in 0..60_usize {
        for count in 0..1_000 {
            let what = match count % 100 {
                50 => What::Tap,
                n if n % 2 == 0 => What::Free(n, -1),
                n => What::Free(-3, n),
            };
            let result = desk.submit(what, Odd::Fine).and_then(|()| desk.pass(MS));
            result.unwrap_or_else(|error| panic!("{second} s: {error}\n{}", desk.history()));
        }
        let fault = faults[second % faults.len()];
        for step in [Step::Fault(fault), Step::Recover] {
            let result = desk.apply(step);
            result.unwrap_or_else(|error| panic!("{second} s: {error}\n{}", desk.history()));
        }
        desk.tidy();
        assert!(
            desk.model.sim.is_open(),
            "{fault:?}: {:?}",
            desk.model.sim.causes()
        );
    }
    println!("{:?}", desk.tally);
    assert_eq!(desk.tally.submitted, 60_000);
    assert!(desk.tally.sums > 40_000 && desk.tally.sent > 4_500);
}
