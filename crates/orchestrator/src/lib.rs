//! The deterministic core of a MirrorBridge session.
//!
//! So far it holds the session derivation (ADR-0006) and the set of closing causes
//! (ADR-0003), and the rules for stream liveness (ADR-0002). The reducer follows.

#[allow(dead_code)] // The reducer uses the rest.
mod cleanup;
#[allow(dead_code)] // The reducer uses the rest.
mod evidence;
#[allow(dead_code)] // The reducer uses the rest.
mod gate;
#[allow(dead_code)] // The reducer uses the rest.
mod geometry;
#[allow(dead_code)] // The reducer uses the rest.
mod liveness;
mod session;

pub use cleanup::ReleaseOwner;
pub use evidence::{OrientationRecords, SameDeviceProof, TargetConfirmation, Versions};
pub use gate::{ClosingCause, ClosingCauses};
pub use geometry::{
    GeometryReading, GeometrySnapshot, OrientationReading, OrientationSource, TransformValidity,
    BARRIER_REPORT_US, SETTLE_US,
};
pub use liveness::{
    Crop, EvidenceSupport, Frame, PipelineHealth, StreamAssessment, StreamConditions,
    TransportEvidence, FRESH_FRAME_US, HEALTHY_PIPELINE_US, LIVENESS_TIMEOUT_US, SLOW_PROBE_US,
    STREAM_RECONNECT_US,
};
pub use session::SessionInputs;
