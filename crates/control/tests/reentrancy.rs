//! Wakers that call back into the mock (finding CR-05).
//!
//! A waker is foreign code: waking it, and dropping its last copy, may call
//! anything. If the mock did that while it holds its own lock, the callback would
//! wait for a lock that its own thread holds, forever.
//!
//! Cloning cannot be observed without `unsafe`, which this workspace forbids. The
//! code clones wakers before it takes a lock.

mod support;

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use mirrorbridge_contracts::{Capabilities, Clock, Delivery, ErrorKind};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockHandle, MockScript, Outcome, TraceStep, VirtualClock,
};
use mirrorbridge_control::ControlBackend;
use support::*;

/// Real time after which a scenario counts as deadlocked. Only the failure needs
/// it. A scenario takes microseconds.
const HANG_LIMIT: Duration = Duration::from_secs(10);

/// Runs a scenario on a thread of its own, so that a deadlock fails one test and
/// does not stop the whole run. A blocked thread ends with the test process.
fn must_finish(scenario: impl FnOnce() + Send + 'static) {
    let (done, finished) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        scenario();
        let _ = done.send(());
    });
    match finished.recv_timeout(HANG_LIMIT) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("deadlock: a callback never returned"),
        // Finished, or panicked: the scenario's own message is in the output.
        _ => thread.join().expect("the scenario failed"),
    }
}

/// A waker that uses the mock and the clock when it is woken and when its last
/// copy is dropped.
struct Reentrant {
    clock: VirtualClock,
    handle: MockHandle,
    wakes: Arc<AtomicU64>,
    drops: Arc<AtomicU64>,
}

impl Reentrant {
    fn call_back(&self) {
        let _ = (self.handle.counters(), self.handle.trace());
        let _ = (self.handle.received(), self.handle.pressed());
        // Also changes the state, sends an event, and adds a timer.
        self.handle.inject(Fault::GeometryChanged(None));
        self.clock.schedule(self.clock.now_us(), |_| {});
    }
}

impl Wake for Reentrant {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        self.call_back();
    }
}

impl Drop for Reentrant {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
        self.call_back();
    }
}

struct Probe {
    clock: VirtualClock,
    handle: MockHandle,
    wakes: Arc<AtomicU64>,
    drops: Arc<AtomicU64>,
}

impl Probe {
    fn new(clock: &VirtualClock, handle: &MockHandle) -> Self {
        Self {
            clock: clock.clone(),
            handle: handle.clone(),
            wakes: Arc::default(),
            drops: Arc::default(),
        }
    }

    /// A new waker. After the poll, only the polled future holds copies of it.
    fn poll<F: Future>(&self, future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
        let waker = Waker::from(Arc::new(Reentrant {
            clock: self.clock.clone(),
            handle: self.handle.clone(),
            wakes: Arc::clone(&self.wakes),
            drops: Arc::clone(&self.drops),
        }));
        future.poll(&mut Context::from_waker(&waker))
    }

    fn wakes(&self) -> u64 {
        self.wakes.load(Ordering::SeqCst)
    }

    fn drops(&self) -> u64 {
        self.drops.load(Ordering::SeqCst)
    }
}

fn answering(answer: Answer) -> MockScript {
    let mut script = MockScript::default();
    script.commands.insert(
        envelope(1, None, tap()).identity(),
        CommandScript {
            answer,
            ..CommandScript::default()
        },
    );
    script
}

#[test]
fn an_answer_wakes_a_reentrant_waker() {
    // An answer from the phone, and a submission that ends the call.
    for (answer, delivery) in [
        (Answer::AfterCompletion, Delivery::BackendAcknowledged),
        (Answer::NotExpected, Delivery::Submitted),
    ] {
        must_finish(move || {
            let (clock, mut backend, handle) = connected(answering(answer));
            let probe = Probe::new(&clock, &handle);
            let mut call = pin!(backend.execute(envelope(1, None, tap())));
            assert!(probe.poll(call.as_mut()).is_pending());
            assert_eq!(probe.wakes(), 0);
            clock.advance_by(2_000);
            assert_eq!(probe.wakes(), 1, "exactly the needed wakeup");
            let Poll::Ready(Ok(ack)) = probe.poll(call.as_mut()) else {
                panic!("the result is there");
            };
            assert_eq!(ack.delivery, delivery);
        });
    }
}

