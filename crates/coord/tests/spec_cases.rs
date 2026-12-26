//! Named cases UT-C01 to UT-C12 of the specification, plus boundary cases.
//!
//! UT-C09 (geometry epoch mismatch) is not here. This crate has no state, so the
//! orchestrator must check the epoch.

use mirrorbridge_contracts::{DevicePoint, ErrorKind, NormalizedPoint, Rotation};
use mirrorbridge_coord::{
    aspect_fit, forward_rotation, inverse_rotation, CoordError, CoordinateTransform, DipPoint, Dpi,
    LogicalGrid, PhysicalPoint, PhysicalRect, PixelSize, MAX_COORDINATE_PX,
};

const ROTATIONS: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
/// 100%, 125%, 150% and 200% scaling.
const DPIS: [u32; 4] = [96, 120, 144, 192];
const NON_FINITE: [f64; 3] = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
const PORTRAIT: PixelSize = PixelSize {
    width_px: 1170,
    height_px: 2532,
};
const LANDSCAPE: PixelSize = PixelSize {
    width_px: 2532,
    height_px: 1170,
};

fn norm(x: f64, y: f64) -> NormalizedPoint {
    NormalizedPoint { x, y }
}

fn px(x_px: f64, y_px: f64) -> PhysicalPoint {
    PhysicalPoint { x_px, y_px }
}

fn rect(left: f64, top: f64, width: f64, height: f64) -> PhysicalRect {
    PhysicalRect::new(left, top, width, height).unwrap()
}

fn transform(dpi: u32, content: PhysicalRect, rotation: Rotation) -> CoordinateTransform {
    CoordinateTransform::new(Dpi::new(dpi).unwrap(), content, rotation)
}

#[track_caller]
fn assert_near(actual: NormalizedPoint, expected: NormalizedPoint) {
    let error = (actual.x - expected.x)
        .abs()
        .max((actual.y - expected.y).abs());
    assert!(error < 1e-9, "{actual:?} is not {expected:?}");
}

#[test]
fn ut_c01_to_c04_inverse_rotation_vectors() {
    for (rotation, displayed, device) in [
        (Rotation::R0, norm(0.5, 0.5), norm(0.5, 0.5)),
        (Rotation::R90, norm(0.3, 0.2), norm(0.2, 0.7)),
        (Rotation::R180, norm(0.1, 0.2), norm(0.9, 0.8)),
        (Rotation::R270, norm(0.7, 0.8), norm(0.2, 0.7)),
    ] {
        assert_near(inverse_rotation(displayed, rotation).unwrap(), device);
        assert_near(forward_rotation(device, rotation).unwrap(), displayed);
    }
}

#[test]
fn rotation_moves_the_device_top_left_corner_clockwise() {
    let corners = ROTATIONS.map(|r| forward_rotation(norm(0.0, 0.0), r).unwrap());
    assert_eq!(
        corners,
        [
            norm(0.0, 0.0),
            norm(1.0, 0.0),
            norm(1.0, 1.0),
            norm(0.0, 1.0)
        ]
    );
}

#[test]
fn spec_reference_vector_maps_to_78_590() {
    let grid = LogicalGrid::new(390.0, 844.0).unwrap();
    // The displayed point (0.3, 0.2) in a landscape picture at (100, 50).
    let t = transform(96, rect(100.0, 50.0, 844.0, 390.0), Rotation::R90);
    let device = t
        .physical_to_device(px(100.0 + 0.3 * 844.0, 50.0 + 0.2 * 390.0))
        .unwrap();
    assert_near(device, norm(0.2, 0.7));
    assert_eq!(
        grid.to_device_point(device),
        Ok(DevicePoint {
            x_pt: 78.0,
            y_pt: 590.0
        })
    );
}

#[test]
fn ut_c05_dpi_is_applied_exactly_once() {
    let dip = DipPoint {
        x_dip: 100.0,
        y_dip: 40.0,
    };
    for (dpi, expected) in DPIS.into_iter().zip([
        px(100.0, 40.0),
        px(125.0, 50.0),
        px(150.0, 60.0),
        px(200.0, 80.0),
    ]) {
        assert_eq!(Dpi::new(dpi).unwrap().to_physical(dip), Ok(expected));
        let t = transform(dpi, rect(0.0, 0.0, 400.0, 400.0), Rotation::R0);
        let device = t.dip_to_device(dip).unwrap();
        assert_near(device, norm(expected.x_px / 400.0, expected.y_px / 400.0));
        // Physical input is not scaled a second time.
        assert_eq!(t.physical_to_device(expected), Ok(device));
    }
}

