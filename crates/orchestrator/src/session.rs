//! The session derivation of ADR-0006.

use mirrorbridge_contracts::{ControlState, SessionState, StreamState};

use crate::ClosingCauses;

/// Everything that the state of a session depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionInputs {
    /// The session was started and has not ended. Also `true` while it stops.
    pub started: bool,
    /// State of the stream.
    pub stream: StreamState,
    /// State of the control connection.
    pub control: ControlState,
    /// Why input is closed.
    pub causes: ClosingCauses,
    /// Control was `Ready` before in this session.
    pub was_ready: bool,
}

impl SessionInputs {
    /// Computes the session state. The first matching row of the table in
    /// ADR-0006 wins.
    #[must_use]
    pub fn state(self) -> SessionState {
        if !self.started {
            return SessionState::Disconnected;
        }
        match self.stream {
            StreamState::Failed => SessionState::Faulted,
            StreamState::Recovering => SessionState::Reconnecting,
            StreamState::Offline | StreamState::Discovering => SessionState::Discovering,
            StreamState::Handshaking => SessionState::StreamHandshaking,
            StreamState::Stalled => SessionState::Degraded,
            StreamState::Live => match self.control {
                ControlState::Disabled => SessionState::Active,
                ControlState::Ready if self.causes.is_empty() => SessionState::Active,
                ControlState::Pairing if !self.was_ready => SessionState::ControlPairing,
                _ => SessionState::Degraded,
            },
        }
    }
}
