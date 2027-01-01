//! A scripted receiver, window, phone and backend for the reducer.
//!
//! Everything here is a simulation in virtual time. It is never evidence about a
//! real device. Every transition is checked against the invariants of the state.
#![allow(dead_code)] // Each test binary uses only a part.

pub mod ledger;

use std::collections::VecDeque;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, Capabilities, CommandEnvelope, Contact, ControlCommand,
    ControlState, CoordinateMode, Delivery, DeviceMetrics, ErrorKind, HealthReport, InputGate,
    NormalizedPoint, OperationIsolation, Orientation, PointerButton, RelativeMotion, Reliability,
    Rotation, SessionLifecycle, SessionSnapshot, SessionState, StreamEligibility, StreamState,
};
use mirrorbridge_control::mock::MockScript;
use mirrorbridge_control::{backend_events, EventSnapshot, SlotReading};
use mirrorbridge_coord::{Dpi, PhysicalRect, PixelSize};
use mirrorbridge_orchestrator::{
    admit, next_deadline, reduce, reduce_batch, ClosingCause, ClosingCauses, CommandOutcome,
    CommandResult, ControlEvent, ControlTarget, Crop, DeviceHandle, Effect, Event, EvidenceSupport,
    Failure, Frame, GeometryReading, InputIdentity, OrientationReading, OrientationRecords,
    OrientationSource, PipelineHealth, PresentationRequest, RecoveryConfirmation, RecoveryQuestion,
    Refusal, Report, SameDeviceProof, SenderAppearance, State, StateReading, Statements,
    StreamEvent, Subsystem, TargetConfirmation, TransformValidity, Transition, UiEvent, UserEvent,
    Versions, Way, MAX_EFFECTS, MAX_QUEUED, MAX_QUEUED_BYTES,
};

use ledger::Ledger;

pub const SESSION: u128 = 0xA11CE;
pub const MS: u64 = 1_000;
/// Both statements about one part of a question.
pub const YES: Statements = Statements {
    is_affected_phone: true,
    has_stopped: true,
};
pub const NO: Statements = Statements {
    is_affected_phone: false,
    has_stopped: false,
};
pub const CENTER: NormalizedPoint = NormalizedPoint { x: 0.5, y: 0.5 };

pub const E1: EvidenceSupport = EvidenceSupport {
    probe_answers: true,
    periodic_messages: false,
    probes_on_request: false,
};
pub const E2: EvidenceSupport = EvidenceSupport {
    probe_answers: false,
    periodic_messages: true,
    probes_on_request: false,
};
/// The reducer decides when a probe is sent.
pub const E1_ON_REQUEST: EvidenceSupport = EvidenceSupport {
    probe_answers: true,
    periodic_messages: false,
    probes_on_request: true,
};
pub const BOTH: EvidenceSupport = EvidenceSupport {
    probe_answers: true,
    periodic_messages: true,
    probes_on_request: true,
};
pub const NO_EVIDENCE: EvidenceSupport = EvidenceSupport {
    probe_answers: false,
    periodic_messages: false,
    probes_on_request: false,
};

pub const VERSIONS: Versions = Versions {
    receiver: 1,
    backend: 1,
    ios_major: 18,
    model_class: 1,
};
/// W4 "passed" in all four directions, with frames that are always upright.
pub const ALL_VERIFIED: [Option<Rotation>; 4] = [Some(Rotation::R0); 4];

/// Every kind of an error that a backend can return.
#[allow(dead_code)] // Not every test binary uses it.
pub const ERROR_KINDS: [ErrorKind; 16] = [
    ErrorKind::Transient,
    ErrorKind::AuthExpired,
    ErrorKind::HardwareUnsupported,
    ErrorKind::TransportLost,
    ErrorKind::PermissionDenied,
    ErrorKind::UnsupportedOperation,
    ErrorKind::InvalidArgument,
    ErrorKind::InvalidSequence,
    ErrorKind::StaleSession,
    ErrorKind::StaleGeometry,
    ErrorKind::CapabilityChanged,
    ErrorKind::DeviceLocked,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
    ErrorKind::ProtocolMismatch,
    ErrorKind::Internal,
];

pub const ORIENTATIONS: [Orientation; 4] = [
    Orientation::Portrait,
    Orientation::PortraitUpsideDown,
    Orientation::LandscapeLeft,
    Orientation::LandscapeRight,
];

pub fn target() -> ControlTarget {
    ControlTarget {
        backend: BackendKind::Mock,
        device: Some(DeviceHandle::new(1)),
        allow_experimental: false,
    }
}

pub fn other_target() -> ControlTarget {
    ControlTarget {
        backend: BackendKind::Wda,
        device: Some(DeviceHandle::new(2)),
        allow_experimental: false,
    }
}

/// The other backend of the same phone.
#[allow(dead_code)] // Not every test binary uses it.
pub fn second_target() -> ControlTarget {
    ControlTarget {
        backend: BackendKind::Wda,
        ..target()
    }
}

pub fn capabilities(mode: CoordinateMode) -> Capabilities {
    Capabilities {
        coordinate_mode: mode,
        ..MockScript::full_capabilities()
    }
}

/// For the judges: the backend made this report for the check that began then, and within its limit
/// (ADR-0021).
pub fn is_from_the_check(health: &HealthReport, began_us: u64, now_us: u64) -> bool {
    let until_us = now_us.min(began_us.saturating_add(1_500 * MS));
    (began_us..=until_us).contains(&health.observed_us)
}

pub fn metrics(width_pt: f64, height_pt: f64) -> DeviceMetrics {
    DeviceMetrics {
        width_pt,
        height_pt,
        scale: 3.0,
        rotation: Rotation::R0,
    }
}

pub fn portrait() -> DeviceMetrics {
    metrics(390.0, 844.0)
}

pub fn landscape() -> DeviceMetrics {
    metrics(844.0, 390.0)
}

pub fn size(width_px: u32, height_px: u32) -> PixelSize {
    PixelSize {
        width_px,
        height_px,
    }
}

/// An automatic reconnect waits, or it has started and has no result yet.
#[allow(dead_code)] // Not every test binary uses it.
pub fn reconnects(state: &State, subsystem: Subsystem) -> bool {
    state.retry_status(subsystem).is_some_and(|status| {
        let is_running = status.is_trying && status.automatic_starts > 0;
        is_running || status.next_start_us.is_some()
    })
}

