//! The virtual clock: monotonic time and timers that run once (finding CR-06).

use std::future::{poll_fn, Future};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use mirrorbridge_contracts::Clock;
use mirrorbridge_control::mock::VirtualClock;

/// Notes the time and a name for every timer that runs.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<(u64, &'static str)>>>);

impl Log {
    fn note(&self, clock: &VirtualClock, name: &'static str) {
        self.0.lock().unwrap().push((clock.now_us(), name));
    }

    fn timer(&self, clock: &VirtualClock, at_us: u64, name: &'static str) {
        let log = self.clone();
        clock.schedule(at_us, move |clock| log.note(clock, name));
    }

    fn entries(&self) -> Vec<(u64, &'static str)> {
        self.0.lock().unwrap().clone()
    }
}

/// The scenario of the review: a timer at 100 advances to 200.
#[test]
fn a_nested_advance_never_turns_the_time_back() {
    let clock = VirtualClock::new();
    let log = Log::default();
    let inner = log.clone();
    clock.schedule(100, move |clock| {
        inner.note(clock, "outer begins");
        clock.advance_to(200);
        inner.note(clock, "outer ends");
    });
    log.timer(&clock, 100, "same moment");
    log.timer(&clock, 150, "in between");
    log.timer(&clock, 200, "at the nested limit");
    log.timer(&clock, 250, "later");

    clock.advance_to(100);
    assert_eq!(clock.now_us(), 200, "the nested advance counts");
    assert_eq!(
        log.entries(),
        [
            (100, "outer begins"),
            (100, "same moment"),
            (150, "in between"),
            (200, "at the nested limit"),
            (200, "outer ends"),
        ]
    );
    clock.advance_to(150);
    assert_eq!(clock.now_us(), 200, "a target in the past changes nothing");
    clock.advance_to(300);
    assert_eq!(log.entries().last(), Some(&(250, "later")));
    assert_eq!(log.entries().len(), 6, "every timer ran once");
}

#[test]
fn deeply_nested_advances_stay_monotonic() {
    let clock = VirtualClock::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    for at_us in [10, 20, 30, 40] {
        let seen = Arc::clone(&seen);
        clock.schedule(at_us, move |clock| {
            clock.advance_by(15);
            seen.lock().unwrap().push(clock.now_us());
        });
    }
    clock.advance_to(10);
    // 10 -> 25 runs 20 -> 35 runs 30 -> 45 runs 40 -> 55. The inner ones end first.
    assert_eq!(*seen.lock().unwrap(), [55, 55, 55, 55]);
    assert_eq!(clock.now_us(), 55);
}

#[test]
fn a_timer_that_is_due_after_a_nested_advance_runs_in_the_same_advance() {
    let clock = VirtualClock::new();
    let log = Log::default();
    let inner = log.clone();
    clock.schedule(100, move |clock| {
        clock.advance_to(200);
        inner.timer(clock, 150, "in the past");
        inner.timer(clock, 200, "now");
    });
    clock.advance_to(120);
    assert_eq!(log.entries(), [(200, "in the past"), (200, "now")]);
}

#[test]
fn a_future_may_be_run_inside_a_timer() {
    let clock = VirtualClock::new();
    let log = Log::default();
    let inner = log.clone();
    clock.schedule(100, move |clock| {
        clock.block_on(clock.sleep(50));
        inner.note(clock, "after the sleep");
    });
    clock.block_on(clock.sleep_until(100));
    assert_eq!(clock.now_us(), 150);
    assert_eq!(log.entries(), [(150, "after the sleep")]);
}

#[test]
fn timers_of_one_moment_run_in_order_of_creation() {
    let clock = VirtualClock::new();
    let log = Log::default();
    log.timer(&clock, 10, "a");
    let inner = log.clone();
    clock.schedule(10, move |clock| {
        inner.note(clock, "b");
        inner.timer(clock, 10, "d");
        inner.timer(clock, 11, "e");
        inner.timer(clock, 0, "in the past");
    });
    log.timer(&clock, 10, "c");
    clock.advance_to(10);
    let names: Vec<_> = log.entries().iter().map(|(_, name)| *name).collect();
    assert_eq!(names, ["a", "b", "c", "d", "in the past"]);
    assert!(log.entries().iter().all(|(at_us, _)| *at_us == 10));
    clock.advance_to(11);
    assert_eq!(log.entries().last(), Some(&(11, "e")));
}

