use mirrorbridge_contracts::{DevicePoint, NormalizedPoint};

use crate::rotation::check_normalized;
use crate::CoordError;

/// Largest accepted device size in points. `[ASSUMPTION]`
const MAX_POINTS: f64 = 131_072.0;

/// The zero-based grid of iOS logical points that a control backend addresses.
///
/// The size must describe the same coordinate system as the normalized points
/// passed to [`to_device_point`](Self::to_device_point).
///
/// `[VERIFY_ON_DEVICE]` The real origin, offsets and valid range of a backend
/// must be confirmed by its adapter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalGrid {
    width_pt: f64,
    height_pt: f64,
}

impl LogicalGrid {
    /// Creates a grid from the device size in points.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::InvalidLogicalSize`] when a size is not finite, not
    /// a whole number, below one or above 131,072. A fractional size has no
    /// defined last grid position.
    pub fn new(width_pt: f64, height_pt: f64) -> Result<Self, CoordError> {
        let valid = |v: f64| (1.0..=MAX_POINTS).contains(&v) && v.fract() == 0.0;
        if valid(width_pt) && valid(height_pt) {
            Ok(Self {
                width_pt,
                height_pt,
            })
        } else {
            Err(CoordError::InvalidLogicalSize)
        }
    }

    /// Maps a normalized device position to the nearest grid position.
    ///
    /// The result is between zero and the size minus one on each axis, and at
    /// most half a point from the exact position.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] or
    /// [`CoordError::OutsideNormalizedRange`] for an invalid position.
    pub fn to_device_point(&self, p: NormalizedPoint) -> Result<DevicePoint, CoordError> {
        let p = check_normalized(p)?;
        Ok(DevicePoint {
            x_pt: (p.x * (self.width_pt - 1.0)).round(),
            y_pt: (p.y * (self.height_pt - 1.0)).round(),
        })
    }
}