/// CR-14. A request to the receiver is of use if its report would count in the next
/// transition. The reducer itself answers that, so its filter is not repeated here.
fn is_of_use(after: &State, effect: &Effect) -> bool {
    let running = after
        .snapshot()
        .is_some_and(|view| view.lifecycle == SessionLifecycle::Running);
    let counts = |event| {
        let next = reduce(after, event, after.now_us()).next.counters();
        let old = after.counters();
        (next.stale, next.ignored) == (old.stale, old.ignored)
    };
    match *effect {
        Effect::SendProbe {
            session_id,
            stream_epoch,
            probe_id,
        } => {
            running
                && counts(Event::Stream {
                    session_id,
                    stream_epoch,
                    event: StreamEvent::ProbeSent {
                        probe_id,
                        sent_us: after.now_us(),
                    },
                })
        }
        Effect::RebuildDecoder {
            session_id,
            stream_epoch,
        }
        | Effect::RebuildRenderer {
            session_id,
            stream_epoch,
        } => {
            running
                && counts(Event::Stream {
                    session_id,
                    stream_epoch,
                    event: StreamEvent::PipelineChanged(PipelineHealth::Healthy),
                })
        }
        _ => true,
    }
}

/// CR-12. A result names a command of the session that was there, or of the last one.
fn check_results(before: &State, after: &State) -> Result<(), &'static str> {
    let ensure = |holds: bool, name: &'static str| if holds { Ok(()) } else { Err(name) };
    let known = [before, after].map(|state| state.snapshot().map(|view| view.session_id));
    let results = after.results();
    for (index, result) in results.iter().enumerate() {
        let session_id = result.input.session_id;
        let late =
            result.outcome == CommandOutcome::NotSent(Refusal::Rejected(ErrorKind::StaleSession));
        ensure(
            known.contains(&Some(session_id)) || late,
            "a result belongs to a session",
        )?;
        ensure(
            results[..index].iter().all(|r| r.input != result.input),
            "one result for each command",
        )?;
        match result.outcome {
            CommandOutcome::Dispatched(identity) => {
                ensure(identity.session_id == session_id, "a dispatch stays inside")?;
            }
            CommandOutcome::MergedInto(into) => ensure(
                into.session_id == session_id && into != result.input,
                "a merge stays inside",
            )?,
            CommandOutcome::NotSent(_) => {}
        }
    }
    Ok(())
}

/// The size of the variable data of a command, and the memory that it owns for it.
pub fn variable_data(command: &ControlCommand) -> (usize, usize) {
    match command {
        ControlCommand::Text { text } | ControlCommand::ClipboardWrite { text } => {
            (text.len(), text.capacity())
        }
        ControlCommand::MultiTouch { contacts } => {
            let size = size_of::<Contact>();
            (contacts.len() * size, contacts.capacity() * size)
        }
        _ => (0, 0),
    }
}

/// CR-13. The state owns no more memory for the variable data than its size.
fn check_memory(state: &State) -> Result<(), &'static str> {
    let ensure = |holds: bool, name: &'static str| if holds { Ok(()) } else { Err(name) };
    let queued = state.queued().map(|waiting| &waiting.envelope);
    let mut total = 0;
    for envelope in queued.chain(state.outgoing()) {
        let (size, owned) = variable_data(&envelope.command);
        ensure(owned == size, "no spare memory")?;
        total += owned;
    }
    ensure(total <= MAX_QUEUED_BYTES, "the variable data is bounded")
}

pub const PORTRAIT_FRAME: PixelSize = PixelSize {
    width_px: 1170,
    height_px: 2532,
};
pub const LANDSCAPE_FRAME: PixelSize = PixelSize {
    width_px: 2532,
    height_px: 1170,
};

pub fn area(width: f64, height: f64) -> PhysicalRect {
    PhysicalRect::new(0.0, 0.0, width, height).expect("a valid test area")
}

pub fn dpi(value: u32) -> Dpi {
    Dpi::new(value).expect("a valid test DPI")
}

/// Which requests the simulation answers by itself, in the same moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Auto {
    pub connect: bool,
    pub release: bool,
    pub read_state: bool,
    pub read_geometry: bool,
    pub present: bool,
    pub disconnect: bool,
    pub stop_receiver: bool,
}

impl Auto {
    pub const ALL: Self = Self {
        connect: true,
        release: true,
        read_state: true,
        read_geometry: true,
        present: true,
        disconnect: true,
        stop_receiver: true,
    };
    pub const NONE: Self = Self {
        connect: false,
        release: false,
        read_state: false,
        read_geometry: false,
        present: false,
        disconnect: false,
        stop_receiver: false,
    };
}

/// Everything that one transition did, for a model that judges the order.
#[derive(Debug, Clone)]
pub struct Moment {
    pub at_us: u64,
    pub was_open: bool,
    pub is_open: bool,
    pub control_epoch: Option<u64>,
    /// The number of the command, if the event submitted one.
    pub submitted: Option<u64>,
    /// The event said that the running command ended, and how.
    pub finished: Option<Delivery>,
    /// The event was only a command, its end, a probe or the time. Nothing else happened
    /// to the phone, the user or the window.
    pub routine: bool,
    pub causes: ClosingCauses,
    pub effects: Vec<Effect>,
    pub results: Vec<CommandResult>,
    pub outgoing: Option<CommandEnvelope>,
}

#[derive(Debug, Clone)]
pub struct Sim {
    pub state: State,
    pub now: u64,
    pub session: u128,
    pub retry_seed: u64,
    pub auto: Auto,
    /// Every effect and its time.
    pub log: Vec<(u64, Effect)>,
    /// The last events, up to `keep_history` of them.
    pub history: VecDeque<Event>,
    pub keep_history: usize,
    /// Largest number of effects in one transition.
    pub most_effects: usize,

    // The phone and the backend.
    pub capabilities: Capabilities,
    pub reports_events: bool,
    pub isolation: OperationIsolation,
    /// What the backend declares for every command.
    pub longest_us: Option<u64>,
    pub metrics: Option<DeviceMetrics>,
    pub orientation: Option<Orientation>,
    pub device_orientation: Option<Orientation>,
    pub locked: Option<bool>,

    // The receiver.
    pub support: EvidenceSupport,
    pub frame_size: PixelSize,
    pub crop: Crop,
    pub revision: u64,
    pub last_frame: Option<Frame>,
    pub frame_id: u64,
    pub probe_id: u64,
    /// Sequence of the last dispatched command.
    pub sequence: u64,

    /// Number of the last submitted command.
    pub input_id: u64,
    /// Every result of a submitted command and its time.
    pub results: Vec<(u64, CommandResult)>,
    /// Every command that the reducer dispatched and its time.
    pub sent: Vec<(u64, CommandEnvelope)>,
    /// The backend answers this long after a dispatch. `None`: the test does.
    pub backend_us: Option<u64>,
    /// When the backend answers the running command: time, control epoch, sequence.
    pub answers_at: Option<(u64, u64, u64)>,
    /// Every transition, if somebody takes them.
    pub tape: Option<Vec<Moment>>,
    /// The independent books about whatever is left of the past.
    pub ledger: Ledger,
    /// How many ends of operations the channel has shown.
    pub ends_reported: u64,
}

