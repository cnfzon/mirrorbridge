//! Property tests: 100,000 random cases each, with a fixed seed.
//!
//! `proptest` shrinks a failure to a small case and stores its seed next to this
//! file. Commit that file together with the fix.

use std::cell::Cell;

use mirrorbridge_contracts::{NormalizedPoint, Rotation};
use mirrorbridge_coord::{
    aspect_fit, forward_rotation, inverse_rotation, CoordError, CoordinateTransform, DipPoint, Dpi,
    LogicalGrid, PhysicalPoint, PhysicalRect, PixelSize,
};
use proptest::prelude::*;
use proptest::test_runner::{FileFailurePersistence, RngAlgorithm, RngSeed, TestRunner};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0001;

/// Runs exactly `CASES` cases and prints the count, so that a log proves it.
fn check<S: Strategy>(
    name: &str,
    strategy: S,
    test: impl Fn(S::Value) -> Result<(), TestCaseError>,
) {
    let passed = Cell::new(0_u32);
    let mut runner = TestRunner::new(ProptestConfig {
        cases: CASES,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(SEED),
        source_file: Some(file!()),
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
    println!("{name}: {} cases, seed {SEED:#x}", passed.get());
    assert!(passed.get() >= CASES);
}

fn rotation() -> impl Strategy<Value = Rotation> {
    prop_oneof![
        Just(Rotation::R0),
        Just(Rotation::R90),
        Just(Rotation::R180),
        Just(Rotation::R270),
    ]
}

/// Common Windows scales and any value between 100% and 500%.
fn dpi() -> impl Strategy<Value = Dpi> {
    prop_oneof![
        prop::sample::select(vec![96_u32, 120, 144, 192]),
        96_u32..=480,
    ]
    .prop_map(|v| Dpi::new(v).unwrap())
}

/// One normalized axis, with extra weight on the edges.
fn unit() -> impl Strategy<Value = f64> {
    prop_oneof![8 => 0.0..=1.0_f64, 1 => Just(0.0), 1 => Just(1.0)]
}

/// A viewport and the picture fitted into it, from phone-sized to extreme shapes.
fn fitted() -> impl Strategy<Value = (PhysicalRect, PhysicalRect)> {
    (
        (-10_000.0..10_000.0_f64, -10_000.0..10_000.0_f64),
        (50.0..16_000.0_f64, 50.0..16_000.0_f64),
        (100_u32..=4_000, 100_u32..=4_000),
    )
        .prop_map(|((left, top), (w, h), (width_px, height_px))| {
            let viewport = PhysicalRect::new(left, top, w, h).unwrap();
            let size = PixelSize {
                width_px,
                height_px,
            };
            (viewport, aspect_fit(&viewport, size).unwrap())
        })
}

#[test]
fn round_trip_error_stays_below_1e_9() {
    let max_error = Cell::new(0.0_f64);
    check(
        "round trip",
        (fitted(), dpi(), rotation(), unit(), unit()),
        |((_, content), dpi, rotation, x, y)| {
            let t = CoordinateTransform::new(dpi, content, rotation);
            let back = t
                .dip_to_device(t.device_to_dip(NormalizedPoint { x, y }).unwrap())
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let error = (back.x - x).abs().max((back.y - y).abs());
            prop_assert!(error < 1e-9, "error {error:e}");
            max_error.set(max_error.get().max(error));
            Ok(())
        },
    );
    println!("max normalized round-trip error: {:e}", max_error.get());
}

#[test]
fn quantization_error_is_at_most_half_a_point() {
    let max_error = Cell::new(0.0_f64);
    check(
        "quantization",
        (1_u32..=4_096, 1_u32..=4_096, unit(), unit()),
        |(w, h, x, y)| {
            let (w, h) = (f64::from(w), f64::from(h));
            let grid = LogicalGrid::new(w, h).unwrap();
            let pt = grid.to_device_point(NormalizedPoint { x, y }).unwrap();
            prop_assert!((0.0..=w - 1.0).contains(&pt.x_pt));
            prop_assert!((0.0..=h - 1.0).contains(&pt.y_pt));
            let error = (pt.x_pt - x * (w - 1.0))
                .abs()
                .max((pt.y_pt - y * (h - 1.0)).abs());
            prop_assert!(error <= 0.5, "error {error}");
            max_error.set(max_error.get().max(error));
            Ok(())
        },
    );
    println!("max quantization error: {} pt", max_error.get());
}

/// A position is accepted exactly when it is inside the picture.
#[test]
fn black_bars_are_rejected_and_content_is_accepted() {
    let rejected = Cell::new(0_u32);
    check(
        "hit test",
        (fitted(), rotation(), -0.2..1.2_f64, -0.2..1.2_f64),
        |((viewport, content), rotation, fx, fy)| {
            let p = PhysicalPoint {
                x_px: viewport.left() + fx * viewport.width(),
                y_px: viewport.top() + fy * viewport.height(),
            };
            // Signed distance to the nearest edge; positive is inside.
            let inside = (p.x_px - content.left())
                .min(content.left() + content.width() - p.x_px)
                .min(p.y_px - content.top())
                .min(content.top() + content.height() - p.y_px);
            // Closer than this, floating-point rounding decides.
            prop_assume!(inside.abs() > 1e-9);

            let t = CoordinateTransform::new(Dpi::new(96).unwrap(), content, rotation);
            let result = t.physical_to_device(p);
            if inside > 0.0 {
                prop_assert!(result.is_ok_and(|n| n.validate().is_ok()));
            } else {
                prop_assert_eq!(result, Err(CoordError::OutsideContent));
                rejected.set(rejected.get() + 1);
            }
            Ok(())
        },
    );
    println!("rejected: {}", rejected.get());
    assert!(rejected.get() > CASES / 10);
}

/// The public rotation functions accept a point exactly when the contract does,
/// and an accepted point stays valid and can be recovered.
#[test]
fn rotation_accepts_exactly_the_valid_points() {
    let axis = || prop_oneof![4 => unit(), 1 => -2.0..3.0_f64, 1 => prop::num::f64::ANY];
    let rejected = Cell::new(0_u32);
    check(
        "rotation",
        (axis(), axis(), rotation()),
        |(x, y, rotation)| {
            let p = NormalizedPoint { x, y };
            let forward = forward_rotation(p, rotation);
            let inverse = inverse_rotation(p, rotation);
            if p.validate().is_err() {
                prop_assert!(forward.is_err() && inverse.is_err());
                rejected.set(rejected.get() + 1);
                return Ok(());
            }
            let (forward, inverse) = (forward.unwrap(), inverse.unwrap());
            prop_assert!(forward.validate().is_ok() && inverse.validate().is_ok());
            for back in [
                inverse_rotation(forward, rotation).unwrap(),
                forward_rotation(inverse, rotation).unwrap(),
            ] {
                prop_assert!((back.x - x).abs().max((back.y - y).abs()) < 1e-9);
            }
            Ok(())
        },
    );
    println!("rejected: {}", rejected.get());
    assert!(rejected.get() > CASES / 10);
}

/// Any bit pattern is either an error or a valid result, and never a panic.
#[test]
fn arbitrary_input_never_panics_or_leaves_the_valid_range() {
    let bits = prop::num::f64::ANY;
    check(
        "arbitrary input",
        (
            (bits, bits, bits, bits),
            (bits, bits),
            (any::<u32>(), any::<u32>(), any::<u32>()),
            rotation(),
            fitted(),
        ),
        |((a, b, c, d), (x, y), (dpi, w, h), rotation, (_, content))| {
            let size = PixelSize {
                width_px: w,
                height_px: h,
            };
            if let Ok(rect) = PhysicalRect::new(a, b, c, d) {
                let _ = aspect_fit(&rect, size);
            }
            let _ = aspect_fit(&content, size);
            let point = NormalizedPoint { x, y };
            if let Ok(grid) = LogicalGrid::new(c, d) {
                let _ = grid.to_device_point(point);
            }
            if let Ok(dpi) = Dpi::new(dpi) {
                let t = CoordinateTransform::new(dpi, content, rotation);
                let _ = t.device_to_dip(point);
                if let Ok(n) = t.dip_to_device(DipPoint { x_dip: x, y_dip: y }) {
                    prop_assert!(n.validate().is_ok());
                }
            }
            Ok(())
        },
    );
}
