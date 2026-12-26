use std::fmt;

use crate::{CoordError, PhysicalPoint};

/// Windows reports 96 DPI at 100% scaling.
const BASE_DPI: f64 = 96.0;

/// A position in device-independent pixels, relative to the window's client area.
///
/// Do not use desktop-wide DIP positions: monitors with different scaling have
/// no common DIP coordinate system.
#[derive(Clone, Copy, PartialEq)]
pub struct DipPoint {
    /// Horizontal position in DIP.
    pub x_dip: f64,
    /// Vertical position in DIP.
    pub y_dip: f64,
}

/// Hides the values, because a position on the on-screen keyboard reveals what
/// was typed (ADR-0004, point 8).
impl fmt::Debug for DipPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DipPoint").finish_non_exhaustive()
    }
}

/// The DPI of the monitor that shows the window; 96 means 100% scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dpi(u32);

impl Dpi {
    /// Wraps a DPI value as Windows reports it.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::InvalidDpi`] for zero.
    pub fn new(dpi: u32) -> Result<Self, CoordError> {
        if dpi == 0 {
            Err(CoordError::InvalidDpi)
        } else {
            Ok(Self(dpi))
        }
    }

    /// The DPI value.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0
    }

    /// Converts DIP to physical pixels.
    ///
    /// Apply this once. Input that is already in physical pixels must not pass
    /// through it.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] when the input or the result is not finite.
    pub fn to_physical(self, p: DipPoint) -> Result<PhysicalPoint, CoordError> {
        let scale = |v: f64| finite(v * f64::from(self.0) / BASE_DPI);
        Ok(PhysicalPoint {
            x_px: scale(p.x_dip)?,
            y_px: scale(p.y_dip)?,
        })
    }

    /// Converts physical pixels to DIP.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] when the input or the result is not finite.
    pub fn to_dip(self, p: PhysicalPoint) -> Result<DipPoint, CoordError> {
        let scale = |v: f64| finite(v * BASE_DPI / f64::from(self.0));
        Ok(DipPoint {
            x_dip: scale(p.x_px)?,
            y_dip: scale(p.y_px)?,
        })
    }
}

fn finite(v: f64) -> Result<f64, CoordError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CoordError::NonFinite)
    }
}
