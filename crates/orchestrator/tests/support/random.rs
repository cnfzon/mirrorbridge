//! Random steps of a session. Every step is valid for some state and may be useless
//! or late in another one, as in reality.

use mirrorbridge_contracts::{BackendEventKind, CoordinateMode, Delivery, ErrorKind, Orientation};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    ControlEvent, Effect, Event, OrientationRecords, PipelineHealth, SameDeviceProof, StreamEvent,
    Subsystem, UiEvent, UserEvent,
};
use proptest::prelude::*;
use proptest::sample::select;

use crate::support::{
    acknowledgement, area, button, capabilities, connect_failed, dpi, key, landscape, motion,
    other_target, portrait, scroll, tap, target, Auto, Sim, ALL_VERIFIED, CENTER, LANDSCAPE_FRAME,
    MS, PORTRAIT_FRAME, VERSIONS,
};

/// Events that a replay can choose from.
const HISTORY: usize = 64;
/// Effects that a step can refer to.
const LOG: usize = 256;

#[derive(Debug, Clone, Copy)]
pub enum Step {
    /// Time passes without evidence.
    Wait(u64),
    /// Time passes on a healthy static screen.
    Run(u64),
    /// The next event comes this much later, and no deadline was served in between.
    Jump(u64),
    /// Everything that is missing for an open gate happens.
    Recover,

    Probe,
    SendProbe,
    AnswerProbe(u64),
    Periodic,
    Frame,
    FrameLate(u64),
    Turn,
    FramesMissing,
    Pipeline(PipelineHealth),
    TransportClosed,
    Fatal,
    Sender {
        proof: bool,
    },
    ReceiverStopped,

    Area(Option<u16>),
    Dpi(u32),
    /// Answers the presentation request that was sent this many requests ago.
    Present(usize),

    Stop,
    Start {
        control: bool,
    },
    Select {
        other: bool,
    },
    Retry,
    Reauthorize,
    Confirm,
    Attempt(Subsystem),

    Connected,
    ConnectFailed(ErrorKind),
    Report(BackendEventKind),
    /// The next read shows that events were lost.
    LoseEvents,
    CloseChannel,
    AnswerState(Result<(), ErrorKind>),
    AnswerGeometry,
    AnswerRelease(Result<(), ErrorKind>),
    Disconnected,
    Dispatch(u8),
    Finish(Delivery),
    /// The running command ends with an error (CR-16). Not part of [`step`], because the
    /// properties of S1 and S2 keep their cases. See [`any_step`].
    Fail(Delivery, ErrorKind),
    /// Also only in [`any_step`].
    InputLost,

    Lock(Option<bool>),
    Mode(CoordinateMode),
    Orientation(Option<Orientation>),
    Records(bool),
    Versions(bool),
    /// Which requests answer themselves from now on, one bit each.
    Automatic(u8),
    /// An earlier event arrives again, with its original identity.
    Replay(usize),
}

fn error() -> impl Strategy<Value = ErrorKind> {
    select(vec![
        ErrorKind::Timeout,
        ErrorKind::Transient,
        ErrorKind::TransportLost,
        ErrorKind::Internal,
        ErrorKind::DeviceLocked,
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::ProtocolMismatch,
        ErrorKind::InvalidArgument,
    ])
}

fn result() -> impl Strategy<Value = Result<(), ErrorKind>> {
    prop_oneof![3 => Just(Ok(())), 1 => error().prop_map(Err)]
}

fn orientation() -> impl Strategy<Value = Orientation> {
    select(crate::support::ORIENTATIONS.to_vec())
}

fn duration() -> impl Strategy<Value = u64> {
    prop_oneof![
        3 => select(vec![0, 1, 50 * MS, 200 * MS, 500 * MS, 1_000 * MS, 2_000 * MS]),
        2 => 0..100 * MS,
        1 => 0..5_000 * MS,
    ]
}

