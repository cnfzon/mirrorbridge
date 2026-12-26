use std::fmt;

use crate::{ErrorKind, Rotation};

/// The category of a control backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// Bluetooth LE mouse and keyboard.
    BleHid,
    /// WebDriverAgent, an authorized developer mode.
    Wda,
    /// A simulation for tests.
    Mock,
}

/// Whether an operation of an old connection can affect a new one (ADR-0004,
/// point 5).
///
/// This is a property of the backend. It is not a result of reconnecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperationIsolation {
    /// An old operation may still run after a reconnect.
    #[default]
    NotGuaranteed,
    /// Device evidence for this backend and its versions shows that it cannot.
    /// An assumption is not enough. No real backend has this evidence today.
    Verified,
}

/// Everything a backend needs to open one connection.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectContext {
    /// The session that owns the connection.
    pub session_id: u128,
    /// Identifies this attempt. The caller increments it before every attempt.
    pub control_epoch: u64,
    /// Which device to connect to. Sensitive: it can be a device identifier.
    pub device_ref: String,
    /// Limit for the whole attempt, in milliseconds.
    pub timeout_ms: u64,
}

impl fmt::Debug for ConnectContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectContext")
            .field("control_epoch", &self.control_epoch)
            .field("timeout_ms", &self.timeout_ms)
            .finish_non_exhaustive()
    }
}

/// Size and rotation of the coordinate system that a backend addresses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceMetrics {
    /// Width in iOS logical points.
    pub width_pt: f64,
    /// Height in iOS logical points.
    pub height_pt: f64,
    /// Physical pixels per point.
    pub scale: f64,
    /// Rotation from control coordinates to the displayed picture.
    pub rotation: Rotation,
}

impl DeviceMetrics {
    /// Rejects sizes and scales that are not finite and positive.
    ///
    /// This does not show that the metrics are current or match the picture.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidArgument`].
    pub fn validate(self) -> Result<Self, ErrorKind> {
        let valid = |v: f64| v.is_finite() && v > 0.0;
        if valid(self.width_pt) && valid(self.height_pt) && valid(self.scale) {
            Ok(self)
        } else {
            Err(ErrorKind::InvalidArgument)
        }
    }
}

/// Result of a health check, which has no visible effect on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthReport {
    /// The transport is open.
    pub connected: bool,
    /// The authorization is valid.
    pub authenticated: bool,
    /// Whether the phone is locked, or `None` if the backend cannot tell.
    pub device_locked: Option<bool>,
    /// Round-trip time in milliseconds, if it was measured.
    pub rtt_ms: Option<u64>,
    /// When the state was observed, in monotonic microseconds.
    pub observed_us: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_is_not_guaranteed_by_default() {
        assert_eq!(
            OperationIsolation::default(),
            OperationIsolation::NotGuaranteed
        );
    }

    #[test]
    fn metrics_must_be_finite_and_positive() {
        let good = DeviceMetrics {
            width_pt: 390.0,
            height_pt: 844.0,
            scale: 3.0,
            rotation: Rotation::R0,
        };
        assert_eq!(good.validate(), Ok(good));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            for metrics in [
                DeviceMetrics {
                    width_pt: bad,
                    ..good
                },
                DeviceMetrics {
                    height_pt: bad,
                    ..good
                },
                DeviceMetrics { scale: bad, ..good },
            ] {
                assert_eq!(metrics.validate(), Err(ErrorKind::InvalidArgument));
            }
        }
    }
}
