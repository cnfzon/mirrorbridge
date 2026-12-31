//! Everything that the reducer reacts to.
//!
//! Each event names the session, and where one exists, the epoch or the request
//! that it belongs to. An event with another identity changes nothing except a
//! counter.

use std::fmt;

use mirrorbridge_contracts::{
    BackendKind, Capabilities, CommandEnvelope, ControlError, Delivery, DeviceMetrics, ErrorKind,
    HealthReport, OperationIsolation,
};
use mirrorbridge_control::EventSnapshot;
use mirrorbridge_coord::{Dpi, PhysicalRect};

use crate::evidence::{OrientationRecords, SameDeviceProof, TargetConfirmation, Versions};
use crate::geometry::{GeometryReading, OrientationReading, ReadRefusal};
use crate::liveness::{EvidenceSupport, Frame, PipelineHealth, PipelineReport};
use crate::recovery::RecoveryConfirmation;

/// An opaque in-process name for a device. The application maps it to the real
/// identifier, which never reaches this crate.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DeviceHandle(u64);

impl DeviceHandle {
    /// Wraps a number that the application chose.
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self(number)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Hides the number, because it stands for a device (ADR-0004, point 8).
impl fmt::Debug for DeviceHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceHandle").finish_non_exhaustive()
    }
}

/// What to control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlTarget {
    /// Category of the backend.
    pub backend: BackendKind,
    /// The device, or `None` if the backend cannot identify it.
    pub device: Option<DeviceHandle>,
    /// The user turned on experimental abilities.
    pub allow_experimental: bool,
}

/// What a receiver shows about the sender. For display only.
///
/// It is **never** a proof of the same device (D2). The numbers are fingerprints
/// that the adapter computes. `Debug` hides them.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct SenderAppearance {
    /// Fingerprint of the address.
    pub address: Option<u64>,
    /// Fingerprint of the device name.
    pub name: Option<u64>,
}

impl fmt::Debug for SenderAppearance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SenderAppearance").finish_non_exhaustive()
    }
}

/// An input of [`reduce`](crate::reduce).
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Only time passed. Send it at [`next_deadline`](crate::next_deadline).
    Tick,
    /// The user starts a session. The caller chose a new random ID.
    ///
    /// The reducer refuses the ID of the last session. It cannot remember every
    /// older one in bounded memory, so the caller must never use an ID twice.
    /// Results of an old connection stay without effect even then, because no epoch
    /// is used twice in one process.
    Start {
        /// The new session.
        session_id: u128,
        /// What to control, or `None` for mirror-only.
        control: Option<ControlTarget>,
        /// Any number, best a different one for each session. The random part of every delay
        /// follows from it, so the same events give the same delays (RT-06-15). It is no
        /// secret, and nothing depends on it being hard to guess.
        retry_seed: u64,
    },
    /// From the user, for a session.
    User {
        /// The session.
        session_id: u128,
        /// What the user did.
        event: UserEvent,
    },
    /// The user did something on the phone's picture. The command waits in the queue
    /// until it can be sent, see [`State::results`](crate::State::results).
    Command {
        /// The stream whose picture the user saw.
        stream_epoch: u64,
        /// The window numbers its commands from 1 in increasing order within a session.
        /// A number that is not higher than the last one is ignored without a result.
        /// Together with the session in the envelope, it is the
        /// [`InputIdentity`](crate::InputIdentity) of the command.
        input_id: u64,
        /// The command. Its sequence must be 0, because the reducer chooses it. The
        /// reducer also limits the time until the deadline.
        envelope: Box<CommandEnvelope>,
    },
    /// Something that the user did was lost before it reached the reducer: the end of
    /// something pressed, a movement, or a modifier. Nobody knows any more what the user
    /// holds, so everything is released and whatever waits is refused (ADR-0003, G3).
    InputLost {
        /// The session that the input was for.
        session_id: u128,
    },
    /// The user confirmed the target.
    TargetConfirmed(TargetConfirmation),
    /// The user answered an [`Effect::AskRecovery`](crate::Effect::AskRecovery). It opens
    /// nothing: a new release and a new check follow, and only they end something.
    RecoveryConfirmed(Box<RecoveryConfirmation>),
    /// From the window.
    Ui {
        /// The session.
        session_id: u128,
        /// What happened.
        event: UiEvent,
    },
    /// From the receiver, the decoder or the renderer.
    Stream {
        /// The session.
        session_id: u128,
        /// The epoch that the receiver was started for.
        stream_epoch: u64,
        /// What happened.
        event: StreamEvent,
    },
    /// From the actor: the application was told to start the receiver of this epoch, at
    /// `called_us`. That can be after the decision, because nobody knows when a thread goes on.
    /// The limit of automatic starts counts from here. It says nothing about the receiver.
    ReceiverStarted {
        /// The session.
        session_id: u128,
        /// The epoch that the receiver was started for.
        stream_epoch: u64,
        /// When [`Ports::perform`](crate::Ports::perform) had returned.
        called_us: u64,
    },
    /// From the actor that owns the control backend.
    Control {
        /// The session.
        session_id: u128,
        /// The epoch of the connection.
        control_epoch: u64,
        /// What happened.
        event: ControlEvent,
    },
    /// Starts a reconnect that waits now, whatever its schedule says. Only for tests. In a
    /// product, nobody outside the state can start one.
    #[cfg(feature = "test-fixtures")]
    AttemptDue {
        /// The session.
        session_id: u128,
        /// Which side reconnects.
        subsystem: Subsystem,
        /// The attempt that the state asks for.
        attempt_id: u64,
    },
    /// The W4 records changed. `None` if no record counts any more.
    RecordsChanged(Option<OrientationRecords>),
    /// The versions of the receiver, the backend, iOS or the device class changed.
    VersionsChanged(Option<Versions>),
}

