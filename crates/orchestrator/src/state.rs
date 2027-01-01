//! The state of the orchestrator. It is a value: nothing outside the reducer can
//! change it, and it has no reference to the outside.

use std::fmt;

use mirrorbridge_contracts::{
    BackendKind, CommandEnvelope, CommandIdentity, ControlState, ControlStatus, Counter,
    DisplayAvailability, ErrorKind, InputGate, PresentationStatus, SessionLifecycle,
    SessionSnapshot, StreamEligibility, StreamState,
};

use crate::admission::{admit_again, Refusal};
use crate::cleanup::Cleanup;
use crate::control::{Control, EndReport, RunningCommand};
use crate::event::{DeviceHandle, Subsystem};
use crate::evidence::{OrientationRecords, Versions};
use crate::gate::{ClosingCause, ClosingCauses};
use crate::geometry::{Geometry, GeometrySnapshot, TransformValidity};
#[cfg(feature = "test-fixtures")]
use crate::liveness::EvidenceView;
use crate::liveness::{Liveness, PipelineFault, StreamAssessment, StreamConditions};
use crate::pace::dispatch_rate;
use crate::queue::{CommandQueue, CommandResult, QueuedCommand};
use crate::recovery::{
    awaits_release_after_end, hears_end, way_of_doubt, way_of_release, Obligation, Recovery,
    RecoveryStatus, ReleaseOwner, PATH_A_US,
};
use crate::retry::{Retry, RetryStatus};
use crate::session::SessionInputs;

/// Identifiers of the whole process. A new session does not reset them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Identifiers {
    pub stream_epoch: Counter,
    pub control_epoch: Counter,
    pub geometry_epoch: Counter,
    pub cleanup_id: Counter,
    pub request_id: Counter,
    pub probe_id: Counter,
    /// The choices of a control target (ADR-0012, point 2).
    pub selection: Counter,
}

/// A command whose result is unknown. It may still run on the phone (ADR-0004,
/// point 5, and D4).
///
/// It belongs to the process and not to a session. Only one of the three [`Path`](crate::Path)s
/// ends it, and no time does. What the caller heard about the command stays
/// [`Unknown`](mirrorbridge_contracts::Delivery::Unknown) also after that, and nothing sends it
/// again.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Doubt {
    pub(crate) command: RunningCommand,
    pub(crate) since_us: u64,
    /// When the operation can no longer act, by what its backend declared when the command was
    /// handed over. `None` if it declared nothing, or if no clock can show that time.
    pub(crate) limit_us: Option<u64>,
    /// The reported end led to all that it can. What the backend said is in `command`.
    pub(crate) is_end_used: bool,
}

impl Doubt {
    /// The command.
    #[must_use]
    pub const fn command(&self) -> CommandIdentity {
        self.command.identity
    }

    /// Category of the backend that ran it.
    #[must_use]
    pub const fn backend(&self) -> BackendKind {
        self.command.origin.backend
    }

    /// The affected device, or `None` if it was not identified. Never log it.
    #[must_use]
    pub const fn device(&self) -> Option<DeviceHandle> {
        self.command.origin.device
    }

    /// When the result became unknown, in monotonic microseconds.
    #[must_use]
    pub const fn since_us(&self) -> u64 {
        self.since_us
    }

    /// From this time on, the operation can no longer act, as its backend declared. `None` if
    /// nobody knows. This time alone ends nothing.
    #[must_use]
    pub const fn limit_us(&self) -> Option<u64> {
        self.limit_us
    }

    /// Nothing shows that the end was reported already.
    pub(crate) fn awaits_end(&self) -> bool {
        self.command.end == EndReport::None
    }

    /// Until when the original connection only waits for the reported end.
    pub(crate) const fn waits_until_us(&self) -> u64 {
        self.since_us.saturating_add(PATH_A_US)
    }

    /// The planned length of the command.
    #[must_use]
    pub const fn duration_ms(&self) -> u32 {
        self.command.duration_ms
    }

    /// The backend reported the end of the operation on the original connection.
    /// This is the first part of path A and does **not** end the doubt.
    #[must_use]
    pub const fn end_reported(&self) -> bool {
        matches!(self.command.end, EndReport::Valid)
    }
}

