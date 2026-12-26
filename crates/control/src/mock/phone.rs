//! The state behind the mock: the phone, the link to it, and the records.

use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Waker;

use mirrorbridge_contracts::{
    BackendEventKind, CommandAck, CommandEnvelope, CommandIdentity, ControlCommand, ControlError,
    ErrorKind, OperationIsolation, Phase, PointerButton,
};

use super::script::{Fault, MockScript};
use super::trace::{MockCounters, ScrollKind, TraceEntry, TraceStep};
use crate::sync::lock;
use crate::BackendEventSender;

/// Largest number of recorded commands, and of trace entries, of one mock.
///
/// Further commands fail with `ErrorKind::Internal` before any I/O, and further
/// trace entries are dropped, so that a runaway test stays bounded.
pub const RECORD_CAPACITY: usize = 65_536;

pub(super) type CommandResult = Result<CommandAck, ControlError>;

/// The phone behind its lock. [`lock`](Self::lock) is the only way to it.
///
/// Lock order: the phone first, then the clock or an event channel. Neither of
/// those ever locks the phone.
#[derive(Clone)]
pub(super) struct SharedPhone(Arc<Mutex<Phone>>);

impl SharedPhone {
    pub fn new(script: MockScript) -> Self {
        Self(Arc::new(Mutex::new(Phone::new(script))))
    }

    pub fn lock(&self) -> PhoneGuard<'_> {
        PhoneGuard {
            phone: Some(lock(&self.0)),
        }
    }
}

/// Access to the phone. Dropping it unlocks the phone first and then wakes and
/// drops the wakers that were collected meanwhile.
///
/// A waker is foreign code that may use the mock again. That would wait forever
/// for a lock that this thread still holds.
pub(super) struct PhoneGuard<'a> {
    /// `None` only while the guard is dropped.
    phone: Option<MutexGuard<'a, Phone>>,
}

impl Deref for PhoneGuard<'_> {
    type Target = Phone;

    fn deref(&self) -> &Phone {
        self.phone.as_ref().expect("locked until the guard drops")
    }
}

impl DerefMut for PhoneGuard<'_> {
    fn deref_mut(&mut self) -> &mut Phone {
        self.phone.as_mut().expect("locked until the guard drops")
    }
}

impl Drop for PhoneGuard<'_> {
    fn drop(&mut self) {
        let Some(mut phone) = self.phone.take() else {
            return;
        };
        let wakers = std::mem::take(&mut phone.wakers);
        drop(phone);
        for waker in wakers {
            match waker {
                Deferred::Wake(waker) => waker.wake(),
                Deferred::Discard(waker) => drop(waker),
            }
        }
    }
}

/// What happens to a waker after the phone is unlocked.
enum Deferred {
    Wake(Waker),
    Discard(Waker),
}

pub(super) struct Connection {
    /// Number of the connection, because a faulty caller can repeat an identity.
    pub number: u64,
    pub session_id: u128,
    pub control_epoch: u64,
    /// `false` while `connect` or `disconnect` runs.
    pub open: bool,
    pub events: Option<BackendEventSender>,
}

/// Names one operation. The identity alone is not enough, because a faulty caller
/// can repeat it, for a command as well as for a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    pub id: CommandIdentity,
    pub number: u64,
    /// The connection that dispatched it.
    connection: Option<u64>,
}

/// The call to `execute` that currently waits for an answer.
struct Waiter {
    /// Number of the operation.
    operation: u64,
    result: Option<CommandResult>,
    waker: Option<Waker>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pressed {
    Button(PointerButton),
    Key(u16),
    Finger(u8),
}

pub(super) struct Phone {
    pub script: MockScript,
    random: u64,

    pub connection: Option<Connection>,
    connections: u64,
    waiter: Option<Waiter>,
    operations: u64,
    /// Wakers to handle after unlocking. At most a few, because every critical
    /// section adds at most one for the waiting call and one for the reader.
    wakers: Vec<Deferred>,

    pub locked: bool,
    pub authorized: bool,
    pressed: BTreeSet<Pressed>,

    pub counters: MockCounters,
    pub trace: Vec<TraceEntry>,
    pub received: Vec<CommandEnvelope>,
    dispatched: BTreeSet<CommandIdentity>,
}

impl Phone {
    pub fn new(script: MockScript) -> Self {
        Self {
            random: script.seed,
            script,
            connection: None,
            connections: 0,
            waiter: None,
            operations: 0,
            wakers: Vec::new(),
            locked: false,
            authorized: true,
            pressed: BTreeSet::new(),
            counters: MockCounters::default(),
            trace: Vec::new(),
            received: Vec::new(),
            dispatched: BTreeSet::new(),
        }
    }

    pub fn pressed(&self) -> usize {
        self.pressed.len()
    }

    /// SplitMix64, so that the mock needs no dependency for a fixed sequence.
    pub fn command_latency_us(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let jitter = z % self.script.jitter_us.saturating_add(1);
        self.script.latency_us.saturating_add(jitter)
    }

