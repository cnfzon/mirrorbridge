/// Source of monotonic time (spec section 3.3).
///
/// Core logic receives time through this trait and never reads the system
/// clock, so that every state transition can be replayed.
pub trait Clock {
    /// Monotonic time in microseconds.
    fn now_us(&self) -> u64;
}