/// `connect` failed. The backend was called as soon as the state asked for it.
pub fn connect_failed(failure: impl Into<Failure>) -> ControlEvent {
    ControlEvent::ConnectFailed {
        called_us: 0,
        failure: failure.into(),
    }
}

impl Sim {
    pub fn new(mode: CoordinateMode) -> Self {
        Self {
            state: State::new(),
            now: 1_000_000,
            session: SESSION,
            retry_seed: 0x4D42_0B35,
            auto: Auto::ALL,
            log: Vec::new(),
            history: VecDeque::new(),
            keep_history: 0,
            most_effects: 0,
            capabilities: capabilities(mode),
            reports_events: true,
            isolation: OperationIsolation::NotGuaranteed,
            longest_us: None,
            metrics: mode.accepts_absolute().then(portrait),
            orientation: mode.accepts_absolute().then_some(Orientation::Portrait),
            device_orientation: None,
            locked: Some(false),
            support: E1,
            frame_size: PORTRAIT_FRAME,
            crop: Crop {
                left_px: 0,
                top_px: 0,
                size: PORTRAIT_FRAME,
            },
            revision: 1,
            last_frame: None,
            frame_id: 0,
            probe_id: 0,
            sequence: 0,
            input_id: 0,
            results: Vec::new(),
            sent: Vec::new(),
            backend_us: None,
            answers_at: None,
            tape: None,
            ledger: Ledger::default(),
            ends_reported: 0,
        }
    }

    /// A session in which everything works and input is open.
    pub fn active(mode: CoordinateMode) -> Self {
        Self::active_with(mode, |_| {})
    }

    /// The same with another phone or backend.
    pub fn active_with(mode: CoordinateMode, change: impl FnOnce(&mut Self)) -> Self {
        let mut sim = Self::new(mode);
        change(&mut sim);
        sim.verify(ALL_VERIFIED);
        sim.start(Some(target()));
        sim.go_live();
        sim.confirm();
        assert_eq!(sim.gate(), InputGate::Open, "{:?}", sim.causes());
        assert_eq!(sim.view().state, SessionState::Active);
        sim
    }

    /// Installs W4 records for the current versions.
    pub fn verify(&mut self, passed: [Option<Rotation>; 4]) {
        self.send(Event::VersionsChanged(Some(VERSIONS)));
        self.send(Event::RecordsChanged(Some(OrientationRecords::for_test(
            VERSIONS, passed,
        ))));
    }

    pub fn start(&mut self, control: Option<ControlTarget>) {
        self.send(Event::Start {
            session_id: self.session,
            control,
            retry_seed: self.retry_seed,
        });
        self.ui(UiEvent::AreaChanged(Some(area(800.0, 1200.0))));
        self.ui(UiEvent::DpiChanged(dpi(96)));
    }

    /// Connects the sender, and waits until the stream allows input.
    pub fn go_live(&mut self) {
        self.go_live_with(None);
    }

    pub fn go_live_with(&mut self, same_device: Option<SameDeviceProof>) {
        self.connect_sender(same_device);
        self.pipeline(PipelineHealth::Healthy);
        self.frame();
        self.prove(2);
        self.run(300 * MS);
    }

    pub fn connect_sender(&mut self, same_device: Option<SameDeviceProof>) {
        self.stream(StreamEvent::SenderConnected {
            support: self.support,
            same_device,
            appearance: SenderAppearance::default(),
        });
    }

    /// Delivers `count` pieces of fresh evidence, if the receiver has any.
    pub fn prove(&mut self, count: u32) {
        for _ in 0..count {
            if self.support.probe_answers {
                self.probe(10 * MS);
            } else if self.support.periodic_messages {
                self.stream(StreamEvent::PeriodicMessage {
                    received_us: self.now,
                });
            }
        }
    }

    /// One probe that is answered after `latency`.
    pub fn probe(&mut self, latency: u64) {
        self.probe_id += 1;
        let probe_id = self.probe_id;
        self.stream(StreamEvent::ProbeSent {
            probe_id,
            sent_us: self.now,
        });
        self.wait(latency);
        self.stream(StreamEvent::ProbeAnswered { probe_id });
    }

    pub fn pipeline(&mut self, health: PipelineHealth) {
        self.stream(StreamEvent::PipelineChanged(health));
    }

    pub fn next_frame(&mut self) -> Frame {
        self.frame_id += 1;
        Frame {
            frame_id: self.frame_id,
            received_us: self.now,
            geometry_revision: self.revision,
            size: self.frame_size,
            crop: self.crop,
            random_access: true,
        }
    }

    pub fn frame(&mut self) {
        let frame = self.next_frame();
        self.present_frame(frame);
    }

    pub fn present_frame(&mut self, frame: Frame) {
        self.last_frame = Some(frame);
        self.stream(StreamEvent::FramePresented(frame));
    }

    /// The picture and the window of the phone turn or change their size.
    pub fn set_picture(&mut self, size: PixelSize) {
        self.frame_size = size;
        self.crop = Crop {
            left_px: 0,
            top_px: 0,
            size,
        };
        self.revision += 1;
        self.stream(StreamEvent::GeometryRevised {
            revision: self.revision,
        });
    }

    pub fn confirm(&mut self) {
        let confirmation =
            TargetConfirmation::for_test(self.session, self.stream_epoch(), self.control_epoch());
        self.send(Event::TargetConfirmed(confirmation));
    }

    /// What the user is asked now.
    pub fn question(&self) -> Option<RecoveryQuestion> {
        self.state.recovery()?.question
    }

    /// The user answers a question.
    pub fn answer_recovery(
        &mut self,
        question: RecoveryQuestion,
        operation: Statements,
        release: Statements,
    ) -> Vec<Effect> {
        let answer = RecoveryConfirmation::new(question, operation, release);
        self.send(Event::RecoveryConfirmed(Box::new(answer)))
    }

    /// The user looks at the phone and confirms everything that is asked.
    pub fn confirm_recovery(&mut self) {
        let question = self.question().expect("a question");
        self.answer_recovery(question, YES, YES);
    }

    // --- Time ---------------------------------------------------------------

    /// Time passes without any evidence.
    pub fn wait(&mut self, duration: u64) {
        let end = self.now.saturating_add(duration);
        loop {
            let answer = self.answers_at.map(|(at, ..)| at);
            let next = next_deadline(&self.state).into_iter().chain(answer).min();
            let Some(at) = next.filter(|at| *at <= end) else {
                break;
            };
            self.now = at;
            if answer == Some(at) {
                self.answer_command();
            }
            self.send(Event::Tick);
        }
        self.now = end;
        self.send(Event::Tick);
    }

