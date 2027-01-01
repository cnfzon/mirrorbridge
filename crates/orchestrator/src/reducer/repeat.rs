//! A release that failed and waits for its next attempt on the same connection (ADR-0031).
//!
//! The phone is locked, and the connection will hear of the unlock. Until then the heartbeat goes
//! on, and no attempt of a reconnect is used. Evidence of the unlock allows one more release, and a
//! good check after it makes control `Ready` again.

use mirrorbridge_contracts::{ControlState, ErrorKind, RecoveryReason};

use super::Step;
use crate::event::Failure;

/// The same call can work a moment later on the same connection.
pub(super) const fn is_passing(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Transient | ErrorKind::Timeout | ErrorKind::Cancelled
    )
}

impl Step<'_> {
    /// A release that began at `called_us` failed, and the phone did not say that it refused because
    /// it is locked. Returns whether it waits for the unlock, so the connection stays. Otherwise the
    /// table of P-08 decides.
    pub(super) fn waits_for_unlock(&mut self, failure: Failure, called_us: u64) -> bool {
        let now_us = self.core.now_us;
        let may_wait = is_passing(failure.kind)
            && self.is_running()
            && !self.keeps_failed_release()
            && self.s.control.can_be_checked()
            && self.s.control.is_surely_locked()
            && !self.s.control.retry.is_over(now_us);
        let control = &mut self.s.control;
        if !may_wait || !control.repeats.failed(now_us, failure.retry_after_ms) {
            return false;
        }
        // An attempt that runs has its result. The wait itself costs nothing. If it ends without
        // an unlock, the next start is as far away as after a refusal (ADR-0024).
        control.retry.charge();
        control.retry.pace_from(now_us, called_us);
        control.retry.stop_lock_clock();
        control.refused_us = now_us;
        let reason = RecoveryReason::WaitingForUnlock;
        control.set(ControlState::Recovering, Some(reason));
        self.hear_hint(Some(failure));
        true
    }

    /// The evidence that was missing is here, from this time. A lock that is known ends only with a
    /// check (ADR-0018), and that one comes after the release.
    pub(super) fn allow_release(&mut self, seen_us: u64) {
        let control = &mut self.s.control;
        if !control.repeats.allow(seen_us) {
            return;
        }
        control.retry.restart_lock_clock(self.core.now_us);
        control.need_proof();
        let reason = self.core.doubt.map(|_| RecoveryReason::UnknownOperation);
        control.set(ControlState::Recovering, reason);
    }

    /// The phone is locked again, before the next attempt has begun.
    pub(super) fn lock_holds_release(&mut self) {
        let control = &mut self.s.control;
        if control.repeats.hold() && !self.keeps_failed_release() {
            let control = &mut self.s.control;
            control.retry.stop_lock_clock();
            let reason = RecoveryReason::WaitingForUnlock;
            control.set(ControlState::Recovering, Some(reason));
        }
    }

    /// A good check that began at this time has answered. Returns whether control still waits for a
    /// release, so nothing else follows from the check.
    pub(super) fn check_allows_release(&mut self, began_us: u64) -> bool {
        let control = &self.s.control;
        if !control.repeats.is_owed() {
            return false;
        }
        if !control.locked {
            // It counts like a reported unlock (ADR-0024).
            self.s.control.retry.unlocked(began_us);
            self.allow_release(began_us);
        } else if !control.is_surely_locked() && !self.keeps_failed_release() {
            // The unlock may be among lost events, and the check cannot tell. So no other report
            // of it may follow, and nobody waits for ever. A new connection finds out.
            self.s.control.end_connection();
            self.s.cleanup.connection_lost();
            self.end_unlock_wait();
        }
        true
    }

    /// The next attempt, if something allows it and the backend did not ask to wait for longer.
    /// Only in the last moment, so nothing in the same batch can forbid it any more. Returns
    /// whether it begins.
    pub(super) fn repeat_release(&mut self) -> bool {
        let now_us = self.core.now_us;
        if !self.s.control.can_be_checked() || !self.s.control.repeats.take(now_us) {
            return false;
        }
        let call = self.s.cleanup.again();
        if let Some(call) = call {
            // The pace belonged to the attempt that failed. If this one fails too, it sets its own.
            self.s.control.retry.end_pace();
            self.release(call);
        }
        call.is_some()
    }
}
