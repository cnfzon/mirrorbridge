use mirrorbridge_contracts::{NormalizedPoint, Rotation};

use crate::rotation::check_normalized;
use crate::{
    forward_rotation, inverse_rotation, CoordError, DipPoint, Dpi, PhysicalPoint, PhysicalRect,
};

/// An immutable mapping between a window and the device control coordinates.
///
/// Build a new transform whenever the DPI, the content rectangle or the rotation
/// changes. Comparing two transforms with `==` shows whether anything changed.
///
/// A transform does not know whether it is still current. The caller must reject
/// input that was created against older geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoordinateTransform {
    dpi: Dpi,
    content: PhysicalRect,
    rotation: Rotation,
}

impl CoordinateTransform {
    /// Creates a transform.
    ///
    /// - `content` is the rectangle in which the picture is really drawn,
    ///   without the black bars. See [`aspect_fit`](crate::aspect_fit).
    /// - `rotation` is the clockwise rotation from the device control coordinates
    ///   to the displayed picture. Use [`Rotation::R0`] when the backend already
    ///   reports coordinates in the displayed orientation.
    #[must_use]
    pub fn new(dpi: Dpi, content: PhysicalRect, rotation: Rotation) -> Self {
        Self {
            dpi,
            content,
            rotation,
        }
    }

    /// The DPI used for DIP input.
    #[must_use]
    pub fn dpi(&self) -> Dpi {
        self.dpi
    }

    /// The rectangle in which the picture is drawn.
    #[must_use]
    pub fn content(&self) -> &PhysicalRect {
        &self.content
    }

    /// The rotation from the device control coordinates to the picture.
    #[must_use]
    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// Maps a DIP position in the window to the device control coordinates.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] for NaN or infinity, and
    /// [`CoordError::OutsideContent`] for a position on a black bar.
    pub fn dip_to_device(&self, p: DipPoint) -> Result<NormalizedPoint, CoordError> {
        self.physical_to_device(self.dpi.to_physical(p)?)
    }

    /// Maps a physical position in the window to the device control coordinates.
    /// The DPI is not applied.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`dip_to_device`](Self::dip_to_device).
    pub fn physical_to_device(&self, p: PhysicalPoint) -> Result<NormalizedPoint, CoordError> {
        let displayed = self.content.normalize(p)?;
        Ok(inverse_rotation(displayed, self.rotation))
    }

    /// Maps a device control position to a DIP position in the window.
    ///
    /// # Errors
    ///
    /// Returns [`CoordError::NonFinite`] or
    /// [`CoordError::OutsideNormalizedRange`] for an invalid position.
    pub fn device_to_dip(&self, p: NormalizedPoint) -> Result<DipPoint, CoordError> {
        self.dpi.to_dip(self.device_to_physical(p)?)
    }

    /// Maps a device control position to a physical position in the window.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`device_to_dip`](Self::device_to_dip).
    pub fn device_to_physical(&self, p: NormalizedPoint) -> Result<PhysicalPoint, CoordError> {
        let displayed = forward_rotation(check_normalized(p)?, self.rotation);
        self.content.denormalize(displayed)
    }
}