/// Leaves out the device and its session.
impl fmt::Debug for Doubt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Doubt")
            .field("control_epoch", &self.command.identity.control_epoch)
            .field("sequence", &self.command.identity.sequence)
            .field("backend", &self.command.origin.backend)
            .field("since_us", &self.since_us)
            .field("limit_us", &self.limit_us)
            .field("end_reported", &self.end_reported())
            .finish_non_exhaustive()
    }
}

/// What the receiver does.
// Only one value exists. A box would cost an allocation in every transition.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StreamPhase {
    Discovering,
    Connected(Liveness),
    Recovering,
    Failed,
}

/// The reconnect of the stream that the state asks for.
///
/// [`State::retry_status`] says when it starts. The delay
/// of ADR-0006 counts from `failed_us` and not from `requested_us`, so it is not added
/// to the reconnect threshold of ADR-0002.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamReconnect {
    /// The ID for the event.
    pub attempt_id: u64,
    /// When the failure was found: the transport became `Dead`, or the picture broke.
    pub failed_us: u64,
    /// When the reconnect became necessary. No reconnect starts before.
    pub requested_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stream {
    pub epoch: u64,
    pub phase: StreamPhase,
    /// A picture was presented in this session.
    pub shown: bool,
    /// When it tries again.
    pub retry: Retry,
    /// The receiver has to show something until then: a sender, and after that a picture
    /// (ADR-0027). `None` if nobody waits for it.
    pub show_until_us: Option<u64>,
    /// The time ran out for a sender without a picture. The receiver begins again with a new
    /// epoch at the end of the transition, so that nothing late of that sender counts.
    pub begins_again: bool,
    /// Since when it has been `Stalled` without a break.
    pub stalled_since_us: Option<u64>,
}

impl Stream {
    pub const fn new(epoch: u64, retry_seed: u64) -> Self {
        Self {
            epoch,
            phase: StreamPhase::Discovering,
            shown: false,
            retry: Retry::of_stream(retry_seed),
            show_until_us: None,
            begins_again: false,
            stalled_since_us: None,
        }
    }

    pub const fn liveness(&self) -> Option<&Liveness> {
        match &self.phase {
            StreamPhase::Connected(liveness) => Some(liveness),
            _ => None,
        }
    }

    pub fn is_stale(&self) -> bool {
        self.liveness().is_none_or(Liveness::is_stale)
    }

    pub fn assess(&self, now_us: u64) -> StreamAssessment {
        let without_connection = |state| StreamAssessment {
            eligibility: StreamEligibility::Closed,
            state,
            display: if self.shown {
                DisplayAvailability::ShowingOld
            } else {
                DisplayAvailability::NotShowing
            },
        };
        match &self.phase {
            StreamPhase::Discovering => without_connection(StreamState::Discovering),
            StreamPhase::Connected(liveness) => liveness.conditions(now_us).assess(),
            StreamPhase::Recovering => without_connection(StreamState::Recovering),
            StreamPhase::Failed => without_connection(StreamState::Failed),
        }
    }
}

/// The end of a session (P-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Teardown {
    /// After this time, the teardown does not wait for a release any more.
    pub release_until_us: u64,
    /// The session ends at this time, whatever happened.
    pub deadline_us: u64,
    pub disconnect_requested: bool,
    pub disconnected: bool,
    pub stream_stopped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Session {
    pub id: u128,
    pub revision: Counter,
    /// `None` while the session runs.
    pub teardown: Option<Teardown>,
    pub stream: Stream,
    pub control: Control,
    pub geometry: Geometry,
    pub cleanup: Cleanup,
    pub recovery: Recovery,
    pub causes: ClosingCauses,
    /// When the gate opened last. Older commands are refused.
    pub opened_us: u64,
    /// Empty while the gate is closed.
    pub queue: CommandQueue,
}

impl Session {
    pub const fn lifecycle(&self) -> SessionLifecycle {
        match self.teardown {
            None => SessionLifecycle::Running,
            Some(_) => SessionLifecycle::Stopping,
        }
    }

