//! The event channel (ADR-0004, points 6 and 7).
//!
//! What the orchestrator does with a snapshot is not tested here.

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use mirrorbridge_contracts::{BackendEvent, BackendEventKind, CommandIdentity};
use mirrorbridge_control::{backend_events, BackendEventReceiver, EventSnapshot, NOTICE_CAPACITY};

use BackendEventKind::{
    AuthorizationLost, CapabilitiesChanged, DeviceLocked, DeviceUnlocked, Disconnected,
    GeometryChanged, Notice, OperationEnded,
};

const SESSION: u128 = 5;
const EPOCH: u64 = 3;
const NOTICE: BackendEventKind = Notice {
    diagnostic_code: "SYNTHETIC",
};

const ALL_KINDS: [BackendEventKind; 8] = [
    Disconnected,
    DeviceLocked,
    DeviceUnlocked,
    AuthorizationLost,
    CapabilitiesChanged {
        capability_revision: 2,
    },
    GeometryChanged,
    OperationEnded {
        command_sequence: 4,
    },
    NOTICE,
];

fn kind(event: Option<BackendEvent>) -> Option<BackendEventKind> {
    event.map(|event| event.kind)
}

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn is_ready(receiver: &mut BackendEventReceiver, wakes: &Arc<WakeCount>) -> bool {
    let waker = Waker::from(Arc::clone(wakes));
    receiver
        .poll_changed(&mut Context::from_waker(&waker))
        .is_ready()
}

#[test]
fn rt_04_24_a_new_receiver_has_observed_nothing() {
    let (_sender, mut receiver) = backend_events(SESSION, EPOCH);
    assert!(!is_ready(&mut receiver, &Arc::default()));
    let snapshot = receiver.read();
    for slot in [
        snapshot.connection,
        snapshot.lock,
        snapshot.authorization,
        snapshot.capabilities,
        snapshot.geometry,
        snapshot.operation,
        snapshot.stale,
    ] {
        assert_eq!((slot.latest, slot.counter, slot.new_events), (None, 0, 0));
        assert_eq!(slot.first_unread_us, None);
    }
    assert!(snapshot.notices.is_empty());
    assert_eq!(snapshot.last_sequence, 0);
    assert!(!snapshot.connection_ended() && !snapshot.lock_occurred());
}

#[test]
fn events_keep_their_identity_and_start_at_sequence_one() {
    for (index, sent) in ALL_KINDS.into_iter().enumerate() {
        let (sender, mut receiver) = backend_events(SESSION, EPOCH);
        for _ in 0..index {
            sender.send(NOTICE, 1);
        }
        sender.send(sent, 40);
        let snapshot = receiver.read();
        let event = [
            snapshot.connection,
            snapshot.lock,
            snapshot.authorization,
            snapshot.capabilities,
            snapshot.geometry,
            snapshot.operation,
        ]
        .iter()
        .find_map(|slot| slot.latest)
        .or(snapshot.notices.last().copied());
        let expected = BackendEvent {
            session_id: SESSION,
            control_epoch: EPOCH,
            sequence: index as u64 + 1,
            observed_us: 40,
            kind: sent,
        };
        assert_eq!(event, Some(expected));
        assert_eq!(snapshot.lost_events, 0);
    }
}

#[test]
fn rt_04_10_notices_never_displace_a_lock_or_a_disconnect() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    for at in 0..10_000 {
        sender.send(NOTICE, at);
    }
    sender.send(DeviceLocked, 10_000);
    sender.send(Disconnected, 10_001);

    let snapshot = receiver.read();
    assert_eq!(kind(snapshot.lock.latest), Some(DeviceLocked));
    assert_eq!(kind(snapshot.connection.latest), Some(Disconnected));
    assert!(snapshot.lock_occurred() && snapshot.connection_ended());
    assert_eq!(snapshot.notices.len(), NOTICE_CAPACITY);
    assert_eq!(snapshot.dropped_notices, 10_000 - NOTICE_CAPACITY as u64);
    // The oldest are dropped, and the rest keeps its order.
    let kept: Vec<u64> = snapshot.notices.iter().map(|e| e.sequence).collect();
    assert_eq!(kept, (9_969..=10_000).collect::<Vec<_>>());
    assert_eq!(snapshot.lost_events, 0, "a dropped notice is not a gap");

    let next = receiver.read();
    assert_eq!((next.dropped_notices, next.notices.len()), (0, 0));
}