    /// Time passes on a static screen with a healthy sender: one proof every
    /// 200 ms and no frame. Without E1 and E2, a frame every 100 ms instead.
    pub fn run(&mut self, duration: u64) {
        let end = self.now + duration;
        while self.now < end {
            let has_evidence = self.support.probe_answers || self.support.periodic_messages;
            let step = if has_evidence { 200 * MS } else { 100 * MS };
            self.wait(step.min(end - self.now));
            if self.state.stream_epoch().is_none() {
                continue;
            }
            if has_evidence {
                if self.support.probe_answers {
                    self.probe(0);
                } else {
                    self.stream(StreamEvent::PeriodicMessage {
                        received_us: self.now,
                    });
                }
            } else {
                self.frame();
            }
        }
    }

    // --- Events -------------------------------------------------------------

    pub fn user(&mut self, event: UserEvent) -> Vec<Effect> {
        self.send(Event::User {
            session_id: self.session,
            event,
        })
    }

    pub fn ui(&mut self, event: UiEvent) -> Vec<Effect> {
        self.send(Event::Ui {
            session_id: self.session,
            event,
        })
    }

    pub fn stream(&mut self, event: StreamEvent) -> Vec<Effect> {
        let stream_epoch = self.stream_epoch();
        self.send(Event::Stream {
            session_id: self.session,
            stream_epoch,
            event,
        })
    }

    pub fn control(&mut self, event: ControlEvent) -> Vec<Effect> {
        let control_epoch = self.control_epoch();
        self.send(Event::Control {
            session_id: self.session,
            control_epoch,
            event,
        })
    }

