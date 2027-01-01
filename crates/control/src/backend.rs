use std::time::Duration;

use async_trait::async_trait;
use mirrorbridge_contracts::{
    BackendKind, Capabilities, CommandAck, CommandEnvelope, ConnectContext, ControlCommand,
    ControlError, DeviceMetrics, HealthReport, OperationIsolation,
};

use crate::BackendEventReceiver;

/// One way to control the phone (spec section 2.6, with ADR-0004).
///
/// One actor owns a backend and makes one call at a time, which `&mut self`
/// enforces. The backend is used as `Box<dyn ControlBackend>`, so that the
/// application can replace it while it runs.
///
/// # Rules for every implementation
///
/// - Reject an impossible command before any I/O. Use
///   [`CommandValidator`](crate::CommandValidator).
/// - Give every I/O operation a time limit, and never retry without a limit.
/// - Never send a command twice, and never decide about the session, the input
///   gate or the geometry epoch.
/// - Keep raw messages of the transport out of every error and log.
///
/// # Dropped futures
///
/// The actor may drop any returned future at any time. **This does not cancel
/// the remote operation.** The backend must tolerate it without a panic and must
/// not start new I/O for the dropped call. The caller records a command whose
/// future was dropped as `Unknown`.
#[async_trait]
pub trait ControlBackend: Send + Sync {
    /// The category of this backend.
    fn kind(&self) -> BackendKind;

    /// The current abilities. Only meaningful while connected.
    fn capabilities(&self) -> Capabilities;

    /// Opens one connection.
    ///
    /// Each attempt needs a new `control_epoch`.
    async fn connect(&mut self, context: ConnectContext) -> Result<Capabilities, ControlError>;

    /// Reads the state of the connection without a visible effect on the phone.
    async fn health_check(&mut self) -> Result<HealthReport, ControlError>;

    /// Reads the size and rotation. `None` if the backend cannot report them.
    async fn device_metrics(&mut self) -> Result<Option<DeviceMetrics>, ControlError>;

    /// Carries out one command, at most once.
    ///
    /// `Ok` means that the backend did its part. It does not prove a visible
    /// effect, and `BackendAcknowledged` can come before the operation ends.
    async fn execute(&mut self, command: CommandEnvelope) -> Result<CommandAck, ControlError>;

    /// Releases everything that is pressed. Safe to repeat, and when nothing is
    /// pressed.
    async fn release_all(&mut self) -> Result<(), ControlError>;

    /// Closes the connection and its event sender. Safe to repeat.
    ///
    /// `Ok` means that nothing of the connection is left, and the same object may connect again.
    /// After an error nobody knows what it still holds. The caller drops the object then and
    /// never uses it again, as after a call that did not return in time. So dropping it must end
    /// everything that it does by itself. Neither the error nor the drop says that the phone
    /// released what was pressed (ADR-0030).
    async fn disconnect(&mut self) -> Result<(), ControlError>;

    /// Hands over the event receiver of the current connection, once.
    ///
    /// `None` after a successful `connect` means that this backend cannot report
    /// events. It must then reject `Swipe`, `LongPress` and `MultiTouch`. A later
    /// call for the same connection also returns `None`, which only means that
    /// the receiver is already taken.
    fn take_events(&mut self) -> Option<BackendEventReceiver> {
        None
    }

    /// Whether an operation of an old connection can affect a new one.
    fn operation_isolation(&self) -> OperationIsolation {
        OperationIsolation::NotGuaranteed
    }

    /// Upper limit for the time that an operation can still act on the phone after its result
    /// became unknown (ADR-0013). `None`: not known.
    ///
    /// The caller asks once for each command, right before it checks for the last time whether
    /// the command may still start, and keeps the answer with the command. No later answer and
    /// no other backend replaces it. The call must return at once: the time that it takes counts
    /// against the command, and [`execute`](Self::execute) does not always follow.
    ///
    /// Only device evidence for this backend and its versions allows a value. The length of the
    /// gesture, a timeout and the longest time that anybody has measured are no such limit.
    /// Without a value, the user cannot confirm that the operation has stopped.
    fn longest_operation(&self, _command: &ControlCommand) -> Option<Duration> {
        None
    }
}
