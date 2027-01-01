use std::collections::VecDeque;
use std::fmt;
use std::future::{poll_fn, Future};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use mirrorbridge_contracts::{
    diagnostic, BackendKind, Capabilities, Clock, CommandAck, CommandEnvelope, ConnectContext,
    ControlCommand, ControlError, Delivery, DeviceMetrics, ErrorKind, HealthReport,
    OperationIsolation, Support,
};

use super::clock::VirtualClock;
use super::phone::{CommandResult, Operation, PhoneGuard, SharedPhone, RECORD_CAPACITY};
use super::script::{Answer, CommandScript, Fault, MockScript, Outcome, RemoteBehavior};
use super::trace::{MockCounters, TraceEntry, TraceStep};
use crate::{
    backend_events, BackendEventReceiver, BackendPolicy, CommandValidator, ControlBackend,
};

/// Time limit of a health check and a metrics read. `[ASSUMPTION]` (spec 3.6)
const HEALTH_TIMEOUT_US: u64 = 1_500_000;
/// Time limit of `release_all`. `[ASSUMPTION]` (ADR-0004, point 4)
const CLEANUP_TIMEOUT_US: u64 = 1_000_000;
/// Time limit of `disconnect`. `[ASSUMPTION]` (ADR-0004, point 4)
const DISCONNECT_TIMEOUT_US: u64 = 800_000;

/// A deterministic [`ControlBackend`] without any device.
pub struct MockBackend {
    clock: VirtualClock,
    phone: SharedPhone,
    policy: BackendPolicy,
    isolation: OperationIsolation,
    longest_operation: Option<Duration>,
    validator: CommandValidator,
    receiver: Option<BackendEventReceiver>,
    last_attempt: Option<(u128, u64)>,
}

/// The test's view of a [`MockBackend`]. It stays usable after the backend moved
/// into an actor.
#[derive(Clone)]
pub struct MockHandle {
    clock: VirtualClock,
    phone: SharedPhone,
}

impl MockHandle {
    /// Makes a fault happen now.
    pub fn inject(&self, fault: Fault) {
        self.phone.lock().fault(self.clock.now_us(), fault);
    }

    /// How often each step happened.
    #[must_use]
    pub fn counters(&self) -> MockCounters {
        self.phone.lock().counters
    }

    /// Everything that happened, in order.
    #[must_use]
    pub fn trace(&self) -> Vec<TraceEntry> {
        self.phone.lock().trace.clone()
    }

    /// Every command that `execute` received, in order, with its contents.
    #[must_use]
    pub fn received(&self) -> Vec<CommandEnvelope> {
        self.phone.lock().received.clone()
    }

    /// Number of keys, buttons and fingers that are down on the phone.
    #[must_use]
    pub fn pressed(&self) -> usize {
        self.phone.lock().pressed()
    }

    /// Another backend object for the same phone, such as an application makes after it dropped
    /// the first one. It goes on with the script of the phone.
    ///
    /// Whatever link the old object held is gone with it. That releases nothing: only
    /// `release_all` of a connection that works does.
    #[must_use]
    pub fn another_backend(&self) -> MockBackend {
        let mut phone = self.phone.lock();
        phone.close_connection(self.clock.now_us());
        let policy = BackendPolicy {
            reports_events: phone.script.reports_events,
            allow_experimental: phone.script.allow_experimental,
        };
        MockBackend {
            clock: self.clock.clone(),
            phone: self.phone.clone(),
            policy,
            isolation: phone.script.isolation,
            longest_operation: phone.script.longest_operation,
            validator: CommandValidator::new(policy),
            receiver: None,
            last_attempt: None,
        }
    }
}

