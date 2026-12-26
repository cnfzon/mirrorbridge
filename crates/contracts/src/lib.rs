//! Shared contract types for MirrorBridge.
//!
//! This crate holds the parts of `WIN-IOS-MIRROR-SPEC-001` that every other
//! module needs and that no open ADR proposal affects. It must not depend on
//! any other MirrorBridge crate or on a platform API.
//!
//! The control contract (`ControlBackend`, `ControlCommand`, `Capabilities`)
//! and the session model are deliberately absent until the proposals in
//! `docs/adr/` are decided.

mod clock;
mod errors;
mod types;

pub use clock::Clock;
pub use errors::ErrorKind;
pub use types::{DevicePoint, NormalizedPoint, RelativeMotion, Rotation};