    pub const fn retry(&self, subsystem: Subsystem) -> &Retry {
        match subsystem {
            Subsystem::Stream => &self.stream.retry,
            Subsystem::Control => &self.control.retry,
        }
    }

    pub fn gate(&self) -> InputGate {
        self.causes.gate(self.lifecycle())
    }

    pub fn is_open(&self) -> bool {
        self.gate() == InputGate::Open
    }

    /// Every time at which something happens to the queue without an event.
    pub fn queue_deadlines(&self) -> impl Iterator<Item = u64> + '_ {
        let control = &self.control;
        let waits_for_a_slot = !self.queue.is_empty() && control.running.is_none();
        let slot = control
            .capabilities
            .as_ref()
            .filter(|_| waits_for_a_slot)
            .and_then(|c| {
                control
                    .pace
                    .earliest_us(dispatch_rate(c.max_event_rate_hz)?)
            });
        self.queue.deadlines().chain(slot)
    }

    pub fn inputs(&self, now_us: u64) -> SessionInputs {
        SessionInputs {
            started: true,
            stream: self.stream.assess(now_us).state,
            control: self.control.state,
            causes: self.causes,
            was_ready: self.control.was_ready,
        }
    }

    fn view(&self, now_us: u64) -> SessionSnapshot {
        let assessment = self.stream.assess(now_us);
        SessionSnapshot {
            session_id: self.id,
            revision: self.revision.last(),
            lifecycle: self.lifecycle(),
            state: self.inputs(now_us).state(),
            presentation: PresentationStatus {
                stream: assessment.state,
                display: assessment.display,
            },
            control: ControlStatus {
                state: self.control.state,
                recovery: self.control.recovery,
                gate: self.gate(),
                stream_eligibility: assessment.eligibility,
                absolute_input: self
                    .geometry
                    .snapshot()
                    .is_some_and(|s| s.validity() == TransformValidity::Valid),
            },
        }
    }
}

/// What is left of the last session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EndedSession {
    pub id: u128,
    pub revision: u64,
    /// The highest number of a command that has its result. A late command can raise it.
    pub last_input_id: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Core {
    pub now_us: u64,
    pub identifiers: Identifiers,
    /// A counter ended. Input stays closed until the process ends.
    pub exhausted: bool,
    pub doubt: Option<Doubt>,
    pub obligation: Option<Obligation>,
    pub records: Option<OrientationRecords>,
    pub versions: Option<Versions>,
    pub session: Option<Session>,
    pub last: Option<EndedSession>,
    /// Merges nothing, to compare the result with and without it.
    pub keeps_every_input: bool,
}

impl Core {
    pub fn view(&self) -> Option<SessionSnapshot> {
        if let Some(session) = &self.session {
            return Some(session.view(self.now_us));
        }
        let ended = self.last?;
        Some(SessionSnapshot {
            session_id: ended.id,
            revision: ended.revision,
            lifecycle: SessionLifecycle::Stopped,
            state: SessionInputs {
                started: false,
                stream: StreamState::Offline,
                control: ControlState::Offline,
                causes: ClosingCauses::new(),
                was_ready: false,
            }
            .state(),
            presentation: PresentationStatus {
                stream: StreamState::Offline,
                display: DisplayAvailability::NotShowing,
            },
            control: ControlStatus {
                state: ControlState::Offline,
                recovery: None,
                gate: InputGate::Closed,
                stream_eligibility: StreamEligibility::Closed,
                absolute_input: false,
            },
        })
    }
}

/// Counters for the diagnostics. No decision depends on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EventCounters {
    /// Events with another session, epoch or request (`REC-002`).
    pub stale: u64,
    /// Events that fit but have no meaning at this moment, such as a repetition.
    pub ignored: u64,
    /// Backend events that were lost before they were read.
    pub lost: u64,
    /// Backend notices that did not fit.
    pub dropped_notices: u64,
}

/// What one transition says about commands. The next transition begins without it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Output {
    pub results: Vec<CommandResult>,
    pub outgoing: Option<Box<CommandEnvelope>>,
}

/// The complete state. Create it once for each process.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    pub(crate) core: Core,
    pub(crate) counters: EventCounters,
    pub(crate) output: Output,
}

