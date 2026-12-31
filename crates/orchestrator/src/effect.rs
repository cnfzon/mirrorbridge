//! Everything that the reducer asks for.
//!
//! An effect names the session and the epoch or request that its answer has to
//! carry. The order of the variants is the order in which one step emits them:
//! whatever makes the phone safe comes first.

use mirrorbridge_contracts::{diagnostic, CommandIdentity};
use mirrorbridge_coord::{Dpi, PhysicalRect};

use crate::event::ControlTarget;
use crate::recovery::{Path, RecoveryQuestion};

/// Upper limit for the effects of one transition.
pub const MAX_EFFECTS: usize = 16;

/// Upper limit for the effects of one call of [`reduce_batch`](crate::reduce_batch).
/// The limit has a reserve: `docs/phase-1b3-s3-design.md` derives at most 39 for what an
/// actor can collect, and `tests/bounds.rs` looks for more of every kind.
pub const MAX_BATCH_EFFECTS: usize = 96;

/// An output of [`reduce`](crate::reduce). The executor performs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    /// Stop waiting for a command, and report how far it got.
    DropCommand(CommandIdentity),
    /// Call `release_all()`, never at the same time as another call, and with a
    /// time limit of 1,000 ms.
    Release {
        /// The session.
        session_id: u128,
        /// The connection.
        control_epoch: u64,
        /// The request.
        cleanup_id: u64,
        /// The call within the request.
        attempt: u32,
    },
    /// Close the connection.
    Disconnect {
        /// The session.
        session_id: u128,
        /// The connection.
        control_epoch: u64,
    },
    /// Stop the receiver.
    StopReceiver {
        /// The session.
        session_id: u128,
        /// The stream.
        stream_epoch: u64,
    },
    /// Start the receiver, or start it again, and wait for an iPhone.
    StartReceiver {
        /// The session.
        session_id: u128,
        /// The new stream.
        stream_epoch: u64,
    },
    /// Replace only the decoder. The stream and the control go on.
    RebuildDecoder {
        /// The session.
        session_id: u128,
        /// The stream.
        stream_epoch: u64,
    },
    /// Replace only the renderer. The stream and the control go on.
    RebuildRenderer {
        /// The session.
        session_id: u128,
        /// The stream.
        stream_epoch: u64,
    },
    /// Send one probe to the iPhone, and report
    /// [`ProbeSent`](crate::StreamEvent::ProbeSent) with the time when it left. This
    /// effect itself is no evidence.
    ///
    /// A probe for another epoch than the current one can be dropped. There is no
    /// second request before the report.
    SendProbe {
        /// The session.
        session_id: u128,
        /// The stream.
        stream_epoch: u64,
        /// The report and the answer carry it. No other probe of the process has it.
        probe_id: u64,
    },
    /// Open a control connection.
    Connect {
        /// The session.
        session_id: u128,
        /// The new connection.
        control_epoch: u64,
        /// What to connect to.
        target: ControlTarget,
    },
    /// Read health, capabilities and metrics.
    ReadState {
        /// The session.
        session_id: u128,
        /// The connection.
        control_epoch: u64,
        /// The answer carries it.
        request_id: u64,
    },
    /// Read the metrics and the orientation, not a stored value.
    ReadGeometry {
        /// The session.
        session_id: u128,
        /// The connection.
        control_epoch: u64,
        /// The answer carries it.
        request_id: u64,
    },
    /// Draw a frame with a new layout and report it.
    PresentGeometry(PresentationRequest),
    /// Hand [`State::outgoing`](crate::State::outgoing) to the backend, once. The state
    /// already counts it as sent, so the result has to be reported with
    /// [`CommandFinished`](crate::ControlEvent::CommandFinished) in any case.
    Dispatch(CommandIdentity),
    /// Close this question. Something that it depends on has changed, so no answer to it counts
    /// any more. An answered question gets no such effect.
    WithdrawRecovery {
        /// The session.
        session_id: u128,
        /// The number of the question.
        request_id: u64,
    },
    /// Ask the user this question, see [`RecoveryQuestion`]. The answer is
    /// [`Event::RecoveryConfirmed`](crate::Event::RecoveryConfirmed). There is one question at a
    /// time.
    AskRecovery(RecoveryQuestion),
    /// Tell the diagnostics.
    Report(Report),
}

/// The layout that the user interface has to show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresentationRequest {
    /// The session.
    pub session_id: u128,
    /// The answer carries it.
    pub stream_epoch: u64,
    /// The answer carries it.
    pub control_epoch: u64,
    /// The answer carries it.
    pub geometry_epoch: u64,
    /// The answer carries the revision of the frame that was shown.
    pub geometry_revision: u64,
    /// The oldest frame that may be shown.
    pub frame_id: u64,
    /// Where the picture is drawn, in physical pixels.
    pub content: PhysicalRect,
    /// The scaling that belongs to `content`.
    pub dpi: Dpi,
}

/// Something that the diagnostics should record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// A command has an unknown result.
    UnknownResult,
    /// The session ended before a release was confirmed.
    ReleaseUnconfirmed,
    /// The phone is locked.
    DeviceLocked,
    /// The picture and the control window disagree about the direction.
    GeometryMismatch,
    /// The geometry is not confirmed after 500 ms.
    GeometryDelayed,
    /// The backend reported an error that this call cannot cause, or the actor
    /// dispatched a command that was not admitted.
    InternalDefect,
    /// The doubt about an unknown result ended on this path. The result stays unknown.
    DoubtEnded(Path),
    /// The user confirmed that nothing from before is pressed any more, and a release and a
    /// check after that worked.
    ReleaseConfirmed,
}

impl Report {
    /// The code of the diagnostic registry (spec section 4.2).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnknownResult => diagnostic::UNKNOWN_RESULT,
            Self::ReleaseUnconfirmed => diagnostic::RELEASE_UNCONFIRMED,
            Self::DeviceLocked => diagnostic::DEVICE_LOCKED,
            Self::GeometryMismatch => "GEO-001",
            Self::GeometryDelayed
            | Self::InternalDefect
            | Self::DoubtEnded(_)
            | Self::ReleaseConfirmed => diagnostic::NONE,
        }
    }
}

impl Effect {
    pub(crate) const fn rank(&self) -> u8 {
        match self {
            Self::DropCommand(_) => 0,
            Self::Release { .. } => 1,
            Self::Disconnect { .. } => 2,
            Self::StopReceiver { .. } => 3,
            Self::StartReceiver { .. } => 4,
            Self::RebuildDecoder { .. } => 5,
            Self::RebuildRenderer { .. } => 6,
            Self::SendProbe { .. } => 7,
            Self::Connect { .. } => 8,
            Self::ReadState { .. } => 9,
            Self::ReadGeometry { .. } => 10,
            Self::PresentGeometry(_) => 11,
            Self::Dispatch(_) => 12,
            Self::WithdrawRecovery { .. } => 13,
            Self::AskRecovery(_) => 14,
            Self::Report(_) => 15,
        }
    }
}