fn backend_event() -> impl Strategy<Value = BackendEventKind> {
    prop_oneof![
        Just(BackendEventKind::Disconnected),
        Just(BackendEventKind::DeviceLocked),
        Just(BackendEventKind::DeviceUnlocked),
        Just(BackendEventKind::AuthorizationLost),
        (1..4_u64).prop_map(
            |capability_revision| BackendEventKind::CapabilitiesChanged {
                capability_revision
            }
        ),
        Just(BackendEventKind::GeometryChanged),
        (1..4_u64)
            .prop_map(|command_sequence| BackendEventKind::OperationEnded { command_sequence }),
        Just(BackendEventKind::Notice {
            diagnostic_code: "NONE"
        }),
    ]
}

fn stream_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => Just(Step::Probe),
        1 => Just(Step::SendProbe),
        1 => (0..3_u64).prop_map(Step::AnswerProbe),
        1 => Just(Step::Periodic),
        3 => Just(Step::Frame),
        1 => duration().prop_map(Step::FrameLate),
        2 => Just(Step::Turn),
        1 => Just(Step::FramesMissing),
        2 => select(vec![
            PipelineHealth::Healthy,
            PipelineHealth::Healthy,
            PipelineHealth::Impaired,
            PipelineHealth::Unknown,
        ])
        .prop_map(Step::Pipeline),
        1 => Just(Step::TransportClosed),
        2 => any::<bool>().prop_map(|proof| Step::Sender { proof }),
        1 => Just(Step::ReceiverStopped),
    ]
}

fn user_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => prop::option::weighted(0.8, 400..1_600_u16).prop_map(Step::Area),
        2 => select(vec![96, 120, 144, 192]).prop_map(Step::Dpi),
        3 => (0..3_usize).prop_map(Step::Present),
        1 => Just(Step::Stop),
        2 => prop::bool::weighted(0.8).prop_map(|control| Step::Start { control }),
        1 => any::<bool>().prop_map(|other| Step::Select { other }),
        1 => Just(Step::Retry),
        1 => Just(Step::Reauthorize),
        2 => Just(Step::Confirm),
        3 => select(vec![Subsystem::Stream, Subsystem::Control]).prop_map(Step::Attempt),
    ]
}

fn control_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        1 => Just(Step::Connected),
        1 => error().prop_map(Step::ConnectFailed),
        4 => backend_event().prop_map(Step::Report),
        1 => Just(Step::LoseEvents),
        1 => Just(Step::CloseChannel),
        2 => result().prop_map(Step::AnswerState),
        2 => Just(Step::AnswerGeometry),
        3 => result().prop_map(Step::AnswerRelease),
        1 => Just(Step::Disconnected),
        4 => (0..8_u8).prop_map(Step::Dispatch),
        3 => select(vec![
            Delivery::NotSent,
            Delivery::Submitted,
            Delivery::BackendAcknowledged,
            Delivery::BackendAcknowledged,
            Delivery::Unknown,
        ])
        .prop_map(Step::Finish),
    ]
}

fn environment_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        select(vec![None, Some(false), Some(false), Some(true)]).prop_map(Step::Lock),
        select(vec![
            CoordinateMode::Relative,
            CoordinateMode::Absolute,
            CoordinateMode::Both,
            CoordinateMode::None,
        ])
        .prop_map(Step::Mode),
        prop::option::weighted(0.8, orientation()).prop_map(Step::Orientation),
        any::<bool>().prop_map(Step::Records),
        any::<bool>().prop_map(Step::Versions),
        any::<u8>().prop_map(Step::Automatic),
        any::<u8>().prop_map(Step::Automatic),
    ]
}

pub fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => duration().prop_map(Step::Wait),
        3 => duration().prop_map(Step::Run),
        2 => duration().prop_map(Step::Jump),
        2 => Just(Step::Recover),
        6 => stream_step(),
        5 => user_step(),
        7 => control_step(),
        3 => environment_step(),
        2 => (0..HISTORY).prop_map(Step::Replay),
        1 => Just(Step::Fatal),
    ]
}

