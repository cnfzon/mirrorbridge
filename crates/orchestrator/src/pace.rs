//! The dispatch rate (spec section 3.7).
//!
//! The time between two dispatches is at least `1 s / rate`. 120 Hz is not a whole
//! number of microseconds, so the time of a slot has a fraction with the rate as its
//! denominator. No rounding error adds up, and no floating point number is used.
//!
//! A slot that was used late moves every later slot. So there is no burst after a
//! pause, and in any second there are at most `rate` dispatches.

use std::num::NonZeroU16;

/// Upper limit for the dispatch rate, whatever a backend declares. `[ASSUMPTION]`
pub const MAX_DISPATCH_RATE_HZ: u16 = 120;

const SECOND_US: u64 = 1_000_000;

/// The rate for a backend. `None` if it declares 0, which allows no command.
pub(crate) fn dispatch_rate(declared_hz: u16) -> Option<NonZeroU16> {
    NonZeroU16::new(declared_hz.min(MAX_DISPATCH_RATE_HZ))
}

/// The exact time `at_us + parts / rate_hz`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    at_us: u64,
    parts: u16,
    rate_hz: NonZeroU16,
}

impl Slot {
    /// The first whole microsecond that is not before the slot.
    fn begins_us(self) -> Option<u64> {
        self.at_us.checked_add(u64::from(self.parts > 0))
    }

    /// `None` at the end of the clock. There is no slot after that.
    fn next(self, rate_hz: NonZeroU16) -> Option<Self> {
        let rate = u64::from(rate_hz.get());
        // A fraction of another rate is rounded up, never down.
        let (at_us, parts) = if self.rate_hz == rate_hz {
            (self.at_us, u64::from(self.parts))
        } else {
            (self.begins_us()?, 0)
        };
        let parts = parts + SECOND_US % rate;
        Some(Self {
            at_us: at_us.checked_add(SECOND_US / rate + parts / rate)?,
            parts: u16::try_from(parts % rate).unwrap_or(0),
            rate_hz,
        })
    }
}

/// When the last command of a connection was dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Pace {
    last: Option<Slot>,
}

impl Pace {
    pub const fn new() -> Self {
        Self { last: None }
    }

    /// The first time at which the next command may go. `None` if there is none.
    pub fn earliest_us(self, rate_hz: NonZeroU16) -> Option<u64> {
        match self.last {
            None => Some(0),
            Some(last) => last.next(rate_hz)?.begins_us(),
        }
    }

    /// Records a dispatch, which was not before [`earliest_us`](Self::earliest_us).
    pub fn record(&mut self, now_us: u64, rate_hz: NonZeroU16) {
        let on_time = self
            .last
            .and_then(|last| last.next(rate_hz))
            .filter(|slot| slot.begins_us() == Some(now_us));
        self.last = on_time.or(Some(Slot {
            at_us: now_us,
            parts: 0,
            rate_hz,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(rate: u16) -> NonZeroU16 {
        dispatch_rate(rate).expect("a usable rate")
    }

    /// Dispatches whenever it is allowed, and looks at every `step` microseconds.
    fn times(rate: NonZeroU16, start: u64, end: u64, step: usize) -> Vec<u64> {
        let mut pace = Pace::new();
        let mut times = Vec::new();
        for now in (start..end).step_by(step) {
            if pace.earliest_us(rate).is_some_and(|at| at <= now) {
                pace.record(now, rate);
                times.push(now);
            }
        }
        times
    }

    #[test]
    fn the_limit_is_the_lower_of_both_rates() {
        assert_eq!(dispatch_rate(0), None);
        for (declared, expected) in [(1, 1), (60, 60), (119, 119), (120, 120), (121, 120)] {
            assert_eq!(hz(declared).get(), expected);
        }
        assert_eq!(hz(u16::MAX).get(), 120);
    }

    /// 1 s / 120 is 8,333.33 us. Three slots are exactly 25 ms, also after a minute.
    #[test]
    fn no_rounding_error_adds_up() {
        let mut pace = Pace::new();
        let mut now = 7;
        for count in 0..7_200_u64 {
            pace.record(now, hz(120));
            assert_eq!(now, 7 + (count * 25_000).div_ceil(3));
            now = pace.earliest_us(hz(120)).expect("not the end");
        }
        assert_eq!(now, 7 + 60_000_000);
    }

    /// The bound of the module text: any window of one second, for every rate.
    #[test]
    fn a_window_of_one_second_has_at_most_the_rate() {
        for rate in 1..=MAX_DISPATCH_RATE_HZ {
            for step in [1_usize, 997, 1_000, 8_334] {
                if step == 1 && rate % 40 != 0 {
                    continue; // Takes longer and shows nothing else.
                }
                let times = times(hz(rate), 3, 3_000_000, step);
                for window in times.windows(usize::from(rate) + 1) {
                    let span = window[usize::from(rate)] - window[0];
                    assert!(span >= SECOND_US, "{rate} Hz, {step} us: {span}");
                }
            }
        }
    }

    #[test]
    fn a_pause_gives_no_credit() {
        let mut pace = Pace::new();
        pace.record(0, hz(120));
        pace.record(1_500_000, hz(120));
        assert_eq!(pace.earliest_us(hz(120)), Some(1_508_334));
        // Late by a fraction of a slot: the next one is a whole interval later.
        pace.record(1_508_335, hz(120));
        assert_eq!(pace.earliest_us(hz(120)), Some(1_516_669));
    }

    #[test]
    fn a_new_rate_counts_from_the_last_dispatch() {
        let mut pace = Pace::new();
        pace.record(0, hz(120));
        pace.record(8_334, hz(120)); // The exact slot is at 8,333.33.
        assert_eq!(pace.earliest_us(hz(120)), Some(16_667));
        assert_eq!(pace.earliest_us(hz(10)), Some(108_334));
        assert_eq!(pace.earliest_us(hz(7)), Some(8_334 + 142_858));
    }

    #[test]
    fn the_end_of_the_clock_allows_nothing_more() {
        let mut pace = Pace::new();
        pace.record(u64::MAX - 8_334, hz(120));
        assert_eq!(pace.earliest_us(hz(120)), Some(u64::MAX));
        pace.record(u64::MAX, hz(120));
        assert_eq!(pace.earliest_us(hz(120)), None);
        assert_eq!(pace.earliest_us(hz(1)), None);
    }
}
