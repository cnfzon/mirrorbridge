//! Reproduces the 163,216 fixed cases of spec section 3.9:
//! 4 rotations x 4 DPI scales x 101 x 101 points.
//!
//! Run with `--nocapture` to see the measured maximum errors.

use mirrorbridge_contracts::{NormalizedPoint, Rotation};
use mirrorbridge_coord::{
    aspect_fit, CoordinateTransform, Dpi, LogicalGrid, PhysicalRect, PixelSize,
};

const DEVICE_PT: (f64, f64) = (390.0, 844.0);

#[test]
fn fixed_grid_of_163_216_cases_meets_the_error_limits() {
    let grid = LogicalGrid::new(DEVICE_PT.0, DEVICE_PT.1).unwrap();
    let viewport = PhysicalRect::new(13.0, 29.0, 1911.0, 1043.0).unwrap();
    let mut cases = 0_u32;
    let mut max_normalized = 0.0_f64;
    let mut max_points = 0.0_f64;

    for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
        // The picture is displayed in landscape after a quarter turn.
        let (width_px, height_px) = match rotation {
            Rotation::R0 | Rotation::R180 => (1170, 2532),
            Rotation::R90 | Rotation::R270 => (2532, 1170),
        };
        let size = PixelSize {
            width_px,
            height_px,
        };
        let content = aspect_fit(&viewport, size).unwrap();
        for dpi in [96, 120, 144, 192] {
            let t = CoordinateTransform::new(Dpi::new(dpi).unwrap(), content, rotation);
            for ix in 0..=100 {
                for iy in 0..=100 {
                    let p = NormalizedPoint {
                        x: f64::from(ix) / 100.0,
                        y: f64::from(iy) / 100.0,
                    };
                    let back = t.dip_to_device(t.device_to_dip(p).unwrap()).unwrap();
                    max_normalized = max_normalized
                        .max((back.x - p.x).abs())
                        .max((back.y - p.y).abs());

                    // Compared with the original point, so this covers the whole path.
                    let pt = grid.to_device_point(back).unwrap();
                    max_points = max_points
                        .max((pt.x_pt - p.x * (DEVICE_PT.0 - 1.0)).abs())
                        .max((pt.y_pt - p.y * (DEVICE_PT.1 - 1.0)).abs());
                    cases += 1;
                }
            }
        }
    }

    println!("cases: {cases}");
    println!("max normalized round-trip error: {max_normalized:e}");
    println!("max quantization error: {max_points} pt");
    assert_eq!(cases, 163_216);
    assert!(max_normalized < 1e-9, "{max_normalized:e}");
    assert!(max_points <= 0.5, "{max_points}");
}
