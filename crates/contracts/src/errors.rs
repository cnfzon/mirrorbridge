use std::fmt;

use crate::Delivery;

/// Error classification shared by all control backends (spec section 2.5).
///
/// Whether a connection may be retried and whether the original command may be
/// resent are separate decisions. This type answers neither by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// A temporary failure; connection attempts may be retried a bounded number of times.
    Transient,
    /// Authorization expired; retrying is forbidden until the user re-authorizes.
    AuthExpired,
    /// The hardware or operating system lacks the capability.
    HardwareUnsupported,
    /// The transport closed and must be rebuilt.
    TransportLost,

    /// The user or a system policy denied access.
    PermissionDenied,
    /// The backend does not support the requested operation.
    UnsupportedOperation,
    /// A command parameter is outside its contract.
    InvalidArgument,
    /// Commands arrived in an impossible order, such as a move before a down.
    InvalidSequence,

    /// The command belongs to an earlier session or control epoch.
    StaleSession,
    /// The command was created against outdated display geometry.
    StaleGeometry,
    /// Backend capabilities changed after the command was created.
    CapabilityChanged,

    /// The iPhone is locked.
    DeviceLocked,
    /// The operation exceeded its time limit.
    Timeout,
    /// The operation was cancelled.
    Cancelled,
    /// The peer speaks an incompatible protocol or version.
    ProtocolMismatch,
    /// An internal defect.
    Internal,
}

/// Codes of the diagnostic registry (spec section 4.2) that the control
/// contract uses.
pub mod diagnostic {
    /// F19: an operation has an unknown result.
    pub const UNKNOWN_RESULT: &str = "CTL-001";
    /// F20: a release could not be confirmed.
    pub const RELEASE_UNCONFIRMED: &str = "CTL-002";
    /// F22: something arrived from an earlier connection.
    pub const STALE_CALLBACK: &str = "REC-002";
    /// F16: the phone is locked.
    pub const DEVICE_LOCKED: &str = "IOS-001";
    /// The registry has no code for this case.
    pub const NONE: &str = "NONE";
}

/// Why a backend operation failed.
///
/// It has no field for a message, because a message from an adapter can contain
/// device identifiers or raw request data. An adapter converts a foreign error
/// into a kind and a code, and drops the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlError {
    /// What went wrong. Decides whether a connection may be retried.
    pub kind: ErrorKind,
    /// How far the command got. Only `NotSent` proves that nothing happened.
    pub delivery: Delivery,
    /// Code from the diagnostic registry, or [`diagnostic::NONE`].
    pub diagnostic_code: &'static str,
    /// Earliest useful time for another connection attempt, in milliseconds from
    /// now. Never a permission to send the command again.
    pub retry_after_ms: Option<u64>,
}

impl ControlError {
    /// An error with the registry code that fits, and without a retry hint.
    #[must_use]
    pub const fn new(kind: ErrorKind, delivery: Delivery) -> Self {
        let diagnostic_code = match (kind, delivery) {
            (_, Delivery::Unknown) => diagnostic::UNKNOWN_RESULT,
            (ErrorKind::DeviceLocked, _) => diagnostic::DEVICE_LOCKED,
            (ErrorKind::StaleSession, _) => diagnostic::STALE_CALLBACK,
            _ => diagnostic::NONE,
        };
        Self {
            kind,
            delivery,
            diagnostic_code,
            retry_after_ms: None,
        }
    }

    /// An error before any I/O.
    #[must_use]
    pub const fn not_sent(kind: ErrorKind) -> Self {
        Self::new(kind, Delivery::NotSent)
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?}, delivery {:?}, code {}",
            self.kind, self.delivery, self.diagnostic_code
        )
    }
}

impl std::error::Error for ControlError {}
