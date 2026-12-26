//! Shared contract types for MirrorBridge.
//!
//! This crate holds the data types that several MirrorBridge modules exchange,
//! and the checks that need nothing but the value itself. It follows contract
//! baseline CB-3 (`docs/spec-amendments.md`). It must not depend on any other
//! MirrorBridge crate or on a platform API.
//!
//! The control backend trait, the event channel and every check that needs the
//! state of a connection are in `mirrorbridge-control`. The session types here
//! only describe a session. All logic that decides about it is in
//! `mirrorbridge-orchestrator`.
//!
//! # Units
//!
//! Every numeric field names its unit: `_us` is monotonic microseconds, `_ms`
//! milliseconds, `_pt` iOS logical points, `_counts` HID counts and `_detents`
//! wheel steps. A position without a unit is normalized to `[0.0, 1.0]`.
//!
//! # Sensitive values
//!
//! Types that hold typed text, clipboard contents, keys, positions, movement or
//! a device identifier implement [`Debug`](std::fmt::Debug) by hand and hide
//! these values (ADR-0004, point 8). A type that contains them may derive
//! `Debug`. None of them implements `Display` or serialization.
//!
//! ```compile_fail,E0277
//! let command = mirrorbridge_contracts::ControlCommand::ReleaseAll;
//! println!("{command}");
//! ```

mod capabilities;
mod clock;
mod commands;
mod connection;
mod counter;
mod delivery;
mod errors;
mod events;
mod session;
mod types;

pub use capabilities::{Capabilities, CoordinateMode, GestureMode, Support};
pub use clock::Clock;
pub use commands::{Contact, ControlCommand, Phase, PointerButton, MAX_GESTURE_MS, MIN_GESTURE_MS};
pub use connection::{
    BackendKind, ConnectContext, DeviceMetrics, HealthReport, OperationIsolation,
};
pub use counter::Counter;
pub use delivery::{CommandAck, CommandEnvelope, CommandIdentity, Delivery};
pub use errors::{diagnostic, ControlError, ErrorKind};
pub use events::{BackendEvent, BackendEventKind};
pub use session::{
    ControlState, ControlStatus, DisplayAvailability, InputGate, Orientation, PresentationStatus,
    RecoveryReason, Reliability, SessionLifecycle, SessionSnapshot, SessionState,
    StreamEligibility, StreamState,
};
pub use types::{DevicePoint, NormalizedPoint, RelativeMotion, Rotation};
