//! The lifecycle of cleanup requests (ADR-0003, and CL in the design record).
//!
//! One invalidation creates one request, and one request has at most one call of
//! `release_all()` in progress. Only the success of the newest attempt ends it.

use mirrorbridge_contracts::BackendKind;

/// The connection on which something may still be pressed.
///
/// ADR-0003 lets the cleanup of the next connection end the request, also after
/// a backend switch. This value makes that case visible (KI-18). It decides
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseOwner {
    /// Category of the backend.
    pub backend: BackendKind,
    /// Its control epoch.
    pub control_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Nothing can be pressed.
    Clean,
    /// Only a new control epoch can clean up.
    WaitsForEpoch,
    /// A request of the current epoch.
    Pending {
        id: u64,
        /// The newest attempt. Only its success counts.
        attempt: u32,
        /// The attempt whose call has not returned. Older than `attempt` while a
        /// repetition waits, because two calls never run at once.
        calling: u32,
    },
}

/// One call of `release_all()` to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Call {
    pub cleanup_id: u64,
    pub attempt: u32,
}

/// What the result of a call means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Returned {
    /// Everything is released.
    Released,
    /// The newest attempt failed.
    Failed,
    /// An older attempt returned. The newest one can start now.
    Superseded(Call),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cleanup {
    step: Step,
    owner: Option<ReleaseOwner>,
    /// This call had not returned when the connection ended. Its result does not count, but it
    /// can still show that the phone is locked.
    lost: Option<Call>,
}

impl Cleanup {
    pub const fn new() -> Self {
        Self {
            step: Step::Clean,
            owner: None,
            lost: None,
        }
    }

    /// `ReleasePending` is set.
    pub fn is_pending(&self) -> bool {
        self.step != Step::Clean
    }

    /// A call of `release_all()` has not returned.
    pub const fn is_calling(&self) -> bool {
        matches!(self.step, Step::Pending { .. })
    }

    pub const fn owner(&self) -> Option<ReleaseOwner> {
        self.owner
    }

    /// Starts a request, because an open gate closed or a new control epoch is
    /// connected. `cleanup_id` is `None` if no connection can be used, and the
    /// next control epoch has to clean up.
    pub fn begin(&mut self, owner: ReleaseOwner, cleanup_id: Option<u64>) -> Option<Call> {
        self.owner.get_or_insert(owner);
        self.lost = None;
        let Some(id) = cleanup_id else {
            self.step = Step::WaitsForEpoch;
            return None;
        };
        self.step = Step::Pending {
            id,
            attempt: 1,
            calling: 1,
        };
        Some(Call {
            cleanup_id: id,
            attempt: 1,
        })
    }

    /// The connection is gone. The result of a running call does not count any
    /// more.
    pub fn connection_lost(&mut self) {
        if let Step::Pending { id, calling, .. } = self.step {
            self.lost = Some(Call {
                cleanup_id: id,
                attempt: calling,
            });
        }
        if self.is_pending() {
            self.step = Step::WaitsForEpoch;
        }
    }

    /// Whether this call had not returned when the connection ended.
    pub fn has_lost(&self, call: Call) -> bool {
        self.lost == Some(call)
    }

    /// The lost call has said everything that it can.
    pub fn forget_lost(&mut self) {
        self.lost = None;
    }

    /// An old command ended while the request was pending. It could have pressed
    /// something after the release began, so the request needs another attempt. It
    /// starts when the running call returned.
    pub fn repeat(&mut self) {
        if let Step::Pending {
            attempt, calling, ..
        } = &mut self.step
        {
            *attempt = calling.saturating_add(1);
        }
    }

    /// Whether this call belongs to the current request and has not returned yet.
    pub fn awaits(&self, call: Call) -> bool {
        matches!(self.step, Step::Pending { id, calling, .. }
            if (id, calling) == (call.cleanup_id, call.attempt))
    }

    /// The running call returned.
    pub fn returned(&mut self, success: bool) -> Returned {
        if let Step::Pending {
            id,
            attempt,
            calling,
        } = &mut self.step
        {
            if calling != attempt {
                *calling = *attempt;
                return Returned::Superseded(Call {
                    cleanup_id: *id,
                    attempt: *attempt,
                });
            }
        }
        if success {
            *self = Self::new();
            Returned::Released
        } else {
            self.step = Step::WaitsForEpoch;
            Returned::Failed
        }
    }
}
