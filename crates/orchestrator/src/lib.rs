//! The deterministic core of a MirrorBridge session.
//!
//! [`reduce`] takes a [`State`], an [`Event`] and the time, and returns the next
//! state and a bounded list of [`Effect`]s. It performs no I/O, reads no clock
//! and creates no random value, so the same events at the same times always give
//! the same result. An executor performs the effects and reports their results
//! as new events.
//!
//! # One transition
//!
//! 1. **Identity.** An event of another session, epoch or request changes nothing
//!    except a counter, not even the time.
//! 2. **Time.** The time never goes back. Every deadline up to now is processed
//!    first, in order and at its own time. A deadline at the same moment as the
//!    event comes before the event. Then the identity is checked again.
//! 3. **Event.** The part of the state that the event belongs to changes.
//! 4. **Consequences.** In a fixed order: stream, geometry, closing causes, one
//!    cleanup request if the gate closed, control, teardown.
//! 5. **Effects.** Sorted by the order of the variants of [`Effect`], within each
//!    deadline and within the event.
//!
//! There are no timer effects. The executor sends [`Event::Tick`] at
//! [`next_deadline`].
//!
//! # Limits
//!
//! - Epochs, cleanup IDs, probe IDs and request IDs belong to the process. They are never
//!   reused and never wrap. When one ends, control fails and input stays closed.
//! - The state has a fixed size, except for the pressed buttons and fingers of the
//!   current gesture, which the backend's abilities limit.
//! - A transition returns at most [`MAX_EFFECTS`] effects.
//!
//! # Not implemented yet
//!
//! The command queue, health checks, delays between reconnects, grace times, and
//! every way out of a [`Doubt`] belong to later steps of P1B-3. Until then, the state
//! only says which reconnect is needed, and a doubt keeps input closed.

mod admission;
mod cleanup;
mod control;
mod effect;
mod event;
mod evidence;
mod gate;
mod geometry;
mod liveness;
mod reducer;
mod session;
mod state;

pub use admission::{admit, may_dispatch, QueuedCommand, Refusal};
pub use cleanup::ReleaseOwner;
pub use effect::{Effect, PresentationRequest, Report, MAX_EFFECTS};
pub use event::{
    ControlEvent, ControlTarget, DeviceHandle, Event, OtherTraffic, SenderAppearance, StateReading,
    StreamEvent, Subsystem, UiEvent, UserEvent,
};
pub use evidence::{OrientationRecords, SameDeviceProof, TargetConfirmation, Versions};
pub use gate::{ClosingCause, ClosingCauses};
pub use geometry::{
    GeometryReading, GeometrySnapshot, OrientationReading, OrientationSource, TransformValidity,
    BARRIER_REPORT_US, SETTLE_US,
};
#[cfg(feature = "test-fixtures")]
pub use liveness::EvidenceView;
pub use liveness::{
    Crop, EvidenceSupport, Frame, PartState, PipelineFault, PipelineHealth, PipelineReport,
    RecoveryTarget, StreamAssessment, StreamConditions, TransportEvidence, FRESH_FRAME_US,
    HEALTHY_PIPELINE_US, LIVENESS_TIMEOUT_US, PIPELINE_WAIT_US, PROBE_INTERVAL_US, SLOW_PROBE_US,
    STREAM_RECONNECT_US,
};
pub use reducer::{next_deadline, reduce, Transition, RELEASE_LIMIT_US, STOP_LIMIT_US};
pub use session::SessionInputs;
#[cfg(feature = "test-fixtures")]
pub use state::TestCounter;
pub use state::{Doubt, EventCounters, State, StreamReconnect};
