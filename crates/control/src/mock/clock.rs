use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

use mirrorbridge_contracts::Clock;

use crate::sync::lock;

type Action = Box<dyn FnOnce(&VirtualClock) + Send>;

/// Monotonic time that moves only when a test moves it.
///
/// It never reads the system clock and never sleeps. Timers run in the order of
/// their time, and timers for the same microsecond in the order of creation.
/// Each one runs at most once.
///
/// **Nested use.** A timer may add and cancel timers, advance the clock and run
/// futures. The time that it reaches stays reached: the outer call continues from
/// there and never turns it back. A timer that keeps adding timers for the
/// current moment never lets the time pass, which is a mistake in the test.
///
/// **Clones** share the same time. Several threads may use them, and the time
/// still only grows and no timer is lost or repeated. But the order between the
/// threads is then up to the operating system, so only a test that advances the
/// clock from one thread is repeatable.
#[derive(Clone, Default)]
pub struct VirtualClock {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    now_us: u64,
    created_timers: u64,
    timers: BTreeMap<TimerKey, Action>,
}

/// Time, then order of creation.
type TimerKey = (u64, u64);

impl VirtualClock {
    /// A clock at time 0.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `action` when the time reaches `at_us`. A time in the past means the
    /// current moment, which the next advance completes.
    ///
    /// # Panics
    ///
    /// After `u64::MAX` timers, because reusing a number would replace a timer.
    pub fn schedule(&self, at_us: u64, action: impl FnOnce(&Self) + Send + 'static) {
        self.add_timer(at_us, Box::new(action));
    }

    fn add_timer(&self, at_us: u64, action: Action) -> TimerKey {
        let mut inner = lock(&self.inner);
        let number = inner.created_timers;
        inner.created_timers = number.checked_add(1).expect("too many timers");
        let key = (at_us.max(inner.now_us), number);
        inner.timers.insert(key, action);
        key
    }

    /// Completes when the time reaches `at_us`.
    pub fn sleep_until(&self, at_us: u64) -> Sleep {
        Sleep {
            clock: self.clone(),
            at_us,
            timer: None,
        }
    }

    /// Completes after `duration_us`, or at `u64::MAX` if that comes first.
    pub fn sleep(&self, duration_us: u64) -> Sleep {
        self.sleep_until(self.now_us().saturating_add(duration_us))
    }

    /// When the next timer is due, or `None` without a timer. A timer whose time has passed
    /// is due now.
    #[must_use]
    pub fn next_timer_us(&self) -> Option<u64> {
        let inner = lock(&self.inner);
        let first = inner.timers.first_key_value();
        first.map(|((at_us, _), _)| (*at_us).max(inner.now_us))
    }

    /// Moves the time to `at_us` and runs every timer up to and including it.
    /// Never moves backwards. If a timer moves the time further, it stays there.
    pub fn advance_to(&self, at_us: u64) {
        while let Some(action) = self.take_due(at_us) {
            action(self);
        }
        let mut inner = lock(&self.inner);
        inner.now_us = inner.now_us.max(at_us);
    }

    /// Moves the time forward by `duration_us`, at most to `u64::MAX`.
    pub fn advance_by(&self, duration_us: u64) {
        self.advance_to(self.now_us().saturating_add(duration_us));
    }

    /// Moves to the next timer that is due by `limit_us` and runs everything due
    /// at that moment. Returns `false` if there is none.
    fn step(&self, limit_us: u64) -> bool {
        let Some(action) = self.take_due(limit_us) else {
            return false;
        };
        action(self);
        // Limit 0 means the current moment.
        while let Some(action) = self.take_due(0) {
            action(self);
        }
        true
    }

    /// Removes the first timer that is due by `limit_us` or already due, and moves
    /// the time to it.
    ///
    /// Both happen in one critical section, so that no timer runs twice and the
    /// time never moves back, whoever else advances. The caller runs the action
    /// without the lock, because it may use the clock.
    fn take_due(&self, limit_us: u64) -> Option<Action> {
        let mut inner = lock(&self.inner);
        let limit_us = limit_us.max(inner.now_us);
        let first = inner.timers.first_entry()?;
        let at_us = first.key().0;
        if at_us > limit_us {
            return None;
        }
        let action = first.remove();
        inner.now_us = inner.now_us.max(at_us);
        Some(action)
    }