#[test]
fn the_notice_queue_drops_exactly_from_the_first_that_does_not_fit() {
    for (sent, dropped) in [(31, 0), (32, 0), (33, 1), (34, 2)] {
        let (sender, mut receiver) = backend_events(SESSION, EPOCH);
        for at in 0..sent {
            sender.send(NOTICE, at);
        }
        assert_eq!(receiver.read().dropped_notices, dropped, "{sent} sent");
    }
}

#[test]
fn rt_04_11_a_lock_that_was_overwritten_is_still_reported() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    sender.send(DeviceLocked, 10);
    sender.send(DeviceUnlocked, 20);
    let snapshot = receiver.read();
    assert_eq!(kind(snapshot.lock.latest), Some(DeviceUnlocked));
    assert_eq!(snapshot.lock.new_events, 2);
    assert_eq!(snapshot.lock.first_unread_us, Some(10));
    assert!(snapshot.lock_occurred());
    assert_eq!(snapshot.lost_events, 0, "an overwritten event is not a gap");

    let next = receiver.read();
    assert_eq!(
        kind(next.lock.latest),
        Some(DeviceUnlocked),
        "state remains"
    );
    assert_eq!((next.lock.counter, next.lock.new_events), (2, 0));
    assert!(!next.lock_occurred());

    sender.send(DeviceUnlocked, 30);
    assert!(
        !receiver.read().lock_occurred(),
        "a single unlock is no lock"
    );
}

#[test]
fn several_changes_keep_the_latest_value() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    for revision in 2..=5 {
        sender.send(
            CapabilitiesChanged {
                capability_revision: revision,
            },
            revision,
        );
    }
    for command_sequence in [8, 9] {
        sender.send(OperationEnded { command_sequence }, 10);
    }
    let snapshot = receiver.read();
    assert_eq!(
        kind(snapshot.capabilities.latest),
        Some(CapabilitiesChanged {
            capability_revision: 5
        })
    );
    assert_eq!(snapshot.capabilities.new_events, 4);
    assert_eq!(
        kind(snapshot.operation.latest),
        Some(OperationEnded {
            command_sequence: 9
        })
    );
    assert_eq!(
        snapshot.operation.new_events, 2,
        "the reader can see that it missed an end"
    );
    assert_eq!(snapshot.lost_events, 0);
}

#[test]
fn rt_04_12_events_of_other_connections_stay_apart() {
    for old_kind in ALL_KINDS {
        for (session_id, control_epoch) in [(SESSION, EPOCH - 1), (SESSION + 1, EPOCH)] {
            let (sender, mut receiver) = backend_events(SESSION, EPOCH);
            sender.send(DeviceLocked, 1);
            let old = BackendEvent {
                session_id,
                control_epoch,
                sequence: 900,
                observed_us: 2,
                kind: old_kind,
            };
            let wakes = Arc::default();
            let _ = receiver.read();
            assert!(!is_ready(&mut receiver, &wakes));
            sender.forward_stale(old);
            assert_eq!(wakes.0.load(Ordering::SeqCst), 1);

            let snapshot = receiver.read();
            assert_eq!(snapshot.stale.latest, Some(old), "unchanged, to be counted");
            assert_eq!(snapshot.stale.new_events, 1);
            assert!(!old.belongs_to(SESSION, EPOCH));
            // The current connection is not affected.
            assert_eq!(kind(snapshot.lock.latest), Some(DeviceLocked));
            assert!(!snapshot.connection_ended() && snapshot.notices.is_empty());
            assert_eq!(snapshot.operation.latest, None);
            assert_eq!((snapshot.last_sequence, snapshot.lost_events), (1, 0));
        }
    }
}

