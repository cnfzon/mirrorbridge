//! Pure coordinate mapping between a Windows window and the iPhone screen
//! (spec section 3.9).
//!
//! ```text
//! Windows DIP -> physical px -> content rectangle -> normalized
//!             -> inverse rotation -> iOS logical points
//! ```
//!
//! | Space | Type | Origin and unit |
//! |---|---|---|
//! | Window, DIP | [`DipPoint`] | Client area origin, 1/96 inch |
//! | Window, physical | [`PhysicalPoint`] | Client area origin, physical pixels |
//! | Displayed content | [`NormalizedPoint`](mirrorbridge_contracts::NormalizedPoint) | Top-left of the displayed picture, `[0, 1]` |
//! | Device control | [`NormalizedPoint`](mirrorbridge_contracts::NormalizedPoint) | Top-left of the control coordinate system, `[0, 1]` |
//! | Device logical | [`DevicePoint`](mirrorbridge_contracts::DevicePoint) | Zero-based grid of iOS points |
//!
//! All axes point right and down. The crate performs no I/O, reads no clock
//! and holds no mutable state. Invalid input returns a [`CoordError`]; it never
//! panics and is never clamped into the picture.
//!
//! The crate does not decide *which* rotation applies or whether a transform is
//! still current. Those questions belong to the orchestrator.

mod dpi;
mod error;
mod logical;
mod rotation;
mod transform;
mod viewport;

pub use dpi::{DipPoint, Dpi};
pub use error::CoordError;
pub use logical::LogicalGrid;
pub use rotation::{forward_rotation, inverse_rotation};
pub use transform::CoordinateTransform;
pub use viewport::{aspect_fit, PhysicalPoint, PhysicalRect, PixelSize, MAX_COORDINATE_PX};