#[test]
fn zero_dpi_is_rejected() {
    assert_eq!(Dpi::new(0), Err(CoordError::InvalidDpi));
}

#[test]
fn aspect_fit_centers_content_in_every_viewport_shape() {
    // Pillarbox, letterbox, square viewport with both pictures, exact fit.
    for (viewport, content, expected) in [
        (
            rect(0.0, 0.0, 1000.0, 500.0),
            (100, 200),
            rect(375.0, 0.0, 250.0, 500.0),
        ),
        (
            rect(0.0, 0.0, 500.0, 1000.0),
            (200, 100),
            rect(0.0, 375.0, 500.0, 250.0),
        ),
        (
            rect(10.0, 20.0, 400.0, 400.0),
            (100, 200),
            rect(110.0, 20.0, 200.0, 400.0),
        ),
        (
            rect(10.0, 20.0, 400.0, 400.0),
            (200, 100),
            rect(10.0, 120.0, 400.0, 200.0),
        ),
        (
            rect(-5.0, 7.0, 300.0, 600.0),
            (1, 2),
            rect(-5.0, 7.0, 300.0, 600.0),
        ),
    ] {
        let size = PixelSize {
            width_px: content.0,
            height_px: content.1,
        };
        assert_eq!(aspect_fit(&viewport, size), Ok(expected));
    }
}

#[test]
fn ut_c06_black_bars_are_rejected_and_never_clamped() {
    let pillarbox = aspect_fit(&rect(0.0, 0.0, 1920.0, 1080.0), PORTRAIT).unwrap();
    let letterbox = aspect_fit(&rect(0.0, 0.0, 1080.0, 1920.0), LANDSCAPE).unwrap();
    for rotation in ROTATIONS {
        let t = transform(96, pillarbox, rotation);
        let (l, r) = (pillarbox.left(), pillarbox.left() + pillarbox.width());
        for x in [0.0, l - 1.0, l - 1e-6, r + 1e-6, r + 1.0, 1920.0] {
            assert_eq!(
                t.physical_to_device(px(x, 540.0)),
                Err(CoordError::OutsideContent)
            );
        }
        let t = transform(96, letterbox, rotation);
        let (top, bottom) = (letterbox.top(), letterbox.top() + letterbox.height());
        for y in [0.0, top - 1.0, top - 1e-6, bottom + 1e-6, bottom + 1.0] {
            assert_eq!(
                t.physical_to_device(px(540.0, y)),
                Err(CoordError::OutsideContent)
            );
        }
    }
}

#[test]
fn integer_pixels_are_tested_at_their_center() {
    // The picture covers pixels 100 to 299.
    let t = transform(96, rect(100.0, 0.0, 200.0, 400.0), Rotation::R0);
    let hit = |x| t.physical_to_device(PhysicalPoint::pixel_center(x, 10));
    assert_eq!(hit(99), Err(CoordError::OutsideContent));
    assert_near(hit(100).unwrap(), norm(0.5 / 200.0, 10.5 / 400.0));
    assert_near(hit(299).unwrap(), norm(199.5 / 200.0, 10.5 / 400.0));
    assert_eq!(hit(300), Err(CoordError::OutsideContent));
}

#[test]
fn ut_c07_invalid_dimensions_are_rejected() {
    for bad in [0.0, -0.0, -1.0, -1920.0, f64::MIN_POSITIVE, 0.999, 1e9] {
        for (w, h) in [(bad, 100.0), (100.0, bad)] {
            assert_eq!(
                PhysicalRect::new(0.0, 0.0, w, h),
                Err(CoordError::InvalidRect)
            );
        }
    }
    for bad in [0.0, -390.0, 0.5, 390.5, 1e9] {
        for (w, h) in [(bad, 844.0), (844.0, bad)] {
            assert_eq!(LogicalGrid::new(w, h), Err(CoordError::InvalidLogicalSize));
        }
    }
    for (width_px, height_px) in [(0, 100), (100, 0), (0, 0)] {
        let size = PixelSize {
            width_px,
            height_px,
        };
        assert_eq!(
            aspect_fit(&rect(0.0, 0.0, 100.0, 100.0), size),
            Err(CoordError::InvalidContentSize)
        );
    }
}