/// [`step`], and what S3 has added.
#[allow(dead_code)] // Not every test binary uses it.
pub fn any_step() -> impl Strategy<Value = Step> {
    let delivery = select(vec![
        Delivery::NotSent,
        Delivery::Submitted,
        Delivery::BackendAcknowledged,
        Delivery::Unknown,
    ]);
    let kind = select(crate::support::ERROR_KINDS.to_vec());
    prop_oneof![
        30 => step(),
        2 => (0..8_u8).prop_map(Step::Dispatch),
        3 => (delivery, kind).prop_map(|(delivery, kind)| Step::Fail(delivery, kind)),
        1 => Just(Step::InputLost),
    ]
}

pub fn mode() -> impl Strategy<Value = CoordinateMode> {
    select(vec![
        CoordinateMode::Relative,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
    ])
}

/// A session with random steps. Everything is a function of the steps.
pub struct World {
    pub sim: Sim,
    channel: Option<(u128, u64, BackendEventSender, BackendEventReceiver)>,
}

impl World {
    /// Three of four worlds start with open input, because random steps alone
    /// rarely get there.
    pub fn new(mode: CoordinateMode, active: bool) -> Self {
        let mut sim = if active {
            Sim::active(mode)
        } else {
            let mut sim = Sim::new(mode);
            sim.start(Some(target()));
            sim
        };
        sim.keep_history = HISTORY;
        Self { sim, channel: None }
    }

    /// Goes on from any state.
    #[allow(dead_code)] // Only for `bounds.rs`.
    pub fn around(mut sim: Sim) -> Self {
        sim.keep_history = HISTORY;
        Self { sim, channel: None }
    }

    /// Runs the steps. Every transition checks the invariants.
    pub fn play(&mut self, steps: &[Step]) {
        for step in steps {
            self.apply(*step);
            // A long run keeps only what a step can refer to.
            let len = self.sim.log.len();
            if len > 2 * LOG {
                self.sim.log.drain(..len - LOG);
            }
        }
    }

    fn read(&mut self, change: impl FnOnce(&BackendEventSender, u64)) -> ControlEvent {
        let identity = (self.sim.session, self.sim.control_epoch());
        let current = self.channel.as_ref().map(|c| (c.0, c.1));
        if current != Some(identity) {
            let (sender, receiver) = backend_events(identity.0, identity.1);
            self.channel = Some((identity.0, identity.1, sender, receiver));
        }
        let (_, _, sender, receiver) = self.channel.as_mut().expect("just created");
        change(sender, self.sim.now);
        ControlEvent::Observed(Box::new(receiver.read()))
    }

