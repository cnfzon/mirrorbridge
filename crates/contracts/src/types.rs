use std::fmt;

use crate::ErrorKind;

/// A position inside the mirrored content, with each axis in `[0.0, 1.0]`.
#[derive(Clone, Copy, PartialEq)]
pub struct NormalizedPoint {
    /// Horizontal position; `0.0` is the left edge.
    pub x: f64,
    /// Vertical position; `0.0` is the top edge.
    pub y: f64,
}

impl NormalizedPoint {
    /// Rejects non-finite and out-of-range coordinates (spec section 2.3).
    ///
    /// Points are never clamped: a click on the letterbox must not turn into a
    /// tap on the edge of the iPhone screen.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidArgument`] when either axis is NaN,
    /// infinite, or outside `[0.0, 1.0]`.
    pub fn validate(self) -> Result<Self, ErrorKind> {
        // `contains` is false for NaN and for both infinities.
        let valid = |v: f64| (0.0..=1.0).contains(&v);
        if valid(self.x) && valid(self.y) {
            Ok(self)
        } else {
            Err(ErrorKind::InvalidArgument)
        }
    }
}

/// A position in iOS logical points. Never mix with pixels or HID counts.
#[derive(Clone, Copy, PartialEq)]
pub struct DevicePoint {
    /// Horizontal position in points.
    pub x_pt: f64,
    /// Vertical position in points.
    pub y_pt: f64,
}

/// Relative pointer movement in HID counts.
///
/// Counts have no fixed relation to iPhone pixels, because iOS applies its own
/// tracking speed and acceleration.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RelativeMotion {
    /// Horizontal movement; positive is right.
    pub dx_counts: i32,
    /// Vertical movement; positive is down.
    pub dy_counts: i32,
}

/// Hides the values, because a position on the on-screen keyboard reveals what
/// was typed. Print the public fields where a test needs them.
macro_rules! redacted_debug {
    ($($name:ident),+) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    )+};
}

redacted_debug!(NormalizedPoint, DevicePoint, RelativeMotion);

/// Clockwise rotation from the device control coordinate system to the
/// displayed coordinate system (spec section 3.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    /// No rotation.
    R0,
    /// 90 degrees clockwise.
    R90,
    /// 180 degrees.
    R180,
    /// 270 degrees clockwise.
    R270,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(x: f64, y: f64) -> Result<NormalizedPoint, ErrorKind> {
        NormalizedPoint { x, y }.validate()
    }

    #[test]
    fn accepts_interior_and_all_corners_unchanged() {
        for (x, y) in [(0.2, 0.7), (0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            assert_eq!(validate(x, y), Ok(NormalizedPoint { x, y }));
        }
    }

    #[test]
    fn rejects_non_finite_values_on_either_axis() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(validate(bad, 0.5), Err(ErrorKind::InvalidArgument));
            assert_eq!(validate(0.5, bad), Err(ErrorKind::InvalidArgument));
        }
    }

    #[test]
    fn rejects_values_just_outside_the_range_instead_of_clamping() {
        for bad in [-f64::EPSILON, 1.0 + f64::EPSILON] {
            assert_eq!(validate(bad, 0.5), Err(ErrorKind::InvalidArgument));
            assert_eq!(validate(0.5, bad), Err(ErrorKind::InvalidArgument));
        }
    }
}
