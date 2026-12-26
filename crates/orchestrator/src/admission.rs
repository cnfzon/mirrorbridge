//! The check directly before a command is handed to the backend.
//!
//! It can only refuse a command. It never opens the gate and changes nothing.
//! The part of ADR-0002, point 6 that waits for recent evidence (D4) belongs to
//! P1B-3.

use mirrorbridge_contracts::{
    CommandEnvelope, ControlCommand, CoordinateMode, ErrorKind, InputGate, StreamEligibility,
};

use crate::geometry::TransformValidity;
use crate::state::State;

/// Why a command must not be sent. Nothing was sent, so it is `NotSent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Input is closed, for the shown reason.
    GateClosed(InputGate),
    /// The command is not younger than the last opening of the gate.
    CreatedBeforeOpening,
    /// The stream became unsafe after the last event.
    StreamUnsafe,
    /// Another command has not ended.
    Busy,
    /// The command does not fit the session, the connection or the geometry.
    Rejected(ErrorKind),
}

/// The frozen dispatch guard (spec section 3.8), without a change.
#[must_use]
pub fn may_dispatch(
    cmd: &CommandEnvelope,
    session_id: u128,
    control_epoch: u64,
    geometry_epoch: u64,
    capability_revision: u64,
    now_us: u64,
    last_sequence: u64,
) -> bool {
    cmd.session_id == session_id
        && cmd.control_epoch == control_epoch
        && cmd.geometry_epoch == geometry_epoch
        && cmd.capability_revision == capability_revision
        && cmd.sequence > last_sequence
        && now_us < cmd.deadline_us
}

/// Decides whether a command may be sent at this moment.
///
/// Process every waiting event with [`reduce`](crate::reduce) first. After `Ok`,
/// report [`CommandDispatched`](crate::ControlEvent::CommandDispatched) for the
/// same state and time, and begin the I/O after that.
///
/// `CancelGesture` gets no exception from the gate. ADR-0003 allows one, but a
/// closed gate has already ended every gesture, and its cleanup releases it.
///
/// # Errors
///
/// The [`Refusal`] with the first reason that applies.
pub fn admit(state: &State, envelope: &CommandEnvelope, now_us: u64) -> Result<(), Refusal> {
    let now_us = now_us.max(state.core.now_us);
    envelope.validate().map_err(Refusal::Rejected)?;
    // Only the cleanup path releases everything (ADR-0003, point 2).
    if envelope.command == ControlCommand::ReleaseAll {
        return Err(Refusal::Rejected(ErrorKind::UnsupportedOperation));
    }
    let lost = Refusal::Rejected(ErrorKind::TransportLost);
    let session = state.core.session.as_ref().ok_or(lost)?;
    let control = &session.control;
    let capabilities = control.capabilities.as_ref().ok_or(lost)?;
    let validator = control.validator.as_ref().ok_or(lost)?;
    if !may_dispatch(
        envelope,
        session.id,
        control.epoch,
        session.geometry.epoch(),
        capabilities.capability_revision,
        now_us,
        control.last_sequence,
    ) {
        let kind = if (envelope.session_id, envelope.control_epoch) != (session.id, control.epoch) {
            ErrorKind::StaleSession
        } else if envelope.geometry_epoch != session.geometry.epoch() {
            ErrorKind::StaleGeometry
        } else if envelope.capability_revision != capabilities.capability_revision {
            ErrorKind::CapabilityChanged
        } else if envelope.sequence <= control.last_sequence {
            ErrorKind::InvalidSequence
        } else {
            ErrorKind::Timeout
        };
        return Err(Refusal::Rejected(kind));
    }
    if !session.is_open() {
        return Err(Refusal::GateClosed(session.gate()));
    }
    if envelope.created_us <= session.opened_us {
        return Err(Refusal::CreatedBeforeOpening);
    }
    if session.stream.assess(now_us).eligibility == StreamEligibility::Closed {
        return Err(Refusal::StreamUnsafe);
    }
    if control.running.is_some() {
        return Err(Refusal::Busy);
    }
    validator
        .check(envelope, capabilities)
        .map_err(Refusal::Rejected)?;
    let valid = session
        .geometry
        .snapshot()
        .is_some_and(|snapshot| snapshot.validity() == TransformValidity::Valid);
    if needs_transform(&envelope.command, capabilities.coordinate_mode) && !valid {
        return Err(Refusal::Rejected(ErrorKind::StaleGeometry));
    }
    Ok(())
}

/// Whether the command uses a position on the screen. A relative backend ignores
/// the position of a `Scroll` (ADR-0010).
fn needs_transform(command: &ControlCommand, mode: CoordinateMode) -> bool {
    match command {
        ControlCommand::Tap { .. }
        | ControlCommand::Swipe { .. }
        | ControlCommand::LongPress { .. }
        | ControlCommand::MultiTouch { .. }
        | ControlCommand::Touch { .. } => true,
        ControlCommand::Scroll { at, .. } => at.is_some() && mode.accepts_absolute(),
        ControlCommand::MoveRelative { .. }
        | ControlCommand::PointerButton { .. }
        | ControlCommand::Key { .. }
        | ControlCommand::Text { .. }
        | ControlCommand::ClipboardRead
        | ControlCommand::ClipboardWrite { .. }
        | ControlCommand::CancelGesture { .. }
        | ControlCommand::ReleaseAll => false,
    }
}

/// A command that waits for its dispatch. The queue itself belongs to P1B-3.
///
/// `Debug` shows only what the envelope shows.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedCommand {
    /// The command.
    pub envelope: CommandEnvelope,
    /// When it entered the queue, in monotonic microseconds.
    pub queued_us: u64,
}
