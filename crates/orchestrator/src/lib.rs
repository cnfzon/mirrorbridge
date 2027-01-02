//! The deterministic core of a MirrorBridge session.
//!
//! [`reduce`] takes a [`State`], an [`Event`] and the time, and returns the next
//! state and a bounded list of [`Effect`]s. It performs no I/O, reads no clock
//! and creates no random value, so the same events at the same times always give
//! the same result. [`reduce_batch`] does the same for everything that is ready at one
//! moment. The [`Actor`] owns the state and the backend: it collects the events of its
//! [`inbox`](inbox()), performs the effects and reports their results as new events.
//!
//! # One transition
//!
//! 1. **Identity.** An event of another session, epoch or request changes nothing
//!    except a counter, not even the time. The only addition is a late command of the
//!    session that ended last: its number is remembered, so that it gets one result.
//! 2. **Time.** The time never goes back. Every deadline up to now is processed
//!    first, in order and at its own time. A deadline at the same moment as the
//!    event comes before the event. Then the identity is checked again.
//! 3. **Event.** The part of the state that the event belongs to changes.
//! 4. **Consequences.** In a fixed order: stream, geometry, closing causes, commands
//!    whose time is over, one cleanup request if the gate closed or something pressed
//!    cannot end normally, control, at most one dispatch, teardown.
//! 5. **Effects.** Sorted by the order of the variants of [`Effect`], within each
//!    deadline and within the event. A request to the receiver is left out if a later
//!    moment of the transition ended its stream.
//!
//! There are no timer effects. The actor sets its [`Timer`] to [`next_deadline`], and a
//! batch without events lets the time pass. Whoever drives [`reduce`] without the actor
//! sends [`Event::Tick`] then.
//!
//! # Commands
//!
//! The window submits commands with [`Event::Command`]. They wait in a queue, are merged
//! with their neighbors where that keeps the meaning, and go to the backend one at a
//! time with [`Effect::Dispatch`]. The command itself is in [`State::outgoing`], and
//! [`State::take_outgoing`] hands it out once. Every command of the current and of the last session gets exactly one [`CommandResult`] in
//! [`State::results`], under its [`InputIdentity`]. A closed gate empties the queue, so
//! nothing survives a reconnect, a rotation or a stop.
//!
//! # Health checks
//!
//! A connection is checked every second, from start to start, and never twice at once. New
//! commands and movements go first until a check has waited for a second. The end of something
//! pressed always goes first, and so do the movements of a gesture that is held: they live too
//! short to wait. Three failures in a row end the connection. What a check finds out for
//! certain, such as a locked phone, counts at once (ADR-0016).
//!
//! # Retries
//!
//! The stream and control each have a budget and a schedule in the state. An automatic
//! start is decided at the end of a transition, after everything that arrived with it. It
//! sends no command again, and by itself it ends no doubt, no owed release and no lock.
//! [`State::retry_status`] shows a copy of the schedule (ADR-0006, ADR-0014, ADR-0024 to
//! ADR-0027).
//!
//! # What is left of the past
//!
//! After an unknown result, input stays closed until one of three things has happened, and
//! after it a new release and a new good check. The backend reports the end of the operation on
//! the same connection, or a new connection is provably out of its reach, or the user answers
//! [`Effect::AskRecovery`]. Time alone never does it, and no command is sent again. Something
//! that may still be pressed is a second entry with its own end: only the backend that pressed
//! it can release it, or the user has to say so. [`State::recovery`] shows both (ADR-0012,
//! ADR-0013, ADR-0028).
//!
//! # Limits
//!
//! - Epochs, cleanup IDs, probe IDs, choices of a target and request IDs belong to the
//!   process. They are never reused and never wrap. When one ends, control fails and input
//!   stays closed.
//! - At most [`MAX_QUEUED`] commands with [`MAX_QUEUED_BYTES`] bytes of variable data
//!   wait. The queue owns no more memory for that data than its size, whatever the
//!   window allocated. At most [`MAX_PRESSED_KEYS`] keys are pressed. The backend's abilities
//!   limit the buttons and fingers of the open gestures. Everything else in the state
//!   has a fixed size.
//! - A transition for one event returns at most [`MAX_EFFECTS`] effects, and one for a
//!   batch of [`MAX_BATCH_EVENTS`] events at most [`MAX_BATCH_EFFECTS`].
//!
//! # Not implemented yet
//!
//! Nothing here survives the end of the process: a [`Doubt`] or a pending release that is left
//! then is lost (KI-17).

mod actor;
mod admission;
mod cleanup;
mod coalesce;
mod control;
mod effect;
mod event;
mod evidence;
mod executor;
mod gate;
mod geometry;
mod heartbeat;
mod inbox;
mod liveness;
mod pace;
mod queue;
mod recovery;
mod reducer;
mod repeat;
mod retry;
mod session;
mod state;

pub use actor::{Actor, Ports, Timer, Turn};
pub use admission::{admit, may_dispatch, Refusal};
pub use coalesce::merge_relative;
pub use effect::{Effect, PresentationRequest, Report, MAX_BATCH_EFFECTS, MAX_EFFECTS};
pub use event::{
    ControlEvent, ControlTarget, DeviceHandle, Event, Failure, OtherTraffic, SenderAppearance,
    StateReading, StreamEvent, Subsystem, UiEvent, UserEvent, MAX_BATCH_EVENTS,
};
pub use evidence::{OrientationRecords, SameDeviceProof, TargetConfirmation, Versions};
pub use gate::{ClosingCause, ClosingCauses};
pub use geometry::{
    GeometryReading, GeometrySnapshot, OrientationReading, OrientationSource, ReadRefusal,
    TransformValidity, BARRIER_REPORT_US, SETTLE_US,
};
pub use inbox::{inbox, Inbox, InboxCounters, InboxSender};
#[cfg(feature = "test-fixtures")]
pub use liveness::EvidenceView;
pub use liveness::{
    Crop, EvidenceSupport, Frame, PartState, PipelineFault, PipelineHealth, PipelineReport,
    RecoveryTarget, StreamAssessment, StreamConditions, TransportEvidence, FRESH_FRAME_US,
    HEALTHY_PIPELINE_US, LIVENESS_TIMEOUT_US, PIPELINE_WAIT_US, PROBE_INTERVAL_US, SLOW_PROBE_US,
    STREAM_RECONNECT_US,
};
pub use pace::MAX_DISPATCH_RATE_HZ;
pub use queue::{
    CommandOutcome, CommandResult, InputIdentity, QueuedCommand, EVIDENCE_WAIT_US,
    MAX_PRESSED_KEYS, MAX_QUEUED, MAX_QUEUED_BYTES, MOVE_TTL_US, TAP_TTL_US, TEXT_TTL_US,
};
pub use recovery::{
    AskedOperation, AskedRelease, Obstacle, Path, RecoveryConfirmation, RecoveryQuestion,
    RecoveryStatus, ReleaseOwner, Statements, Way, PATH_A_US,
};
pub use reducer::{
    next_deadline, reduce, reduce_batch, Transition, GRACE_US, RELEASE_LIMIT_US, STOP_LIMIT_US,
};
pub use retry::RetryStatus;
pub use session::SessionInputs;
#[cfg(feature = "test-fixtures")]
pub use state::TestCounter;
pub use state::{Doubt, EventCounters, State, StreamReconnect};
