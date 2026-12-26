use std::fmt;

use mirrorbridge_contracts::NormalizedPoint;

use crate::error::CoordError;
use crate::rotation::check_normalized;

/// Largest accepted distance of a rectangle edge from the origin, in pixels.
///
/// `[ASSUMPTION]` This is far beyond any real window. The limit, together with
/// the one-pixel minimum size, keeps rounding errors below `1e-9` in normalized
/// coordinates.
pub const MAX_COORDINATE_PX: f64 = 131_072.0;

/// Smallest accepted width and height of a rectangle, in pixels.
const MIN_EXTENT_PX: f64 = 1.0;

/// Relative rounding error allowed at the edge of a rectangle.
///
/// The tolerance of an axis in pixels is
/// `4 * f64::EPSILON * max(|start|, |end|)`, where `start` and `end` are the
/// edges of the rectangle on that axis. It is not a fixed distance: it grows with
/// the distance of the rectangle from the origin.
///
/// Converting pixels to DIP and back rounds four times, by at most half an
/// epsilon each, which adds up to two epsilons. The factor four leaves a margin.
const EDGE_ROUNDING: f64 = 4.0 * f64::EPSILON;

/// A position in physical pixels, relative to the window's client area.
#[derive(Clone, Copy, PartialEq)]
pub struct PhysicalPoint {
    /// Horizontal position in physical pixels.
    pub x_px: f64,
    /// Vertical position in physical pixels.
    pub y_px: f64,
}

/// Hides the values, because a position on the on-screen keyboard reveals what
/// was typed (ADR-0004, point 8).
impl fmt::Debug for PhysicalPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PhysicalPoint").finish_non_exhaustive()
    }
}

impl PhysicalPoint {
    /// The center of a whole pixel, as reported by integer mouse messages.
    ///
    /// Coordinates in this crate are continuous, so pixel `n` covers `n` to
    /// `n + 1`. Without the half-pixel offset, the first pixel of a right or
    /// bottom black bar would count as the edge of the picture.
    #[must_use]
    pub fn pixel_center(x: i32, y: i32) -> Self {
        Self {
            x_px: f64::from(x) + 0.5,
            y_px: f64::from(y) + 0.5,
        }
    }
}

/// The size of the picture in pixels, in the orientation in which it is displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSize {
    /// Width in pixels.
    pub width_px: u32,
    /// Height in pixels.
    pub height_px: u32,
}

/// A validated rectangle in physical pixels, relative to the window's client area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalRect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl PhysicalRect {
    /// Creates a rectangle from its top-left corner and size.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::InvalidRect`] when a value is not finite, when the
    /// width or height is below one pixel (which includes zero and negative
    /// sizes), or when an edge is beyond [`MAX_COORDINATE_PX`].
    pub fn new(left: f64, top: f64, width: f64, height: f64) -> Result<Self, CoordError> {
        // Every comparison is false for NaN, so NaN is rejected too.
        let valid_axis = |start: f64, extent: f64| {
            extent >= MIN_EXTENT_PX
                && start >= -MAX_COORDINATE_PX
                && start + extent <= MAX_COORDINATE_PX
        };
        if valid_axis(left, width) && valid_axis(top, height) {
            Ok(Self {
                left,
                top,
                width,
                height,
            })
        } else {
            Err(CoordError::InvalidRect)
        }
    }

    /// Left edge in physical pixels.
    #[must_use]
    pub fn left(&self) -> f64 {
        self.left
    }

    /// Top edge in physical pixels.
    #[must_use]
    pub fn top(&self) -> f64 {
        self.top
    }

    /// Width in physical pixels.
    #[must_use]
    pub fn width(&self) -> f64 {
        self.width
    }

    /// Height in physical pixels.
    #[must_use]
    pub fn height(&self) -> f64 {
        self.height
    }

    /// Maps a physical position to a position relative to this rectangle.
    ///
    /// All four edges belong to the rectangle. A position beyond an edge is
    /// rejected, except when the distance is within the rounding error of the
    /// conversions. Such a position maps to the edge. The tolerance is
    /// `4 * f64::EPSILON * max(|start|, |end|)` per axis: about `1.7e-12` px for
    /// an edge at 1920 px, and at most about `1.2e-10` px, which is reached at
    /// [`MAX_COORDINATE_PX`].
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] for NaN or infinity, and
    /// [`CoordError::OutsideContent`] for a position outside the rectangle.
    pub fn normalize(&self, p: PhysicalPoint) -> Result<NormalizedPoint, CoordError> {
        if !(p.x_px.is_finite() && p.y_px.is_finite()) {
            return Err(CoordError::NonFinite);
        }
        Ok(NormalizedPoint {
            x: normalize_axis(p.x_px, self.left, self.width)?,
            y: normalize_axis(p.y_px, self.top, self.height)?,
        })
    }

    /// Maps a position relative to this rectangle to physical pixels.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] or
    /// [`CoordError::OutsideNormalizedRange`] for an invalid position.
    pub fn denormalize(&self, p: NormalizedPoint) -> Result<PhysicalPoint, CoordError> {
        let p = check_normalized(p)?;
        Ok(PhysicalPoint {
            x_px: self.left + p.x * self.width,
            y_px: self.top + p.y * self.height,
        })
    }
}

fn normalize_axis(v: f64, start: f64, extent: f64) -> Result<f64, CoordError> {
    let end = start + extent;
    let tolerance = EDGE_ROUNDING * start.abs().max(end.abs());
    if v < start - tolerance || v > end + tolerance {
        return Err(CoordError::OutsideContent);
    }
    // The position is already accepted. This only removes rounding residue.
    Ok(((v - start) / extent).clamp(0.0, 1.0))
}

/// Returns the largest centered rectangle inside `viewport` that has the aspect
/// ratio of `content`. The rest of the viewport is black.
///
/// The edges are not rounded to whole pixels. A renderer that rounds them must
/// build the transform from its own rounded rectangle.
///
/// # Errors
///
/// Returns [`CoordError::InvalidContentSize`] when the picture has a zero axis,
/// and [`CoordError::InvalidRect`] when the fitted picture would be thinner than
/// one pixel.
pub fn aspect_fit(viewport: &PhysicalRect, content: PixelSize) -> Result<PhysicalRect, CoordError> {
    if content.width_px == 0 || content.height_px == 0 {
        return Err(CoordError::InvalidContentSize);
    }
    let (cw, ch) = (f64::from(content.width_px), f64::from(content.height_px));
    let (vw, vh) = (viewport.width, viewport.height);

    let (width, height) = if vw * ch <= vh * cw {
        (vw, (vw * ch / cw).min(vh))
    } else {
        ((vh * cw / ch).min(vw), vh)
    };
    PhysicalRect::new(
        viewport.left + (vw - width) / 2.0,
        viewport.top + (vh - height) / 2.0,
        width,
        height,
    )
}