/// Largest number of events in one call of [`reduce_batch`](crate::reduce_batch). The actor
/// can collect 89 at most, so 3 are a reserve.
pub const MAX_BATCH_EVENTS: usize = 92;

impl Event {
    /// The session of an event. Records and versions belong to the process.
    pub(crate) const fn session(&self) -> Option<u128> {
        match self {
            Self::Start { session_id, .. }
            | Self::User { session_id, .. }
            | Self::Ui { session_id, .. }
            | Self::Stream { session_id, .. }
            | Self::ReceiverStarted { session_id, .. }
            | Self::InputLost { session_id }
            | Self::Control { session_id, .. } => Some(*session_id),
            #[cfg(feature = "test-fixtures")]
            Self::AttemptDue { session_id, .. } => Some(*session_id),
            Self::TargetConfirmed(confirmation) => Some(confirmation.session_id),
            Self::RecoveryConfirmed(confirmation) => Some(confirmation.session_id()),
            Self::Command { envelope, .. } => Some(envelope.session_id),
            Self::RecordsChanged(_) | Self::VersionsChanged(_) | Self::Tick => None,
        }
    }

    /// The place of its source in a batch. See [`reduce_batch`](crate::reduce_batch).
    pub(crate) const fn rank(&self) -> u8 {
        match self {
            // A session has to exist before anything of it counts.
            Self::Start { .. } => 0,
            // Nothing was called, so a stop in the same batch has nothing to close.
            Self::Control {
                event: ControlEvent::CommandFinished { .. } | ControlEvent::ConnectWithheld,
                ..
            } => 1,
            Self::User {
                event: UserEvent::Stop,
                ..
            } => 2,
            // What the backend reported while it connected belongs to this connection. It
            // opens nothing by itself.
            Self::Control {
                event:
                    ControlEvent::Connected { .. }
                    | ControlEvent::ConnectFailed {
                        failure:
                            Failure {
                                kind: ErrorKind::DeviceLocked,
                                ..
                            },
                        ..
                    },
                ..
            }
            // Before anything that this receiver says.
            | Self::ReceiverStarted { .. } => 3,
            Self::Control {
                event: ControlEvent::Observed(_),
                ..
            } => 4,
            // News about the phone too. If the user leaves it in the same batch, the lock comes
            // first and is remembered.
            Self::Control { event, .. } if event.shows_lock() || event.ends_link().is_some() => 5,
            Self::InputLost { .. } => 6,
            Self::RecordsChanged(_) | Self::VersionsChanged(_) => 7,
            // What can open input comes after everything that closes it. Otherwise it
            // would open and close again, with one more cleanup.
            Self::Ui {
                event: UiEvent::GeometryPresented { .. },
                ..
            } => 13,
            Self::Ui { .. } => 8,
            Self::User { .. } => 9,
            Self::Stream { .. } => 10,
            #[cfg(feature = "test-fixtures")]
            Self::AttemptDue { .. } => 11,
            Self::Control { .. } => 12,
            Self::TargetConfirmed(_) => 14,
            Self::RecoveryConfirmed(_) => 15,
            Self::Tick => 16,
            Self::Command { .. } => 17,
        }
    }

