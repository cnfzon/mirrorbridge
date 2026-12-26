use std::fmt;

use mirrorbridge_contracts::ErrorKind;

/// Why a coordinate or a geometry value was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordError {
    /// A coordinate is NaN or infinite, or became infinite when it was scaled.
    NonFinite,
    /// The position is outside the displayed picture, for example on a black bar.
    OutsideContent,
    /// A normalized coordinate is outside `[0, 1]`.
    OutsideNormalizedRange,
    /// The DPI value is zero.
    InvalidDpi,
    /// A rectangle is not finite, is smaller than one pixel, or exceeds
    /// [`MAX_COORDINATE_PX`](crate::MAX_COORDINATE_PX).
    InvalidRect,
    /// The picture has no pixels on at least one axis.
    InvalidContentSize,
    /// The device size is not a whole, positive and plausible number of points.
    InvalidLogicalSize,
}

impl fmt::Display for CoordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NonFinite => "coordinate is not finite",
            Self::OutsideContent => "position is outside the displayed content",
            Self::OutsideNormalizedRange => "normalized coordinate is outside [0, 1]",
            Self::InvalidDpi => "DPI must be greater than zero",
            Self::InvalidRect => "rectangle is not finite, too small or too large",
            Self::InvalidContentSize => "content size must be at least one pixel per axis",
            Self::InvalidLogicalSize => "device size must be a positive whole number of points",
        })
    }
}

impl std::error::Error for CoordError {}

/// Every mapping failure is an argument outside its contract (spec section 2.3).
impl From<CoordError> for ErrorKind {
    fn from(_: CoordError) -> Self {
        Self::InvalidArgument
    }
}