    #[allow(clippy::too_many_lines)] // One arm for each step.
    pub fn apply(&mut self, step: Step) {
        match step {
            Step::Wait(duration) => self.sim.wait(duration),
            Step::Run(duration) => self.sim.run(duration),
            Step::Jump(duration) => self.sim.now += duration,
            Step::Recover => self.recover(),
            Step::Probe => self.sim.probe(MS),
            Step::SendProbe => {
                self.sim.probe_id += 1;
                let probe_id = self.sim.probe_id;
                self.sim.stream(StreamEvent::ProbeSent {
                    probe_id,
                    sent_us: self.sim.now,
                });
            }
            Step::AnswerProbe(age) => {
                let probe_id = self.sim.probe_id.saturating_sub(age);
                self.sim.stream(StreamEvent::ProbeAnswered { probe_id });
            }
            Step::Periodic => {
                self.sim.stream(StreamEvent::PeriodicMessage {
                    received_us: self.sim.now,
                });
            }
            Step::Frame => self.sim.frame(),
            Step::FrameLate(age) => {
                let mut frame = self.sim.next_frame();
                frame.received_us = frame.received_us.saturating_sub(age);
                self.sim.present_frame(frame);
            }
            Step::Turn => {
                let (size, metrics) = if self.sim.frame_size == PORTRAIT_FRAME {
                    (LANDSCAPE_FRAME, landscape())
                } else {
                    (PORTRAIT_FRAME, portrait())
                };
                if self.sim.metrics.is_some() {
                    self.sim.metrics = Some(metrics);
                }
                self.sim.set_picture(size);
            }
            Step::FramesMissing => {
                self.sim.stream(StreamEvent::FramesMissing);
            }
            Step::Pipeline(health) => self.sim.pipeline(health),
            Step::TransportClosed => {
                self.sim.stream(StreamEvent::TransportClosed);
            }
            Step::Fatal => {
                self.sim.stream(StreamEvent::Fatal);
            }
            Step::Sender { proof } => self
                .sim
                .connect_sender(proof.then(SameDeviceProof::for_test)),
            Step::ReceiverStopped => {
                self.sim.stream(StreamEvent::Stopped);
            }
            Step::Area(width) => {
                let new = width.map(|width| area(f64::from(width), 1_200.0));
                self.sim.ui(UiEvent::AreaChanged(new));
            }
            Step::Dpi(value) => {
                self.sim.ui(UiEvent::DpiChanged(dpi(value)));
            }
            Step::Present(age) => {
                let requests = self.sim.log.iter().rev().filter_map(|(_, e)| match e {
                    Effect::PresentGeometry(request) => Some(*request),
                    _ => None,
                });
                let request = requests.take(age + 1).last();
                if let Some(request) = request {
                    self.sim.send(acknowledgement(&request));
                }
            }
            Step::Stop => {
                self.sim.user(UserEvent::Stop);
            }
            Step::Start { control } => {
                if self.sim.state.session_inputs().is_none() {
                    self.sim.session += 1;
                    let session_id = self.sim.session;
                    let control = control.then(target);
                    self.sim.send(Event::Start {
                        session_id,
                        control,
                        retry_seed: 0x4D42_0B35,
                    });
                }
            }
            Step::Select { other } => {
                let target = if other { other_target() } else { target() };
                self.sim.user(UserEvent::SelectControl(target));
            }
            Step::Retry => {
                self.sim.user(UserEvent::RetryControl);
            }
            Step::Reauthorize => {
                self.sim.user(UserEvent::Reauthorized);
            }
            Step::Confirm => self.sim.confirm(),
            Step::Attempt(subsystem) => {
                if self.sim.state.needed_attempt(subsystem).is_some() {
                    self.sim.attempt(subsystem);
                }
            }
            Step::Connected => self.sim.connected(),
            Step::ConnectFailed(kind) => {
                self.sim.control(connect_failed(kind));
            }
            Step::Report(kind) => {
                let event = self.read(|sender, now| {
                    sender.send(kind, now);
                });
                self.sim.control(event);
            }
            Step::LoseEvents => {
                let event = self.read(|sender, _| {
                    sender.report_lost(2);
                });
                self.sim.control(event);
            }
            Step::CloseChannel => {
                let ControlEvent::Observed(mut snapshot) = self.read(|_, _| {}) else {
                    return;
                };
                snapshot.closed = true;
                self.sim.control(ControlEvent::Observed(snapshot));
            }
            Step::AnswerState(result) => {
                if let Some(request_id) = self.last(|e| match e {
                    Effect::ReadState { request_id, .. } => Some(*request_id),
                    _ => None,
                }) {
                    let result = result.map(|()| Box::new(self.sim.state_reading()));
                    let began_us = self.sim.state_request_us();
                    let event = ControlEvent::StateRead {
                        request_id,
                        began_us,
                        result: result.map_err(Into::into),
                    };
                    self.sim.control(event);
                }
            }
            Step::AnswerGeometry => {
                if let Some(request_id) = self.last(|e| match e {
                    Effect::ReadGeometry { request_id, .. } => Some(*request_id),
                    _ => None,
                }) {
                    let reading = self.sim.geometry_reading();
                    self.sim.control(ControlEvent::GeometryRead {
                        request_id,
                        reading,
                    });
                }
            }
            Step::AnswerRelease(result) => {
                if self.sim.releases() > 0 {
                    let (epoch, id, attempt) = self.sim.release();
                    self.sim.finish_cleanup(epoch, id, attempt, result);
                }
            }
            Step::Disconnected => {
                self.sim.control(ControlEvent::Disconnected);
            }
            Step::Dispatch(kind) => self.dispatch(kind),
            Step::Finish(delivery) => {
                let sequence = self.sim.sequence;
                self.sim.finish(sequence, delivery);
            }
            Step::Fail(delivery, kind) => {
                let sequence = self.sim.sequence;
                self.sim.control(ControlEvent::CommandFinished {
                    sequence,
                    delivery,
                    error: Some(kind.into()),
                    longest_us: None,
                });
            }
            Step::InputLost => {
                let session_id = self.sim.session;
                self.sim.send(Event::InputLost { session_id });
            }
            Step::Lock(locked) => self.sim.locked = locked,
            Step::Mode(mode) => {
                let revision = self.sim.capabilities.capability_revision + 1;
                self.sim.capabilities = capabilities(mode);
                self.sim.capabilities.capability_revision = revision;
                self.sim.metrics = mode.accepts_absolute().then(portrait);
            }
            Step::Orientation(orientation) => self.sim.orientation = orientation,
            Step::Records(present) => {
                let records = present.then(|| OrientationRecords::for_test(VERSIONS, ALL_VERIFIED));
                self.sim.send(Event::RecordsChanged(records));
            }
            Step::Versions(known) => {
                self.sim
                    .send(Event::VersionsChanged(known.then_some(VERSIONS)));
            }
            Step::Automatic(bits) => {
                let bit = |n: u8| bits & (1 << n) != 0;
                self.sim.auto = Auto {
                    connect: bit(0),
                    release: bit(1),
                    read_state: bit(2),
                    read_geometry: bit(3),
                    present: bit(4),
                    disconnect: bit(5),
                    stop_receiver: bit(6),
                };
            }
            Step::Replay(index) => {
                let len = self.sim.history.len();
                if len > 0 {
                    let event = self.sim.history[index % len].clone();
                    self.sim.send(event);
                }
            }
        }
    }