#[test]
fn an_event_of_this_connection_cannot_be_forwarded_as_stale() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    sender.forward_stale(BackendEvent {
        session_id: SESSION,
        control_epoch: EPOCH,
        sequence: 1,
        observed_us: 0,
        kind: Disconnected,
    });
    assert_eq!(receiver.read().stale.latest, None);
}

#[test]
fn rt_04_13_sending_without_a_receiver_does_nothing() {
    let (sender, receiver) = backend_events(SESSION, EPOCH);
    drop(receiver);
    for kind in ALL_KINDS {
        sender.send(kind, 0);
    }
    sender.report_lost(u64::MAX);
    sender.close();
}

#[test]
fn rt_04_13_a_closed_sender_counts_as_a_disconnect() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    let wakes = Arc::default();
    assert!(!is_ready(&mut receiver, &wakes));
    drop(sender);
    assert_eq!(
        wakes.0.load(Ordering::SeqCst),
        1,
        "closing wakes the reader"
    );
    let snapshot = receiver.read();
    assert_eq!(snapshot.connection.latest, None);
    assert!(snapshot.closed && snapshot.connection_ended());
    assert!(is_ready(&mut receiver, &wakes), "never waits after the end");
}

#[test]
fn rt_04_27_events_directly_before_the_end_stay_readable() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    sender.send(NOTICE, 1);
    sender.send(DeviceLocked, 2);
    sender.send(Disconnected, 3);
    drop(sender);
    let snapshot = receiver.read();
    assert!(snapshot.closed && snapshot.lock_occurred());
    assert_eq!(kind(snapshot.connection.latest), Some(Disconnected));
    assert_eq!(snapshot.notices.len(), 1);
    assert_eq!(snapshot.lost_events, 0);
}

#[test]
fn rt_04_25_an_exhausted_sequence_closes_instead_of_wrapping() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    sender.report_lost(u64::MAX - 1);
    sender.send(DeviceUnlocked, 1);
    let snapshot = receiver.read();
    assert_eq!(snapshot.last_sequence, u64::MAX);
    assert_eq!(snapshot.lock.latest.unwrap().sequence, u64::MAX);
    assert!(!snapshot.connection_ended());

    sender.send(DeviceLocked, 2);
    sender.send(DeviceLocked, 3);
    let snapshot = receiver.read();
    assert!(snapshot.closed && snapshot.connection_ended());
    assert_eq!(snapshot.last_sequence, u64::MAX);
    assert_eq!(kind(snapshot.lock.latest), Some(DeviceUnlocked));
}

#[test]
fn rt_04_26_a_gap_is_told_apart_from_overwritten_and_dropped_events() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    for at in 0..40 {
        sender.send(NOTICE, at);
    }
    for at in 0..3 {
        sender.send(GeometryChanged, at);
    }
    assert_eq!(receiver.read().lost_events, 0);

    let wakes = Arc::default();
    assert!(!is_ready(&mut receiver, &wakes));
    sender.report_lost(2);
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1, "a gap wakes the reader");
    sender.send(GeometryChanged, 9);
    let snapshot = receiver.read();
    assert_eq!(snapshot.lost_events, 2);
    assert_eq!(snapshot.last_sequence, 46);
    assert_eq!(receiver.read().lost_events, 0, "reported once");
}