#[test]
fn every_way_to_lose_the_connection_wakes_a_reentrant_waker() {
    let mut last_revision = MockScript::default();
    last_revision.capabilities.capability_revision = u64::MAX;
    for (script, fault) in [
        (MockScript::default(), Fault::Disconnect),
        (MockScript::default(), Fault::SilentDisconnect),
        (
            last_revision,
            Fault::CapabilitiesChanged(Box::new(Capabilities::none(0))),
        ),
    ] {
        must_finish(move || {
            let mut command = envelope(1, None, tap());
            command.capability_revision = script.capabilities.capability_revision;
            let (clock, mut backend, handle) = connected(script);
            let mut receiver = backend.take_events().unwrap();
            let probe = Probe::new(&clock, &handle);
            let mut call = pin!(backend.execute(command));
            assert!(probe.poll(call.as_mut()).is_pending());
            assert!(probe.poll(pin!(receiver.changed())).is_pending());

            handle.inject(fault);
            assert_eq!(probe.wakes(), 2, "the call and the event reader");
            let Poll::Ready(Err(error)) = probe.poll(call.as_mut()) else {
                panic!("the connection is gone");
            };
            assert_eq!(
                (error.kind, error.delivery),
                (ErrorKind::TransportLost, Delivery::Unknown)
            );
            assert!(receiver.read().connection_ended());
        });
    }
}

#[test]
fn every_event_wakes_a_reentrant_reader() {
    must_finish(|| {
        let (clock, mut backend, handle) = connected(MockScript::default());
        let mut receiver = backend.take_events().unwrap();
        let probe = Probe::new(&clock, &handle);
        let stale = mirrorbridge_contracts::BackendEvent {
            session_id: SESSION + 1,
            control_epoch: 1,
            sequence: 1,
            observed_us: 0,
            kind: mirrorbridge_contracts::BackendEventKind::Disconnected,
        };
        let faults = [
            Fault::DeviceLocked,
            Fault::DeviceUnlocked,
            Fault::AuthenticationExpired,
            Fault::GeometryChanged(None),
            Fault::CapabilitiesChanged(Box::new(MockScript::full_capabilities())),
            Fault::OperationEnded {
                command_sequence: 1,
            },
            Fault::Notices {
                count: 40,
                diagnostic_code: "SYNTHETIC",
            },
            Fault::EventsLost(2),
            Fault::StaleCallback(stale),
        ];
        for (index, fault) in faults.into_iter().enumerate() {
            assert!(probe.poll(pin!(receiver.changed())).is_pending());
            handle.inject(fault);
            // One wakeup each time, and none is lost over many rounds.
            assert_eq!(probe.wakes(), index as u64 + 1);
            assert!(probe.poll(pin!(receiver.changed())).is_ready());
            // The callback itself reported a geometry change.
            assert!(receiver.read().geometry.new_events >= 1);
            // The waker of the ready poll was dropped and reported another one.
            let _ = receiver.read();
        }
    });
}

#[test]
fn a_replaced_waker_is_dropped_outside_the_locks() {
    must_finish(|| {
        let (clock, mut backend, handle) = connected(MockScript::default());
        let probe = Probe::new(&clock, &handle);
        let mut call = pin!(backend.execute(envelope(1, None, tap())));
        for replaced in 0..5 {
            assert!(probe.poll(call.as_mut()).is_pending());
            assert_eq!(probe.drops(), replaced, "the previous waker is gone");
        }
        clock.advance_by(2_000);
        assert_eq!(probe.wakes(), 1, "only the latest waker is woken");
        assert!(probe.poll(call.as_mut()).is_ready());
    });
}

#[test]
fn a_cancelled_call_drops_its_waker_outside_the_locks() {
    must_finish(|| {
        let (clock, mut backend, handle) = connected(answering(Answer::DelayedUs(9_000)));
        let mut receiver = backend.take_events().unwrap();
        let probe = Probe::new(&clock, &handle);
        {
            let mut call = pin!(backend.execute(envelope(1, None, tap())));
            assert!(probe.poll(call.as_mut()).is_pending());
        }
        assert_eq!((probe.wakes(), probe.drops()), (0, 1));
        let _ = receiver.read();
        // The late answer wakes the reader and not the cancelled call.
        assert!(probe.poll(pin!(receiver.changed())).is_pending());
        clock.advance_by(20_000);
        assert_eq!(probe.wakes(), 1);
        assert_eq!(steps(&handle, 1).last(), Some(&TraceStep::LateAnswer));
        assert!(receiver.read().operation.latest.is_some());
        // The backend is still usable.
        clock
            .block_on(backend.execute(envelope(2, None, tap())))
            .unwrap();
    });
}

