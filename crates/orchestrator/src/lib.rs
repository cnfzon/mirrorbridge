//! The deterministic core of a MirrorBridge session.
//!
//! So far it holds the session derivation (ADR-0006) and the set of closing causes
//! (ADR-0003). The reducer follows.

#[allow(dead_code)] // The reducer uses the rest.
mod gate;
mod session;

pub use gate::{ClosingCause, ClosingCauses};
pub use session::SessionInputs;