    /// Runs a future until it completes or the time reaches `limit_us`.
    ///
    /// Everything due at one moment happens before the future runs again, so the
    /// order of wakeups cannot change the result. If the future is still waiting,
    /// the time is `limit_us` afterwards. With `u64::MAX` it stays at the last
    /// timer instead.
    pub fn poll_until<F: Future>(&self, limit_us: u64, mut future: Pin<&mut F>) -> Poll<F::Output> {
        let flag = Arc::new(Flag::default());
        let waker = Waker::from(Arc::clone(&flag));
        let mut context = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return Poll::Ready(output);
            }
            while !flag.0.swap(false, Ordering::SeqCst) {
                if !self.step(limit_us) {
                    if limit_us != u64::MAX {
                        self.advance_to(limit_us);
                    }
                    return Poll::Pending;
                }
            }
        }
    }

    /// Runs a future to its end and moves the time as far as needed.
    ///
    /// # Panics
    ///
    /// If the future waits for something that no timer will cause.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        match self.poll_until(u64::MAX, pin!(future)) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("the future waits, but no timer is left"),
        }
    }
}

impl Clock for VirtualClock {
    fn now_us(&self) -> u64 {
        lock(&self.inner).now_us
    }
}

impl fmt::Debug for VirtualClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VirtualClock")
            .field("now_us", &self.now_us())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A wait in virtual time. Dropping it removes its timer.
#[derive(Debug)]
#[must_use = "a future does nothing until it is polled"]
pub struct Sleep {
    clock: VirtualClock,
    at_us: u64,
    timer: Option<TimerKey>,
}

impl Sleep {
    fn remove_timer(&mut self) {
        if let Some(key) = self.timer.take() {
            let action = lock(&self.clock.inner).timers.remove(&key);
            // After the lock, because the action holds a waker, which is foreign code.
            drop(action);
        }
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.remove_timer();
        if self.clock.now_us() >= self.at_us {
            return Poll::Ready(());
        }
        let waker = cx.waker().clone();
        let key = self
            .clock
            .add_timer(self.at_us, Box::new(move |_| waker.wake()));
        self.timer = Some(key);
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.remove_timer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_run_in_order_of_time_and_creation() {
        let clock = VirtualClock::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        for (at_us, name) in [(20, 'c'), (10, 'a'), (10, 'b')] {
            let log = Arc::clone(&log);
            clock.schedule(at_us, move |clock| {
                lock(&log).push((clock.now_us(), name));
            });
        }
        clock.advance_to(15);
        assert_eq!(clock.now_us(), 15);
        assert_eq!(*lock(&log), [(10, 'a'), (10, 'b')]);
        clock.advance_to(5);
        assert_eq!(clock.now_us(), 15, "time never goes back");
        clock.advance_by(5);
        assert_eq!(lock(&log).last(), Some(&(20, 'c')));
    }

    #[test]
    fn a_timer_can_add_a_timer_for_the_same_moment() {
        let clock = VirtualClock::new();
        let done = Arc::new(Mutex::new(false));
        let inner_done = Arc::clone(&done);
        clock.schedule(10, move |clock| {
            clock.schedule(10, move |_| *lock(&inner_done) = true);
        });
        clock.advance_to(10);
        assert!(*lock(&done));
    }

    #[test]
    fn a_dropped_sleep_leaves_no_timer() {
        let clock = VirtualClock::new();
        {
            let mut sleep = pin!(clock.sleep(100));
            assert_eq!(clock.poll_until(50, sleep.as_mut()), Poll::Pending);
            assert_eq!(clock.now_us(), 50);
        }
        assert!(lock(&clock.inner).timers.is_empty());
    }

    /// Only another thread can leave a timer behind like this, by adding it while
    /// `advance_to` moves the time.
    #[test]
    fn an_overdue_timer_runs_without_turning_the_time_back() {
        let clock = VirtualClock::new();
        let seen = Arc::new(Mutex::new(None));
        let in_timer = Arc::clone(&seen);
        clock.schedule(50, move |clock| *lock(&in_timer) = Some(clock.now_us()));
        lock(&clock.inner).now_us = 100;
        clock.advance_by(0);
        assert_eq!(*lock(&seen), Some(100));
        assert_eq!(clock.now_us(), 100);
    }

    #[test]
    #[should_panic(expected = "too many timers")]
    fn the_timer_number_never_wraps() {
        let clock = VirtualClock::new();
        lock(&clock.inner).created_timers = u64::MAX;
        clock.schedule(1, |_| {});
    }

    #[test]
    #[should_panic(expected = "no timer is left")]
    fn waiting_forever_is_reported_instead_of_hanging() {
        VirtualClock::new().block_on(std::future::pending::<()>());
    }
}
