//! An independent judge of a release that is repeated on its own connection (ADR-0031 and
//! ADR-0033).
//!
//! It sees only what the backend said and when it was called, and it keeps its own books. It never
//! reads the decisions of the state.
//!
//! It finds a repetition that should not be there, and not one that is missing. It also allows a
//! little more than the state does: a check that fails takes no evidence back here, and an unlock
//! counts from the start of the refused call. Fixed examples test both (`lock_wait.rs` and
//! `release_retries.rs`).

use std::collections::BTreeSet;

use mirrorbridge_contracts::{BackendEventKind, Delivery, ErrorKind};
use mirrorbridge_control::EventSnapshot;
use mirrorbridge_orchestrator::{ControlEvent, Event, Failure};

/// How often one connection may repeat a release that failed, for both reasons together.
const MOST: u32 = 2;
/// Older unread events count as lost (ADR-0004, point 7).
const UNREAD_US: u64 = 1_000_000;

/// A release that failed while another attempt on the same connection is worth waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waits {
    /// The number of the request and of the attempt that failed.
    release: (u64, u32),
    called_us: u64,
    failed_us: u64,
    /// The backend asked to wait until then.
    not_before_us: u64,
}

/// The books of the connection of now.
#[derive(Debug, Clone, Default)]
pub struct Book {
    /// This connection said that the phone was locked at this time, and nothing is missing since.
    locked_us: Option<u64>,
    unlocked_us: Option<u64>,
    /// The phone was locked when somebody looked last. Only a look ends that.
    is_locked: bool,
    /// The lock that no unlock has ended since was seen at this time.
    unlocks_from_us: Option<u64>,
    /// The result of this command of this connection is unknown.
    in_doubt: Option<u64>,
    /// This connection reported the end of this command.
    ended: Option<u64>,
    waits: Option<Waits>,
    /// Something after the failure showed that the phone is not locked.
    has_evidence: bool,
    used: u32,
    /// What the release that runs had before it, and when it began.
    running: Option<(Waits, u64)>,
    /// The attempts of a request that had such a reason.
    pub reasons: BTreeSet<(u64, u32)>,
    /// A repetition that nothing allowed is found by the judge of the whole journal. This is
    /// what broke the other rules.
    pub broken: Option<String>,
}

impl Book {
    /// `connect` was called, so nothing of the old connection counts any more.
    pub fn connecting(&mut self) {
        *self = Self {
            reasons: std::mem::take(&mut self.reasons),
            broken: self.broken.take(),
            ..Self::default()
        };
    }

    /// Input opened, so nothing is in doubt any more.
    pub fn opened(&mut self) {
        self.in_doubt = None;
    }

    /// `release_all` was called.
    pub fn releasing(&mut self, now_us: u64) {
        let waits = self.waits.filter(|_| self.has_evidence);
        self.running = waits.map(|waits| (waits, now_us));
    }

    /// An attempt has ended. It was a repetition only if it had the next number of its request.
    fn ended(&mut self, release: (u64, u32)) {
        let (id, attempt) = release;
        let is_next = |own: (u64, u32)| own.0 == id && own.1 + 1 == attempt;
        let running = self.running.take();
        let Some((waits, began_us)) = running.filter(|(waits, _)| is_next(waits.release)) else {
            return;
        };
        self.reasons.insert(release);
        self.used += 1;
        if began_us < waits.not_before_us || self.used > MOST {
            let times = self.used;
            self.broken
                .get_or_insert(format!("repetition {times} at {began_us} after {waits:?}"));
        }
    }