    /// The user answers what the window showed before the batch. Whatever else is in the
    /// batch cannot be meant: a loss that nobody has seen, or a phone that connects only now.
    pub(crate) const fn answers_the_window(&self) -> bool {
        matches!(
            self,
            Self::TargetConfirmed(_)
                | Self::RecoveryConfirmed(_)
                | Self::User {
                    event: UserEvent::Reauthorized | UserEvent::RetryControl,
                    ..
                }
        )
    }
}

/// The two sides that connect and fail independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subsystem {
    /// The picture.
    Stream,
    /// The control.
    Control,
}

/// Decisions of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserEvent {
    /// End the session.
    Stop,
    /// Use another backend or device, or add control to a mirror-only session.
    SelectControl(ControlTarget),
    /// Connect control again now, or have a phone checked that was locked. Refused without
    /// authorization.
    RetryControl,
    /// The control is authorized again.
    Reauthorized,
}

/// Events of the window that shows the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UiEvent {
    /// The area for the picture changed, in physical pixels. `None` if nothing can
    /// be shown, for example in a minimized window.
    AreaChanged(Option<PhysicalRect>),
    /// The scaling changed, in place or by a move to another monitor.
    DpiChanged(Dpi),
    /// The answer to [`Effect::PresentGeometry`](crate::Effect::PresentGeometry).
    /// It is no new frame and no evidence that the stream lives.
    GeometryPresented {
        /// Copied from the request.
        stream_epoch: u64,
        /// Copied from the request.
        control_epoch: u64,
        /// Copied from the request.
        geometry_epoch: u64,
        /// Geometry revision of the shown frame.
        geometry_revision: u64,
        /// The shown frame: the requested one or a newer one.
        frame_id: u64,
    },
}

/// Data that arrived but proves nothing about the picture (ADR-0002, point 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherTraffic {
    /// Bytes, or a part of a frame.
    PartialData,
    /// Audio packets.
    Audio,
    /// A keepalive of the connection.
    KeepAlive,
    /// The receiver process answered.
    ReceiverAnswer,
}

/// Events of one stream epoch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StreamEvent {
    /// An iPhone connected. The evidence of the epoch starts now.
    SenderConnected {
        /// Which evidence the receiver delivers.
        support: EvidenceSupport,
        /// Proof that this is the phone of the last stream epoch.
        same_device: Option<SameDeviceProof>,
        /// For display only, never a proof.
        appearance: SenderAppearance,
    },
    /// A probe was really sent. Only now it can become evidence.
    ProbeSent {
        /// The ID from [`Effect::SendProbe`](crate::Effect::SendProbe). A receiver
        /// that takes no requests counts its own probes upwards within the epoch.
        probe_id: u64,
        /// When it left, in monotonic microseconds. A late report must not make the
        /// answer look younger.
        ///
        /// A time after the time of the transition is refused, here and in the other
        /// events. So read the events first, and the clock after them. Report the
        /// sending of a probe before its answer.
        sent_us: u64,
    },
    /// The iPhone answered a probe (E1). A late report only makes the answer look
    /// slower, so it needs no time of its own.
    ProbeAnswered {
        /// The answered probe.
        probe_id: u64,
    },
    /// A periodic message of the iPhone arrived (E2).
    PeriodicMessage {
        /// When it arrived, in monotonic microseconds.
        received_us: u64,
    },
    /// A complete new frame was presented (E3).
    FramePresented(Frame),
    /// The decoder and renderer changed their state. For an adapter that knows only
    /// the result. It replaces the last report.
    PipelineChanged(PipelineHealth),
    /// What waits in the pipeline changed. It replaces the last report.
    PipelineReported(PipelineReport),
    /// Frames are missing. The picture is invalid until the next random access
    /// point.
    FramesMissing,
    /// The stream has a new geometry. A frame that shows it may follow.
    GeometryRevised {
        /// Increases within the epoch.
        revision: u64,
    },
    /// Something arrived that is no evidence.
    Other(OtherTraffic),
    /// The transport closed.
    TransportClosed,
    /// The receiver cannot continue, and a new attempt would not help.
    Fatal,
    /// The answer to [`Effect::StopReceiver`](crate::Effect::StopReceiver).
    Stopped,
}