/// Every order in which the steps of a reader and a sender can happen.
///
/// Each step is one critical section of the same mutex, so real threads can only
/// produce these orders. This covers the channel's own logic exhaustively for
/// these steps. It does not check the mutex of the standard library.
#[test]
fn rt_04_28_no_event_is_lost_in_any_order_of_steps() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Step {
        Poll,
        Read,
        Send(BackendEventKind),
        Close,
    }

    fn interleave(left: &[Step], right: &[Step], prefix: &mut Vec<Step>, all: &mut Vec<Vec<Step>>) {
        if left.is_empty() && right.is_empty() {
            all.push(prefix.clone());
        }
        for (first, rest, is_left) in [
            (left.first(), left.get(1..), true),
            (right.first(), right.get(1..), false),
        ] {
            if let (Some(step), Some(rest)) = (first, rest) {
                prefix.push(*step);
                if is_left {
                    interleave(rest, right, prefix, all);
                } else {
                    interleave(left, rest, prefix, all);
                }
                prefix.pop();
            }
        }
    }

    let reader = [Step::Poll, Step::Read, Step::Poll, Step::Read, Step::Poll];
    let writer = [
        Step::Send(DeviceLocked),
        Step::Send(NOTICE),
        Step::Send(DeviceUnlocked),
        Step::Close,
    ];
    let mut orders = Vec::new();
    interleave(&reader, &writer, &mut Vec::new(), &mut orders);
    assert_eq!(orders.len(), 126, "9 over 4");

    for order in orders {
        let (sender, mut receiver) = backend_events(SESSION, EPOCH);
        let wakes = Arc::<WakeCount>::default();
        let mut waiting = false;
        let mut locks = 0;
        let mut unlocks_and_locks = 0;
        let mut notices = 0;
        let mut closed = false;
        let mut take = |snapshot: EventSnapshot| {
            locks += u64::from(snapshot.lock_occurred());
            unlocks_and_locks += snapshot.lock.new_events;
            notices += snapshot.notices.len();
            closed |= snapshot.closed;
            assert_eq!(snapshot.lost_events, 0);
        };
        for step in &order {
            let before = wakes.0.load(Ordering::SeqCst);
            match step {
                Step::Poll => waiting = !is_ready(&mut receiver, &wakes),
                Step::Read => {
                    take(receiver.read());
                }
                Step::Send(kind) => sender.send(*kind, 0),
                Step::Close => sender.close(),
            }
            if waiting && matches!(step, Step::Send(_) | Step::Close) {
                let woken = wakes.0.load(Ordering::SeqCst) - before;
                assert_eq!(woken, 1, "a waiting reader is woken: {order:?}");
                waiting = false;
            }
        }
        take(receiver.read());
        assert!(locks >= 1, "{order:?}");
        assert_eq!(
            (unlocks_and_locks, notices, closed),
            (2, 1, true),
            "{order:?}"
        );
    }
}

/// A stress test with real threads. It can find a mistake but proves nothing.
#[test]
fn events_from_another_thread_arrive_completely() {
    const LOCKS: u64 = 20_000;
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    let writer = std::thread::spawn(move || {
        for at in 0..LOCKS {
            sender.send(NOTICE, at);
            sender.send(
                if at % 2 == 0 {
                    DeviceLocked
                } else {
                    DeviceUnlocked
                },
                at,
            );
        }
    });
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let (mut locks, mut notices) = (0, 0);
    loop {
        // `changed` is dropped and created again each time.
        while pin!(receiver.changed()).as_mut().poll(&mut context) == Poll::Pending {
            std::thread::park();
        }
        let snapshot = receiver.read();
        assert_eq!(snapshot.lost_events, 0);
        locks += snapshot.lock.new_events;
        notices += snapshot.notices.len() as u64 + snapshot.dropped_notices;
        if snapshot.closed {
            assert_eq!(kind(snapshot.lock.latest), Some(DeviceUnlocked));
            break;
        }
    }
    writer.join().unwrap();
    assert_eq!((locks, notices), (LOCKS, LOCKS));
}

fn command(sequence: u64) -> CommandIdentity {
    CommandIdentity {
        session_id: SESSION,
        control_epoch: EPOCH,
        sequence,
    }
}

fn ended(command_sequence: u64) -> BackendEventKind {
    OperationEnded { command_sequence }
}