    /// A reconnect waits, or it has started and has no result yet.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn reconnects(&self, subsystem: Subsystem) -> bool {
        reconnects(&self.state, subsystem)
    }

    /// When a receiver was started, except by a new session.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn receiver_starts(&self) -> Vec<u64> {
        let starts = self
            .log
            .iter()
            .filter(|(_, effect)| matches!(effect, Effect::StartReceiver { stream_epoch, .. } if *stream_epoch > 1));
        starts.map(|(at_us, _)| *at_us).collect()
    }

    /// Makes sure that the reconnect has started, whatever its schedule says.
    pub fn attempt(&mut self, subsystem: Subsystem) -> Vec<Effect> {
        let Some(attempt_id) = self.state.needed_attempt(subsystem) else {
            // Its time had come already.
            assert!(self.reconnects(subsystem), "a reconnect is needed");
            return Vec::new();
        };
        self.send(Event::AttemptDue {
            session_id: self.session,
            subsystem,
            attempt_id,
        })
    }

    /// Reconnects the stream after it was lost, without a wait.
    pub fn reconnect_stream(&mut self, same_device: Option<SameDeviceProof>) {
        self.attempt(Subsystem::Stream);
        self.connect_sender(same_device);
        self.pipeline(PipelineHealth::Healthy);
        self.frame();
        self.prove(2);
        self.run(300 * MS);
    }

    /// One transition without automatic answers.
    pub fn step(&mut self, event: Event) -> Vec<Effect> {
        if self.keep_history > 0 {
            if self.history.len() == self.keep_history {
                self.history.pop_front();
            }
            self.history.push_back(event.clone());
        }
        let submitted = match &event {
            Event::Command { input_id, .. } => Some(*input_id),
            _ => None,
        };
        let finished = match &event {
            Event::Control {
                event: ControlEvent::CommandFinished { delivery, .. },
                ..
            } => Some(*delivery),
            _ => None,
        };
        let probes = matches!(
            &event,
            Event::Stream {
                event: StreamEvent::ProbeSent { .. } | StreamEvent::ProbeAnswered { .. },
                ..
            }
        );
        let routine =
            submitted.is_some() || finished.is_some() || probes || matches!(event, Event::Tick);
        let Transition { next, effects } = reduce(&self.state, event.clone(), self.now);
        let before = std::mem::replace(&mut self.state, next);
        self.check_past(&before, std::slice::from_ref(&event), &effects);
        if let Some(tape) = &mut self.tape {
            let open = |state: &State| {
                let view = state.snapshot();
                view.is_some_and(|view| view.control.gate == InputGate::Open)
            };
            tape.push(Moment {
                at_us: self.now,
                was_open: open(&before),
                is_open: open(&self.state),
                control_epoch: self.state.control_epoch(),
                submitted,
                finished,
                routine,
                causes: self.state.closing_causes().unwrap_or_default(),
                effects: effects.clone(),
                results: self.state.results().to_vec(),
                outgoing: self.state.outgoing().cloned(),
            });
        }
        self.most_effects = self.most_effects.max(effects.len());
        assert_invariants(&self.state);
        assert_transition(&before, &self.state, &effects);
        assert_revision(&before, &self.state, self.now);
        self.log
            .extend(effects.iter().map(|effect| (self.now, *effect)));
        let results = self.state.results().iter();
        self.results
            .extend(results.map(|result| (self.now, *result)));
        if let Some(outgoing) = self.state.outgoing() {
            self.sequence = outgoing.sequence;
            self.sent.push((self.now, outgoing.clone()));
            let at = self.now.saturating_add(self.backend_us.unwrap_or(u64::MAX));
            self.answers_at = Some((at, outgoing.control_epoch, outgoing.sequence));
        }
        effects
    }

    /// One transition, and the automatic answers to its effects. Returns the
    /// effects of the first transition only.
    pub fn send(&mut self, event: Event) -> Vec<Effect> {
        let effects = self.step(event);
        for effect in &effects {
            self.answer(effect);
        }
        effects
    }

    fn check_past(&mut self, before: &State, events: &[Event], effects: &[Effect]) {
        let states = (before, &self.state);
        if let Err(broken) = self.ledger.step(states, events, effects, self.now) {
            panic!("the books say something else: {broken}");
        }
    }

    /// Everything arrives in one turn of the actor. The effects get their automatic answers.
    pub fn send_batch(&mut self, events: Vec<Event>) {
        let transition = reduce_batch(&self.state, events.clone(), self.now);
        assert_invariants(&transition.next);
        assert_transition(&self.state, &transition.next, &transition.effects);
        let before = std::mem::replace(&mut self.state, transition.next);
        let effects = transition.effects;
        self.check_past(&before, &events, &effects);
        self.log
            .extend(effects.iter().map(|effect| (self.now, *effect)));
        for effect in &effects {
            self.answer(effect);
        }
    }

    fn answer(&mut self, effect: &Effect) {
        match *effect {
            Effect::Connect { .. } if self.auto.connect => self.connected(),
            Effect::Release {
                cleanup_id,
                attempt,
                control_epoch,
                ..
            } if self.auto.release => {
                self.finish_cleanup(control_epoch, cleanup_id, attempt, Ok(()));
            }
            Effect::ReadState {
                request_id,
                control_epoch,
                ..
            } if self.auto.read_state => {
                let result = Ok(Box::new(self.state_reading()));
                self.send_control(
                    control_epoch,
                    ControlEvent::StateRead {
                        request_id,
                        began_us: self.now,
                        result,
                    },
                );
            }
            Effect::ReadGeometry {
                request_id,
                control_epoch,
                ..
            } if self.auto.read_geometry => {
                let reading = self.geometry_reading();
                self.send_control(
                    control_epoch,
                    ControlEvent::GeometryRead {
                        request_id,
                        reading,
                    },
                );
            }
            Effect::PresentGeometry(request) if self.auto.present => self.acknowledge(&request),
            Effect::Disconnect { control_epoch, .. } if self.auto.disconnect => {
                self.send_control(control_epoch, ControlEvent::Disconnected);
            }
            Effect::StopReceiver { stream_epoch, .. } if self.auto.stop_receiver => {
                self.send(Event::Stream {
                    session_id: self.session,
                    stream_epoch,
                    event: StreamEvent::Stopped,
                });
            }
            _ => {}
        }
    }

    pub fn send_control(&mut self, control_epoch: u64, event: ControlEvent) {
        self.send(Event::Control {
            session_id: self.session,
            control_epoch,
            event,
        });
    }

    pub fn connected(&mut self) {
        let capabilities = Box::new(self.capabilities.clone());
        let reports_events = self.reports_events;
        self.control(ControlEvent::Connected {
            capabilities,
            reports_events,
            called_us: 0,
            isolation: self.isolation,
        });
    }

    pub fn finish_cleanup(
        &mut self,
        control_epoch: u64,
        cleanup_id: u64,
        attempt: u32,
        result: Result<(), ErrorKind>,
    ) {
        self.send_control(
            control_epoch,
            ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us: self.now,
                result: result.map_err(Into::into),
            },
        );
    }

    pub fn acknowledge(&mut self, request: &PresentationRequest) {
        self.send(acknowledgement(request));
    }

    pub fn state_reading(&self) -> StateReading {
        StateReading {
            health: HealthReport {
                connected: true,
                authenticated: true,
                device_locked: self.locked,
                rtt_ms: None,
                observed_us: self.now,
            },
            capabilities: self.capabilities.clone(),
            metrics: self.metrics,
            are_metrics_late: false,
            orientations: self.geometry_reading().orientations,
        }
    }

    pub fn geometry_reading(&self) -> GeometryReading {
        let reading = |source, orientation: Option<Orientation>| {
            orientation.map(|orientation| OrientationReading {
                source,
                orientation,
                reliability: Reliability::Reported,
                observed_us: self.now,
            })
        };
        GeometryReading {
            metrics: self.metrics,
            orientations: [
                reading(OrientationSource::Device, self.device_orientation),
                reading(OrientationSource::Interface, self.orientation),
            ],
            refusal: None,
            is_late: false,
        }
    }

    /// The backend says that an operation is over, on the connection of this epoch.
    pub fn report_end(&mut self, epoch: u64, sequence: u64) -> Vec<Effect> {
        let snapshot = self.end_of(self.session, epoch, sequence);
        self.send(Event::Control {
            session_id: self.session,
            control_epoch: epoch,
            event: ControlEvent::Observed(Box::new(snapshot)),
        })
    }

    /// What a channel shows that has just heard of this end, and before that only of others.
    pub fn end_of(&mut self, session_id: u128, epoch: u64, command_sequence: u64) -> EventSnapshot {
        let (sender, mut receiver) = backend_events(session_id, epoch);
        sender.send(
            BackendEventKind::OperationEnded { command_sequence },
            self.now,
        );
        let mut snapshot = receiver.read();
        self.ends_reported += 1;
        snapshot.operation.counter = self.ends_reported;
        snapshot.last_sequence = self.ends_reported;
        snapshot
    }

    /// Answers the last request for a release.
    pub fn answer_release(&mut self, result: Result<(), ErrorKind>) {
        let (epoch, id, attempt) = self.release();
        self.finish_cleanup(epoch, id, attempt, result);
    }

    /// Answers the last request for the state.
    pub fn answer_state(&mut self, result: Result<(), ErrorKind>) {
        let (began_us, request_id) = self.last_state_request();
        let reading = result.map(|()| Box::new(self.state_reading()));
        self.control(ControlEvent::StateRead {
            request_id,
            began_us,
            result: reading.map_err(Into::into),
        });
    }

    /// The way out of the doubt and of the pending release.
    pub fn ways(&self) -> (Option<Way>, Option<Way>) {
        let status = self.state.recovery();
        status.map_or((None, None), |status| (status.doubt, status.release))
    }

    /// Delivers one read of the event channel.
    pub fn observe(&mut self, snapshot: EventSnapshot) -> Vec<Effect> {
        self.control(ControlEvent::Observed(Box::new(snapshot)))
    }

    // --- Commands -----------------------------------------------------------

    /// A command that was just created and fits everything.
    pub fn envelope(&self, gesture_id: Option<u64>, command: ControlCommand) -> CommandEnvelope {
        CommandEnvelope {
            session_id: self.session,
            control_epoch: self.state.control_epoch().unwrap_or(1),
            geometry_epoch: self.state.geometry_epoch().unwrap_or(1),
            capability_revision: self.state.capability_revision().unwrap_or(1),
            sequence: self.sequence.saturating_add(1),
            gesture_id,
            created_us: self.now,
            deadline_us: self.now.saturating_add(200 * MS),
            command,
        }
    }

    pub fn admit(&self, envelope: &CommandEnvelope) -> Result<(), Refusal> {
        admit(&self.state, envelope, self.now)
    }

    /// Whether a new command is admitted now.
    pub fn accepts(
        &mut self,
        gesture_id: Option<u64>,
        command: ControlCommand,
    ) -> Result<(), Refusal> {
        self.wait(1); // Not created in the same moment as the gate opened.
        self.admit(&self.envelope(gesture_id, command))
    }

    /// Submits a command that was just created. The core limits its deadline.
    pub fn submit(&mut self, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
        let envelope = CommandEnvelope {
            sequence: 0,
            deadline_us: u64::MAX,
            ..self.envelope(gesture_id, command)
        };
        self.submit_envelope(envelope)
    }

    pub fn submit_envelope(&mut self, envelope: CommandEnvelope) -> u64 {
        self.input_id += 1;
        let event = Event::Command {
            stream_epoch: self.stream_epoch(),
            input_id: self.input_id,
            envelope: Box::new(envelope),
        };
        self.send(event);
        self.input_id
    }

    /// The backend finishes the running command, if there is one.
    pub fn answer_command(&mut self) {
        if let Some((_, epoch, sequence)) = self.answers_at.take() {
            let delivery = Delivery::BackendAcknowledged;
            self.send_control(
                epoch,
                ControlEvent::CommandFinished {
                    sequence,
                    delivery,
                    error: None,
                    longest_us: None,
                },
            );
        }
    }

    /// A command of the current session.
    pub const fn input(&self, input_id: u64) -> InputIdentity {
        InputIdentity {
            session_id: self.session,
            input_id,
        }
    }

    /// The only result of a command of the current session, or `None` while it waits.
    pub fn outcome(&self, input_id: u64) -> Option<CommandOutcome> {
        let input = self.input(input_id);
        let mut own = self.results.iter().filter(|(_, r)| r.input == input);
        let outcome = own.next().map(|(_, result)| result.outcome);
        assert!(own.next().is_none(), "one result for each command");
        outcome
    }

    pub fn refusal(&self, input_id: u64) -> Option<Refusal> {
        match self.outcome(input_id) {
            Some(CommandOutcome::NotSent(refusal)) => Some(refusal),
            _ => None,
        }
    }

    pub fn was_dispatched(&self, input_id: u64) -> bool {
        matches!(self.outcome(input_id), Some(CommandOutcome::Dispatched(_)))
    }

    pub fn queue_len(&self) -> usize {
        self.state.queued().count()
    }

    /// The names of the dispatched commands.
    pub fn sent_names(&self) -> Vec<&'static str> {
        self.sent.iter().map(|(_, e)| e.command.name()).collect()
    }

    /// Dispatches a new command past the queue. It stays running.
    pub fn dispatch(&mut self, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
        self.wait(1);
        let envelope = self.envelope(gesture_id, command);
        assert_eq!(self.admit(&envelope), Ok(()));
        self.sequence += 1;
        let sequence = envelope.sequence;
        self.control(ControlEvent::CommandDispatched(Box::new(envelope)));
        sequence
    }

    pub fn finish(&mut self, sequence: u64, delivery: Delivery) {
        self.control(ControlEvent::CommandFinished {
            sequence,
            delivery,
            error: None,
            longest_us: self.longest_us,
        });
    }

    /// Dispatches a command that ends at once.
    pub fn perform(&mut self, gesture_id: Option<u64>, command: ControlCommand) {
        let sequence = self.dispatch(gesture_id, command);
        self.finish(sequence, Delivery::BackendAcknowledged);
    }

    /// Leaves the process in doubt about a tap or a key.
    pub fn lose_a_command(&mut self) -> u64 {
        let sequence = self.dispatch(None, key(true));
        self.finish(sequence, Delivery::Unknown);
        assert!(self.state.doubt().is_some());
        sequence
    }

    // --- Results ------------------------------------------------------------

    pub fn view(&self) -> SessionSnapshot {
        self.state.snapshot().expect("a session exists or existed")
    }

    pub fn gate(&self) -> InputGate {
        self.view().control.gate
    }

    pub fn is_open(&self) -> bool {
        self.gate() == InputGate::Open
    }

    pub fn causes(&self) -> ClosingCauses {
        self.state.closing_causes().unwrap_or_default()
    }

    pub fn has(&self, cause: ClosingCause) -> bool {
        self.causes().contains(cause)
    }

    pub fn stream_epoch(&self) -> u64 {
        self.state.stream_epoch().unwrap_or(1)
    }

    pub fn control_epoch(&self) -> u64 {
        self.state.control_epoch().unwrap_or(1)
    }

    pub fn validity(&self) -> Option<TransformValidity> {
        self.state.geometry().map(|snapshot| snapshot.validity())
    }

    /// Forgets the effects so far.
    pub fn clear(&mut self) {
        self.log.clear();
        self.results.clear();
        self.sent.clear();
    }

    pub fn effects(&self) -> Vec<Effect> {
        self.log.iter().map(|(_, effect)| *effect).collect()
    }

    pub fn count(&self, matches: impl Fn(&Effect) -> bool) -> usize {
        self.log.iter().filter(|(_, e)| matches(e)).count()
    }

    pub fn releases(&self) -> usize {
        self.count(|e| matches!(e, Effect::Release { .. }))
    }

    pub fn connects(&self) -> usize {
        self.count(|e| matches!(e, Effect::Connect { .. }))
    }

    pub fn reports(&self, report: Report) -> usize {
        self.count(|e| *e == Effect::Report(report))
    }

    /// The last presentation request.
    pub fn presentation(&self) -> PresentationRequest {
        self.log
            .iter()
            .rev()
            .find_map(|(_, effect)| match effect {
                Effect::PresentGeometry(request) => Some(*request),
                _ => None,
            })
            .expect("a presentation was requested")
    }

    /// The last release: control epoch, cleanup ID and attempt.
    pub fn release(&self) -> (u64, u64, u32) {
        self.log
            .iter()
            .rev()
            .find_map(|(_, effect)| match effect {
                Effect::Release {
                    control_epoch,
                    cleanup_id,
                    attempt,
                    ..
                } => Some((*control_epoch, *cleanup_id, *attempt)),
                _ => None,
            })
            .expect("a release was requested")
    }

    /// The last read of the geometry.
    pub fn geometry_request(&self) -> u64 {
        self.log
            .iter()
            .rev()
            .find_map(|(_, effect)| match effect {
                Effect::ReadGeometry { request_id, .. } => Some(*request_id),
                _ => None,
            })
            .expect("a read was requested")
    }

    /// The last read of the state.
    pub fn state_request(&self) -> u64 {
        self.last_state_request().1
    }

    /// When the last read of the state was requested. No backend can begin it earlier.
    pub fn state_request_us(&self) -> u64 {
        self.last_state_request().0
    }

    pub fn last_state_request(&self) -> (u64, u64) {
        self.log
            .iter()
            .rev()
            .find_map(|(at_us, effect)| match effect {
                Effect::ReadState { request_id, .. } => Some((*at_us, *request_id)),
                _ => None,
            })
            .expect("a read was requested")
    }
}