    /// The state hears this now.
    pub fn hear(&mut self, event: &Event, now_us: u64) {
        let Event::Control { event, .. } = event else {
            return;
        };
        match event {
            ControlEvent::Observed(snapshot) => self.observed(snapshot, now_us),
            ControlEvent::HealthChecked {
                began_us, health, ..
            } => self.checked(*began_us, health.device_locked, false),
            ControlEvent::StateRead {
                began_us,
                result: Ok(reading),
                ..
            } => self.checked(*began_us, reading.health.device_locked, true),
            ControlEvent::StateRead {
                began_us,
                result: Err(failure),
                ..
            } if failure.kind == ErrorKind::DeviceLocked => self.locked(*began_us),
            ControlEvent::CommandFinished {
                sequence,
                delivery: Delivery::Unknown,
                ..
            } => self.in_doubt = Some(*sequence),
            ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us,
                result,
            } => {
                let release = (*cleanup_id, *attempt);
                self.ended(release);
                match result {
                    Ok(()) => (self.waits, self.used) = (None, 0),
                    Err(failure) => self.failed(release, *failure, *began_us, now_us),
                }
            }
            _ => {}
        }
    }

    fn is_locked_for_certain(&self) -> bool {
        self.locked_us
            .is_some_and(|locked_us| self.unlocked_us.is_none_or(|at_us| at_us < locked_us))
    }

    fn locked(&mut self, seen_us: u64) {
        self.locked_us = self.locked_us.max(Some(seen_us));
        self.unlocks_from_us = self.unlocks_from_us.max(Some(seen_us));
        self.is_locked = true;
        self.has_evidence = false;
    }

    /// An unlock is evidence if it ends a lock that was known, and if it is not older than the call
    /// that failed. A repeated report ends nothing, and a time from the future is not comparable.
    fn unlocked(&mut self, seen_us: u64, now_us: u64) {
        self.unlocked_us = self.unlocked_us.max(Some(seen_us));
        let is_newer = |from_us: &mut u64| (*from_us..=now_us).contains(&seen_us);
        let has_ended = self.unlocks_from_us.take_if(is_newer).is_some();
        let waits = self.waits.filter(|waits| seen_us >= waits.called_us);
        self.has_evidence |= has_ended && waits.is_some();
    }

    fn observed(&mut self, snapshot: &EventSnapshot, now_us: u64) {
        let slots = [
            &snapshot.connection,
            &snapshot.lock,
            &snapshot.authorization,
            &snapshot.capabilities,
            &snapshot.geometry,
            &snapshot.operation,
        ];
        let is_old = slots.iter().any(|slot| {
            let first_us = slot.first_unread_us.filter(|_| slot.new_events > 0);
            first_us.is_some_and(|at_us| now_us >= at_us.saturating_add(UNREAD_US))
        });
        let lock = &snapshot.lock;
        match lock.latest.filter(|_| lock.new_events > 0) {
            Some(latest) if latest.kind == BackendEventKind::DeviceUnlocked => {
                self.unlocked(latest.observed_us, now_us);
            }
            Some(latest) => self.locked(latest.observed_us.min(now_us)),
            None => {}
        }
        let operation = &snapshot.operation;
        let latest = operation.latest.filter(|_| operation.new_events > 0);
        if let Some(BackendEventKind::OperationEnded { command_sequence }) =
            latest.map(|event| event.kind)
        {
            let is_gone = snapshot.closed || snapshot.connection.new_events > 0;
            if snapshot.lost_events == 0 && !is_gone {
                self.ended = Some(command_sequence);
            }
        }
        if snapshot.lost_events > 0 || is_old {
            // The unlock may be missing.
            self.locked_us = None;
        }
    }

    /// A check answered. Only its whole answer is evidence, and only if it began after the release
    /// had failed.
    fn checked(&mut self, began_us: u64, is_locked: Option<bool>, is_whole: bool) {
        if is_locked == Some(true) {
            return self.locked(began_us);
        }
        let is_new = self.waits.is_some_and(|waits| began_us >= waits.failed_us);
        self.is_locked &= is_locked.is_none();
        self.has_evidence |= is_whole && is_new && !self.is_locked;
    }

    fn failed(&mut self, release: (u64, u32), failure: Failure, began_us: u64, now_us: u64) {
        if failure.kind == ErrorKind::DeviceLocked {
            self.locked(began_us);
        }
        let is_passing = matches!(
            failure.kind,
            ErrorKind::Transient | ErrorKind::Timeout | ErrorKind::Cancelled
        );
        let may_wait = if self.in_doubt.is_some() {
            // Only the reported end makes another release worth anything.
            let is_over = self.in_doubt == self.ended;
            is_over && (is_passing || failure.kind == ErrorKind::DeviceLocked)
        } else {
            is_passing && self.is_locked_for_certain()
        };
        let hint_us = failure.retry_after_ms.unwrap_or(0).saturating_mul(1_000);
        self.has_evidence = false;
        self.waits = may_wait.then(|| Waits {
            release,
            called_us: began_us,
            failed_us: now_us,
            not_before_us: now_us.saturating_add(hint_us),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAULT: Failure = Failure {
        kind: ErrorKind::Transient,
        retry_after_ms: None,
    };

    /// The first attempt of request 1 failed at 10, on a phone that is locked for certain.
    fn waiting() -> Book {
        let mut book = Book::default();
        book.locked(5);
        book.failed((1, 1), FAULT, 6, 10);
        book
    }

    /// The next attempt begins then. Returns whether the books have a reason for it.
    fn again(book: &mut Book, now_us: u64) -> bool {
        let (id, attempt) = book.waits.map_or((1, 1), |waits| waits.release);
        book.reasons.clear();
        book.releasing(now_us);
        book.ended((id, attempt + 1));
        !book.reasons.is_empty()
    }

    #[test]
    fn only_a_new_whole_check_allows_it() {
        let mut book = waiting();
        assert!(!again(&mut book, 11), "nothing happened");
        book.checked(10, None, true);
        assert!(!again(&mut book, 12), "no word about the lock");
        book.checked(9, Some(false), true);
        assert!(!again(&mut book, 13), "the check began before the failure");
        book.checked(10, Some(false), false);
        assert!(!again(&mut book, 13), "half an answer");
        book.checked(10, Some(false), true);
        assert!(again(&mut book, 14));
        assert_eq!(book.broken, None);
    }

    #[test]
    fn only_an_unlock_that_ends_the_lock_allows_it() {
        // The lock was seen at 5, the call began at 6, and its error came at 10.
        for (seen_us, is_reason) in [(4, false), (5, false), (6, true), (20, true), (21, false)] {
            let mut book = waiting();
            book.unlocked(seen_us, 20);
            assert_eq!(again(&mut book, 20), is_reason, "{seen_us}");
        }
        let mut book = waiting();
        book.unlocked(12, 12);
        assert!(again(&mut book, 12));
        book.failed((1, 2), FAULT, 13, 14);
        book.unlocked(15, 15);
        assert!(!again(&mut book, 15), "the same report again");
    }

    #[test]
    fn another_request_is_no_repetition() {
        let mut book = waiting();
        book.checked(10, Some(false), true);
        book.releasing(11);
        book.ended((2, 1));
        assert!(book.reasons.is_empty() && book.used == 0);
    }

    #[test]
    fn without_a_lock_that_is_certain_nothing_waits() {
        for (locked_us, unlocked_us) in [(None, None), (Some(5), Some(5)), (Some(5), Some(7))] {
            let mut book = Book {
                locked_us,
                unlocked_us,
                ..Book::default()
            };
            book.failed((1, 1), FAULT, 6, 10);
            book.checked(10, Some(false), true);
            assert!(!again(&mut book, 11));
        }
    }

    #[test]
    fn in_doubt_only_the_reported_end_of_this_command_counts() {
        for (ended, is_reason) in [(None, false), (Some(3), false), (Some(4), true)] {
            for locked_us in [None, Some(5)] {
                let mut book = Book {
                    in_doubt: Some(4),
                    ended,
                    locked_us,
                    ..Book::default()
                };
                book.failed((1, 2), FAULT, 6, 10);
                book.checked(10, Some(false), true);
                assert_eq!(again(&mut book, 11), is_reason, "{ended:?}");
                book.opened();
                book.failed((1, 3), FAULT, 12, 13);
                assert_eq!(book.waits.is_some(), locked_us.is_some(), "no doubt");
            }
        }
    }

    #[test]
    fn a_new_lock_ends_the_evidence_and_a_new_connection_ends_everything() {
        let mut book = waiting();
        book.checked(10, Some(false), true);
        book.locked(12);
        assert!(!again(&mut book, 13));
        book.checked(13, Some(false), true);
        book.connecting();
        assert!(!again(&mut book, 14));
    }

    #[test]
    fn the_third_time_and_a_time_before_the_hint_are_broken() {
        let mut book = waiting();
        for attempt in 1..=3 {
            let now_us = 10 * u64::from(attempt);
            book.locked(now_us);
            book.failed((1, attempt), FAULT, now_us, now_us);
            book.checked(now_us, Some(false), true);
            assert!(again(&mut book, now_us));
            assert_eq!(book.broken.is_some(), attempt == 3);
        }
        for (now_us, is_broken) in [(1_009, true), (1_010, false)] {
            let mut early = waiting();
            let hint = Failure {
                retry_after_ms: Some(1),
                ..FAULT
            };
            early.failed((1, 1), hint, 6, 10);
            early.checked(10, Some(false), true);
            assert!(again(&mut early, now_us));
            assert_eq!(early.broken.is_some(), is_broken);
        }
    }
}
