//! A simulated backend and phone in virtual time (spec section 2.8).
//!
//! [`MockBackend`] implements the same trait as a real backend. [`MockHandle`]
//! stays with the test: it injects faults and shows what happened. The mock only
//! provides evidence. It does not derive a session state, decide about input,
//! retry, or hide a repeated or late command from the test.
//!
//! **A result with this mock is never evidence about a real device.**

mod backend;
mod clock;
mod phone;
mod script;
mod trace;

pub use backend::{MockBackend, MockHandle};
pub use clock::{Sleep, VirtualClock};
pub use phone::RECORD_CAPACITY;
pub use script::{
    Answer, CommandScript, Fault, MockScript, Outcome, RemoteBehavior, ScheduledFault,
};
pub use trace::{MockCounters, ScrollKind, TraceEntry, TraceStep};