pub fn acknowledgement(request: &PresentationRequest) -> Event {
    Event::Ui {
        session_id: request.session_id,
        event: UiEvent::GeometryPresented {
            stream_epoch: request.stream_epoch,
            control_epoch: request.control_epoch,
            geometry_epoch: request.geometry_epoch,
            geometry_revision: request.geometry_revision,
            frame_id: request.frame_id,
        },
    }
}

// --- Commands ---------------------------------------------------------------

pub fn tap() -> ControlCommand {
    ControlCommand::Tap { at: CENTER }
}

pub fn motion() -> ControlCommand {
    ControlCommand::MoveRelative {
        motion: RelativeMotion {
            dx_counts: 3,
            dy_counts: -2,
        },
    }
}

pub fn scroll(at: Option<NormalizedPoint>) -> ControlCommand {
    ControlCommand::Scroll {
        horizontal_detents: 0,
        vertical_detents: 1,
        at,
    }
}

pub fn button(pressed: bool) -> ControlCommand {
    ControlCommand::PointerButton {
        button: PointerButton::Primary,
        pressed,
    }
}

pub fn key(pressed: bool) -> ControlCommand {
    ControlCommand::Key {
        usage_id: 4,
        pressed,
    }
}

// --- Event snapshots --------------------------------------------------------