/// Why something of the control connection failed: the part of a [`ControlError`] that the state
/// needs.
///
/// Whether a command was delivered is not in here, because it has its own field in
/// [`CommandFinished`](ControlEvent::CommandFinished). The hint is never a permission to send a
/// command again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    /// What went wrong. It alone decides whether another connection is tried.
    pub kind: ErrorKind,
    /// The backend expects no success before this time, in milliseconds from now (ADR-0026).
    /// `None` if the backend did not say so, or if it did not answer at all.
    pub retry_after_ms: Option<u64>,
}

impl From<ErrorKind> for Failure {
    fn from(kind: ErrorKind) -> Self {
        Self {
            kind,
            retry_after_ms: None,
        }
    }
}

impl From<&ControlError> for Failure {
    fn from(error: &ControlError) -> Self {
        Self {
            kind: error.kind,
            retry_after_ms: error.retry_after_ms,
        }
    }
}

/// What a check of the control connection found.
#[derive(Debug, Clone, PartialEq)]
pub struct StateReading {
    /// The health check.
    pub health: HealthReport,
    /// The current abilities.
    pub capabilities: Capabilities,
    /// The metrics. `None` if only their read failed, or if the backend has none. The health
    /// check counts all the same (ADR-0017).
    pub metrics: Option<DeviceMetrics>,
    /// The metrics came after the limit of the check. They carry no time of their own, so they
    /// can only show that something has changed (ADR-0021).
    pub are_metrics_late: bool,
    /// Orientation readings, at most one for each source.
    pub orientations: [Option<OrientationReading>; 2],
}

/// Events of one control epoch.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlEvent {
    /// `connect` succeeded.
    Connected {
        /// The abilities of the connection.
        capabilities: Box<Capabilities>,
        /// The backend handed over an event receiver.
        reports_events: bool,
        /// What the backend declares for this connection, read after `connect` returned.
        isolation: OperationIsolation,
        /// When the backend was called, at the latest. That can be long after the state asked
        /// for it, and the limits of the reconnects count from here (CR-52).
        called_us: u64,
    },
    /// `connect` failed, or its time limit passed.
    ConnectFailed {
        /// As for [`Connected`](Self::Connected). Without a backend, when there was none.
        called_us: u64,
        /// Why. After a [`Timeout`](ErrorKind::Timeout), the backend may hold half a link, so
        /// the state closes it like any other (KI-39).
        failure: Failure,
    },
    /// The actor did not call `connect` for an automatic attempt, and it will not: the five
    /// minutes of a locked phone were over at its last look at the clock (ADR-0024, rule 5). So
    /// nothing failed, and nothing has to be closed.
    ConnectWithheld,
    /// One read of the backend's event receiver.
    Observed(Box<EventSnapshot>),
    /// The first part of the answer to [`Effect::ReadState`](crate::Effect::ReadState): the
    /// health check has ended, and the metrics are still to come. So whatever interrupts the
    /// second part cannot hide what the first one found (CR-18).
    HealthChecked {
        /// Copied from the request.
        request_id: u64,
        /// When the backend was called. The answer says nothing about the time before.
        began_us: u64,
        /// What the health check said.
        health: HealthReport,
        /// The revision of the abilities after it. The abilities themselves come with the
        /// whole answer.
        capability_revision: u64,
    },
    /// The answer to [`Effect::ReadState`](crate::Effect::ReadState).
    StateRead {
        /// Copied from the request.
        request_id: u64,
        /// When the backend was called. The answer says nothing about the time before.
        began_us: u64,
        /// The state, or why it could not be read.
        result: Result<Box<StateReading>, Failure>,
    },
    /// The answer to [`Effect::ReadGeometry`](crate::Effect::ReadGeometry).
    GeometryRead {
        /// Copied from the request.
        request_id: u64,
        /// The values. A failed read has none.
        reading: GeometryReading,
    },
    /// `release_all` returned, or its time limit passed.
    CleanupFinished {
        /// Copied from the request.
        cleanup_id: u64,
        /// Copied from the request.
        attempt: u32,
        /// When the backend was called. The answer says nothing about the time before.
        began_us: u64,
        /// The result.
        result: Result<(), Failure>,
    },
    /// A test sends a command past the queue. It checked it with
    /// [`admit`](crate::admit) on this same state. In a product only the reducer
    /// decides about a dispatch.
    #[cfg(feature = "test-fixtures")]
    CommandDispatched(Box<CommandEnvelope>),
    /// The command ended, or the actor dropped it.
    CommandFinished {
        /// The command.
        sequence: u64,
        /// How far it got. Nothing overrules it.
        delivery: Delivery,
        /// Why it failed, if the backend said so. It tells something about the connection
        /// and never about the command: whether it may be sent again is no question.
        error: Option<Failure>,
        /// How long the operation can still act after an unknown result, in microseconds. The
        /// backend declared it for this command before the call
        /// ([`longest_operation`](mirrorbridge_control::ControlBackend::longest_operation)).
        /// `None` if it declared nothing. The state uses it only for a doubt.
        longest_us: Option<u64>,
    },
    /// `disconnect` returned.
    Disconnected,
}

