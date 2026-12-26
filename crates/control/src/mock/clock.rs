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
/// Clones share the same time.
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

    /// Runs `action` when the time reaches `at_us`. A time in the past means at
    /// the next step.
    pub fn schedule(&self, at_us: u64, action: impl FnOnce(&Self) + Send + 'static) {
        self.add_timer(at_us, Box::new(action));
    }

    fn add_timer(&self, at_us: u64, action: Action) -> TimerKey {
        let mut inner = lock(&self.inner);
        let key = (at_us.max(inner.now_us), inner.created_timers);
        inner.created_timers += 1;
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

    /// Completes after `duration_us`.
    pub fn sleep(&self, duration_us: u64) -> Sleep {
        self.sleep_until(self.now_us().saturating_add(duration_us))
    }

    /// Moves the time to `at_us` and runs every timer up to and including it.
    /// Never moves backwards.
    pub fn advance_to(&self, at_us: u64) {
        while self.step(at_us) {}
        let mut inner = lock(&self.inner);
        inner.now_us = inner.now_us.max(at_us);
    }

    /// Moves the time forward by `duration_us`.
    pub fn advance_by(&self, duration_us: u64) {
        self.advance_to(self.now_us().saturating_add(duration_us));
    }

    /// Moves to the next timer that is due by `limit_us` and runs everything due
    /// at that moment. Returns `false` if there is none.
    fn step(&self, limit_us: u64) -> bool {
        let next = lock(&self.inner).timers.keys().next().copied();
        let Some((at_us, _)) = next.filter(|(at_us, _)| *at_us <= limit_us) else {
            return false;
        };
        loop {
            let action = {
                let mut inner = lock(&self.inner);
                let due = inner
                    .timers
                    .first_entry()
                    .filter(|entry| entry.key().0 <= at_us)
                    .map(|entry| entry.remove());
                inner.now_us = at_us;
                due
            };
            // Outside the lock, because an action may add timers.
            match action {
                Some(action) => action(self),
                None => return true,
            }
        }
    }

    /// Runs a future until it completes or the time reaches `limit_us`.
    ///
    /// Everything due at one moment happens before the future runs again, so the
    /// order of wakeups cannot change the result.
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
            lock(&self.clock.inner).timers.remove(&key);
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

    #[test]
    #[should_panic(expected = "no timer is left")]
    fn waiting_forever_is_reported_instead_of_hanging() {
        VirtualClock::new().block_on(std::future::pending::<()>());
    }
}
