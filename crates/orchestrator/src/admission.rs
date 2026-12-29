//! The check directly before a command is handed to the backend.
//!
//! It can only refuse a command. It never opens the gate and changes nothing.
//!
//! It runs twice with the same rules (ADR-0002, point 6). The reducer asks before it
//! dispatches a command, and the actor asks again when it is about to call the backend,
//! because time has passed by then. Only the recent evidence (D4) is a question of its own
//! in the reducer, since a command can wait for it there. It cannot in the actor.

use mirrorbridge_contracts::{
    CommandEnvelope, ControlCommand, CoordinateMode, ErrorKind, InputGate, StreamEligibility,
};

use crate::geometry::TransformValidity;
use crate::liveness::Liveness;
use crate::queue::Rules;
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
    /// The connection has to be checked first, and a gesture is held that cannot wait. This is not
    /// a part of that gesture, and it stood in front of it (ADR-0020).
    CheckIsDue,
    /// The iPhone did not answer a probe in time (ADR-0002, point 6, D4).
    NoRecentEvidence,
    /// Before the backend could be called, something new arrived again and again. So nobody
    /// could say that the state is up to date.
    Unsettled,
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
    let control = &session.control;
    check_moment(session, envelope, control.last_sequence, now_us)?;
    if control.running.is_some() {
        return Err(Refusal::Busy);
    }
    let (Some(validator), Some(capabilities)) = (&control.validator, &control.capabilities) else {
        return Err(LOST);
    };
    validator
        .check(envelope, capabilities)
        .map_err(Refusal::Rejected)?;
    check_position(session, envelope)
}

/// The same decision again, directly before the actor hands the command to the backend.
///
/// The state already counts the command as sent, so its number and its place in a gesture are
/// settled. Everything that the time or an event can change is not: input can have closed, and
/// the evidence can have expired.
pub(crate) fn admit_again(
    session: &Session,
    envelope: &CommandEnvelope,
    now_us: u64,
) -> Result<(), Refusal> {
    let before = envelope.sequence.saturating_sub(1);
    check_moment(session, envelope, before, now_us)?;
    let running = session.control.running.as_ref();
    if running.is_none_or(|command| command.identity != envelope.identity() || command.is_dropped) {
        return Err(Refusal::Rejected(ErrorKind::Cancelled));
    }
    check_position(session, envelope)?;
    if lacks_evidence(session, envelope, now_us) {
        return Err(Refusal::NoRecentEvidence);
    }
    Ok(())
}

/// D4: a command that starts something new needs evidence of less than 250 ms, if the
/// receiver can be asked for it. Otherwise D3 has asked for everything that can be known.
///
/// Nothing else decides about that. The reducer lets such a command wait, and the actor does
/// not hand it over any more.
pub(crate) fn lacks_evidence(session: &Session, envelope: &CommandEnvelope, now_us: u64) -> bool {
    let is_recent =
        |liveness: &Liveness| !liveness.takes_requests() || liveness.has_recent_evidence(now_us);
    envelope.starts_effect() && !session.stream.liveness().is_some_and(is_recent)
}

const LOST: Refusal = Refusal::Rejected(ErrorKind::TransportLost);

/// Everything that depends on the moment: the frozen guard, the gate (D2) and the decision
/// table with the current time (D1 and D3).
fn check_moment(
    session: &Session,
    envelope: &CommandEnvelope,
    last_sequence: u64,
    now_us: u64,
) -> Result<(), Refusal> {
    let control = &session.control;
    let capabilities = control.capabilities.as_ref().ok_or(LOST)?;
    if !may_dispatch(
        envelope,
        session.id,
        control.epoch,
        session.geometry.epoch(),
        capabilities.capability_revision,
        now_us,
        last_sequence,
    ) {
        let kind = if (envelope.session_id, envelope.control_epoch) != (session.id, control.epoch) {
            ErrorKind::StaleSession
        } else if envelope.geometry_epoch != session.geometry.epoch() {
            ErrorKind::StaleGeometry
        } else if envelope.capability_revision != capabilities.capability_revision {
            ErrorKind::CapabilityChanged
        } else if envelope.sequence <= last_sequence {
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
    Ok(())
}

/// A position on the screen needs a valid transform.
fn check_position(session: &Session, envelope: &CommandEnvelope) -> Result<(), Refusal> {
    let mode = session.control.mode().ok_or(LOST)?;
    let snapshot = session.geometry.snapshot();
    let is_valid = snapshot.is_some_and(|s| s.validity() == TransformValidity::Valid);
    if needs_transform(&envelope.command, mode) && !is_valid {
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