impl State {
    /// A state without a session.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether everything is equal except the diagnostic counters and what the last
    /// transition said about commands.
    #[must_use]
    pub fn same_core(&self, other: &Self) -> bool {
        self.core == other.core
    }

    /// Time of the last event, in monotonic microseconds.
    #[must_use]
    pub const fn now_us(&self) -> u64 {
        self.core.now_us
    }

    /// The current or the last session, for the user interface.
    #[must_use]
    pub fn snapshot(&self) -> Option<SessionSnapshot> {
        self.core.view()
    }

    /// Why input is closed. `None` without a session.
    #[must_use]
    pub fn closing_causes(&self) -> Option<ClosingCauses> {
        self.core.session.as_ref().map(|s| s.causes)
    }

    /// What the last transition decided about submitted commands. Every command of the
    /// current and of the last session gets exactly one result. There are at most 65 of
    /// them: one for each command that waited, and one for a new one. Read them after
    /// every transition, because the next one drops them.
    ///
    /// A command of any other session gets none, because the state remembers no older
    /// numbers. When a session has ended, no command of it waits, and every one that was
    /// sent has its result. So one without a result was never sent.
    #[must_use]
    pub fn results(&self) -> &[CommandResult] {
        &self.output.results
    }

    /// The command of the [`Dispatch`](crate::Effect::Dispatch) of the last transition.
    #[must_use]
    pub fn outgoing(&self) -> Option<&CommandEnvelope> {
        self.output.outgoing.as_deref()
    }

    /// Moves the command of the last transition out, to hand it to the backend. A second
    /// call returns `None`, so nobody can hand it over twice.
    ///
    /// It is no input of [`reduce`](crate::reduce), so taking it changes no replay.
    #[must_use = "the state counts the command as sent"]
    pub fn take_outgoing(&mut self) -> Option<Box<CommandEnvelope>> {
        self.output.outgoing.take()
    }

    /// The session that exists, also while it ends.
    pub(crate) fn live_session(&self) -> Option<u128> {
        self.core.session.as_ref().map(|session| session.id)
    }

    /// The connection with these numbers can still be used. After its end, a release or a
    /// read could not reach the phone, and only `disconnect` is left.
    pub(crate) fn has_link(&self, session_id: u128, control_epoch: u64) -> bool {
        let session = self.core.session.as_ref();
        let session = session.filter(|session| session.id == session_id);
        session.is_some_and(|s| s.control.connected && s.control.epoch == control_epoch)
    }

    /// How many heartbeats have failed in a row (ADR-0016). `None` without a session.
    #[must_use]
    pub fn failed_checks(&self) -> Option<u8> {
        let session = self.core.session.as_ref()?;
        Some(session.control.heartbeat.failures())
    }

    /// Only the user can go on with the control connection.
    pub(crate) fn control_needs_user(&self) -> bool {
        let session = self.core.session.as_ref();
        session.is_some_and(|session| session.control.needs_user())
    }

    /// The check with this number is still of use for the state.
    pub(crate) fn awaits_check(&self, session_id: u128, control_epoch: u64, id: u64) -> bool {
        let session = self.core.session.as_ref();
        self.has_link(session_id, control_epoch)
            && session.is_some_and(|session| session.control.awaits_state(id))
    }

    /// Whether a dispatched command may still be handed to the backend. Between the
    /// dispatch and this moment, time can have passed and input can have closed.
    pub(crate) fn may_start(&self, envelope: &CommandEnvelope, now_us: u64) -> Result<(), Refusal> {
        let closed = Refusal::Rejected(ErrorKind::StaleSession);
        let session = self.core.session.as_ref().ok_or(closed)?;
        let running = session.control.running.as_ref();
        if running.is_some_and(|running| running.end != EndReport::None) {
            // The backend says that this command is over, and has not got it yet. So nobody could
            // believe what it says about this number later.
            return Err(Refusal::Rejected(ErrorKind::InvalidSequence));
        }
        admit_again(session, envelope, now_us.max(self.core.now_us))
    }

