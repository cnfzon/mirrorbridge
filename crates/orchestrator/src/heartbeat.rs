//! When the control connection is checked, and how many checks failed in a row (ADR-0016).
//!
//! The state asks for a check and the actor makes it. Nothing here calls the backend, so a
//! replay of the events shows every check and every failure.

/// From the start of one check to the start of the next. `[ASSUMPTION]`
pub(crate) const HEARTBEAT_US: u64 = 1_000_000;
/// Limit for both parts of one check, and for one read of the barrier. `[ASSUMPTION]`
pub(crate) const CHECK_LIMIT_US: u64 = 1_500_000;
/// A check that has been due for this long goes before new commands. `[ASSUMPTION]`
pub(crate) const PATIENCE_US: u64 = 1_000_000;
/// With this many failures in a row, the control connection is lost. `[ASSUMPTION]`
pub(crate) const MAX_FAILURES: u8 = 3;

/// The schedule of one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Heartbeat {
    /// Since when a check is due, or when the next one will be. Only the end of a check moves
    /// it: neither an interruption nor a new request does, so the wait always counts from the
    /// first moment. `None` without a connection.
    due_us: Option<u64>,
    /// Failures since the last good health check.
    failures: u8,
}

impl Heartbeat {
    pub const NONE: Self = Self {
        due_us: None,
        failures: 0,
    };

    /// A connection opened.
    pub fn begin(&mut self, now_us: u64) {
        *self = Self {
            due_us: Some(now_us.saturating_add(HEARTBEAT_US)),
            failures: 0,
        };
    }

    /// The check that began then has an answer or ran out of time. The next one never begins
    /// before this one ended, and missed ones are not caught up.
    pub fn finished(&mut self, began_us: u64, now_us: u64) {
        if self.due_us.is_some() {
            self.due_us = Some(began_us.saturating_add(HEARTBEAT_US).max(now_us));
        }
    }

    /// The health check was good.
    pub fn succeeded(&mut self) {
        self.failures = 0;
    }

    /// Returns whether this was one failure too many.
    #[must_use]
    pub fn failed(&mut self) -> bool {
        self.failures = self.failures.saturating_add(1).min(MAX_FAILURES);
        self.failures == MAX_FAILURES
    }

    pub const fn failures(&self) -> u8 {
        self.failures
    }

    /// The time at which a check is due. At the end of the clock there is no next one.
    pub fn due_us(&self) -> Option<u64> {
        self.due_us.filter(|due_us| *due_us != u64::MAX)
    }

    pub fn is_due(&self, now_us: u64) -> bool {
        self.due_us().is_some_and(|due_us| due_us <= now_us)
    }

    /// The time at which the check has waited long enough.
    pub fn overdue_us(&self) -> Option<u64> {
        self.due_us()
            .map(|due_us| due_us.saturating_add(PATIENCE_US))
    }

    pub fn is_overdue(&self, now_us: u64) -> bool {
        self.overdue_us()
            .is_some_and(|overdue_us| overdue_us <= now_us)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;

    fn begun() -> Heartbeat {
        let mut heartbeat = Heartbeat::NONE;
        heartbeat.begin(S);
        heartbeat
    }

    #[test]
    fn a_check_is_due_from_start_to_start_and_never_before_the_last_one_ended() {
        let mut heartbeat = begun();
        assert_eq!(heartbeat.due_us(), Some(2 * S));
        assert!(!heartbeat.is_due(2 * S - 1) && heartbeat.is_due(2 * S));
        heartbeat.finished(2 * S, 2 * S + 20);
        assert_eq!(heartbeat.due_us(), Some(3 * S), "from start to start");
        heartbeat.finished(3 * S, 3 * S + 1_500_000);
        assert_eq!(heartbeat.due_us(), Some(4 * S + 500_000), "no overlap");
        heartbeat.finished(600 * S, 600 * S + 1);
        assert_eq!(heartbeat.due_us(), Some(601 * S), "nothing is caught up");
    }

    #[test]
    fn a_check_goes_first_after_1000_ms_and_not_before() {
        let heartbeat = begun();
        assert!(!heartbeat.is_overdue(3 * S - 1) && heartbeat.is_overdue(3 * S));
    }

    #[test]
    fn without_a_connection_no_check_is_due() {
        let mut none = Heartbeat::NONE;
        none.finished(1, 2);
        assert_eq!(none, Heartbeat::NONE);
        assert!(!none.is_due(u64::MAX) && !none.is_overdue(u64::MAX));
    }

    #[test]
    fn only_a_third_failure_in_a_row_is_too_many() {
        let mut heartbeat = begun();
        assert!(!heartbeat.failed() && !heartbeat.failed());
        heartbeat.succeeded();
        assert!(!heartbeat.failed() && !heartbeat.failed() && heartbeat.failed());
        assert!(heartbeat.failed() && heartbeat.failures() == MAX_FAILURES);
    }

    #[test]
    fn at_the_end_of_the_clock_there_is_no_next_check() {
        let mut heartbeat = begun();
        heartbeat.finished(u64::MAX - 5, u64::MAX);
        assert_eq!(heartbeat.due_us(), None);
        assert!(!heartbeat.is_due(u64::MAX) && !heartbeat.is_overdue(u64::MAX));
    }
}