#[test]
fn content_that_would_be_thinner_than_a_pixel_is_rejected() {
    let sliver = PixelSize {
        width_px: 1,
        height_px: u32::MAX,
    };
    assert_eq!(
        aspect_fit(&rect(0.0, 0.0, 1920.0, 1080.0), sliver),
        Err(CoordError::InvalidRect)
    );
}

#[test]
fn ut_c08_non_finite_input_is_rejected() {
    let t = transform(120, rect(0.0, 0.0, 100.0, 100.0), Rotation::R90);
    let grid = LogicalGrid::new(390.0, 844.0).unwrap();
    for bad in NON_FINITE {
        for (x, y) in [(bad, 0.5), (0.5, bad)] {
            assert_eq!(t.physical_to_device(px(x, y)), Err(CoordError::NonFinite));
            let dip = DipPoint { x_dip: x, y_dip: y };
            assert_eq!(t.dip_to_device(dip), Err(CoordError::NonFinite));
            assert_eq!(t.device_to_dip(norm(x, y)), Err(CoordError::NonFinite));
            assert_eq!(grid.to_device_point(norm(x, y)), Err(CoordError::NonFinite));
            assert_eq!(
                PhysicalRect::new(x, y, 10.0, 10.0),
                Err(CoordError::InvalidRect)
            );
            assert_eq!(
                PhysicalRect::new(0.0, 0.0, 10.0 * x, 10.0 * y),
                Err(CoordError::InvalidRect)
            );
            assert_eq!(LogicalGrid::new(x, y), Err(CoordError::InvalidLogicalSize));
        }
    }
    // Finite input that overflows when it is scaled.
    let huge = DipPoint {
        x_dip: f64::MAX,
        y_dip: 0.0,
    };
    assert_eq!(t.dip_to_device(huge), Err(CoordError::NonFinite));
}

#[test]
fn out_of_range_normalized_points_are_rejected() {
    let t = transform(96, rect(0.0, 0.0, 100.0, 100.0), Rotation::R0);
    let grid = LogicalGrid::new(390.0, 844.0).unwrap();
    for bad in [-f64::EPSILON, 1.0 + f64::EPSILON] {
        for p in [norm(bad, 0.5), norm(0.5, bad)] {
            assert_eq!(
                t.device_to_physical(p),
                Err(CoordError::OutsideNormalizedRange)
            );
            assert_eq!(
                grid.to_device_point(p),
                Err(CoordError::OutsideNormalizedRange)
            );
        }
    }
}

#[test]
fn ut_c10_a_dpi_change_needs_a_new_transform() {
    let content = rect(0.0, 0.0, 600.0, 600.0);
    let dip = DipPoint {
        x_dip: 200.0,
        y_dip: 100.0,
    };
    let old = transform(96, content, Rotation::R0);
    let new = transform(144, content, Rotation::R0);
    assert_ne!(old, new);
    assert_near(old.dip_to_device(dip).unwrap(), norm(1.0 / 3.0, 1.0 / 6.0));
    assert_near(new.dip_to_device(dip).unwrap(), norm(0.5, 0.25));
}

#[test]
fn ut_c11_corners_and_edges_survive_every_rotation_and_dpi() {
    let grid = LogicalGrid::new(390.0, 844.0).unwrap();
    // The odd offset and size make the DIP conversion inexact at 125% and 150%.
    let viewport = rect(17.0, 33.0, 1913.0, 1041.0);
    for content in [PORTRAIT, LANDSCAPE] {
        let content = aspect_fit(&viewport, content).unwrap();
        for dpi in DPIS {
            for rotation in ROTATIONS {
                let t = transform(dpi, content, rotation);
                for x in [0.0, 0.5, 1.0] {
                    for y in [0.0, 0.5, 1.0] {
                        let p = norm(x, y);
                        let back = t.dip_to_device(t.device_to_dip(p).unwrap()).unwrap();
                        assert_eq!(back.validate(), Ok(back));
                        assert_near(back, p);
                        let pt = grid.to_device_point(back).unwrap();
                        assert!((0.0..=389.0).contains(&pt.x_pt));
                        assert!((0.0..=843.0).contains(&pt.y_pt));
                    }
                }
            }
        }
    }
}