impl MockBackend {
    /// Creates a backend that follows `script` on `clock`.
    #[must_use]
    pub fn new(mut script: MockScript, clock: &VirtualClock) -> (Self, MockHandle) {
        let faults = std::mem::take(&mut script.faults);
        let policy = BackendPolicy {
            reports_events: script.reports_events,
            allow_experimental: script.allow_experimental,
        };
        let isolation = script.isolation;
        let longest_operation = script.longest_operation;
        let phone = SharedPhone::new(script);
        for scheduled in faults {
            let phone = phone.clone();
            clock.schedule(scheduled.at_us, move |clock| {
                phone.lock().fault(clock.now_us(), scheduled.fault);
            });
        }
        let handle = MockHandle {
            clock: clock.clone(),
            phone: phone.clone(),
        };
        let backend = Self {
            clock: clock.clone(),
            phone,
            policy,
            isolation,
            longest_operation,
            validator: CommandValidator::new(policy),
            receiver: None,
            last_attempt: None,
        };
        (backend, handle)
    }

    fn phone(&self) -> PhoneGuard<'_> {
        self.phone.lock()
    }

    /// Session and epoch of the open connection.
    fn open_connection(&self) -> Result<(u128, u64), ErrorKind> {
        self.phone()
            .connection
            .as_ref()
            .filter(|connection| connection.open)
            .map(|connection| (connection.session_id, connection.control_epoch))
            .ok_or(ErrorKind::TransportLost)
    }

    /// Takes the next result from a queue of the script and waits for it.
    async fn perform(
        &self,
        queue: fn(&mut MockScript) -> &mut VecDeque<Outcome>,
        timeout_us: u64,
    ) -> Result<(), ErrorKind> {
        let (outcome, latency_us) = {
            let mut phone = self.phone();
            let outcome = queue(&mut phone.script).pop_front();
            (outcome.unwrap_or(Outcome::Succeed), phone.script.latency_us)
        };
        let (duration_us, result) = match outcome {
            Outcome::Succeed => (latency_us, Ok(())),
            Outcome::SucceedAfterUs(duration_us) => (duration_us, Ok(())),
            Outcome::Fail(kind) => (latency_us, Err(kind)),
            Outcome::Hang => (u64::MAX, Ok(())),
        };
        if duration_us >= timeout_us {
            self.clock.sleep(timeout_us).await;
            return Err(ErrorKind::Timeout);
        }
        self.clock.sleep(duration_us).await;
        result
    }

    /// The checks before any I/O. Records a refusal.
    fn check(&self, envelope: &CommandEnvelope) -> Result<(), ControlError> {
        let now_us = self.clock.now_us();
        let mut phone = self.phone();
        let result = if phone.connection.is_none() {
            Err(ErrorKind::TransportLost)
        } else {
            self.validator.check(envelope, &phone.script.capabilities)
        };
        result.map_err(|kind| {
            phone.record_command(now_us, envelope.identity(), TraceStep::Rejected(kind));
            ControlError::not_sent(kind)
        })
    }

    /// Hands a command to the simulated transport. What follows happens on the
    /// clock, whether or not anyone still waits for it.
    fn transmit(&self, envelope: CommandEnvelope, script: CommandScript) {
        let now_us = self.clock.now_us();
        let mut phone = self.phone();
        let operation = phone.dispatch(now_us, &envelope);
        let latency_us = phone.command_latency_us();
        drop(phone);

        let transfer = Transfer {
            phone: self.phone.clone(),
            operation,
            latency_us,
            command: envelope.command,
            answer: script.answer,
        };
        let submitted_us = now_us.saturating_add(script.submit_delay_us);
        self.clock.schedule(submitted_us, move |clock| {
            transfer.submit(clock, script.remote);
        });
    }
}

/// One command on its way to the phone and back.
struct Transfer {
    phone: SharedPhone,
    operation: Operation,
    latency_us: u64,
    command: ControlCommand,
    answer: Answer,
}

impl Transfer {
    fn submit(self, clock: &VirtualClock, remote: RemoteBehavior) {
        let now_us = clock.now_us();
        {
            let mut phone = self.phone.lock();
            phone.record_command(now_us, self.operation.id, TraceStep::Submitted);
            if self.answer == Answer::NotExpected {
                let ack = self.ack(now_us, Delivery::Submitted, None);
                phone.finish_waiter(self.operation.number, Ok(ack));
            }
        }
        let arrival_us = now_us.saturating_add(self.latency_us);
        let (start_us, refusal) = match remote {
            RemoteBehavior::Execute => (arrival_us, None),
            RemoteBehavior::ExecuteAfterUs(delay_us) => (arrival_us.saturating_add(delay_us), None),
            RemoteBehavior::Refuse(kind) => (arrival_us, Some(kind)),
            RemoteBehavior::NeverArrives => return,
        };
        clock.schedule(start_us, move |clock| self.start(clock, refusal));
    }

