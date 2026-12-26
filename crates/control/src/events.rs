//! The bounded event channel of ADR-0004, points 6 and 7.
//!
//! All state sits behind one mutex, and every operation holds it from start to
//! end. Operations therefore happen one after another, a snapshot is consistent,
//! and an event is either in the snapshot or wakes the reader again.
//!
//! What this guarantees, and what it does not:
//!
//! - **Fixed memory.** The slots and the notice queue never grow.
//! - **No waiting for space.** A full queue drops the oldest notice.
//! - **Short critical sections.** They copy a fixed amount of data, do no I/O and
//!   call no foreign code. Wakers are woken and dropped after the mutex is free.
//! - **Not lock-free, not wait-free.** A sender can wait for the mutex while the
//!   reader or another sender is in its critical section. The operating system
//!   decides how long a thread that holds the mutex is paused.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use mirrorbridge_contracts::{BackendEvent, BackendEventKind, CommandIdentity, Counter};

use crate::sync::lock;

/// Largest number of unread notices. `[ASSUMPTION]`
pub const NOTICE_CAPACITY: usize = 32;

/// Creates the event channel of one connection.
///
/// Call it at the start of `connect`, so that events during the attempt are kept.
#[must_use]
pub fn backend_events(
    session_id: u128,
    control_epoch: u64,
) -> (BackendEventSender, BackendEventReceiver) {
    let shared = Arc::new(Mutex::new(Shared {
        notices: VecDeque::with_capacity(NOTICE_CAPACITY),
        ..Shared::default()
    }));
    let sender = BackendEventSender {
        session_id,
        control_epoch,
        shared: Arc::clone(&shared),
    };
    (sender, BackendEventReceiver { shared })
}

#[derive(Default)]
struct Shared {
    connection: Slot,
    lock: Slot,
    authorization: Slot,
    capabilities: Slot,
    geometry: Slot,
    operation: Slot,
    /// Events that carry the identity of another connection.
    stale: Slot,

    notices: VecDeque<BackendEvent>,
    dropped_notices: u64,

    sequence: Counter,
    /// Value of `sequence` at the last read.
    read_sequence: u64,

    closed: bool,
    receiver_dropped: bool,
    waker: Option<Waker>,
}

#[derive(Default)]
struct Slot {
    latest: Option<BackendEvent>,
    counter: Counter,
    unread: u64,
    first_unread_us: Option<u64>,
}

impl Slot {
    /// Returns `false` if the counter is exhausted.
    fn store(&mut self, event: BackendEvent) -> bool {
        if self.counter.advance().is_none() {
            return false;
        }
        self.latest = Some(event);
        self.unread += 1; // Never above the counter.
        self.first_unread_us.get_or_insert(event.observed_us);
        true
    }

    fn read(&mut self) -> SlotReading {
        SlotReading {
            latest: self.latest,
            counter: self.counter.last(),
            new_events: std::mem::take(&mut self.unread),
            first_unread_us: self.first_unread_us.take(),
        }
    }
}

impl Shared {
    fn has_news(&self) -> bool {
        self.closed || self.read_sequence != self.sequence.last() || self.stale.unread > 0
    }

    fn store(&mut self, event: BackendEvent) -> bool {
        let slot = match event.kind {
            BackendEventKind::Disconnected => &mut self.connection,
            BackendEventKind::DeviceLocked | BackendEventKind::DeviceUnlocked => &mut self.lock,
            BackendEventKind::AuthorizationLost => &mut self.authorization,
            BackendEventKind::CapabilitiesChanged { .. } => &mut self.capabilities,
            BackendEventKind::GeometryChanged => &mut self.geometry,
            BackendEventKind::OperationEnded { .. } => &mut self.operation,
            BackendEventKind::Notice { .. } => {
                if self.notices.len() == NOTICE_CAPACITY {
                    self.notices.pop_front();
                    self.dropped_notices += 1; // Never above the sequence.
                }
                self.notices.push_back(event);
                return true;
            }
        };
        slot.store(event)
    }

    fn read(&mut self) -> EventSnapshot {
        let mut snapshot = EventSnapshot {
            connection: self.connection.read(),
            lock: self.lock.read(),
            authorization: self.authorization.read(),
            capabilities: self.capabilities.read(),
            geometry: self.geometry.read(),
            operation: self.operation.read(),
            stale: self.stale.read(),
            notices: self.notices.drain(..).collect(),
            dropped_notices: std::mem::take(&mut self.dropped_notices),
            last_sequence: self.sequence.last(),
            lost_events: 0,
            closed: self.closed,
        };
        let sent = snapshot.last_sequence - self.read_sequence;
        self.read_sequence = snapshot.last_sequence;
        // What was sent and is neither here, overwritten nor dropped is lost.
        snapshot.lost_events = sent.saturating_sub(snapshot.accounted_events());
        snapshot
    }
}

