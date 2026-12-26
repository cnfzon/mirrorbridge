//! The state behind the mock: the phone, the link to it, and the records.

use std::collections::BTreeSet;
use std::task::Waker;

use mirrorbridge_contracts::{
    BackendEventKind, CommandAck, CommandEnvelope, CommandIdentity, ControlCommand, ControlError,
    ErrorKind, OperationIsolation, Phase, PointerButton,
};

use super::script::{Fault, MockScript};
use super::trace::{MockCounters, TraceEntry, TraceStep};
use crate::BackendEventSender;

/// Largest number of recorded commands, and of trace entries, of one mock.
///
/// Further commands fail with `ErrorKind::Internal` before any I/O, and further
/// trace entries are dropped, so that a runaway test stays bounded.
pub const RECORD_CAPACITY: usize = 65_536;

pub(super) type CommandResult = Result<CommandAck, ControlError>;

pub(super) struct Connection {
    pub session_id: u128,
    pub control_epoch: u64,
    /// `false` while `connect` or `disconnect` runs.
    pub open: bool,
    pub events: Option<BackendEventSender>,
}

/// The call to `execute` that currently waits for an answer.
pub(super) struct Waiter {
    /// Number of the dispatch, because a faulty caller can repeat an identity.
    pub operation: u64,
    pub result: Option<CommandResult>,
    pub waker: Option<Waker>,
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
    pub waiter: Option<Waiter>,
    operations: u64,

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
            waiter: None,
            operations: 0,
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

    pub fn is_connected_to(&self, id: CommandIdentity) -> bool {
        self.connection.as_ref().is_some_and(|connection| {
            connection.session_id == id.session_id && connection.control_epoch == id.control_epoch
        })
    }

    /// Begins the I/O of a command and returns the number of the operation.
    pub fn dispatch(&mut self, now_us: u64, envelope: &CommandEnvelope) -> u64 {
        let id = envelope.identity();
        if !self.dispatched.insert(id) {
            self.counters.duplicate_dispatches += 1;
        }
        if now_us >= envelope.deadline_us {
            self.counters.expired_dispatches += 1;
        }
        self.record_command(now_us, id, TraceStep::Dispatched);
        self.operations += 1;
        self.waiter = Some(Waiter {
            operation: self.operations,
            result: None,
            waker: None,
        });
        self.operations
    }

    /// Whether an operation still has an effect on the phone.
    pub fn may_run(&self, id: CommandIdentity) -> bool {
        self.script.isolation == OperationIsolation::NotGuaranteed || self.is_connected_to(id)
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
        id: CommandIdentity,
        operation: u64,
        ended: bool,
        result: CommandResult,
    ) {
        if self.finish_waiter(operation, result) {
            self.record_command(now_us, id, TraceStep::Acknowledged);
        } else if self.is_connected_to(id) {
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
                if let Some(waker) = waiter.waker.take() {
                    waker.wake();
                }
                true
            }
            _ => false,
        }
    }

    fn send_event(&self, now_us: u64, kind: BackendEventKind) {
        if let Some(events) = self.events() {
            events.send(kind, now_us);
        }
    }

    fn events(&self) -> Option<&BackendEventSender> {
        self.connection.as_ref()?.events.as_ref()
    }

    /// Closes the link. Dropping the connection closes its event channel.
    pub fn close_connection(&mut self, now_us: u64) {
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
                if let Some(events) = self.events() {
                    events.report_lost(count);
                }
                return;
            }
            Fault::OperationEnded { command_sequence } => {
                BackendEventKind::OperationEnded { command_sequence }
            }
            Fault::StaleCallback(event) => {
                if let Some(events) = self.events() {
                    events.forward_stale(event);
                }
                return;
            }
        };
        self.send_event(now_us, kind);
    }
}