    fn start(self, clock: &VirtualClock, scripted_refusal: Option<ErrorKind>) {
        let now_us = clock.now_us();
        let mut phone = self.phone.lock();
        if !phone.may_run(self.operation) {
            phone.record_command(now_us, self.operation.id, TraceStep::RemoteAborted);
            return;
        }
        let refusal = if !phone.authorized {
            Some(ErrorKind::AuthExpired)
        } else if phone.locked {
            Some(ErrorKind::DeviceLocked)
        } else {
            scripted_refusal
        };
        if let Some(kind) = refusal {
            phone.record_command(now_us, self.operation.id, TraceStep::RemoteRefused(kind));
            drop(phone);
            let error = ControlError::new(kind, Delivery::BackendAcknowledged);
            self.schedule_answer(clock, true, Err(error));
            return;
        }
        phone.record_command(now_us, self.operation.id, TraceStep::RemoteStarted);
        drop(phone);

        if self.answer == Answer::OnArrival {
            let ack = self.ack(now_us, Delivery::BackendAcknowledged, None);
            self.schedule_answer(clock, false, Ok(ack));
        }
        let duration_us = u64::from(self.command.duration_ms().unwrap_or(0)) * 1_000;
        let end_us = now_us.saturating_add(duration_us);
        clock.schedule(end_us, move |clock| self.finish(clock));
    }

    fn finish(self, clock: &VirtualClock) {
        let now_us = clock.now_us();
        let clipboard_text = {
            let mut phone = self.phone.lock();
            if !phone.may_run(self.operation) {
                phone.record_command(now_us, self.operation.id, TraceStep::RemoteAborted);
                return;
            }
            phone.record_pointer(now_us, self.operation.id, &self.command);
            phone.apply(&self.command);
            phone.record_command(now_us, self.operation.id, TraceStep::RemoteExecuted);
            matches!(self.command, ControlCommand::ClipboardRead)
                .then(|| phone.script.clipboard.clone())
        };
        if self.answer != Answer::OnArrival {
            let ack = self.ack(now_us, Delivery::BackendAcknowledged, clipboard_text);
            self.schedule_answer(clock, true, Ok(ack));
        }
    }

    /// `completed_us` is set again when the answer arrives.
    fn ack(&self, now_us: u64, delivery: Delivery, clipboard_text: Option<String>) -> CommandAck {
        CommandAck {
            sequence: self.operation.id.sequence,
            control_epoch: self.operation.id.control_epoch,
            delivery,
            completed_us: now_us,
            clipboard_text,
        }
    }

    fn schedule_answer(&self, clock: &VirtualClock, ended: bool, mut result: CommandResult) {
        let extra_us = match self.answer {
            Answer::AfterCompletion | Answer::OnArrival => 0,
            Answer::DelayedUs(delay_us) => delay_us,
            Answer::NotExpected | Answer::Lost => return,
        };
        let phone = self.phone.clone();
        let operation = self.operation;
        let answer_us = clock
            .now_us()
            .saturating_add(self.latency_us)
            .saturating_add(extra_us);
        clock.schedule(answer_us, move |clock| {
            let now_us = clock.now_us();
            if let Ok(ack) = &mut result {
                ack.completed_us = now_us;
            }
            phone.lock().answer(now_us, operation, ended, result);
        });
    }
}

/// Removes the waiter when `execute` ends or its future is dropped.
struct WaiterGuard<'a>(&'a SharedPhone);

impl Drop for WaiterGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().stop_waiting();
    }
}

/// Closes a connection that is not open when `connect` or `disconnect` ends, or
/// when its future is dropped.
struct CloseUnlessOpen<'a> {
    clock: &'a VirtualClock,
    phone: &'a SharedPhone,
}

