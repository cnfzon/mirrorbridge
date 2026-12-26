/// A counter that starts at 1 and never wraps.
///
/// Used for sequence numbers and epochs. Zero means "none yet", so that the
/// frozen dispatch guard, which requires `sequence > last_sequence`, accepts the
/// first command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Counter(u64);

impl Counter {
    /// A counter that has not produced a value yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(0)
    }

    /// The latest value, or 0 if there is none.
    #[must_use]
    pub const fn last(self) -> u64 {
        self.0
    }

    /// Produces the next value.
    ///
    /// Returns `None` at the maximum and stays there. The owner must then start
    /// a new epoch, because reusing a number could make an old command valid.
    #[must_use = "an exhausted counter must be handled"]
    pub fn advance(&mut self) -> Option<u64> {
        self.advance_by(1)
    }

    /// Skips ahead by `count` values and returns the new latest value.
    ///
    /// Returns `None`, and changes nothing, if that would pass the maximum.
    #[must_use = "an exhausted counter must be handled"]
    pub fn advance_by(&mut self, count: u64) -> Option<u64> {
        self.0 = self.0.checked_add(count)?;
        Some(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sr_19_first_value_is_one() {
        let mut counter = Counter::new();
        assert_eq!(counter.last(), 0);
        assert_eq!(counter.advance(), Some(1));
        assert_eq!(counter.advance(), Some(2));
        assert_eq!(counter.last(), 2);
    }

    #[test]
    fn stops_at_the_maximum_instead_of_wrapping() {
        let mut counter = Counter(u64::MAX - 1);
        assert_eq!(counter.advance_by(2), None);
        assert_eq!(counter.last(), u64::MAX - 1);
        assert_eq!(counter.advance(), Some(u64::MAX));
        assert_eq!(counter.advance(), None);
        assert_eq!(counter.advance(), None);
        assert_eq!(counter.last(), u64::MAX);
    }
}
