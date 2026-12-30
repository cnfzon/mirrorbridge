//! Runs a property with a fixed seed and an exact number of cases.
#![allow(dead_code)] // Each test binary uses only a part.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::time::Instant;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{FileFailurePersistence, RngAlgorithm, RngSeed, TestRunner};

/// Runs exactly `cases` cases and prints the count, so that a log proves it.
pub fn check<S: Strategy>(
    source: &'static str,
    seed: u64,
    name: &str,
    cases: u32,
    strategy: S,
    test: impl Fn(S::Value) -> Result<(), TestCaseError>,
) where
    S::Value: Debug,
{
    let started = Instant::now(); // Only for the report, never for a result.
    let passed = Cell::new(0_u32);
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        source_file: Some(source),
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..ProptestConfig::default()
    });
    let result = runner.run(&strategy, |value| {
        test(value)?;
        passed.set(passed.get() + 1);
        Ok(())
    });
    if let Err(error) = result {
        panic!("{name}: {error}");
    }
    println!(
        "{name}: {} cases, seed {seed:#x}, {:.1} s",
        passed.get(),
        started.elapsed().as_secs_f64()
    );
    assert!(passed.get() >= cases);
}

/// How often something interesting happened. A property that never meets its own
/// condition would prove nothing.
pub struct Met(&'static str, Cell<u32>);

impl Met {
    pub const fn new(what: &'static str) -> Self {
        Self(what, Cell::new(0))
    }

    pub fn count(&self, met: bool) {
        self.1.set(self.1.get() + u32::from(met));
    }

    pub fn at_least(&self, times: u32) {
        println!("  {}: {} times", self.0, self.1.get());
        assert!(self.1.get() >= times, "{} is too rare", self.0);
    }
}

/// The first `count` values of a strategy for a seed.
pub fn sample<S: Strategy>(seed: u64, count: usize, strategy: &S) -> Vec<S::Value> {
    let mut runner = TestRunner::new(ProptestConfig {
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let value = |_| {
        let tree = strategy.new_tree(&mut runner);
        tree.expect("nothing is filtered out").current()
    };
    (0..count).map(value).collect()
}

// --- Four threads ---------------------------------------------------------------------

/// `RETRY_CASES` and `RETRY_SEED` change them.
const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B35;
/// The cases of one test are split between this many threads, each with its own seed.
const PARTS: u32 = 4;

fn setting<T: std::str::FromStr>(name: &str, default: T) -> T {
    let value = std::env::var(name).ok();
    value.map_or(default, |text| {
        let number = text.parse();
        number.unwrap_or_else(|_| panic!("{name} is a number"))
    })
}

/// How often the cases met what a property is about.
#[derive(Debug, Default)]
pub struct Counts(RefCell<BTreeMap<&'static str, u64>>);

impl Counts {
    pub fn count(&self, what: &'static str, met: bool) {
        *self.0.borrow_mut().entry(what).or_default() += u64::from(met);
    }
}

/// Runs the cases, and `extra` percent more or less, in four threads. Every condition has to be
/// met often enough, or the property would prove nothing.
pub fn check_in_parts<T: std::fmt::Debug, S: Strategy<Value = T>>(
    source: &'static str,
    name: &str,
    extra: i32,
    strategy: impl Fn() -> S + Sync,
    test: impl Fn(T, &Counts) -> Result<(), TestCaseError> + Sync,
    least: &[(&'static str, u64)],
) {
    let cases = setting("RETRY_CASES", CASES);
    let part = cases / 100 * extra.unsigned_abs();
    let runs = if extra < 0 {
        cases - part
    } else {
        cases + part
    };
    let seed = setting("RETRY_SEED", SEED);
    let mut sum = BTreeMap::new();
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..PARTS)
            .map(|part| {
                let (strategy, test) = (&strategy, &test);
                scope.spawn(move || {
                    let counts = Counts::default();
                    check(
                        source,
                        seed + (u64::from(part) << 32),
                        &format!("{name}, part {part}"),
                        runs.div_ceil(PARTS),
                        strategy(),
                        |case| test(case, &counts),
                    );
                    counts.0.into_inner()
                })
            })
            .collect();
        for part in parts {
            for (what, count) in part.join().expect("no panic") {
                *sum.entry(what).or_insert(0) += count;
            }
        }
    });
    for (what, count) in &sum {
        println!("  {what}: {count} times");
    }
    for (what, least) in least {
        let least = least * u64::from(cases) / u64::from(CASES);
        let least = if cases < CASES { least / 2 } else { least };
        let count = sum.get(what).copied().unwrap_or(0);
        assert!(count >= least, "{name}: {what} is too rare: {count}");
    }
}