#[test]
fn rounding_at_an_edge_is_accepted_but_a_real_distance_is_not() {
    let r = rect(100.0, 100.0, 200.0, 200.0);
    assert_eq!(
        r.normalize(px(300.0_f64.next_up(), 100.0_f64.next_down())),
        Ok(norm(1.0, 0.0))
    );
    assert_eq!(
        r.normalize(px(300.0 + 1e-9, 200.0)),
        Err(CoordError::OutsideContent)
    );
}

/// The tolerance scales with the coordinates: four units in the last place at a
/// power of two, and never a fixed distance.
#[test]
fn edge_tolerance_scales_with_the_distance_from_the_origin() {
    let steps_up = |v: f64, n: usize| (0..n).fold(v, |v, _| v.next_up());
    for edge in [256.0, MAX_COORDINATE_PX] {
        let r = rect(0.0, 0.0, edge, edge);
        assert_eq!(r.normalize(px(steps_up(edge, 4), 0.0)), Ok(norm(1.0, 0.0)));
        assert_eq!(
            r.normalize(px(steps_up(edge, 5), 0.0)),
            Err(CoordError::OutsideContent)
        );
    }
    // Accepted at the largest coordinate, but a real distance at a small one.
    assert_eq!(
        rect(0.0, 0.0, 256.0, 256.0).normalize(px(256.0 + 1.1e-10, 0.0)),
        Err(CoordError::OutsideContent)
    );
}

#[test]
fn rotation_rejects_invalid_points_in_every_direction() {
    let out_of_range = [-f64::EPSILON, -0.5, -1.0, 1.0 + f64::EPSILON, 1.5, f64::MAX];
    let cases = NON_FINITE
        .map(|v| (v, CoordError::NonFinite))
        .into_iter()
        .chain(out_of_range.map(|v| (v, CoordError::OutsideNormalizedRange)));
    for (bad, error) in cases {
        for rotation in ROTATIONS {
            for p in [norm(bad, 0.5), norm(0.5, bad), norm(bad, bad)] {
                assert_eq!(forward_rotation(p, rotation), Err(error));
                assert_eq!(inverse_rotation(p, rotation), Err(error));
            }
        }
    }
}

/// Mathematical part of UT-C12 only. Detecting that a backend already follows
/// the interface orientation is not part of this crate.
#[test]
fn ut_c12_r0_does_not_rotate_coordinates_that_already_match_the_picture() {
    let content = aspect_fit(&rect(0.0, 0.0, 1920.0, 1080.0), LANDSCAPE).unwrap();
    let t = transform(96, content, Rotation::R0);
    let grid = LogicalGrid::new(844.0, 390.0).unwrap();
    let displayed = content.denormalize(norm(0.25, 0.75)).unwrap();
    let device = t.physical_to_device(displayed).unwrap();
    assert_near(device, norm(0.25, 0.75));
    assert_eq!(
        grid.to_device_point(device),
        Ok(DevicePoint {
            x_pt: 211.0,
            y_pt: 292.0
        })
    );
}

#[test]
fn very_small_and_very_large_viewports_round_trip() {
    let max = MAX_COORDINATE_PX;
    for r in [
        rect(0.0, 0.0, 1.0, 1.0),
        rect(max - 1.0, -max, 1.0, 1.0),
        rect(-max, -max, 2.0 * max, 2.0 * max),
    ] {
        for dpi in DPIS {
            for rotation in ROTATIONS {
                let t = transform(dpi, r, rotation);
                for p in [norm(0.0, 1.0), norm(1.0, 0.0), norm(0.123, 0.987)] {
                    assert_near(t.dip_to_device(t.device_to_dip(p).unwrap()).unwrap(), p);
                }
            }
        }
    }
    let one_point = LogicalGrid::new(1.0, 1.0).unwrap();
    assert_eq!(
        one_point.to_device_point(norm(1.0, 1.0)),
        Ok(DevicePoint {
            x_pt: 0.0,
            y_pt: 0.0
        })
    );
}

#[test]
fn errors_map_to_invalid_argument() {
    assert_eq!(
        ErrorKind::from(CoordError::OutsideContent),
        ErrorKind::InvalidArgument
    );
}

/// ADR-0004, point 8: positions of input never appear in debug output.
#[test]
fn rt_04_14_points_hide_their_values() {
    let physical = PhysicalPoint {
        x_px: 123.5,
        y_px: 456.5,
    };
    let dip = DipPoint {
        x_dip: 123.5,
        y_dip: 456.5,
    };
    assert_eq!(
        format!("{:?}", (physical, dip)),
        "(PhysicalPoint { .. }, DipPoint { .. })"
    );
}
