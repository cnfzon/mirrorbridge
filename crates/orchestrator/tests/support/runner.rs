//! Runs a property with a fixed seed and an exact number of cases.
#![allow(dead_code)] // Each test binary uses only a part.

use std::cell::Cell;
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
