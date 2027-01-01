//! A release that failed and is repeated on its own connection (ADR-0031 and ADR-0033).
//!
//! Only for a connection that stays, because no other one could do better. Evidence allows one
//! more attempt, never time alone. The request, its number and its connection stay the same.

use crate::heartbeat::{CHECK_LIMIT_US, HEARTBEAT_US, PATIENCE_US};

/// How often one connection repeats a release that failed. After that, a release that fails is
/// settled like any other. `[ASSUMPTION]`
pub(crate) const MAX_REPEATS: u8 = 2;
/// For so long, events may be missing again and again while a release waits for evidence. A check
/// that runs already, the longest wait of the next one for the barrier, and that check itself need
/// less. `[ASSUMPTION]`
const UNSURE_LIMIT_US: u64 = 2 * CHECK_LIMIT_US + HEARTBEAT_US + PATIENCE_US;
/// The longest hint that anybody waits for (ADR-0026).
const HINT_LIMIT_MS: u64 = 300_000;

/// The part of one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Repeats {
    /// Since the last release that worked.
    used: u8,
    owed: Option<Owed>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Owed {
    /// When the release that failed was called, and when its error arrived.
    called_us: u64,
    failed_us: u64,
    /// The backend asked to wait until then.
    not_before_us: u64,
    /// The evidence that was missing is here.
    is_allowed: bool,
    /// Events are missing since then, and no good check has answered after that.
    unsure_since_us: Option<u64>,
}

impl Repeats {
    pub const NONE: Self = Self {
        used: 0,
        owed: None,
    };

    /// A release that was called at this time failed. Returns whether it waits for another attempt
    /// here.
    #[must_use]
    pub fn failed(&mut self, called_us: u64, now_us: u64, retry_after_ms: Option<u64>) -> bool {
        let hint_ms = retry_after_ms.unwrap_or(0);
        let may_wait = self.used < MAX_REPEATS && hint_ms <= HINT_LIMIT_MS;
        self.owed = may_wait.then(|| Owed {
            called_us,
            failed_us: now_us,
            not_before_us: now_us.saturating_add(hint_ms.saturating_mul(1_000)),
            is_allowed: false,
            unsure_since_us: None,
        });
        may_wait
    }

    /// Nothing is repeated any more, because something else settles the release.
    pub fn withdraw(&mut self) {
        self.owed = None;
    }

    /// A release waits for another attempt.
    pub const fn is_owed(&self) -> bool {
        self.owed.is_some()
    }

    /// Events are missing. Returns whether that has gone on for so long, without a good check in
    /// between, that no evidence can be expected any more.
    pub fn lost_events(&mut self, now_us: u64) -> bool {
        self.owed.as_mut().is_some_and(|owed| {
            let since_us = *owed.unsure_since_us.get_or_insert(now_us);
            !owed.is_allowed && now_us - since_us >= UNSURE_LIMIT_US
        })
    }

    /// A good check has answered, so somebody knows how the phone is.
    pub fn check_answered(&mut self) {
        if let Some(owed) = &mut self.owed {
            owed.unsure_since_us = None;
        }
    }

    /// A release waits for another attempt, and only evidence is missing. No hint of the backend
    /// delays it any more.
    pub fn is_soon(&self, now_us: u64) -> bool {
        self.owed.is_some_and(|owed| owed.not_before_us <= now_us)
    }

    /// A check that began at this time shows that another attempt makes sense. It has to be newer
    /// than the failure. Returns whether that is new.
    pub fn allow_by_check(&mut self, began_us: u64) -> bool {
        self.allow(|owed| began_us >= owed.failed_us)
    }

    /// The same for an unlock that the backend saw at this time. Also one during the call is newer
    /// than the lock that made it fail (ADR-0024).
    pub fn allow_by_unlock(&mut self, seen_us: u64) -> bool {
        self.allow(|owed| seen_us >= owed.called_us)
    }

    fn allow(&mut self, is_newer: impl Fn(&Owed) -> bool) -> bool {
        let owed = self.owed.as_mut();
        let owed = owed.filter(|owed| !owed.is_allowed && is_newer(owed));
        owed.map(|owed| owed.is_allowed = true).is_some()
    }

    /// The evidence does not hold any more.
    pub fn hold(&mut self) {
        if let Some(owed) = &mut self.owed {
            owed.is_allowed = false;
        }
    }

