use mirrorbridge_contracts::ErrorKind;

/// One observable step. A trace contains no arguments of commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceEntry {
    /// Virtual time in microseconds.
    pub at_us: u64,
    /// Session of the connection concerned.
    pub session_id: u128,
    /// Control epoch of the connection concerned.
    pub control_epoch: u64,
    /// Sequence of the command concerned.
    pub sequence: Option<u64>,
    /// What happened.
    pub step: TraceStep,
}

/// How the phone scrolled (ADR-0010).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollKind {
    /// Where the pointer is.
    Relative,
    /// At the position in the command.
    AtPosition,
}

/// The steps of a [`TraceEntry`].
///
/// The steps of a command are separate, because none of them implies the next:
/// received, accepted, dispatched, submitted, remote start, remote end, answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceStep {
    /// A connection attempt began.
    ConnectStarted,
    /// The connection is open.
    Connected,
    /// The connection attempt failed.
    ConnectFailed(ErrorKind),
    /// `disconnect` was called.
    DisconnectCalled,
    /// The connection is closed.
    Disconnected,
    /// A health check ran.
    HealthChecked,
    /// The metrics were read.
    MetricsRead,

    /// `execute` was called.
    Received,
    /// The backend refused before any I/O.
    Rejected(ErrorKind),
    /// The command passed validation. Nothing was sent yet.
    Accepted,
    /// The I/O began. From here on, the phone may act.
    Dispatched,
    /// The transport has the command.
    Submitted,
    /// The phone began to act.
    RemoteStarted,
    /// The pointer moved to another place, because of a motion or a scroll at a
    /// position. The place is not recorded.
    PointerMoved,
    /// The phone scrolled.
    Scrolled(ScrollKind),
    /// The phone finished.
    RemoteExecuted,
    /// The phone refused.
    RemoteRefused(ErrorKind),
    /// The phone dropped the operation, because its connection is gone and the
    /// isolation is verified.
    RemoteAborted,
    /// The answer reached the call that waited for it.
    Acknowledged,
    /// The answer came after the call had ended, on the same connection.
    LateAnswer,
    /// The answer came after its connection had ended. The backend ignores it.
    StaleAnswer,

    /// `release_all` was called.
    CleanupStarted,
    /// Everything is released.
    CleanupSucceeded,
    /// The release could not be confirmed.
    CleanupFailed(ErrorKind),

    /// A scripted or injected fault happened.
    FaultOccurred,
}

/// How often each step happened, for all connections together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MockCounters {
    /// Calls to `execute`.
    pub received: u64,
    /// Commands that passed validation.
    pub accepted: u64,
    /// Commands that were refused before any I/O.
    pub rejected: u64,
    /// Commands whose I/O began.
    pub dispatched: u64,
    /// Commands that the transport took over.
    pub submitted: u64,
    /// Operations that the phone finished.
    pub remote_executions: u64,
    /// Answers that reached the waiting call.
    pub acknowledgements: u64,
    /// Successful calls to `release_all`.
    pub releases: u64,
    /// Dispatched commands whose identity was dispatched before. The mock does
    /// not prevent this, because it is a defect of the caller.
    pub duplicate_dispatches: u64,
    /// Commands dispatched at or after their deadline. Also not prevented.
    pub expired_dispatches: u64,
}