impl Drop for CloseUnlessOpen<'_> {
    fn drop(&mut self) {
        let mut phone = self.phone.lock();
        if phone.connection.as_ref().is_some_and(|c| !c.open) {
            phone.close_connection(self.clock.now_us());
        }
    }
}

#[async_trait]
impl ControlBackend for MockBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Mock
    }

    fn capabilities(&self) -> Capabilities {
        self.phone().script.capabilities.clone()
    }

    async fn connect(&mut self, context: ConnectContext) -> Result<Capabilities, ControlError> {
        let (session_id, control_epoch) = (context.session_id, context.control_epoch);
        if self.phone().connection.is_some() {
            return Err(ControlError::not_sent(ErrorKind::InvalidSequence));
        }
        let repeated = self
            .last_attempt
            .is_some_and(|(session, epoch)| session == session_id && control_epoch <= epoch);
        if repeated || control_epoch == 0 {
            return Err(ControlError::not_sent(ErrorKind::StaleSession));
        }
        self.last_attempt = Some((session_id, control_epoch));

        let (sender, receiver) = backend_events(session_id, control_epoch);
        {
            let mut phone = self.phone();
            let now_us = self.clock.now_us();
            phone.record(now_us, session_id, control_epoch, TraceStep::ConnectStarted);
            let events = self.policy.reports_events.then_some(sender);
            phone.begin_connection(session_id, control_epoch, events);
        }
        let _guard = CloseUnlessOpen {
            clock: &self.clock,
            phone: &self.phone,
        };
        let timeout_us = context.timeout_ms.saturating_mul(1_000);
        let performed = self
            .perform(|script| &mut script.connects, timeout_us)
            .await;

        let mut phone = self.phone();
        let authorized = phone.authorized;
        let result = match (performed, &mut phone.connection) {
            (Err(kind), _) => Err(kind),
            (Ok(()), None) => Err(ErrorKind::TransportLost),
            (Ok(()), Some(_)) if !authorized => Err(ErrorKind::AuthExpired),
            (Ok(()), Some(connection)) => {
                connection.open = true;
                Ok(())
            }
        };
        let step = match result {
            Ok(()) => TraceStep::Connected,
            Err(kind) => TraceStep::ConnectFailed(kind),
        };
        phone.record(self.clock.now_us(), session_id, control_epoch, step);
        let capabilities = phone.script.capabilities.clone();
        drop(phone);
        result.map_err(ControlError::not_sent)?;

        self.validator.connected(session_id, control_epoch);
        self.receiver = self.policy.reports_events.then_some(receiver);
        Ok(capabilities)
    }

    async fn health_check(&mut self) -> Result<HealthReport, ControlError> {
        let (session_id, control_epoch) = self.open_connection().map_err(ControlError::not_sent)?;
        self.perform(|script| &mut script.health_checks, HEALTH_TIMEOUT_US)
            .await
            .map_err(ControlError::not_sent)?;
        self.open_connection().map_err(ControlError::not_sent)?;
        let now_us = self.clock.now_us();
        let mut phone = self.phone();
        phone.record(now_us, session_id, control_epoch, TraceStep::HealthChecked);
        Ok(HealthReport {
            connected: true,
            authenticated: phone.authorized,
            device_locked: Some(phone.locked),
            rtt_ms: Some(phone.script.latency_us / 1_000),
            observed_us: now_us,
        })
    }

    async fn device_metrics(&mut self) -> Result<Option<DeviceMetrics>, ControlError> {
        let (session_id, control_epoch) = self.open_connection().map_err(ControlError::not_sent)?;
        if self.phone().script.capabilities.viewport_report == Support::Unsupported {
            return Ok(None);
        }
        self.perform(|script| &mut script.metrics_reads, HEALTH_TIMEOUT_US)
            .await
            .map_err(ControlError::not_sent)?;
        self.open_connection().map_err(ControlError::not_sent)?;
        let mut phone = self.phone();
        let now_us = self.clock.now_us();
        phone.record(now_us, session_id, control_epoch, TraceStep::MetricsRead);
        Ok(phone.script.metrics)
    }

    async fn execute(&mut self, command: CommandEnvelope) -> Result<CommandAck, ControlError> {
        let id = command.identity();
        let script = {
            let mut phone = self.phone();
            if phone.received.len() == RECORD_CAPACITY {
                return Err(ControlError::not_sent(ErrorKind::Internal));
            }
            phone.record_command(self.clock.now_us(), id, TraceStep::Received);
            phone.received.push(command.clone());
            phone.script.commands.get(&id).copied().unwrap_or_default()
        };
        self.check(&command)?;
        self.phone()
            .record_command(self.clock.now_us(), id, TraceStep::Accepted);
        if script.dispatch_delay_us > 0 {
            self.clock.sleep(script.dispatch_delay_us).await;
            // The connection or the abilities may have changed meanwhile.
            self.check(&command)?;
        }

        self.validator.record_dispatch(&command);
        let timeout_us = u64::from(command.command.timeout_ms()) * 1_000;
        let mut timeout = pin!(self.clock.sleep(timeout_us));
        self.transmit(command, script);
        let waiter = WaiterGuard(&self.phone);
        poll_fn(|cx| {
            // A result comes before a timeout at the same moment. The waker is
            // cloned before the lock, because it is foreign code.
            let waker = cx.waker().clone();
            let result = waiter.0.lock().poll_result(waker);
            if let Some(result) = result {
                return Poll::Ready(result);
            }
            timeout
                .as_mut()
                .poll(cx)
                .map(|()| Err(ControlError::new(ErrorKind::Timeout, Delivery::Unknown)))
        })
        .await
    }

    async fn release_all(&mut self) -> Result<(), ControlError> {
        let unconfirmed = |kind| ControlError {
            diagnostic_code: diagnostic::RELEASE_UNCONFIRMED,
            ..ControlError::new(kind, Delivery::Unknown)
        };
        let (session_id, control_epoch) = self.open_connection().map_err(ControlError::not_sent)?;
        self.phone().record(
            self.clock.now_us(),
            session_id,
            control_epoch,
            TraceStep::CleanupStarted,
        );
        let performed = self
            .perform(|script| &mut script.cleanups, CLEANUP_TIMEOUT_US)
            .await;
        let result = performed.and_then(|()| self.open_connection().map(|_| ()));

        let mut phone = self.phone();
        let step = match result {
            Ok(()) => {
                phone.release_everything();
                TraceStep::CleanupSucceeded
            }
            Err(kind) => TraceStep::CleanupFailed(kind),
        };
        phone.record(self.clock.now_us(), session_id, control_epoch, step);
        drop(phone);
        result.map_err(unconfirmed)?;
        self.validator.released();
        Ok(())
    }

    async fn disconnect(&mut self) -> Result<(), ControlError> {
        self.receiver = None;
        self.validator.disconnected();
        let Ok((session_id, control_epoch)) = self.open_connection() else {
            return Ok(());
        };
        {
            let mut phone = self.phone();
            phone.record(
                self.clock.now_us(),
                session_id,
                control_epoch,
                TraceStep::DisconnectCalled,
            );
            if let Some(connection) = &mut phone.connection {
                connection.open = false;
            }
        }
        let _guard = CloseUnlessOpen {
            clock: &self.clock,
            phone: &self.phone,
        };
        self.perform(|script| &mut script.disconnects, DISCONNECT_TIMEOUT_US)
            .await
            .map_err(|kind| ControlError::new(kind, Delivery::Unknown))
    }

    fn take_events(&mut self) -> Option<BackendEventReceiver> {
        self.receiver.take()
    }

    fn operation_isolation(&self) -> OperationIsolation {
        self.isolation
    }

    fn longest_operation(&self, _command: &ControlCommand) -> Option<Duration> {
        self.longest_operation
    }
}

impl fmt::Debug for MockBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockBackend").finish_non_exhaustive()
    }
}

impl fmt::Debug for MockHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockHandle")
            .field("counters", &self.counters())
            .finish_non_exhaustive()
    }
}
