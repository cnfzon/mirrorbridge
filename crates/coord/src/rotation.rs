use mirrorbridge_contracts::{NormalizedPoint, Rotation};

use crate::CoordError;

/// Maps a device control position to the displayed picture.
///
/// `rotation` is the clockwise rotation from the device control coordinate
/// system to the displayed one. A valid point stays valid.
///
/// # Errors
///
/// Returns [`CoordError::NonFinite`] or [`CoordError::OutsideNormalizedRange`]
/// for an invalid position.
pub fn forward_rotation(
    p: NormalizedPoint,
    rotation: Rotation,
) -> Result<NormalizedPoint, CoordError> {
    let p = check_normalized(p)?;
    let (x, y) = match rotation {
        Rotation::R0 => (p.x, p.y),
        Rotation::R90 => (1.0 - p.y, p.x),
        Rotation::R180 => (1.0 - p.x, 1.0 - p.y),
        Rotation::R270 => (p.y, 1.0 - p.x),
    };
    Ok(NormalizedPoint { x, y })
}

/// Maps a position in the displayed picture to the device control coordinates.
///
/// This is the inverse of [`forward_rotation`], with the same conventions.
///
/// # Errors
///
/// Returns the same errors as [`forward_rotation`].
pub fn inverse_rotation(
    p: NormalizedPoint,
    rotation: Rotation,
) -> Result<NormalizedPoint, CoordError> {
    let p = check_normalized(p)?;
    let (x, y) = match rotation {
        Rotation::R0 => (p.x, p.y),
        Rotation::R90 => (p.y, 1.0 - p.x),
        Rotation::R180 => (1.0 - p.x, 1.0 - p.y),
        Rotation::R270 => (1.0 - p.y, p.x),
    };
    Ok(NormalizedPoint { x, y })
}

/// Applies the shared contract check, and tells the two causes apart.
pub(crate) fn check_normalized(p: NormalizedPoint) -> Result<NormalizedPoint, CoordError> {
    p.validate().map_err(|_| {
        if p.x.is_finite() && p.y.is_finite() {
            CoordError::OutsideNormalizedRange
        } else {
            CoordError::NonFinite
        }
    })
}