    /// Whether `connect` may still be called for the connection that the state has asked for.
    /// Between that decision and this moment, time can have passed, and every automatic start
    /// has an end (ADR-0024, rule 5).
    pub(crate) fn may_connect(&self, now_us: u64) -> bool {
        let session = self.core.session.as_ref();
        session.is_some_and(|session| session.control.retry.may_call(now_us))
    }

    /// The commands that wait, in their order.
    pub fn queued(&self) -> impl Iterator<Item = &QueuedCommand> {
        let session = self.core.session.iter();
        session.flat_map(|s| s.queue.iter().map(|entry| &entry.command))
    }

    /// Until when the first command waits for the answer to a probe (ADR-0002, point 6).
    #[must_use]
    pub fn awaits_evidence_until(&self) -> Option<u64> {
        let waiting = self.core.session.as_ref()?.queue.waiting?;
        (!waiting.satisfied).then_some(waiting.until_us)
    }

    /// The diagnostic counters.
    #[must_use]
    pub const fn counters(&self) -> EventCounters {
        self.counters
    }

    /// Epoch of the current stream.
    #[must_use]
    pub fn stream_epoch(&self) -> Option<u64> {
        self.core.session.as_ref().map(|s| s.stream.epoch)
    }

    /// Epoch of the current control connection or attempt.
    #[must_use]
    pub fn control_epoch(&self) -> Option<u64> {
        let epoch = self.core.session.as_ref()?.control.epoch;
        (epoch > 0).then_some(epoch)
    }

    /// Epoch of the current geometry. Commands for an older one are refused, also
    /// while the new one is not confirmed.
    #[must_use]
    pub fn geometry_epoch(&self) -> Option<u64> {
        self.core.session.as_ref().map(|s| s.geometry.epoch())
    }

    /// The confirmed geometry.
    #[must_use]
    pub fn geometry(&self) -> Option<&GeometrySnapshot> {
        self.core.session.as_ref()?.geometry.snapshot()
    }

    /// The revision that new commands have to carry.
    #[must_use]
    pub fn capability_revision(&self) -> Option<u64> {
        let capabilities = self.core.session.as_ref()?.control.capabilities.as_ref();
        capabilities.map(|c| c.capability_revision)
    }

    /// The command whose result is unknown.
    #[must_use]
    pub const fn doubt(&self) -> Option<&Doubt> {
        self.core.doubt.as_ref()
    }

    /// How a doubt or a release from before can end, and what stands in the way. `None` if there
    /// is neither. The window shows it, because nothing else says why input stays closed.
    #[must_use]
    pub fn recovery(&self) -> Option<RecoveryStatus> {
        let core = &self.core;
        let session = core.session.as_ref();
        let (doubt, release) = (way_of_doubt(core, session), way_of_release(core, session));
        if doubt.is_none() && release.is_none() {
            return None;
        }

        Some(RecoveryStatus {
            doubt,
            release,
            hears_end: session.is_some_and(|session| hears_end(core, session)),
            awaits_release_after_end: session
                .is_some_and(|session| awaits_release_after_end(core, session)),
            question: session.and_then(|session| session.recovery.question),
        })
    }

    /// The automatic reconnect that a side asks for and that has not started.
    #[must_use]
    pub fn needed_attempt(&self, subsystem: Subsystem) -> Option<u64> {
        let session = self.core.session.as_ref()?;
        let request = session.retry(subsystem).automatic()?;
        Some(request.attempt_id)
    }

    /// The needed reconnect of the stream, with its times.
    #[must_use]
    pub fn stream_reconnect(&self) -> Option<StreamReconnect> {
        let session = self.core.session.as_ref()?;
        let request = session.stream.retry.automatic()?;
        Some(StreamReconnect {
            attempt_id: request.attempt_id,
            failed_us: request.failed_us,
            requested_us: request.requested_us,
        })
    }

    /// The budget and the schedule of a side. `None` without a session.
    #[must_use]
    pub fn retry_status(&self, subsystem: Subsystem) -> Option<RetryStatus> {
        let session = self.core.session.as_ref()?;
        Some(session.retry(subsystem).status())
    }

    /// What the eligibility of the stream follows from, at the time of the last event.
    /// It shows why the stream keeps input closed. `None` without a connected iPhone.
    #[must_use]
    pub fn stream_conditions(&self) -> Option<StreamConditions> {
        Some(self.liveness()?.conditions(self.core.now_us))
    }

