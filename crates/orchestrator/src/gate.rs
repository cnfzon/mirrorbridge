//! The set of closing causes (ADR-0003).

use std::fmt;

use mirrorbridge_contracts::{InputGate, SessionLifecycle};

use crate::reducer::GRACE_US;

/// Why input is closed, in display priority.
///
/// Each cause has one owner in the reducer, and only the owner removes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClosingCause {
    /// Something may still be pressed. Owner: cleanup.
    ReleasePending,
    /// The phone is or was locked. Owner: control.
    DeviceLocked,
    /// The user has to authorize again. Owner: control.
    AuthorizationRequired,
    /// The picture cannot be trusted. Owner: liveness.
    StreamStale,
    /// The geometry is not confirmed. Owner: geometry.
    GeometryPending,
    /// Control is not `Ready`. Owner: control.
    ControlUnavailable,
    /// The user has not confirmed that this is the right phone. Owner: control.
    TargetUnconfirmed,
    /// The validation mode is active (ADR-0005, point 6). Belongs to P4B, and
    /// nothing in the reducer adds it yet.
    ValidationActive,
}

impl ClosingCause {
    /// Every cause, in display priority.
    pub const ALL: [Self; 8] = [
        Self::ReleasePending,
        Self::DeviceLocked,
        Self::AuthorizationRequired,
        Self::StreamStale,
        Self::GeometryPending,
        Self::ControlUnavailable,
        Self::TargetUnconfirmed,
        Self::ValidationActive,
    ];

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    /// How long a running command may go on while this cause keeps input closed.
    ///
    /// Only what is known to be harmless for it gives it time: the picture, the geometry, a
    /// check of the connection, and a cleanup that nothing makes urgent. ADR-0004 lists the
    /// first ones. The ruling behind ADR-0015 adds the unconfirmed target to the others. A
    /// new cause has to be put on one of the two sides.
    pub(crate) const fn grace_us(self) -> u64 {
        match self {
            Self::StreamStale
            | Self::GeometryPending
            | Self::ControlUnavailable
            | Self::ReleasePending => GRACE_US,
            Self::DeviceLocked
            | Self::AuthorizationRequired
            | Self::TargetUnconfirmed
            | Self::ValidationActive => 0,
        }
    }

    const fn shown_as(self) -> InputGate {
        match self {
            Self::ReleasePending => InputGate::ReleasePending,
            Self::DeviceLocked => InputGate::DeviceLocked,
            Self::AuthorizationRequired => InputGate::AuthorizationRequired,
            Self::StreamStale => InputGate::StreamStale,
            Self::GeometryPending => InputGate::GeometryPending,
            Self::ControlUnavailable | Self::TargetUnconfirmed | Self::ValidationActive => {
                InputGate::Closed
            }
        }
    }
}

/// A set of [`ClosingCause`].
///
/// It has no operation that opens the gate or removes several causes at once.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct ClosingCauses(u8);

impl ClosingCauses {
    /// A set without any cause.
    #[must_use]
    pub const fn new() -> Self {
        Self(0)
    }

    /// Adds one cause.
    pub fn insert(&mut self, cause: ClosingCause) {
        self.0 |= cause.bit();
    }

    /// Removes one cause and no other.
    pub fn remove(&mut self, cause: ClosingCause) {
        self.0 &= !cause.bit();
    }

    /// Adds or removes one cause, as its owner decides.
    pub(crate) fn assign(&mut self, cause: ClosingCause, present: bool) {
        if present {
            self.insert(cause);
        } else {
            self.remove(cause);
        }
    }

    /// Whether the cause is in the set.
    #[must_use]
    pub const fn contains(self, cause: ClosingCause) -> bool {
        self.0 & cause.bit() != 0
    }

    /// Whether no cause is left.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The causes in display priority.
    pub fn iter(self) -> impl Iterator<Item = ClosingCause> {
        ClosingCause::ALL
            .into_iter()
            .filter(move |cause| self.contains(*cause))
    }

    /// The displayed gate. This is the only place that produces `Open`, and it
    /// needs an empty set and a running session.
    #[must_use]
    pub fn gate(self, lifecycle: SessionLifecycle) -> InputGate {
        if lifecycle != SessionLifecycle::Running {
            return InputGate::Closed;
        }
        self.iter()
            .next()
            .map_or(InputGate::Open, ClosingCause::shown_as)
    }
}

impl FromIterator<ClosingCause> for ClosingCauses {
    fn from_iter<I: IntoIterator<Item = ClosingCause>>(causes: I) -> Self {
        let mut set = Self::new();
        for cause in causes {
            set.insert(cause);
        }
        set
    }
}

impl fmt::Debug for ClosingCauses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}