/// The backend's end of the channel.
///
/// It stamps every event with the identity of its connection. Dropping it closes
/// the channel. It never waits for space or for the reader to read, and it never
/// fails: after the receiver is gone, sending does nothing. It can wait for the
/// mutex of the channel, which every holder keeps only for a short copy. An adapter
/// that needs it in several callbacks shares it in an [`Arc`].
///
/// **Do not call it while you hold a lock of your own.** Sending, closing and
/// dropping wake the reader. A waker is foreign code and may call back into the
/// adapter.
#[derive(Debug)]
pub struct BackendEventSender {
    session_id: u128,
    control_epoch: u64,
    shared: Arc<Mutex<Shared>>,
}

impl BackendEventSender {
    /// Reports an event of this connection.
    ///
    /// If the sequence or a counter is exhausted, the channel closes instead,
    /// which the reader treats as a disconnect.
    pub fn send(&self, kind: BackendEventKind, observed_us: u64) {
        wake(self.store(kind, observed_us));
    }

    /// Like [`send`](Self::send), but leaves the wakeup to the caller.
    #[must_use = "the reader must be woken"]
    pub(crate) fn store(&self, kind: BackendEventKind, observed_us: u64) -> Option<Waker> {
        self.update(|shared| {
            let Some(sequence) = shared.sequence.advance() else {
                return false;
            };
            shared.store(BackendEvent {
                session_id: self.session_id,
                control_epoch: self.control_epoch,
                sequence,
                observed_us,
                kind,
            })
        })
    }

    /// Passes on a callback that belongs to another connection, unchanged.
    ///
    /// It gets a slot of its own, so that it cannot replace the state of the
    /// current connection. The reader must discard it and count it as `REC-002`.
    /// An event with the identity of this connection is ignored, because only
    /// [`send`](Self::send) may number those.
    pub fn forward_stale(&self, event: BackendEvent) {
        wake(self.store_stale(event));
    }

    /// Like [`forward_stale`](Self::forward_stale), but leaves the wakeup to the
    /// caller.
    #[must_use = "the reader must be woken"]
    pub(crate) fn store_stale(&self, event: BackendEvent) -> Option<Waker> {
        if event.belongs_to(self.session_id, self.control_epoch) {
            return None;
        }
        self.update(|shared| shared.stale.store(event))
    }

    /// Records that `count` events were lost before they reached this channel,
    /// for example because the operating system dropped callbacks.
    ///
    /// The reader sees a sequence gap and reads the state again.
    pub fn report_lost(&self, count: u64) {
        wake(self.store_loss(count));
    }

    /// Like [`report_lost`](Self::report_lost), but leaves the wakeup to the caller.
    #[must_use = "the reader must be woken"]
    pub(crate) fn store_loss(&self, count: u64) -> Option<Waker> {
        self.update(|shared| shared.sequence.advance_by(count).is_some())
    }

    /// Closes the channel. Unread events stay readable.
    pub fn close(&self) {
        wake(self.store_end());
    }

    /// Like [`close`](Self::close), but leaves the wakeup to the caller.
    #[must_use = "the reader must be woken"]
    pub(crate) fn store_end(&self) -> Option<Waker> {
        self.update(|_| false)
    }

    /// Runs `change` and returns the reader's waker if there is news. Closes the
    /// channel if `change` returns `false`.
    fn update(&self, change: impl FnOnce(&mut Shared) -> bool) -> Option<Waker> {
        let mut shared = lock(&self.shared);
        if shared.closed || shared.receiver_dropped {
            return None;
        }
        if !change(&mut shared) {
            shared.closed = true;
        }
        if shared.has_news() {
            shared.waker.take()
        } else {
            None
        }
    }
}

/// Call it without any lock, because a waker is foreign code.
fn wake(waker: Option<Waker>) {
    if let Some(waker) = waker {
        waker.wake();
    }
}

impl Drop for BackendEventSender {
    fn drop(&mut self) {
        self.close();
    }
}

/// The actor's end of the channel. There is exactly one for each connection.
#[derive(Debug)]
pub struct BackendEventReceiver {
    shared: Arc<Mutex<Shared>>,
}

impl BackendEventReceiver {
    /// Takes a consistent snapshot and marks everything in it as read.
    #[must_use = "everything in the snapshot counts as read"]
    pub fn read(&mut self) -> EventSnapshot {
        lock(&self.shared).read()
    }

    /// Waits until there is something to read. Dropping the future loses nothing.
    ///
    /// Always ready after the channel closed. Drop the receiver after reading
    /// the final snapshot.
    pub async fn changed(&mut self) {
        poll_fn(|cx| self.poll_changed(cx)).await;
    }

    /// The poll form of [`changed`](Self::changed).
    pub fn poll_changed(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        // Cloned before and dropped after the lock, because a waker is foreign code.
        let waker = cx.waker().clone();
        let replaced = {
            let mut shared = lock(&self.shared);
            if shared.has_news() {
                return Poll::Ready(());
            }
            shared.waker.replace(waker)
        };
        drop(replaced);
        Poll::Pending
    }
}