    pub fn record(&mut self, at_us: u64, session_id: u128, control_epoch: u64, step: TraceStep) {
        self.push(TraceEntry {
            at_us,
            session_id,
            control_epoch,
            sequence: None,
            step,
        });
    }

    pub fn record_command(&mut self, at_us: u64, id: CommandIdentity, step: TraceStep) {
        let counter = match step {
            TraceStep::Received => Some(&mut self.counters.received),
            TraceStep::Rejected(_) => Some(&mut self.counters.rejected),
            TraceStep::Accepted => Some(&mut self.counters.accepted),
            TraceStep::Dispatched => Some(&mut self.counters.dispatched),
            TraceStep::Submitted => Some(&mut self.counters.submitted),
            TraceStep::RemoteExecuted => Some(&mut self.counters.remote_executions),
            TraceStep::Acknowledged => Some(&mut self.counters.acknowledgements),
            _ => None,
        };
        if let Some(counter) = counter {
            *counter += 1;
        }
        self.push(TraceEntry {
            at_us,
            session_id: id.session_id,
            control_epoch: id.control_epoch,
            sequence: Some(id.sequence),
            step,
        });
    }

    fn push(&mut self, entry: TraceEntry) {
        if self.trace.len() < RECORD_CAPACITY {
            self.trace.push(entry);
        }
    }

    /// Starts a connection that is not open yet.
    pub fn begin_connection(
        &mut self,
        session_id: u128,
        control_epoch: u64,
        events: Option<BackendEventSender>,
    ) {
        self.connections += 1;
        self.connection = Some(Connection {
            number: self.connections,
            session_id,
            control_epoch,
            open: false,
            events,
        });
    }

    /// Whether the connection that dispatched an operation still exists.
    fn is_connected_to(&self, operation: Operation) -> bool {
        let current = self.connection.as_ref().map(|connection| connection.number);
        current.is_some() && current == operation.connection
    }

    /// Begins the I/O of a command.
    pub fn dispatch(&mut self, now_us: u64, envelope: &CommandEnvelope) -> Operation {
        let id = envelope.identity();
        if !self.dispatched.insert(id) {
            self.counters.duplicate_dispatches += 1;
        }
        if now_us >= envelope.deadline_us {
            self.counters.expired_dispatches += 1;
        }
        self.record_command(now_us, id, TraceStep::Dispatched);
        self.operations += 1;
        self.stop_waiting();
        self.waiter = Some(Waiter {
            operation: self.operations,
            result: None,
            waker: None,
        });
        Operation {
            id,
            number: self.operations,
            connection: self.connection.as_ref().map(|connection| connection.number),
        }
    }

    /// Takes the result of the waiting call, or keeps `waker` until it is there.
    pub fn poll_result(&mut self, waker: Waker) -> Option<CommandResult> {
        let Some(waiter) = &mut self.waiter else {
            self.wakers.push(Deferred::Discard(waker));
            return None;
        };
        let result = waiter.result.take();
        let unused = if result.is_some() {
            Some(waker)
        } else {
            waiter.waker.replace(waker)
        };
        self.wakers.extend(unused.map(Deferred::Discard));
        result
    }

    /// The call to `execute` ended or was dropped.
    pub fn stop_waiting(&mut self) {
        let waker = self.waiter.take().and_then(|waiter| waiter.waker);
        self.wakers.extend(waker.map(Deferred::Discard));
    }

    /// Whether an operation still has an effect on the phone.
    pub fn may_run(&self, operation: Operation) -> bool {
        self.script.isolation == OperationIsolation::NotGuaranteed
            || self.is_connected_to(operation)
    }

    /// Records how a command scrolled and whether it moved the pointer. A relative
    /// backend ignores the position of a `Scroll` (ADR-0010).
    pub fn record_pointer(&mut self, at_us: u64, id: CommandIdentity, command: &ControlCommand) {
        let (moved, scrolled) = match command {
            ControlCommand::MoveRelative { .. } => (true, None),
            ControlCommand::Scroll { at, .. } => {
                let mode = self.script.capabilities.coordinate_mode;
                if at.is_some() && mode.accepts_absolute() {
                    (true, Some(ScrollKind::AtPosition))
                } else {
                    (false, Some(ScrollKind::Relative))
                }
            }
            _ => (false, None),
        };
        if moved {
            self.record_command(at_us, id, TraceStep::PointerMoved);
        }
        if let Some(kind) = scrolled {
            self.record_command(at_us, id, TraceStep::Scrolled(kind));
        }
    }

    /// The visible effect of a finished command.
    pub fn apply(&mut self, command: &ControlCommand) {
        let (item, pressed) = match command {
            ControlCommand::PointerButton { button, pressed } => {
                (Pressed::Button(*button), *pressed)
            }
            ControlCommand::Key { usage_id, pressed } => (Pressed::Key(*usage_id), *pressed),
            ControlCommand::Touch { contact, .. } => (
                Pressed::Finger(contact.id),
                matches!(contact.phase, Phase::Down | Phase::Move),
            ),
            ControlCommand::ClipboardWrite { text } => {
                self.script.clipboard.clone_from(text);
                return;
            }
            ControlCommand::CancelGesture { .. } => {
                self.pressed.retain(|item| matches!(item, Pressed::Key(_)));
                return;
            }
            ControlCommand::ReleaseAll => {
                self.pressed.clear();
                return;
            }
            _ => return,
        };
        if pressed {
            self.pressed.insert(item);
        } else {
            self.pressed.remove(&item);
        }
    }