/// After the time limit has passed, only the phone still holds the waker. The
/// caller then drops the call, or polls it once more.
#[test]
fn the_last_copy_of_a_waker_is_dropped_outside_the_locks() {
    for poll_again in [false, true] {
        must_finish(move || {
            let (clock, mut backend, handle) = connected(answering(Answer::Lost));
            let probe = Probe::new(&clock, &handle);
            let mut call = Box::pin(backend.execute(envelope(1, None, tap())));
            assert!(probe.poll(call.as_mut()).is_pending());
            clock.advance_by(2_000_000);
            assert_eq!((probe.wakes(), probe.drops()), (1, 0));
            if poll_again {
                let Poll::Ready(Err(error)) = probe.poll(call.as_mut()) else {
                    panic!("the time limit has passed");
                };
                assert_eq!(error.delivery, Delivery::Unknown);
            }
            drop(call);
            assert_eq!(probe.drops(), 1 + u64::from(poll_again));
        });
    }
}

/// Dropping a `Sleep` removes its timer, and with it a waker.
#[test]
fn a_cancelled_timer_drops_its_waker_outside_the_locks() {
    must_finish(|| {
        let (clock, _backend, handle) = connected(MockScript::default());
        let probe = Probe::new(&clock, &handle);
        {
            let mut sleep = pin!(clock.sleep(1_000));
            assert!(probe.poll(sleep.as_mut()).is_pending());
            assert!(probe.poll(sleep.as_mut()).is_pending());
            assert_eq!(probe.drops(), 1, "replaced");
        }
        assert_eq!(probe.drops(), 2, "cancelled");
        clock.advance_by(10_000);
        assert_eq!(probe.wakes(), 0);
    });
}

#[test]
fn a_dropped_receiver_drops_its_waker_outside_the_locks() {
    must_finish(|| {
        let (clock, mut backend, handle) = connected(MockScript::default());
        let mut receiver = backend.take_events().unwrap();
        let probe = Probe::new(&clock, &handle);
        assert!(probe.poll(pin!(receiver.changed())).is_pending());
        drop(receiver);
        assert_eq!((probe.wakes(), probe.drops()), (0, 1));
        handle.inject(Fault::DeviceLocked);
        clock.block_on(backend.disconnect()).unwrap();
    });
}

/// `connect` and `disconnect` close the channel when their future ends or is
/// dropped.
#[test]
fn a_closing_connection_wakes_a_reentrant_reader() {
    for cancel in [false, true] {
        must_finish(move || {
            let script = MockScript {
                disconnects: [Outcome::SucceedAfterUs(500)].into(),
                ..MockScript::default()
            };
            let (clock, mut backend, handle) = connected(script);
            let mut receiver = backend.take_events().unwrap();
            let probe = Probe::new(&clock, &handle);
            assert!(probe.poll(pin!(receiver.changed())).is_pending());
            {
                let mut call = pin!(backend.disconnect());
                let limit = clock.now_us() + if cancel { 100 } else { 1_000 };
                let result = clock.poll_until(limit, call.as_mut());
                assert_eq!(result.is_pending(), cancel);
            }
            assert_eq!(probe.wakes(), 1);
            assert!(receiver.read().closed);
        });
    }
}

/// A callback changes the state and the outer change still finishes as ordered.
#[test]
fn a_reentrant_fault_keeps_the_order_and_the_replay() {
    fn run() -> (Vec<TraceStep>, Vec<u64>) {
        struct Unlock(MockHandle);
        impl Wake for Unlock {
            fn wake(self: Arc<Self>) {
                self.0.inject(Fault::DeviceUnlocked);
            }
        }
        let (_clock, mut backend, handle) = connected(MockScript::default());
        let mut receiver = backend.take_events().unwrap();
        let waker = Waker::from(Arc::new(Unlock(handle.clone())));
        assert!(receiver
            .poll_changed(&mut Context::from_waker(&waker))
            .is_pending());
        handle.inject(Fault::DeviceLocked);
        let snapshot = receiver.read();
        assert!(snapshot.lock_occurred());
        assert_eq!(snapshot.lost_events, 0);
        let latest = snapshot.lock.latest.unwrap();
        assert_eq!(
            latest.kind,
            mirrorbridge_contracts::BackendEventKind::DeviceUnlocked
        );
        (
            handle.trace().iter().map(|entry| entry.step).collect(),
            vec![latest.sequence, snapshot.lock.new_events],
        )
    }
    must_finish(|| {
        let first = run();
        assert_eq!(first.1, [2, 2]);
        assert_eq!(first, run());
    });
}
