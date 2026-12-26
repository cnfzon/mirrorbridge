use std::fmt;

use crate::{ControlCommand, ErrorKind};

/// How far a command is known to have got (spec section 2.4).
///
/// None of the values proves a visible effect on the phone, and none except
/// [`NotSent`](Self::NotSent) allows the command to be sent again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Proven: nothing was handed to the operating system or the transport.
    NotSent,
    /// Handed to the operating system or the transport. No answer is expected.
    Submitted,
    /// The remote side answered. This may happen before the operation ends.
    BackendAcknowledged,
    /// It may have run, may still be running, or may never have arrived. A
    /// timeout and a dropped future both end here.
    Unknown,
}

/// What identifies one command (spec section 3.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandIdentity {
    /// Session that created the command.
    pub session_id: u128,
    /// Connection that the command was created for.
    pub control_epoch: u64,
    /// Position in the command order of that connection, starting at 1.
    pub sequence: u64,
}

/// A command with everything needed to decide whether it is still valid.
#[derive(Clone, PartialEq)]
pub struct CommandEnvelope {
    /// Session that created the command.
    pub session_id: u128,
    /// Connection that the command was created for.
    pub control_epoch: u64,
    /// Geometry that its position refers to. Only the orchestrator checks it.
    pub geometry_epoch: u64,
    /// Capability revision that it was created for.
    pub capability_revision: u64,

    /// Position in the command order, starting at 1.
    pub sequence: u64,
    /// The gesture that the command belongs to, if any.
    pub gesture_id: Option<u64>,

    /// Creation time in monotonic microseconds.
    pub created_us: u64,
    /// The command may not be sent at or after this time, in monotonic
    /// microseconds. Only the orchestrator checks it.
    pub deadline_us: u64,

    /// What to do. Sensitive.
    pub command: ControlCommand,
}

impl CommandEnvelope {
    /// The identity of the command.
    #[must_use]
    pub const fn identity(&self) -> CommandIdentity {
        CommandIdentity {
            session_id: self.session_id,
            control_epoch: self.control_epoch,
            sequence: self.sequence,
        }
    }

    /// Checks everything that depends on nothing but the envelope: the sequence,
    /// the arguments, and the presence of a gesture ID (ADR-0004, point 10).
    ///
    /// Whether a `MoveRelative` needs a gesture ID depends on the pressed
    /// buttons, so only the backend's validator can check it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidSequence`] for sequence 0 or a wrong gesture ID, and
    /// the errors of [`ControlCommand::validate`].
    pub fn validate(&self) -> Result<(), ErrorKind> {
        if self.sequence == 0 {
            return Err(ErrorKind::InvalidSequence);
        }
        self.command.validate()?;
        let gesture_id_fits = match &self.command {
            ControlCommand::Touch { gesture_id, .. }
            | ControlCommand::CancelGesture { gesture_id } => self.gesture_id == Some(*gesture_id),
            // These have no ID of their own to compare with.
            ControlCommand::Swipe { .. }
            | ControlCommand::LongPress { .. }
            | ControlCommand::MultiTouch { .. }
            | ControlCommand::PointerButton { .. } => self.gesture_id.is_some(),
            ControlCommand::MoveRelative { .. } => true,
            ControlCommand::Tap { .. }
            | ControlCommand::Scroll { .. }
            | ControlCommand::Key { .. }
            | ControlCommand::Text { .. }
            | ControlCommand::ClipboardRead
            | ControlCommand::ClipboardWrite { .. }
            | ControlCommand::ReleaseAll => self.gesture_id.is_none(),
        };
        if gesture_id_fits {
            Ok(())
        } else {
            Err(ErrorKind::InvalidSequence)
        }
    }
}

impl fmt::Debug for CommandEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandEnvelope")
            .field("control_epoch", &self.control_epoch)
            .field("geometry_epoch", &self.geometry_epoch)
            .field("capability_revision", &self.capability_revision)
            .field("sequence", &self.sequence)
            .field("created_us", &self.created_us)
            .field("deadline_us", &self.deadline_us)
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

/// The answer to a command that a backend carried out as far as it can tell.
#[derive(Clone, PartialEq, Eq)]
pub struct CommandAck {
    /// Sequence of the command.
    pub sequence: u64,
    /// Connection that sent the command. An answer from an old one is ignored.
    pub control_epoch: u64,
    /// How far the command got.
    pub delivery: Delivery,
    /// When the backend finished with it, in monotonic microseconds.
    pub completed_us: u64,
    /// Result of `ClipboardRead`. Sensitive.
    pub clipboard_text: Option<String>,
}

impl fmt::Debug for CommandAck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandAck")
            .field("sequence", &self.sequence)
            .field("control_epoch", &self.control_epoch)
            .field("delivery", &self.delivery)
            .field("completed_us", &self.completed_us)
            .finish_non_exhaustive()
    }
}