    pub fn release_everything(&mut self) {
        self.pressed.clear();
        self.counters.releases += 1;
    }

    /// Delivers the answer to a command. `ended` tells whether the operation is
    /// over, which an early answer does not show.
    pub fn answer(
        &mut self,
        now_us: u64,
        operation: Operation,
        ended: bool,
        result: CommandResult,
    ) {
        let id = operation.id;
        if self.finish_waiter(operation.number, result) {
            self.record_command(now_us, id, TraceStep::Acknowledged);
        } else if self.is_connected_to(operation) {
            self.record_command(now_us, id, TraceStep::LateAnswer);
            if ended {
                self.send_event(
                    now_us,
                    BackendEventKind::OperationEnded {
                        command_sequence: id.sequence,
                    },
                );
            }
        } else {
            self.record_command(now_us, id, TraceStep::StaleAnswer);
        }
    }

    /// Returns `false` if nobody waits for this operation any more.
    pub fn finish_waiter(&mut self, operation: u64, result: CommandResult) -> bool {
        match &mut self.waiter {
            // The first result stays. A finished command never becomes unknown.
            Some(waiter) if waiter.operation == operation && waiter.result.is_none() => {
                waiter.result = Some(result);
                self.wakers.extend(waiter.waker.take().map(Deferred::Wake));
                true
            }
            _ => false,
        }
    }

    fn send_event(&mut self, now_us: u64, kind: BackendEventKind) {
        self.with_events(|events| events.store(kind, now_us));
    }

    /// Changes the event channel, if there is one, and wakes its reader later.
    fn with_events(&mut self, change: impl FnOnce(&BackendEventSender) -> Option<Waker>) {
        let events = self.connection.as_ref().and_then(|c| c.events.as_ref());
        let waker = events.and_then(change);
        self.wakers.extend(waker.map(Deferred::Wake));
    }

    /// Closes the link and its event channel.
    pub fn close_connection(&mut self, now_us: u64) {
        // Before the sender drops, because dropping it would wake the reader now.
        self.with_events(BackendEventSender::store_end);
        let Some(connection) = self.connection.take() else {
            return;
        };
        self.record(
            now_us,
            connection.session_id,
            connection.control_epoch,
            TraceStep::Disconnected,
        );
        if let Some(operation) = self.waiter.as_ref().map(|waiter| waiter.operation) {
            let lost = ControlError::new(
                ErrorKind::TransportLost,
                mirrorbridge_contracts::Delivery::Unknown,
            );
            self.finish_waiter(operation, Err(lost));
        }
    }

    pub fn fault(&mut self, now_us: u64, fault: Fault) {
        let (session_id, control_epoch) = self
            .connection
            .as_ref()
            .map_or((0, 0), |c| (c.session_id, c.control_epoch));
        self.record(now_us, session_id, control_epoch, TraceStep::FaultOccurred);
        let kind = match fault {
            Fault::Disconnect => {
                self.send_event(now_us, BackendEventKind::Disconnected);
                self.close_connection(now_us);
                return;
            }
            Fault::SilentDisconnect => {
                self.close_connection(now_us);
                return;
            }
            Fault::AuthenticationExpired => {
                self.authorized = false;
                BackendEventKind::AuthorizationLost
            }
            Fault::Reauthorized => {
                self.authorized = true;
                return;
            }
            Fault::DeviceLocked => {
                self.locked = true;
                BackendEventKind::DeviceLocked
            }
            Fault::DeviceUnlocked => {
                self.locked = false;
                BackendEventKind::DeviceUnlocked
            }
            Fault::GeometryChanged(metrics) => {
                self.script.metrics = metrics;
                BackendEventKind::GeometryChanged
            }
            Fault::CapabilitiesChanged(capabilities) => {
                let revision = self.script.capabilities.capability_revision;
                // At the maximum no new revision exists, so the link must end.
                let Some(capability_revision) = revision.checked_add(1) else {
                    self.close_connection(now_us);
                    return;
                };
                self.script.capabilities = *capabilities;
                self.script.capabilities.capability_revision = capability_revision;
                BackendEventKind::CapabilitiesChanged {
                    capability_revision,
                }
            }
            Fault::Notices {
                count,
                diagnostic_code,
            } => {
                for _ in 0..count {
                    self.send_event(now_us, BackendEventKind::Notice { diagnostic_code });
                }
                return;
            }
            Fault::EventsLost(count) => {
                self.with_events(|events| events.store_loss(count));
                return;
            }
            Fault::OperationEnded { command_sequence } => {
                BackendEventKind::OperationEnded { command_sequence }
            }
            Fault::StaleCallback(event) => {
                self.with_events(|events| events.store_stale(event));
                return;
            }
        };
        self.send_event(now_us, kind);
    }
}
