//! The contract between MirrorBridge and its control backends.
//!
//! - [`ControlBackend`] is what a backend implements.
//! - [`backend_events`] creates the bounded channel through which a backend
//!   reports events while a command runs.
//! - [`CommandValidator`] rejects impossible commands before any I/O. Every
//!   backend uses it, so that all of them reject the same commands.
//! - `mock`, behind the feature `test-fixtures`, simulates a backend and a phone
//!   in virtual time.
//!
//! The crate needs no async runtime. It makes no decision about sessions, the
//! input gate, retries or recovery. Those belong to the orchestrator.

mod backend;
mod events;
#[cfg(feature = "test-fixtures")]
pub mod mock;
mod sync;
mod validation;

pub use backend::ControlBackend;
pub use events::{
    backend_events, BackendEventReceiver, BackendEventSender, EventSnapshot, SlotReading,
    NOTICE_CAPACITY,
};
pub use validation::{BackendPolicy, CommandValidator};