const EMPTY_SLOT: SlotReading = SlotReading {
    latest: None,
    counter: 0,
    new_events: 0,
    first_unread_us: None,
};

/// A read of a channel in which nothing happened yet.
pub fn empty_snapshot() -> EventSnapshot {
    EventSnapshot {
        connection: EMPTY_SLOT,
        lock: EMPTY_SLOT,
        authorization: EMPTY_SLOT,
        capabilities: EMPTY_SLOT,
        geometry: EMPTY_SLOT,
        operation: EMPTY_SLOT,
        stale: EMPTY_SLOT,
        notices: Vec::new(),
        dropped_notices: 0,
        last_sequence: 0,
        lost_events: 0,
        closed: false,
    }
}

// --- Invariants -------------------------------------------------------------

/// Conditions of the section "Session" in `docs/phase-1b2-readiness.md`, and of
/// P1B2-P13-03. They hold after every transition of every test.
pub fn assert_invariants(state: &State) {
    if let Err(broken) = check_invariants(state) {
        panic!("{broken}: {state:#?}");
    }
}

pub fn check_invariants(state: &State) -> Result<(), &'static str> {
    let ensure = |holds: bool, name: &'static str| if holds { Ok(()) } else { Err(name) };
    ensure(
        next_deadline(state).is_none_or(|at| at > state.now_us()),
        "a deadline is in the future",
    )?;
    ensure(state.queued().count() <= MAX_QUEUED, "the queue is bounded")?;
    ensure(
        state.results().len() <= MAX_QUEUED + 1,
        "one result for each waiting command and the new one",
    )?;
    ensure(
        state.queued().all(|waiting| {
            let envelope = &waiting.envelope;
            envelope.sequence == 0
                && state.now_us() < envelope.deadline_us
                && Some(envelope.control_epoch) == state.control_epoch()
                && Some(envelope.geometry_epoch) == state.geometry_epoch()
                && Some(envelope.capability_revision) == state.capability_revision()
        }),
        "only commands that could still be sent wait",
    )?;
    let Some(view) = state.snapshot() else {
        return ensure(state.closing_causes().is_none(), "no session, no causes");
    };
    let open = view.control.gate == InputGate::Open;
    ensure(
        open || state.queued().next().is_none(),
        "a closed gate has an empty queue",
    )?;
    if open {
        ensure(
            view.lifecycle == SessionLifecycle::Running
                && view.control.state == ControlState::Ready
                && view.control.stream_eligibility != StreamEligibility::Closed
                && view.state == SessionState::Active,
            "an open gate needs a running, live and ready session",
        )?;
        ensure(state.geometry().is_some(), "an open gate needs a snapshot")?;
    }
    let Some(inputs) = state.session_inputs() else {
        return ensure(
            view.lifecycle == SessionLifecycle::Stopped
                && view.state == SessionState::Disconnected
                && !open,
            "a session that ended is disconnected",
        );
    };
    let causes = inputs.causes;
    let has = |cause| causes.contains(cause);
    ensure(
        has(ClosingCause::ControlUnavailable) == (inputs.control != ControlState::Ready),
        "ControlUnavailable is set exactly when control is not Ready",
    )?;
    ensure(
        inputs.stream == StreamState::Live || has(ClosingCause::StreamStale),
        "StreamStale is set whenever the stream is not Live",
    )?;
    ensure(
        has(ClosingCause::AuthorizationRequired) == (inputs.control == ControlState::Unauthorized),
        "AuthorizationRequired is set exactly when control is Unauthorized",
    )?;
    ensure(
        inputs.control != ControlState::Ready || inputs.was_ready,
        "Ready sets the flag",
    )?;
    ensure(
        state.doubt().is_none() || inputs.control != ControlState::Ready,
        "a doubt excludes Ready",
    )?;
    let is_trying = state
        .retry_status(Subsystem::Control)
        .is_some_and(|status| status.is_trying);
    ensure(
        inputs.control != ControlState::Ready || !is_trying,
        "Ready needs a connection that has answered a check",
    )?;
    if inputs.control == ControlState::Disabled {
        ensure(
            [
                ClosingCause::ReleasePending,
                ClosingCause::DeviceLocked,
                ClosingCause::AuthorizationRequired,
                ClosingCause::ValidationActive,
            ]
            .into_iter()
            .all(|cause| !has(cause)),
            "mirror-only has no control",
        )?;
    } else if view.lifecycle == SessionLifecycle::Running {
        ensure(
            open == (view.state == SessionState::Active),
            "a session with control is Active exactly when the gate is open",
        )?;
    }
    ensure(
        !has(ClosingCause::ValidationActive),
        "nothing arms the validation mode",
    )?;
    ensure(
        open == (causes.is_empty() && view.lifecycle == SessionLifecycle::Running),
        "the gate follows the set and the lifecycle",
    )
}

/// What must hold between two states.
pub fn assert_transition(before: &State, after: &State, effects: &[Effect]) {
    if let Err(broken) = check_transition(before, after, effects) {
        panic!("{broken}\nbefore: {before:#?}\nafter: {after:#?}\neffects: {effects:#?}");
    }
}

/// P1B2-P13-02. If no deadline passed on the way, the transition is one step, and
/// it counts one visible change or none.
fn assert_revision(before: &State, after: &State, now: u64) {
    let (Some(old), Some(new)) = (before.snapshot(), after.snapshot()) else {
        return;
    };
    let ended = old.revision == u64::MAX; // Input stays closed then.
    let catches_up = next_deadline(before).is_some_and(|at| at <= now);
    if ended || catches_up || old.session_id != new.session_id {
        return;
    }
    let expected = SessionSnapshot {
        revision: old.revision,
        ..new
    };
    assert_eq!(
        new.revision - old.revision,
        u64::from(expected != old),
        "a revision counts visible changes only"
    );
}