    /// Why the picture cannot be trusted. `None` if nothing is known to be wrong.
    #[must_use]
    pub fn pipeline_fault(&self) -> Option<PipelineFault> {
        self.liveness()?.fault(self.core.now_us)
    }

    /// Whether the evidence is recent enough for a command that starts something new
    /// (ADR-0002, point 6, D4): a fresh frame, or an answered probe that was sent less
    /// than 250 ms ago. It allows nothing by itself.
    #[must_use]
    pub fn has_recent_evidence(&self, now_us: u64) -> bool {
        let now_us = now_us.max(self.core.now_us);
        self.liveness()
            .is_some_and(|liveness| liveness.has_recent_evidence(now_us))
    }

    fn liveness(&self) -> Option<&Liveness> {
        self.core.session.as_ref()?.stream.liveness()
    }

    /// Automatic reconnects that really started in this session. A failure alone
    /// does not count.
    #[must_use]
    pub fn automatic_starts(&self, subsystem: Subsystem) -> u64 {
        let session = self.core.session.as_ref();
        session.map_or(0, |session| session.retry(subsystem).starts())
    }

    /// The connection on which something may still be pressed, also after its session. It keeps
    /// input closed until the same origin has released everything, or until the user has
    /// confirmed it (ADR-0012).
    #[must_use]
    pub fn release_owner(&self) -> Option<ReleaseOwner> {
        self.core.obligation.map(|obligation| obligation.owner())
    }

    /// The closing cause is set.
    #[must_use]
    pub fn is_closed_by(&self, cause: ClosingCause) -> bool {
        self.closing_causes().is_some_and(|c| c.contains(cause))
    }
}

/// Which counter a test moves.
#[cfg(feature = "test-fixtures")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestCounter {
    /// Stream epochs.
    StreamEpoch,
    /// Control epochs.
    ControlEpoch,
    /// Geometry epochs.
    GeometryEpoch,
    /// Cleanup requests.
    CleanupId,
    /// Reads and reconnects.
    RequestId,
    /// Probes.
    ProbeId,
    /// Choices of a control target.
    Selection,
    /// Revision of the current session's snapshot.
    Revision,
    /// Sequence of the commands of the current connection.
    Sequence,
}

#[cfg(feature = "test-fixtures")]
impl State {
    /// Leaves `remaining` values in a counter, to test its end.
    #[must_use]
    pub fn with_remaining(mut self, counter: TestCounter, remaining: u64) -> Self {
        let ids = &mut self.core.identifiers;
        let counter = match counter {
            TestCounter::StreamEpoch => &mut ids.stream_epoch,
            TestCounter::ControlEpoch => &mut ids.control_epoch,
            TestCounter::GeometryEpoch => &mut ids.geometry_epoch,
            TestCounter::CleanupId => &mut ids.cleanup_id,
            TestCounter::RequestId => &mut ids.request_id,
            TestCounter::ProbeId => &mut ids.probe_id,
            TestCounter::Selection => &mut ids.selection,
            TestCounter::Sequence => {
                if let Some(session) = &mut self.core.session {
                    session.control.last_sequence = u64::MAX - remaining;
                }
                return self;
            }
            TestCounter::Revision => match &mut self.core.session {
                Some(session) => &mut session.revision,
                None => return self,
            },
        };
        let skipped = u64::MAX - remaining - counter.last();
        let _ = counter.advance_by(skipped);
        self
    }

    /// Merges no input, to compare the result with the normal one.
    #[must_use]
    pub const fn without_merging(mut self) -> Self {
        self.core.keeps_every_input = true;
        self
    }

    /// The evidence of the current stream, for the tests of its rules.
    #[must_use]
    pub fn evidence_view(&self) -> Option<EvidenceView> {
        Some(self.liveness()?.view(self.core.now_us))
    }

    /// The input of the session derivation, for the invariant tests.
    #[must_use]
    pub fn session_inputs(&self) -> Option<SessionInputs> {
        let session = self.core.session.as_ref()?;
        Some(session.inputs(self.core.now_us))
    }
}