impl Drop for BackendEventReceiver {
    fn drop(&mut self) {
        let waker = {
            let mut shared = lock(&self.shared);
            shared.receiver_dropped = true;
            shared.notices = VecDeque::new();
            shared.waker.take()
        };
        drop(waker);
    }
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("sequence", &self.sequence.last())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

/// What one state slot held at the time of a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotReading {
    /// The latest event, also if an earlier read has seen it. `None` means "not
    /// observed", which is no statement about the state.
    pub latest: Option<BackendEvent>,
    /// Number of events in this slot since the connection began.
    pub counter: u64,
    /// Number of events since the last read. All but the latest are overwritten.
    pub new_events: u64,
    /// When the backend saw the first event since the last read, in monotonic
    /// microseconds.
    pub first_unread_us: Option<u64>,
}

/// Everything the channel held at the time of a read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSnapshot {
    /// `Disconnected`.
    pub connection: SlotReading,
    /// `DeviceLocked` and `DeviceUnlocked`.
    pub lock: SlotReading,
    /// `AuthorizationLost`.
    pub authorization: SlotReading,
    /// `CapabilitiesChanged`.
    pub capabilities: SlotReading,
    /// `GeometryChanged`.
    pub geometry: SlotReading,
    /// `OperationEnded`.
    pub operation: SlotReading,
    /// Events of other connections. Discard and count them.
    pub stale: SlotReading,

    /// Unread notices in order, at most [`NOTICE_CAPACITY`].
    pub notices: Vec<BackendEvent>,
    /// Notices since the last read that did not fit.
    pub dropped_notices: u64,

    /// Sequence of the last event, or 0.
    pub last_sequence: u64,
    /// Size of the sequence gap since the last read. Overwritten events and
    /// dropped notices are not lost. Above 0, the state must be read again.
    pub lost_events: u64,

    /// No further event can arrive.
    pub closed: bool,
}

impl EventSnapshot {
    /// Whether the connection is over. A channel that closed without a
    /// `Disconnected` event counts as well.
    #[must_use]
    pub const fn connection_ended(&self) -> bool {
        self.closed || self.connection.latest.is_some()
    }

    /// Whether the phone may have been locked since the last read, even if it is
    /// unlocked again.
    #[must_use]
    pub fn lock_occurred(&self) -> bool {
        // With several events, an overwritten one may have been a lock.
        self.lock.new_events > 1
            || (self.lock.new_events == 1
                && self
                    .lock
                    .latest
                    .is_some_and(|event| event.kind == BackendEventKind::DeviceLocked))
    }

    /// Whether this snapshot newly proves that the remote operation of `command`
    /// ended (ADR-0004, point 5, path A).
    ///
    /// Only a new event counts that names this command and its connection. An event
    /// that an earlier read has seen, an event of another connection, and an
    /// overwritten event prove nothing: the contents of an overwritten event are
    /// gone, and `new_events` shows only that something was missed.
    ///
    /// `true` says nothing about the outcome. A command recorded as `Unknown` keeps
    /// that record, and input stays closed until the rest of path A is done. The
    /// orchestrator decides that.
    #[must_use]
    pub fn proves_end_of(&self, command: CommandIdentity) -> bool {
        self.operation.new_events > 0
            && self.operation.latest.is_some_and(|event| {
                event.belongs_to(command.session_id, command.control_epoch)
                    && event.kind
                        == BackendEventKind::OperationEnded {
                            command_sequence: command.sequence,
                        }
            })
    }

    /// New events of this connection that were received, overwritten or dropped.
    fn accounted_events(&self) -> u64 {
        let slots = [
            &self.connection,
            &self.lock,
            &self.authorization,
            &self.capabilities,
            &self.geometry,
            &self.operation,
        ];
        slots.iter().map(|slot| slot.new_events).sum::<u64>()
            + self.notices.len() as u64
            + self.dropped_notices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt_04_25_exhausted_slot_counter_closes_the_channel() {
        let (sender, mut receiver) = backend_events(1, 1);
        {
            let mut shared = lock(&sender.shared);
            let max = shared.lock.counter.advance_by(u64::MAX);
            assert_eq!(max, Some(u64::MAX));
        }
        sender.send(BackendEventKind::DeviceUnlocked, 1);
        let snapshot = receiver.read();
        assert!(snapshot.closed && snapshot.connection_ended());
        assert_eq!(snapshot.lock.counter, u64::MAX);
        assert_eq!(
            snapshot.lost_events, 1,
            "the event itself could not be kept"
        );
    }

    #[test]
    fn memory_does_not_grow_after_the_receiver_is_dropped() {
        let (sender, receiver) = backend_events(1, 1);
        drop(receiver);
        for at in 0..1_000 {
            sender.send(
                BackendEventKind::Notice {
                    diagnostic_code: "X",
                },
                at,
            );
        }
        assert_eq!(lock(&sender.shared).notices.capacity(), 0);
        assert_eq!(lock(&sender.shared).sequence.last(), 0);
    }
}