/// What S6 promises about every single transition: nothing ends without its report, and a
/// question is open exactly while the state shows it.
fn check_recovery(before: &State, after: &State, effects: &[Effect]) -> Result<(), &'static str> {
    let ensure = |holds: bool, name: &'static str| if holds { Ok(()) } else { Err(name) };
    let reports = |find: fn(&Report) -> bool| {
        let own = |effect: &&Effect| matches!(effect, Effect::Report(report) if find(report));
        effects.iter().filter(own).count()
    };
    let doubt = |state: &State| state.doubt().map(|doubt| doubt.command());
    let has_ended = doubt(before).is_some() && doubt(after) != doubt(before);
    ensure(
        usize::from(has_ended) == reports(|report| matches!(report, Report::DoubtEnded(_))),
        "a doubt ends once and with its report",
    )?;
    let control = |state: &State| state.snapshot().map(|view| view.control.state);
    // After the last number, control fails for good in the same transition.
    let is_exhausted = || format!("{after:?}").contains("exhausted: true");
    ensure(
        !has_ended || control(after) == Some(ControlState::Ready) || is_exhausted(),
        "a doubt ends only with a proven connection",
    )?;
    let has_released = before.release_owner().is_some() && after.release_owner().is_none();
    ensure(
        has_released || reports(|report| *report == Report::ReleaseConfirmed) == 0,
        "only something that was pending is confirmed",
    )?;
    let question = |state: &State| {
        let status = state.recovery();
        status.and_then(|status| status.question)
    };
    let asked: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::AskRecovery(question) => Some(*question),
            _ => None,
        })
        .collect();
    let withdrawn: Vec<u64> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::WithdrawRecovery { request_id, .. } => Some(*request_id),
            _ => None,
        })
        .collect();
    let (old, new) = (question(before), question(after));
    let news: Vec<_> = new.into_iter().filter(|_| new != old).collect();
    ensure(asked == news, "a new question is asked once")?;
    let gone = old
        .filter(|_| new != old)
        .map(|question| question.request_id());
    ensure(
        withdrawn.iter().all(|id| Some(*id) == gone) && withdrawn.len() <= 1,
        "only the open question is withdrawn",
    )?;
    let status = after.recovery();
    let flags = status.as_ref();
    let flags = flags.map(|status| (status.hears_end, status.awaits_release_after_end));
    ensure(
        flags != Some((true, true)),
        "an end cannot come after it came",
    )?;
    let now = after.snapshot().map(|view| view.session_id);
    let now = now.zip(after.control_epoch());
    let began = doubt(after).map(|command| (command.session_id, command.control_epoch));
    ensure(
        flags.is_none_or(|flags| flags == (false, false)) || (began.is_some() && began == now),
        "only the connection of the doubt knows its end",
    )?;
    let is_right = status.as_ref().is_none_or(|status| {
        let offers = |way| way == Some(Way::Offered);
        let question = status.question.as_ref();
        offers(status.doubt) == question.is_some_and(|it| it.operation().is_some())
            && offers(status.release) == question.is_some_and(|it| it.release().is_some())
    });
    ensure(
        is_right,
        "the question has exactly the parts that are offered",
    )?;
    let session = after.snapshot().map(|view| view.session_id);
    ensure(
        after.recovery().is_some() || (after.doubt(), after.release_owner()) == (None, None),
        "whatever is left shows its way out",
    )?;
    let is_closed = after.doubt().is_none() && after.release_owner().is_none();
    let is_open = after.closing_causes().is_some_and(|it| it.is_empty());
    ensure(
        is_closed || !is_open || session.is_none(),
        "whatever is left keeps input closed",
    )
}

pub fn check_transition(
    before: &State,
    after: &State,
    effects: &[Effect],
) -> Result<(), &'static str> {
    let ensure = |holds: bool, name: &'static str| if holds { Ok(()) } else { Err(name) };
    ensure(effects.len() <= MAX_EFFECTS, "the effects are bounded")?;
    ensure(after.now_us() >= before.now_us(), "time never goes back")?;
    let count = |find: fn(&Effect) -> bool| effects.iter().filter(|e| find(e)).count();
    let dispatches = count(|e| matches!(e, Effect::Dispatch(_)));
    ensure(
        dispatches == usize::from(after.outgoing().is_some()),
        "a dispatch has one command",
    )?;
    ensure(
        after.outgoing().is_none_or(|sent| {
            let session = after.snapshot().map(|view| view.session_id);
            after.now_us() < sent.deadline_us
                && Some(sent.session_id) == session
                && Some(sent.control_epoch) == after.control_epoch()
                && Some(sent.geometry_epoch) == after.geometry_epoch()
                && Some(sent.capability_revision) == after.capability_revision()
        }),
        "a dispatched command is in time and belongs to the present",
    )?;
    ensure(
        dispatches == 0
            || count(|e| matches!(e, Effect::Release { .. } | Effect::StopReceiver { .. })) == 0,
        "nothing is dispatched next to a cleanup or a stop",
    )?;
    ensure(
        effects.iter().all(|effect| is_of_use(after, effect)),
        "the receiver still needs every request",
    )?;
    check_results(before, after)?;
    check_memory(after)?;
    check_recovery(before, after, effects)?;
    let releases = effects
        .iter()
        .filter(|e| matches!(e, Effect::Release { .. }));
    ensure(releases.count() <= 2, "releases are bounded")?;
    let (Some(old), Some(new)) = (before.snapshot(), after.snapshot()) else {
        return Ok(());
    };
    if old.session_id != new.session_id {
        return Ok(());
    }
    ensure(
        old.control.gate != InputGate::Open
            || new.control.gate == InputGate::Open
            || after.release_owner().is_some(),
        "whoever could press something owes a release after input closed",
    )?;
    ensure(
        new.control.state != ControlState::Ready
            || count(|e| matches!(e, Effect::Connect { .. } | Effect::Disconnect { .. })) == 0
            || new.lifecycle != SessionLifecycle::Running,
        "Ready needs a connection",
    )?;
    // P1B2-P13-02. Several visible changes can happen in one catch-up.
    let same = SessionSnapshot {
        revision: old.revision,
        ..new
    } == old;
    ensure(new.revision >= old.revision, "a revision never goes back")?;
    ensure(
        same || new.revision > old.revision || old.revision == u64::MAX,
        "a visible change increases the revision",
    )?;
    for (old, new) in [
        (before.stream_epoch(), after.stream_epoch()),
        (before.control_epoch(), after.control_epoch()),
        (before.geometry_epoch(), after.geometry_epoch()),
    ] {
        if let (Some(old), Some(new)) = (old, new) {
            ensure(new >= old, "an epoch never goes back")?;
        }
    }
    Ok(())
}