/// CR-08, cases 1, 4 and 5: only the named command, and no guess about an
/// overwritten event.
#[test]
fn an_overwritten_end_is_missed_and_never_guessed() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    sender.send(ended(7), 1);
    sender.send(ended(8), 2);
    let snapshot = receiver.read();
    assert!(snapshot.proves_end_of(command(8)));
    assert!(!snapshot.proves_end_of(command(7)), "its event is gone");
    assert!(!snapshot.proves_end_of(command(9)));
    assert_eq!(snapshot.operation.new_events, 2, "the loss is visible");
    assert_eq!(snapshot.lost_events, 0, "and is no sequence gap");

    // A repeated event proves the same and nothing more.
    sender.send(ended(8), 3);
    sender.send(ended(8), 4);
    let snapshot = receiver.read();
    assert!(snapshot.proves_end_of(command(8)) && !snapshot.proves_end_of(command(7)));
    assert_eq!(snapshot.operation.new_events, 2);
}

/// CR-08, cases 6 and 7.
#[test]
fn an_end_counts_only_in_the_read_that_first_sees_it() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    assert!(!receiver.read().proves_end_of(command(0)), "nothing sent");
    sender.send(ended(7), 1);
    assert!(receiver.read().proves_end_of(command(7)));
    let second = receiver.read();
    assert_eq!(kind(second.operation.latest), Some(ended(7)));
    assert_eq!(second.operation.new_events, 0);
    assert!(!second.proves_end_of(command(7)));
    // Another event does not make it new again.
    sender.send(GeometryChanged, 2);
    assert!(!receiver.read().proves_end_of(command(7)));
}

/// CR-08, cases 2 and 3, and the conditions for the slot `stale`.
#[test]
fn a_stale_end_proves_nothing_and_changes_nothing() {
    for (session_id, control_epoch) in [
        (SESSION, EPOCH - 1),
        (SESSION, EPOCH + 1),
        (SESSION + 1, EPOCH),
    ] {
        let (sender, mut receiver) = backend_events(SESSION, EPOCH);
        let old = BackendEvent {
            session_id,
            control_epoch,
            sequence: 1,
            observed_us: 1,
            kind: ended(7),
        };
        for _ in 0..1_000 {
            sender.forward_stale(old);
        }
        let snapshot = receiver.read();
        assert!(!snapshot.proves_end_of(command(7)));
        assert_eq!(snapshot.operation.latest, None);
        // Overwritten ones stay countable for `REC-002`.
        assert_eq!(
            (snapshot.stale.counter, snapshot.stale.new_events),
            (1_000, 1_000)
        );
        assert_eq!(snapshot.last_sequence, 0);
        assert!(!snapshot.connection_ended());

        // A current end does not count for a command of the other connection.
        sender.send(ended(7), 2);
        let snapshot = receiver.read();
        assert!(snapshot.proves_end_of(command(7)));
        assert!(!snapshot.proves_end_of(CommandIdentity {
            session_id,
            control_epoch,
            sequence: 7,
        }));
    }
}

/// CR-08, cases 8 and 10: other problems in the same snapshot stay visible.
#[test]
fn an_end_does_not_hide_a_gap_or_the_end_of_the_connection() {
    let (sender, mut receiver) = backend_events(SESSION, EPOCH);
    sender.report_lost(3);
    sender.send(ended(7), 1);
    let snapshot = receiver.read();
    assert!(snapshot.proves_end_of(command(7)));
    assert_eq!(snapshot.lost_events, 3);

    // A lost event is never taken for the missing end.
    sender.report_lost(1);
    let snapshot = receiver.read();
    assert!(!snapshot.proves_end_of(command(7)) && !snapshot.proves_end_of(command(8)));
    assert_eq!(snapshot.lost_events, 1);

    sender.send(ended(9), 2);
    sender.send(Disconnected, 3);
    drop(sender);
    let snapshot = receiver.read();
    assert!(snapshot.proves_end_of(command(9)) && snapshot.connection_ended());
    assert!(!receiver.read().proves_end_of(command(9)));
}