impl ControlEvent {
    /// The answer of the backend says that the phone is locked. It never opens input.
    pub(crate) const fn shows_lock(&self) -> bool {
        match self {
            Self::HealthChecked { health, .. } => matches!(health.device_locked, Some(true)),
            Self::StateRead {
                result: Ok(reading),
                ..
            } => matches!(reading.health.device_locked, Some(true)),
            Self::StateRead {
                result: Err(failure),
                ..
            }
            | Self::CleanupFinished {
                result: Err(failure),
                ..
            } => matches!(failure.kind, ErrorKind::DeviceLocked),
            Self::GeometryRead { reading, .. } => {
                let refusal = reading.refusal.as_ref();
                matches!(refusal, Some(refusal) if matches!(refusal.failure.kind, ErrorKind::DeviceLocked))
            }
            _ => false,
        }
    }

    /// The error in the answer to a call, if it is about more than a value that is missing.
    pub(crate) const fn failure(&self) -> Option<Failure> {
        match self {
            Self::ConnectFailed { failure, .. }
            | Self::StateRead {
                result: Err(failure),
                ..
            }
            | Self::CleanupFinished {
                result: Err(failure),
                ..
            } => Some(*failure),
            Self::CommandFinished { error, .. } => *error,
            Self::GeometryRead { reading, .. } => match reading.refusal {
                Some(ReadRefusal { failure, .. }) => Some(failure),
                None => None,
            },
            _ => None,
        }
    }

    /// The answer to a question says that its connection is over: the link is gone or the
    /// authorization, or the backend cannot or may not work with this phone. That is final for
    /// the connection, so it counts also if nobody waits for the answer any more.
    pub(crate) const fn ends_link(&self) -> Option<Failure> {
        let health = match self {
            Self::HealthChecked { health, .. } => health,
            Self::StateRead {
                result: Ok(reading),
                ..
            } => &reading.health,
            Self::StateRead {
                result:
                    Err(
                        failure @ Failure {
                            kind:
                                ErrorKind::AuthExpired
                                | ErrorKind::TransportLost
                                | ErrorKind::StaleSession
                                | ErrorKind::PermissionDenied
                                | ErrorKind::HardwareUnsupported
                                | ErrorKind::ProtocolMismatch,
                            ..
                        },
                    ),
                ..
            } => return Some(*failure),
            Self::GeometryRead { reading, .. } => {
                return match reading.refusal {
                    Some(ReadRefusal { failure, .. })
                        if !matches!(failure.kind, ErrorKind::DeviceLocked) =>
                    {
                        Some(failure)
                    }
                    _ => None,
                };
            }
            _ => return None,
        };
        // A dead link says nothing about the authorization. The next one will.
        let kind = if !health.connected {
            ErrorKind::TransportLost
        } else if !health.authenticated {
            ErrorKind::AuthExpired
        } else {
            return None;
        };
        Some(Failure {
            kind,
            retry_after_ms: None,
        })
    }
}