#[test]
fn a_cancelled_sleep_never_wakes_and_leaves_the_others() {
    let clock = VirtualClock::new();
    let mut cancelled = Box::pin(clock.sleep(10));
    let mut kept = pin!(clock.sleep(10));
    let mut context = Context::from_waker(Waker::noop());
    assert!(cancelled.as_mut().poll(&mut context).is_pending());
    assert!(kept.as_mut().poll(&mut context).is_pending());
    drop(cancelled);
    assert!(clock.poll_until(9, kept.as_mut()).is_pending());
    assert_eq!(clock.poll_until(10, kept.as_mut()), Poll::Ready(()));
}

/// A timer cancels another timer of the same moment before it runs.
#[test]
fn a_timer_may_cancel_a_later_timer_of_the_same_moment() {
    let clock = VirtualClock::new();
    let slot = Arc::new(Mutex::new(None));
    let victim = Arc::clone(&slot);
    clock.schedule(10, move |_| {
        let sleep = victim.lock().unwrap().take();
        drop(sleep);
    });
    let mut sleep = Box::pin(clock.sleep(10));
    struct Count(std::sync::atomic::AtomicU64);
    impl std::task::Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let count = Arc::new(Count(0.into()));
    let waker = Waker::from(Arc::clone(&count));
    assert!(sleep
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    *slot.lock().unwrap() = Some(sleep);
    clock.advance_to(20);
    assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn the_end_of_time_is_reached_and_not_passed() {
    let clock = VirtualClock::new();
    let log = Log::default();
    log.timer(&clock, u64::MAX, "last");
    clock.advance_to(u64::MAX - 1);
    assert!(log.entries().is_empty());
    clock.advance_by(u64::MAX);
    assert_eq!(clock.now_us(), u64::MAX, "saturates");
    assert_eq!(log.entries(), [(u64::MAX, "last")]);
    log.timer(&clock, 5, "still possible");
    clock.advance_by(1);
    assert_eq!(log.entries().last(), Some(&(u64::MAX, "still possible")));
    clock.block_on(clock.sleep(1));
}

#[test]
fn a_long_sleep_saturates_and_is_never_short() {
    let clock = VirtualClock::new();
    clock.advance_to(10);
    let mut sleep = pin!(clock.sleep(u64::MAX));
    assert!(clock.poll_until(u64::MAX - 1, sleep.as_mut()).is_pending());
    assert_eq!(clock.now_us(), u64::MAX - 1);
    clock.block_on(sleep);
    assert_eq!(clock.now_us(), u64::MAX);
}

/// A stress test with real threads. It can find a mistake but proves nothing, and
/// the order of the timers is not fixed here.
#[test]
fn advancing_from_several_threads_never_turns_back_or_repeats() {
    use std::sync::atomic::{AtomicU64, Ordering};
    const TIMERS: u64 = 2_000;
    for _ in 0..20 {
        let clock = VirtualClock::new();
        let runs = Arc::new(AtomicU64::new(0));
        for at_us in 1..=TIMERS {
            let runs = Arc::clone(&runs);
            clock.schedule(at_us, move |_| {
                runs.fetch_add(1, Ordering::SeqCst);
            });
        }
        std::thread::scope(|scope| {
            for step_us in [1, 3, 7] {
                let clock = clock.clone();
                scope.spawn(move || {
                    let mut last = 0;
                    for target in (0..=TIMERS).step_by(step_us) {
                        clock.advance_to(target);
                        let now = clock.now_us();
                        assert!(now >= target && now >= last);
                        last = now;
                    }
                });
            }
        });
        clock.advance_to(TIMERS);
        assert_eq!(runs.load(Ordering::SeqCst), TIMERS);
    }
}

/// The future decides when it is ready, not the number of wakeups.
#[test]
fn a_wakeup_without_progress_loses_nothing() {
    let clock = VirtualClock::new();
    let mut sleep = pin!(clock.sleep(10));
    let mut polls = 0;
    clock.block_on(poll_fn(|cx| {
        polls += 1;
        if polls < 4 {
            cx.waker().wake_by_ref();
        }
        sleep.as_mut().poll(cx)
    }));
    assert_eq!(clock.now_us(), 10);
}