    /// When the next attempt may begin, if it is allowed.
    pub fn due_us(&self) -> Option<u64> {
        let owed = self.owed.filter(|owed| owed.is_allowed);
        owed.map(|owed| owed.not_before_us)
    }

    /// Takes the attempt, if it may begin now.
    #[must_use]
    pub fn take(&mut self, now_us: u64) -> bool {
        let is_due = self.due_us().is_some_and(|due_us| due_us <= now_us);
        if is_due {
            self.owed = None;
            self.used += 1;
        }
        is_due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_allows_one_attempt_and_time_allows_none() {
        let mut repeats = Repeats::NONE;
        assert!(!repeats.allow_by_check(u64::MAX) && !repeats.allow_by_unlock(u64::MAX));
        assert!(!repeats.take(u64::MAX));
        assert!(repeats.failed(5, 10, None));
        assert!(repeats.is_owed());
        assert!(!repeats.take(u64::MAX), "time alone");
        assert!(!repeats.allow_by_check(9), "older than the failure");
        assert!(
            repeats.allow_by_check(10) && !repeats.allow_by_check(11),
            "once"
        );
        assert!(repeats.take(10) && !repeats.take(10), "once");
        assert!(!repeats.is_owed());
    }

    #[test]
    fn an_unlock_counts_from_the_call() {
        let mut repeats = Repeats::NONE;
        assert!(repeats.failed(5, 10, None));
        assert!(!repeats.allow_by_unlock(4), "older than the call");
        assert!(
            repeats.allow_by_unlock(5) && !repeats.allow_by_unlock(6),
            "once"
        );
        assert!(repeats.take(10));
    }

    #[test]
    fn two_attempts_and_no_more() {
        let mut repeats = Repeats::NONE;
        for _ in 0..MAX_REPEATS {
            assert!(repeats.failed(1, 1, None) && repeats.allow_by_check(1) && repeats.take(1));
        }
        assert!(!repeats.failed(1, 1, None));
        assert!(!repeats.allow_by_check(1) && !repeats.take(1));
    }

    #[test]
    fn evidence_can_be_taken_back() {
        let mut repeats = Repeats::NONE;
        assert!(repeats.failed(1, 1, None) && repeats.allow_by_check(1));
        repeats.hold();
        assert!(!repeats.take(1) && repeats.allow_by_check(2) && repeats.take(2));
        assert!(repeats.failed(3, 3, None) && repeats.allow_by_check(3));
        repeats.withdraw();
        assert!(!repeats.take(3) && !repeats.allow_by_check(3));
    }

    #[test]
    fn losses_count_from_the_first_one_that_no_check_has_answered() {
        const LIMIT_US: u64 = 5_000_000;
        let mut repeats = Repeats::NONE;
        assert!(!repeats.lost_events(0) && !repeats.lost_events(LIMIT_US));
        assert!(repeats.failed(1, 1, None));
        assert!(!repeats.lost_events(10), "one loss");
        assert!(!repeats.lost_events(9 + LIMIT_US) && repeats.lost_events(10 + LIMIT_US));
        repeats.check_answered();
        assert!(!repeats.lost_events(11 + LIMIT_US), "the first one again");
        assert!(repeats.allow_by_check(1));
        assert!(!repeats.lost_events(u64::MAX), "the evidence is here");
        repeats.hold();
        assert!(repeats.lost_events(u64::MAX));
        assert!(repeats.failed(2, 2, None));
        assert!(!repeats.lost_events(u64::MAX), "another release");
    }

    #[test]
    fn a_hint_moves_the_attempt_and_a_long_one_forbids_it() {
        let mut repeats = Repeats::NONE;
        assert!(repeats.failed(7, 7, Some(300_000)) && repeats.allow_by_check(7));
        assert_eq!(repeats.due_us(), Some(300_000_007));
        assert!(!repeats.take(300_000_006) && repeats.take(300_000_007));
        assert!(!repeats.failed(7, 7, Some(300_001)));
        assert!(!repeats.failed(7, 7, Some(u64::MAX)));
        assert!(!repeats.is_owed());
        let mut late = Repeats::NONE;
        assert!(late.failed(0, u64::MAX - 1, Some(1)) && late.allow_by_check(u64::MAX));
        assert!(!late.take(u64::MAX - 1) && late.take(u64::MAX));
    }
}
