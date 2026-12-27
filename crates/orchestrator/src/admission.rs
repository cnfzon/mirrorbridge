//! The check directly before a command is handed to the backend.
//!
//! It can only refuse a command. It never opens the gate and changes nothing. It is
//! the whole check of ADR-0002, point 6 except the recent evidence (D4), for which a
//! command can wait. The reducer asks for that before a dispatch.

use mirrorbridge_contracts::{
    CommandEnvelope, ControlCommand, CoordinateMode, ErrorKind, InputGate, StreamEligibility,
};

use crate::geometry::TransformValidity;
use crate::state::{Session, State};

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
    /// The queue is full, and nothing in it can go without harm.
    QueueFull,
    /// The queue was full, and this movement could go without harm.
    Evicted,
    /// Its text or contacts are larger than the whole queue may hold.
    TooLarge,
    /// More keys would be pressed than the state can remember.
    TooManyKeys,
    /// Something that it was meant with is not sent: the rest of its gesture, the press
    /// of its key, a modifier, or the movement that aimed it. Or the gesture was
    /// cancelled.
    GestureEnded,
    /// The iPhone did not answer a probe in time (ADR-0002, point 6, D4).
    NoRecentEvidence,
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
/// The reducer asks this for a waiting command directly before it dispatches it. An
/// answer allows nobody else to send a command. It says nothing about the recent
/// evidence that a new effect needs too, see
/// [`State::has_recent_evidence`](crate::State::has_recent_evidence).
///
/// `CancelGesture` gets no exception from the gate. ADR-0003 allows one, but a
/// closed gate has already ended every gesture, and its cleanup releases it.
///
/// # Errors
///
/// The [`Refusal`] with the first reason that applies.
pub fn admit(state: &State, envelope: &CommandEnvelope, now_us: u64) -> Result<(), Refusal> {
    let now_us = now_us.max(state.core.now_us);
    match &state.core.session {
        Some(session) => admit_to(session, envelope, now_us),
        None => {
            envelope.validate().map_err(Refusal::Rejected)?;
            Err(Refusal::Rejected(ErrorKind::TransportLost))
        }
    }
}

pub(crate) fn admit_to(
    session: &Session,
    envelope: &CommandEnvelope,
    now_us: u64,
) -> Result<(), Refusal> {
    envelope.validate().map_err(Refusal::Rejected)?;
    // Only the cleanup path releases everything (ADR-0003, point 2).
    if envelope.command == ControlCommand::ReleaseAll {
        return Err(Refusal::Rejected(ErrorKind::UnsupportedOperation));
    }
    let lost = Refusal::Rejected(ErrorKind::TransportLost);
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
