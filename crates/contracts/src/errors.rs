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