    fn last(&self, find: impl Fn(&Effect) -> Option<u64>) -> Option<u64> {
        self.sim
            .log
            .iter()
            .rev()
            .find_map(|(_, effect)| find(effect))
    }

    /// Only an admitted command is dispatched, as the actor will do.
    fn dispatch(&mut self, kind: u8) {
        self.sim.wait(1);
        let (gesture_id, command) = match kind {
            0 => (None, tap()),
            1 => (None, motion()),
            2 => (Some(1), button(true)),
            3 => (Some(1), button(false)),
            4 => (None, key(true)),
            5 => (None, key(false)),
            6 => (None, scroll(None)),
            _ => (None, scroll(Some(CENTER))),
        };
        let envelope = self.sim.envelope(gesture_id, command);
        if self.sim.admit(&envelope).is_ok() {
            self.sim.sequence = envelope.sequence;
            self.sim
                .control(ControlEvent::CommandDispatched(Box::new(envelope)));
        }
    }

    /// The user, the phone and the scheduler do what they can to continue.
    pub fn recover(&mut self) {
        let sim = &mut self.sim;
        sim.auto = Auto::ALL;
        sim.locked = Some(false);
        if sim.state.session_inputs().is_none() {
            sim.session += 1;
            sim.start(Some(target()));
        }
        sim.ui(UiEvent::AreaChanged(Some(area(800.0, 1_200.0))));
        for _ in 0..2 {
            if sim.state.needed_attempt(Subsystem::Stream).is_some() {
                sim.attempt(Subsystem::Stream);
            }
            if sim.state.needed_attempt(Subsystem::Control).is_some() {
                sim.attempt(Subsystem::Control);
            }
            sim.connect_sender(Some(SameDeviceProof::for_test()));
            sim.pipeline(PipelineHealth::Healthy);
            sim.wait(1);
            sim.frame();
            sim.prove(2);
            sim.run(300 * MS);
        }
        sim.confirm();
    }
}
