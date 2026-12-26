//! Evidence that no production code can create yet.
//!
//! The constructors exist only with the feature `test-fixtures`. P3 designs how
//! the user confirms a target (SR-13) and what proves the same device. P4B
//! records test W4.

use mirrorbridge_contracts::{Orientation, Rotation};

/// The user confirmed that the mirrored phone is the controlled one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetConfirmation {
    pub(crate) session_id: u128,
    pub(crate) stream_epoch: u64,
    pub(crate) control_epoch: u64,
}

#[cfg(feature = "test-fixtures")]
impl TargetConfirmation {
    /// A confirmation for tests. It is never evidence about a real device.
    #[must_use]
    pub const fn for_test(session_id: u128, stream_epoch: u64, control_epoch: u64) -> Self {
        Self {
            session_id,
            stream_epoch,
            control_epoch,
        }
    }
}

/// Proof that a new stream comes from the same phone as the one before (D2).
///
/// An address, a name, a resolution or an identical picture is never a proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SameDeviceProof(());

#[cfg(feature = "test-fixtures")]
impl SameDeviceProof {
    /// A proof for tests. It is never evidence about a real device.
    #[must_use]
    pub const fn for_test() -> Self {
        Self(())
    }
}

/// The versions that a W4 record belongs to (ADR-0005, point 5).
///
/// The adapters assign the numbers. Equal numbers mean equal versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Versions {
    /// Version of the receiver.
    pub receiver: u32,
    /// Version of the control backend, for example WDA.
    pub backend: u32,
    /// Major version of iOS.
    pub ios_major: u16,
    /// Class of the device model.
    pub model_class: u16,
}

/// Which orientations passed test W4, and with which rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrientationRecords {
    versions: Versions,
    /// In the order portrait, upside down, landscape left, landscape right.
    passed: [Option<Rotation>; 4],
}

impl OrientationRecords {
    #[cfg(feature = "test-fixtures")]
    /// Records for tests. They are never evidence about a real device.
    #[must_use]
    pub const fn for_test(versions: Versions, passed: [Option<Rotation>; 4]) -> Self {
        Self { versions, passed }
    }

    /// The tested rotation, if this orientation passed with these versions. A
    /// result never extends to another orientation.
    pub(crate) fn rotation(
        &self,
        versions: Option<Versions>,
        orientation: Orientation,
    ) -> Option<Rotation> {
        if versions != Some(self.versions) {
            return None;
        }
        let index = match orientation {
            Orientation::Portrait => 0,
            Orientation::PortraitUpsideDown => 1,
            Orientation::LandscapeLeft => 2,
            Orientation::LandscapeRight => 3,
            Orientation::Unknown => return None,
        };
        self.passed[index]
    }
}
