/// Something that a backend reports by itself (ADR-0004, point 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendEvent {
    /// Session of the connection that saw the event.
    pub session_id: u128,
    /// Control epoch of the connection that saw the event.
    pub control_epoch: u64,
    /// Position in the event order of that connection, starting at 1.
    pub sequence: u64,
    /// When the backend saw it, in monotonic microseconds.
    pub observed_us: u64,
    /// What happened.
    pub kind: BackendEventKind,
}

impl BackendEvent {
    /// Whether the event comes from the given connection.
    ///
    /// The consumer must discard an event that does not, whatever its kind, and
    /// count it as [`diagnostic::STALE_CALLBACK`](crate::diagnostic::STALE_CALLBACK).
    #[must_use]
    pub const fn belongs_to(&self, session_id: u128, control_epoch: u64) -> bool {
        self.session_id == session_id && self.control_epoch == control_epoch
    }
}

/// The kinds of [`BackendEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendEventKind {
    /// The transport closed.
    Disconnected,
    /// The phone was locked.
    DeviceLocked,
    /// The phone was unlocked.
    DeviceUnlocked,
    /// The authorization ended.
    AuthorizationLost,
    /// The abilities changed. Read them again.
    CapabilitiesChanged {
        /// The new revision.
        capability_revision: u64,
    },
    /// The size or orientation changed. Read the metrics again.
    GeometryChanged,
    /// The backend knows that a remote operation ended. Its outcome stays
    /// unknown, so a command recorded as `Unknown` keeps that record.
    OperationEnded {
        /// Sequence of the command that started the operation.
        command_sequence: u64,
    },
    /// Information without effect on control.
    Notice {
        /// A code from the diagnostic registry. Never a message from outside.
        diagnostic_code: &'static str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_needs_the_session_and_the_epoch() {
        let event = BackendEvent {
            session_id: 7,
            control_epoch: 2,
            sequence: 1,
            observed_us: 0,
            kind: BackendEventKind::Disconnected,
        };
        assert!(event.belongs_to(7, 2));
        assert!(!event.belongs_to(7, 3));
        assert!(!event.belongs_to(8, 2));
    }
}
