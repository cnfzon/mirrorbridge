//! A user at a window, a scripted iPhone and backend, and a judge.
//!
//! The judge keeps its own books about every submitted command. It uses only what goes
//! into the reducer and what comes out, so no rule of the queue is repeated here in the
//! same words. Everything is virtual time and never evidence about a real device.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::{BTreeMap, BTreeSet};

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, Contact, ControlCommand, CoordinateMode, Delivery,
    ErrorKind, NormalizedPoint, Phase, RelativeMotion,
};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, ControlEvent, Effect, Event, EvidenceSupport, Refusal, Subsystem,
    UiEvent, UserEvent, FRESH_FRAME_US, MAX_QUEUED, MAX_QUEUED_BYTES,
};
use proptest::prelude::*;
use proptest::sample::select;

use crate::stream_model::Model;
use crate::support::{
    button, dpi, other_target, tap, target, Moment, Sim, BOTH, CENTER, E1_ON_REQUEST, E2, MS,
    NO_EVIDENCE,
};

pub const RATES: [u16; 9] = [1, 7, 30, 60, 90, 119, 120, 121, 1_000];
pub const RECEIVERS: [EvidenceSupport; 4] = [E1_ON_REQUEST, BOTH, E2, NO_EVIDENCE];
/// Left Shift, left Control and two letters.
const USAGES: [u16; 4] = [0xE1, 0xE0, 4, 5];
const POINTER_GESTURES: u64 = 1_000;
const TOUCH_GESTURES: u64 = 2_000_000;

// --- Input --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Tap,
    Free(i32, i32),
    Drag(i32, i32),
    Press(bool),
    /// Which key, and whether it goes down.
    Key(u8, bool),
    /// Horizontal, vertical, and which position.
    Wheel(i32, i32, u8),
    /// Finger, phase, position.
    Touch(u8, Phase, u8),
    Text(u16),
    CancelDrag,
    CancelTouch,
    ReleaseAll,
}

/// What is wrong with a submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Odd {
    Fine,
    /// The caller allows only this much time.
    Short(u64),
    /// It was created this long ago.
    Old(u64),
    FromTheFuture,
    Geometry,
    Revision,
    Control,
    Session,
    Stream,
    Numbered,
    /// The number of an earlier command.
    Repeated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Lock,
    LoseAuthorization,
    /// New abilities, and perhaps another rate.
    Revise(u8),
    Dpi(u32),
    Cut,
    Close,
    /// The event loop hangs.
    Stall(u64),
    Restart,
    Disconnect,
    Select,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Submit(What, Odd),
    /// The same command several times, this far apart.
    Burst(What, u8, u64),
    /// A whole drag, because random steps rarely make one. With one, two or no finger,
    /// and this many movements this far apart.
    Stroke {
        fingers: u8,
        moves: u8,
        gap: u64,
        end: Odd,
    },
    /// A command while a key is held.
    Chord(u8, What),
    Wait(u64),
    /// How long an answer to a probe takes. `None`: it is lost.
    Latency(Option<u64>),
    /// How long the backend needs for a command. `None`: until `Finish`.
    Backend(Option<u64>),
    Finish(Delivery),
    Fault(Fault),
    Recover,
}

fn counts() -> impl Strategy<Value = i32> {
    prop_oneof![
        12 => -300..300_i32,
        1 => select(vec![i32::MAX, i32::MIN, i32::MAX - 1, 0]),
    ]
}

fn phase() -> impl Strategy<Value = Phase> {
    prop_oneof![
        3 => Just(Phase::Down),
        8 => Just(Phase::Move),
        3 => Just(Phase::Up),
        1 => Just(Phase::Cancel),
    ]
}

/// Weights of the inputs. A property looks harder at what it is about.
#[derive(Debug, Clone, Copy)]
pub struct Focus {
    pub taps: u32,
    pub free: u32,
    pub drags: u32,
    pub keys: u32,
    pub wheels: u32,
    pub touches: u32,
    pub texts: u32,
    pub odd: u32,
    /// These are long, so they weigh an eighth of the others.
    pub bursts: u32,
    pub faults: u32,
    pub probes: u32,
    pub slow_backend: u32,
}

impl Focus {
    pub const ALL: Self = Self {
        taps: 4,
        free: 4,
        drags: 4,
        keys: 3,
        wheels: 3,
        touches: 4,
        texts: 1,
        odd: 2,
        bursts: 1,
        faults: 1,
        probes: 2,
        slow_backend: 1,
    };
}

pub fn what(focus: Focus) -> impl Strategy<Value = What> {
    let drag = prop_oneof![
        3 => Just(What::Press(true)),
        5 => (counts(), counts()).prop_map(|(x, y)| What::Drag(x, y)),
        3 => Just(What::Press(false)),
        1 => Just(What::CancelDrag),
    ];
    let touch = prop_oneof![
        12 => (0..2_u8, phase(), 0..100_u8).prop_map(|(f, p, x)| What::Touch(f, p, x)),
        1 => Just(What::CancelTouch),
    ];
    prop_oneof![
        focus.taps => Just(What::Tap),
        focus.free => (counts(), counts()).prop_map(|(x, y)| What::Free(x, y)),
        focus.drags => drag,
        focus.keys => (0..4_u8, any::<bool>()).prop_map(|(k, d)| What::Key(k, d)),
        focus.wheels => (-3..4_i32, -3..4_i32, 0..3_u8).prop_map(|(h, v, at)| What::Wheel(h, v, at)),
        focus.touches => touch,
        focus.texts => (0..40_000_u16).prop_map(What::Text),
        1 => Just(What::ReleaseAll),
    ]
}

fn odd() -> impl Strategy<Value = Odd> {
    prop_oneof![
        3 => (0..60 * MS).prop_map(Odd::Short),
        3 => (0..250 * MS).prop_map(Odd::Old),
        1 => select(vec![
            Odd::FromTheFuture,
            Odd::Geometry,
            Odd::Revision,
            Odd::Control,
            Odd::Session,
            Odd::Stream,
            Odd::Numbered,
            Odd::Repeated,
        ]),
    ]
}

fn duration() -> impl Strategy<Value = u64> {
    prop_oneof![
        8 => 0..12 * MS,
        3 => 0..60 * MS,
        1 => select(vec![0, 1, 8_333, 8_334, 50 * MS, 200 * MS, 250 * MS, 500 * MS]),
        1 => 0..600 * MS,
    ]
}

fn fault() -> impl Strategy<Value = Fault> {
    prop_oneof![
        Just(Fault::Lock),
        Just(Fault::LoseAuthorization),
        (0..9_u8).prop_map(Fault::Revise),
        select(vec![96, 120, 144, 192]).prop_map(Fault::Dpi),
        Just(Fault::Cut),
        Just(Fault::Close),
        (0..1_500 * MS).prop_map(Fault::Stall),
        Just(Fault::Restart),
        Just(Fault::Disconnect),
        Just(Fault::Select),
    ]
}

fn stroke(fingers: std::ops::Range<u8>) -> impl Strategy<Value = Step> {
    let gap = prop_oneof![4 => 0..10 * MS, 1 => 0..60 * MS];
    let end = prop_oneof![6 => Just(Odd::Fine), 1 => odd()];
    (fingers, 0..4_u8, gap, end).prop_map(|(fingers, moves, gap, end)| Step::Stroke {
        fingers,
        moves,
        gap,
        end,
    })
}

pub fn step(focus: Focus) -> impl Strategy<Value = Step> {
    let delivery = prop_oneof![
        8 => Just(Delivery::BackendAcknowledged),
        2 => Just(Delivery::Submitted),
        2 => Just(Delivery::NotSent),
        1 => Just(Delivery::Unknown),
    ];
    let latency = prop_oneof![
        4 => (0..100 * MS).prop_map(Some),
        2 => (100 * MS..260 * MS).prop_map(Some),
        1 => Just(None),
    ];
    let backend = prop_oneof![
        5 => (0..4 * MS).prop_map(Some),
        focus.slow_backend => (4 * MS..80 * MS).prop_map(Some),
        focus.slow_backend => Just(None),
    ];
    prop_oneof![
        192 => what(focus).prop_map(|what| Step::Submit(what, Odd::Fine)),
        8 * focus.odd => (what(focus), odd()).prop_map(|(what, odd)| Step::Submit(what, odd)),
        8 * focus.drags => stroke(0..1),
        8 * focus.touches => stroke(1..3),
        8 * focus.keys => (0..4_u8, what(focus)).prop_map(|(key, what)| Step::Chord(key, what)),
        focus.bursts => (what(focus), 2..80_u8, select(vec![0, 1, 200, MS]))
            .prop_map(|(what, count, gap)| Step::Burst(what, count, gap)),
        112 => duration().prop_map(Step::Wait),
        8 * focus.probes => latency.prop_map(Step::Latency),
        16 => backend.prop_map(Step::Backend),
        24 => delivery.prop_map(Step::Finish),
        8 * focus.faults => fault().prop_map(Step::Fault),
        16 * focus.faults => Just(Step::Recover),
    ]
}

// --- The books ----------------------------------------------------------------------

/// Something that stays pressed: a button, a finger of a gesture, or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Button(u64),
    Finger(u64, u8),
    Key(u16),
}

impl Part {
    fn is_of(self, gesture: Option<u64>) -> bool {
        match self {
            Self::Button(id) | Self::Finger(id, _) => Some(id) == gesture,
            Self::Key(_) => false,
        }
    }
}

/// What a command does to a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Acts {
    Starts(Part),
    Moves(Part),
    Ends(Part),
    Cancels(u64),
    Nothing,
}

fn acts(envelope: &CommandEnvelope) -> Acts {
    match (&envelope.command, envelope.gesture_id) {
        (ControlCommand::PointerButton { pressed, .. }, Some(id)) => {
            if *pressed {
                Acts::Starts(Part::Button(id))
            } else {
                Acts::Ends(Part::Button(id))
            }
        }
        (ControlCommand::MoveRelative { .. }, Some(id)) => Acts::Moves(Part::Button(id)),
        (
            ControlCommand::Touch {
                gesture_id,
                contact,
            },
            _,
        ) => {
            let part = Part::Finger(*gesture_id, contact.id);
            match contact.phase {
                Phase::Down => Acts::Starts(part),
                Phase::Move => Acts::Moves(part),
                Phase::Up | Phase::Cancel => Acts::Ends(part),
            }
        }
        (ControlCommand::Key { usage_id, pressed }, _) => {
            if *pressed {
                Acts::Starts(Part::Key(*usage_id))
            } else {
                Acts::Ends(Part::Key(*usage_id))
            }
        }
        (ControlCommand::CancelGesture { gesture_id }, _) => Acts::Cancels(*gesture_id),
        _ => Acts::Nothing,
    }
}

fn is_movement(command: &ControlCommand) -> bool {
    match command {
        ControlCommand::MoveRelative { .. } => true,
        ControlCommand::Touch { contact, .. } => contact.phase == Phase::Move,
        _ => false,
    }
}

/// Text, clipboard and pictures aside, the times of the specification, section 3.7.
fn time_to_live(command: &ControlCommand) -> u64 {
    match command {
        ControlCommand::Text { .. }
        | ControlCommand::ClipboardRead
        | ControlCommand::ClipboardWrite { .. } => 1_000 * MS,
        command if is_movement(command) => 50 * MS,
        _ => 200 * MS,
    }
}

/// The reducer could not know what the command belonged to, so it changes nothing.
fn is_foreign(refusal: Refusal) -> bool {
    matches!(
        refusal,
        Refusal::Rejected(
            ErrorKind::StaleSession | ErrorKind::InvalidSequence | ErrorKind::TransportLost
        ) | Refusal::GateClosed(_)
            | Refusal::CreatedBeforeOpening
    )
}

#[derive(Debug, Clone)]
struct Input {
    envelope: CommandEnvelope,
    /// The last moment at which it may be sent, by the rules of the specification.
    limit_us: u64,
    /// How often input had been closed before.
    closures: u32,
    /// The modifiers that the user held.
    modifiers: BTreeSet<u16>,
    outcome: Option<CommandOutcome>,
}

/// How often something interesting happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub submitted: u32,
    pub sent: u32,
    pub longest_queue: u32,
    pub refused_full: u32,
    pub evicted: u32,
    pub expired: u32,
    pub sums: u32,
    pub scroll_sums: u32,
    pub newest: u32,
    pub closed_with_waiting: u32,
    pub ends_lost: u32,
    pub ups_after_moves: u32,
    pub waited_for_probe: u32,
    pub no_evidence: u32,
    pub at_full_rate: u32,
    pub overtook: u32,
}

/// The user, the window and the judge around one session.
#[derive(Debug, Clone)]
pub struct Desk {
    pub model: Model,
    receiver: Option<Channel>,
    mode: CoordinateMode,
    pub tally: Tally,
    /// A hash of every transition, if somebody wants one.
    pub trace: Option<u64>,

    /// Which gesture the next movement or end belongs to.
    pointer: u64,
    touch: u64,
    fingers: BTreeSet<u8>,
    repeated: Option<u64>,

    /// Number of the first command in `inputs`. A long run forgets the rest.
    first_id: u64,
    inputs: Vec<Input>,
    waiting: Vec<u64>,
    /// Which command does the work of a merged one.
    merged: BTreeMap<u64, Vec<u64>>,
    held: BTreeSet<Part>,
    epoch: Option<u64>,
    closures: u32,
    running: bool,
    last_sequence: u64,
    /// Dispatches of the current connection at the current rate.
    times: Vec<u64>,
    rate: u16,
    /// The last command that starts something and was sent.
    last_start: u64,
}

struct Channel {
    identity: (u128, u64),
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
}

impl Clone for Channel {
    /// Only a desk without faults is cloned, and that has no channel yet.
    fn clone(&self) -> Self {
        unreachable!("a channel has one reader")
    }
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Channel")
    }
}

impl Desk {
    /// Input is open and nothing was submitted.
    pub fn new(mode: CoordinateMode, support: EvidenceSupport, rate: u16) -> Self {
        let mut sim = Sim::new(mode);
        sim.capabilities.max_event_rate_hz = rate;
        let mut model = Model::open(sim, support);
        model.always_static = model.frame_interval.is_none();
        model.backoff = Some(500 * MS);
        model.sim.backend_us = Some(MS);
        model.run(1);
        model.sim.clear();
        model.sim.tape = Some(Vec::new());
        // The effects that are gone were performed.
        let mut desk = Self {
            epoch: model.sim.state.control_epoch(),
            model,
            receiver: None,
            mode,
            tally: Tally::default(),
            trace: None,
            pointer: POINTER_GESTURES,
            touch: TOUCH_GESTURES,
            fingers: BTreeSet::new(),
            repeated: None,
            first_id: 1,
            inputs: Vec::new(),
            waiting: Vec::new(),
            merged: BTreeMap::new(),
            held: BTreeSet::new(),
            closures: 0,
            running: false,
            last_sequence: 0,
            times: Vec::new(),
            rate: rate.min(120),
            last_start: 0,
        };
        desk.forget_effects();
        desk
    }

    fn forget_effects(&mut self) {
        let probes = std::mem::take(&mut self.model.probes);
        self.model.clear();
        self.model.probes = probes;
    }

    fn sim(&mut self) -> &mut Sim {
        &mut self.model.sim
    }

    /// A long run keeps only what still matters.
    pub fn tidy(&mut self) {
        let keep = self.model.now.saturating_sub(2_000 * MS);
        self.model.probes.retain(|p| p.requested_us >= keep);
        self.model.sim.results.clear();
        self.model.sim.sent.clear();
        self.forget_effects();
        if self.waiting.is_empty() && self.held.is_empty() {
            self.first_id += u64::try_from(self.inputs.len()).expect("few");
            self.inputs.clear();
            self.merged.clear();
        }
        let len = self.times.len();
        self.times.drain(..len.saturating_sub(130));
    }

    // --- Steps --------------------------------------------------------------

    pub fn play(&mut self, steps: &[Step]) -> Result<(), TestCaseError> {
        for step in steps {
            self.apply(*step)?;
        }
        self.pass(0)
    }

    pub fn apply(&mut self, step: Step) -> Result<(), TestCaseError> {
        match step {
            Step::Submit(what, odd) => return self.submit(what, odd),
            Step::Burst(what, count, gap) => {
                for _ in 0..count {
                    self.submit(what, Odd::Fine)?;
                    self.pass(gap)?;
                }
            }
            Step::Stroke {
                fingers,
                moves,
                gap,
                end,
            } => self.stroke(fingers, moves, gap, end)?,
            Step::Chord(key, what) => {
                for what in [What::Key(key, true), what, What::Key(key, false)] {
                    self.submit(what, Odd::Fine)?;
                }
            }
            Step::Wait(duration) => return self.pass(duration),
            Step::Latency(latency) => {
                self.model.connected = latency.is_some();
                self.model.latency = latency.unwrap_or(MS);
            }
            Step::Backend(time) => self.sim().backend_us = time,
            Step::Finish(delivery) => {
                if let Some((_, epoch, sequence)) = self.sim().answers_at.take() {
                    let event = ControlEvent::CommandFinished { sequence, delivery };
                    self.sim().send_control(epoch, event);
                }
            }
            Step::Fault(fault) => self.fail(fault)?,
            Step::Recover => self.recover()?,
        }
        self.model.settle();
        self.judge()
    }

    fn stroke(&mut self, fingers: u8, moves: u8, gap: u64, end: Odd) -> Result<(), TestCaseError> {
        let all = |phase, x| (0..fingers).map(move |finger| What::Touch(finger, phase, x));
        let mut whats: Vec<What> = all(Phase::Down, 0).collect();
        whats.extend((fingers == 0).then_some(What::Press(true)));
        for index in 0..moves {
            whats.extend(all(Phase::Move, index + 1));
            whats.extend((fingers == 0).then_some(What::Drag(5, -3)));
        }
        whats.extend(all(Phase::Up, moves));
        whats.extend((fingers == 0).then_some(What::Press(false)));
        let last = whats.len() - 1;
        for (index, what) in whats.into_iter().enumerate() {
            let odd = if index == last { end } else { Odd::Fine };
            self.submit(what, odd)?;
            self.pass(gap)?;
        }
        Ok(())
    }

    /// Time passes. The backend and the iPhone answer at their own times.
    pub fn pass(&mut self, duration: u64) -> Result<(), TestCaseError> {
        let end = self.model.now + duration;
        while let Some((at, ..)) = self.model.sim.answers_at.filter(|a| a.0 <= end) {
            self.model.run_until(at.max(self.model.now));
            self.sim().answer_command();
            self.model.settle();
            self.judge()?;
        }
        self.model.run_until(end);
        self.judge()
    }

    fn fail(&mut self, fault: Fault) -> Result<(), TestCaseError> {
        match fault {
            Fault::Lock => self.report(BackendEventKind::DeviceLocked),
            Fault::LoseAuthorization => self.report(BackendEventKind::AuthorizationLost),
            Fault::Revise(rate) => {
                let abilities = &mut self.sim().capabilities;
                abilities.max_event_rate_hz = RATES[usize::from(rate)];
                abilities.capability_revision += 1;
                let capability_revision = abilities.capability_revision;
                self.report(BackendEventKind::CapabilitiesChanged {
                    capability_revision,
                });
            }
            Fault::Dpi(value) => {
                self.sim().ui(UiEvent::DpiChanged(dpi(value)));
            }
            Fault::Cut => self.model.cut(),
            Fault::Close => self.model.close(),
            Fault::Stall(duration) => {
                self.model.stall(duration);
                self.judge()?;
                self.pass(0)?;
            }
            Fault::Restart => {
                self.sim().user(UserEvent::Stop);
                self.model.settle();
                self.judge()?;
                if self.sim().state.session_inputs().is_none() {
                    self.sim().session += 1;
                    self.sim().start(Some(target()));
                }
            }
            Fault::Disconnect => {
                self.sim().control(ControlEvent::Disconnected);
            }
            Fault::Select => {
                self.sim().user(UserEvent::SelectControl(other_target()));
            }
        }
        Ok(())
    }

    fn report(&mut self, kind: BackendEventKind) {
        let identity = (self.sim().session, self.sim().control_epoch());
        if self.receiver.as_ref().map(|c| c.identity) != Some(identity) {
            let (sender, receiver) = backend_events(identity.0, identity.1);
            self.receiver = Some(Channel {
                identity,
                sender,
                receiver,
            });
        }
        let now = self.model.now;
        let channel = self.receiver.as_mut().expect("just created");
        channel.sender.send(kind, now);
        let snapshot = channel.receiver.read();
        self.sim().observe(snapshot);
    }

    /// The user and the phone do what they can to continue.
    pub fn recover(&mut self) -> Result<(), TestCaseError> {
        // A release waits for the running command, so a stuck one ends first (KI-19).
        self.sim().answer_command();
        self.sim().backend_us.get_or_insert(MS);
        if self.sim().state.session_inputs().is_none() {
            self.sim().session += 1;
            self.sim().start(Some(target()));
        }
        self.sim().locked = Some(false);
        self.model.repair();
        self.report(BackendEventKind::DeviceUnlocked);
        self.sim().user(UserEvent::Reauthorized);
        if self
            .sim()
            .state
            .needed_attempt(Subsystem::Control)
            .is_some()
        {
            self.sim().attempt(Subsystem::Control);
        }
        self.pass(1_200 * MS)?;
        if self.sim().has(ClosingCause::StreamStale) {
            self.pass(1_500 * MS)?; // A new stream needs more evidence.
        }
        self.sim().confirm();
        self.pass(1)
    }

    // --- Submission ---------------------------------------------------------

    fn command(&mut self, what: What) -> (Option<u64>, ControlCommand) {
        let point = |x: u8| NormalizedPoint {
            x: f64::from(x) / 128.0,
            y: 0.5,
        };
        let motion = |dx_counts, dy_counts| ControlCommand::MoveRelative {
            motion: RelativeMotion {
                dx_counts,
                dy_counts,
            },
        };
        match what {
            What::Tap => (None, tap()),
            What::Free(x, y) => (None, motion(x, y)),
            What::Drag(x, y) => (Some(self.pointer), motion(x, y)),
            What::Press(pressed) => {
                self.pointer += u64::from(pressed);
                (Some(self.pointer), button(pressed))
            }
            What::Key(which, pressed) => {
                let usage_id = USAGES[usize::from(which)];
                (None, ControlCommand::Key { usage_id, pressed })
            }
            What::Wheel(horizontal_detents, vertical_detents, place) => {
                let at = [Some(CENTER), None, Some(point(1))][usize::from(place)];
                let scroll = ControlCommand::Scroll {
                    horizontal_detents,
                    vertical_detents,
                    at,
                };
                (None, scroll)
            }
            What::Touch(id, phase, x) => {
                if phase == Phase::Down && self.fingers.is_empty() {
                    self.touch += 1;
                }
                match phase {
                    Phase::Down => self.fingers.insert(id),
                    Phase::Move => false,
                    Phase::Up | Phase::Cancel => self.fingers.remove(&id),
                };
                let contact = Contact {
                    id,
                    point: point(x),
                    phase,
                    offset_ms: 0,
                };
                let gesture_id = self.touch;
                let command = ControlCommand::Touch {
                    gesture_id,
                    contact,
                };
                (Some(gesture_id), command)
            }
            What::Text(length) => {
                let text = "x".repeat(usize::from(length));
                (None, ControlCommand::Text { text })
            }
            What::CancelDrag => {
                let gesture_id = self.pointer;
                (
                    Some(gesture_id),
                    ControlCommand::CancelGesture { gesture_id },
                )
            }
            What::CancelTouch => {
                self.fingers.clear();
                let gesture_id = self.touch;
                (
                    Some(gesture_id),
                    ControlCommand::CancelGesture { gesture_id },
                )
            }
            What::ReleaseAll => (None, ControlCommand::ReleaseAll),
        }
    }

    pub fn submit(&mut self, what: What, odd: Odd) -> Result<(), TestCaseError> {
        let (gesture_id, command) = self.command(what);
        let now = self.model.now;
        let sim = &mut self.model.sim;
        let mut envelope = CommandEnvelope {
            sequence: 0,
            deadline_us: u64::MAX,
            ..sim.envelope(gesture_id, command)
        };
        let mut stream_epoch = sim.stream_epoch();
        match odd {
            Odd::Fine | Odd::Repeated => {}
            Odd::Short(time) => envelope.deadline_us = now + time,
            Odd::Old(age) => envelope.created_us -= age,
            Odd::FromTheFuture => envelope.created_us += 1,
            Odd::Geometry => envelope.geometry_epoch -= 1,
            Odd::Revision => envelope.capability_revision += 1,
            Odd::Control => envelope.control_epoch -= 1,
            Odd::Session => envelope.session_id -= 1,
            Odd::Stream => stream_epoch -= 1,
            Odd::Numbered => envelope.sequence = self.last_sequence + 1,
        }
        let modifiers = self.modifiers();
        let first_id = self.first_id;
        let next_id = first_id + u64::try_from(self.inputs.len()).expect("few");
        let session = self.model.sim.session;
        let last = self.inputs.last();
        let same_session = last.is_some_and(|input| input.envelope.session_id == session);
        let input_id = if odd == Odd::Repeated && same_session {
            self.repeated = Some(next_id - 1);
            next_id - 1
        } else {
            let limit = envelope.created_us + time_to_live(&envelope.command);
            self.inputs.push(Input {
                limit_us: limit.min(envelope.deadline_us),
                envelope: envelope.clone(),
                closures: self.closures,
                modifiers,
                outcome: None,
            });
            next_id
        };
        self.tally.submitted += 1;
        self.sim().send(Event::Command {
            stream_epoch,
            input_id,
            envelope: Box::new(envelope),
        });
        self.model.settle();
        self.judge()
    }

    /// What the user holds, if everything that waits is sent.
    fn modifiers(&self) -> BTreeSet<u16> {
        let mut held: BTreeSet<Part> = self.held.clone();
        for id in &self.waiting {
            match acts(&self.input(*id).envelope) {
                Acts::Starts(part) => held.insert(part),
                Acts::Ends(part) => held.remove(&part),
                _ => false,
            };
        }
        modifiers(&held)
    }

    /// The last commands and what became of them, for a failure.
    pub fn history(&self) -> String {
        let skipped = self.inputs.len().saturating_sub(24);
        let numbers = self.first_id..;
        let lines = numbers.zip(&self.inputs).skip(skipped).map(|(id, input)| {
            format!(
                "{id} at {}: {:?} {:?} -> {:?}\n",
                input.envelope.created_us,
                input.envelope.command,
                acts(&input.envelope),
                input.outcome
            )
        });
        lines.collect()
    }

    // --- Judgement ----------------------------------------------------------

    fn input(&self, id: u64) -> &Input {
        let index = usize::try_from(id - self.first_id).expect("a known command");
        &self.inputs[index]
    }

    fn judge(&mut self) -> Result<(), TestCaseError> {
        let tape = self.model.sim.tape.as_mut().map(std::mem::take);
        for moment in tape.unwrap_or_default() {
            self.judge_moment(&moment)?;
        }
        let waiting = self.model.sim.state.queued();
        prop_assert!(waiting.count() <= self.waiting.len());
        Ok(())
    }

    fn judge_moment(&mut self, moment: &Moment) -> Result<(), TestCaseError> {
        if let Some(trace) = &mut self.trace {
            // FNV-1a, because the hasher of the standard library may change.
            for byte in format!("{moment:?}").bytes() {
                *trace = (*trace ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
            }
        }
        if moment.control_epoch != self.epoch {
            self.epoch = moment.control_epoch;
            self.held.clear();
            self.running = false;
            self.last_sequence = 0;
            self.times.clear();
        }
        if moment.finished {
            self.running = false;
        }
        let released = |e: &Effect| matches!(e, Effect::Release { .. });
        let releases = moment.effects.iter().any(released);
        let waited = self.waiting.clone();
        if let Some(id) = moment.submitted.filter(|id| Some(*id) != self.repeated) {
            self.waiting.push(id);
        }
        for result in &moment.results {
            self.judge_result(moment, result.input_id, result.outcome)?;
        }
        if releases {
            self.held.clear();
        }
        if moment.was_open && !moment.is_open {
            self.closures += 1;
            self.tally.closed_with_waiting += u32::from(waited.len() > 1);
            prop_assert!(self.waiting.is_empty(), "a closure ends every command");
        }
        if !moment.is_open {
            prop_assert!(self.waiting.is_empty());
        } else if !moment.was_open {
            prop_assert!(self.held.is_empty(), "input opens with a pressed part");
        }
        // P1: the number and the size of what waits.
        let bytes = |id: &u64| match &self.input(*id).envelope.command {
            ControlCommand::Text { text } => text.len(),
            _ => 0,
        };
        let size: usize = self.waiting.iter().map(bytes).sum();
        prop_assert!(self.waiting.len() <= MAX_QUEUED && size <= MAX_QUEUED_BYTES);
        let longest = u32::try_from(self.waiting.len()).expect("few");
        self.tally.longest_queue = self.tally.longest_queue.max(longest);
        // Nothing waits past its time, whoever looks.
        for id in &self.waiting {
            prop_assert!(
                moment.at_us < self.input(*id).limit_us,
                "{id} waits too long"
            );
        }
        Ok(())
    }

    fn judge_result(
        &mut self,
        moment: &Moment,
        id: u64,
        outcome: CommandOutcome,
    ) -> Result<(), TestCaseError> {
        if self.repeated == Some(id) && moment.submitted == Some(id) {
            self.repeated = None;
            let refused = CommandOutcome::NotSent(Refusal::Rejected(ErrorKind::InvalidSequence));
            prop_assert_eq!(outcome, refused, "a repetition");
            return Ok(());
        }
        // P8: one result for each command.
        let place = self.waiting.iter().position(|waiting| *waiting == id);
        prop_assert!(place.is_some(), "{} has no open result", id);
        self.waiting.remove(place.unwrap_or(0));
        let index = usize::try_from(id - self.first_id).expect("a known command");
        prop_assert!(self.inputs[index].outcome.replace(outcome).is_none());
        match outcome {
            CommandOutcome::NotSent(refusal) => self.judge_refusal(moment, id, refusal),
            CommandOutcome::MergedInto { input_id } => self.judge_merge(id, input_id),
            CommandOutcome::Dispatched(identity) => {
                let sent = moment.outgoing.as_ref();
                prop_assert_eq!(sent.map(CommandEnvelope::identity), Some(identity));
                self.judge_dispatch(moment, id, sent.expect("just compared"))
            }
        }
    }

    fn judge_refusal(
        &mut self,
        moment: &Moment,
        id: u64,
        refusal: Refusal,
    ) -> Result<(), TestCaseError> {
        let t = &mut self.tally;
        match refusal {
            Refusal::QueueFull => t.refused_full += 1,
            Refusal::Evicted => t.evicted += 1,
            Refusal::Rejected(ErrorKind::Timeout) => t.expired += 1,
            Refusal::NoRecentEvidence => t.no_evidence += 1,
            _ => {}
        }
        let input = self.input(id);
        if refusal == Refusal::Evicted {
            prop_assert!(is_movement(&input.envelope.command), "only movements go");
        }
        // P10: whatever is held on the phone and loses its end is released.
        let loses = match acts(&input.envelope) {
            Acts::Ends(part) => self.held.contains(&part),
            Acts::Cancels(gesture) => self.held.iter().any(|p| p.is_of(Some(gesture))),
            _ => false,
        };
        // An earlier end or a cancellation that still waits does its work.
        let ended = |other: &u64| match (acts(&self.input(*other).envelope), acts(&input.envelope))
        {
            (Acts::Ends(part), Acts::Ends(same)) => part == same,
            (Acts::Cancels(gesture), Acts::Ends(part)) => part.is_of(Some(gesture)),
            (Acts::Cancels(gesture), Acts::Cancels(same)) => gesture == same,
            _ => false,
        };
        let loses = loses && !self.waiting.iter().any(ended);
        if loses && !is_foreign(refusal) {
            self.tally.ends_lost += 1;
            prop_assert!(
                !moment.is_open,
                "input goes on with a part that stays pressed"
            );
        }
        Ok(())
    }

    /// P4: both commands mean the same thing, and nothing else was between them.
    fn judge_merge(&mut self, id: u64, into: u64) -> Result<(), TestCaseError> {
        let (older, newer) = (id.min(into), id.max(into));
        let a = &self.input(older).envelope;
        let b = &self.input(newer).envelope;
        prop_assert!(self.waiting.contains(&into), "the other one must go on");
        let origin = |e: &CommandEnvelope| {
            let epochs = (e.control_epoch, e.geometry_epoch, e.capability_revision);
            (e.session_id, epochs, e.gesture_id)
        };
        prop_assert_eq!(origin(a), origin(b));
        prop_assert_eq!(self.input(older).closures, self.input(newer).closures);
        let same = match (&a.command, &b.command) {
            (ControlCommand::MoveRelative { .. }, ControlCommand::MoveRelative { .. }) => {
                into == older
            }
            (
                ControlCommand::Scroll { at: first, .. },
                ControlCommand::Scroll { at: second, .. },
            ) => into == older && (first == second || self.mode == CoordinateMode::Relative),
            (
                ControlCommand::Touch { contact: first, .. },
                ControlCommand::Touch {
                    contact: second, ..
                },
            ) => {
                let moves = first.phase == Phase::Move && second.phase == Phase::Move;
                into == newer && moves && first.id == second.id
            }
            _ => false,
        };
        prop_assert!(same, "{:?} and {:?} are different", a.command, b.command);
        for between in self
            .waiting
            .iter()
            .filter(|i| (older + 1..newer).contains(i))
        {
            let other = &self.input(*between).envelope;
            let finger = matches!(other.command, ControlCommand::Touch { .. });
            let passes = finger && is_movement(&other.command) && other.gesture_id == a.gesture_id;
            // A cancellation of another gesture went before both.
            let ahead = matches!(other.command, ControlCommand::CancelGesture { .. });
            prop_assert!(passes || ahead, "{:?} is between them", other.command);
        }
        match (
            into == older,
            matches!(b.command, ControlCommand::Scroll { .. }),
        ) {
            (true, true) => self.tally.scroll_sums += 1,
            (true, false) => self.tally.sums += 1,
            (false, _) => self.tally.newest += 1,
        }
        let mut sources = self.merged.remove(&id).unwrap_or_default();
        sources.push(id);
        self.merged.entry(into).or_default().extend(sources);
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // One paragraph for each property.
    fn judge_dispatch(
        &mut self,
        moment: &Moment,
        id: u64,
        sent: &CommandEnvelope,
    ) -> Result<(), TestCaseError> {
        let now = moment.at_us;
        let mut sources = self.merged.remove(&id).unwrap_or_default();
        sources.push(id);
        sources.sort_unstable();
        let input = self.input(id).clone();
        self.tally.sent += 1;

        // P2 and P9: in time for everything that it carries, and no later deadline.
        let own_time_only = matches!(sent.command, ControlCommand::Touch { .. });
        let limits = sources.iter().map(|source| self.input(*source).limit_us);
        let limit = limits.min().filter(|_| !own_time_only);
        let limit = limit.unwrap_or(input.limit_us);
        prop_assert_eq!(sent.deadline_us, limit);
        prop_assert!(now < limit);

        // P3: nothing from before the last closure, and only current numbers.
        for source in &sources {
            prop_assert_eq!(self.input(*source).closures, self.closures);
        }
        prop_assert!(moment.is_open);
        let cancels = matches!(sent.command, ControlCommand::CancelGesture { .. });
        let numbers = |e: &CommandEnvelope| (e.geometry_epoch, e.capability_revision);
        prop_assert!(cancels || numbers(sent) == numbers(&input.envelope));
        prop_assert_eq!(sent.session_id, input.envelope.session_id);
        prop_assert_eq!(Some(sent.control_epoch), self.epoch);
        prop_assert_eq!(sent.gesture_id, input.envelope.gesture_id);

        // P5, P6 and P7: the same effect as all of its sources.
        match &sent.command {
            ControlCommand::MoveRelative { motion } => {
                let mut sum = (0_i64, 0_i64);
                for source in &sources {
                    if let ControlCommand::MoveRelative { motion } =
                        self.input(*source).envelope.command
                    {
                        sum.0 += i64::from(motion.dx_counts);
                        sum.1 += i64::from(motion.dy_counts);
                    }
                }
                let all = (i64::from(motion.dx_counts), i64::from(motion.dy_counts));
                prop_assert_eq!(all, sum);
            }
            ControlCommand::Scroll {
                horizontal_detents,
                vertical_detents,
                at,
            } => {
                let total = (i64::from(*horizontal_detents), i64::from(*vertical_detents));
                let mut sum = (0_i64, 0_i64);
                for source in &sources {
                    if let ControlCommand::Scroll {
                        horizontal_detents: h,
                        vertical_detents: v,
                        ..
                    } = self.input(*source).envelope.command
                    {
                        let (h, v) = (i64::from(h), i64::from(v));
                        prop_assert!(h * total.0 >= 0 && v * total.1 >= 0, "it turned around");
                        sum = (sum.0 + h, sum.1 + v);
                    }
                }
                prop_assert_eq!(total, sum);
                let first = &self.input(sources[0]).envelope.command;
                let same = matches!(first, ControlCommand::Scroll { at: a, .. } if a == at);
                prop_assert!(same, "the position of the first one");
            }
            command => prop_assert_eq!(command, &input.envelope.command),
        }

        // P8: one at a time, with numbers that only go up.
        prop_assert!(!self.running, "two commands at the same time");
        self.running = true;
        prop_assert!(sent.sequence > self.last_sequence);
        self.last_sequence = sent.sequence;

        self.judge_parts(id, sent)?;
        self.judge_evidence(now, sent)?;

        // P11: in every window.
        self.times.push(now);
        let rate = self.model.sim.capabilities.max_event_rate_hz.min(120);
        if rate != self.rate {
            self.rate = rate;
            self.times = vec![now];
        }
        let times = self.times.iter().rev().enumerate().skip(1).take(125);
        for (count, earlier) in times {
            let count = u64::try_from(count).expect("few");
            let least = count * 1_000_000 / u64::from(rate);
            prop_assert!(now - earlier >= least, "{count} slots in {}", now - earlier);
            self.tally.at_full_rate += u32::from(count >= 4 && now - earlier <= least + 1);
        }
        Ok(())
    }

    /// P6 and P10: what is pressed, and where the fingers are.
    fn judge_parts(&mut self, id: u64, sent: &CommandEnvelope) -> Result<(), TestCaseError> {
        let before = |other: &u64| *other < id;
        let input = self.input(id);
        let starts =
            !is_movement(&sent.command) && !matches!(acts(sent), Acts::Ends(_) | Acts::Cancels(_));
        if starts {
            prop_assert!(id > self.last_start, "the user's order");
            let held = modifiers(&self.held);
            prop_assert_eq!(&held, &input.modifiers, "the modifiers of the user");
        }
        match acts(sent) {
            Acts::Starts(part) => {
                // Its end was not already lost.
                let later = usize::try_from(id - self.first_id + 1).expect("few");
                for input in &self.inputs[later..] {
                    let Some(CommandOutcome::NotSent(refusal)) = input.outcome else {
                        continue;
                    };
                    let ends = match acts(&input.envelope) {
                        Acts::Ends(other) => other == part,
                        Acts::Cancels(gesture) => part.is_of(Some(gesture)),
                        _ => false,
                    };
                    let gone = matches!(part, Part::Key(_)); // A key can go down again.
                    prop_assert!(!ends || gone || is_foreign(refusal), "it can never end");
                }
                prop_assert!(self.held.insert(part), "{part:?} is pressed already");
            }
            Acts::Moves(part) => prop_assert!(self.held.contains(&part)),
            Acts::Ends(part) => {
                prop_assert!(self.held.remove(&part), "{part:?} is not pressed");
                self.judge_last_move(id, part, sent)?;
            }
            Acts::Cancels(gesture) => {
                let held = self.held.len();
                self.held.retain(|part| !part.is_of(Some(gesture)));
                prop_assert!(self.held.len() < held, "nothing to cancel");
            }
            Acts::Nothing => {}
        }
        let first = self.waiting.first().copied();
        if first.is_some_and(|first| before(&first)) {
            // Only an end, or a movement that belongs before one, goes first.
            prop_assert!(!starts, "{:?} was not first", sent.command);
            self.tally.overtook += 1;
        }
        if starts {
            self.last_start = id;
        }
        Ok(())
    }

    /// The last movement of a finger or button was sent before its end.
    fn judge_last_move(
        &mut self,
        id: u64,
        part: Part,
        sent: &CommandEnvelope,
    ) -> Result<(), TestCaseError> {
        if let ControlCommand::Touch { contact, .. } = &sent.command {
            if contact.phase == Phase::Cancel {
                return Ok(()); // It needs no position.
            }
        }
        let known = usize::try_from(id - self.first_id).expect("few");
        // Only since it went down. A gesture can use its number again.
        let since = self.inputs[..known].iter().rev().take_while(|input| {
            let sent = matches!(input.outcome, Some(CommandOutcome::Dispatched(_)));
            !(sent && acts(&input.envelope) == Acts::Starts(part))
        });
        let last = since.into_iter().find(|input| {
            let foreign =
                matches!(input.outcome, Some(CommandOutcome::NotSent(r)) if is_foreign(r));
            acts(&input.envelope) == Acts::Moves(part) && !foreign
        });
        if let Some(last) = last {
            let mut outcome = last.outcome;
            while let Some(CommandOutcome::MergedInto { input_id }) = outcome {
                outcome = self.input(input_id).outcome;
            }
            let arrived = matches!(outcome, Some(CommandOutcome::Dispatched(_)));
            prop_assert!(arrived, "the last movement is lost: {outcome:?}");
            self.tally.ups_after_moves += 1;
        }
        Ok(())
    }

    /// D4 of ADR-0002: a new effect needs evidence that is less than 250 ms old.
    fn judge_evidence(&mut self, now: u64, sent: &CommandEnvelope) -> Result<(), TestCaseError> {
        let starts =
            !is_movement(&sent.command) && !matches!(acts(sent), Acts::Ends(_) | Acts::Cancels(_));
        if !starts || !self.model.support.probes_on_request {
            return Ok(());
        }
        let recent = |at: Option<u64>, age| at.is_some_and(|at| now < at + age);
        let answered = self.model.probes.iter().rev().take(16).any(|probe| {
            probe.answered_us.is_some_and(|at| at <= now) && recent(probe.sent_us, 250 * MS)
        });
        let shown = self.model.frames.iter().rev().take(16).any(|frame| {
            frame.presented_us.is_some_and(|at| at <= now)
                && recent(frame.received_us, FRESH_FRAME_US)
        });
        prop_assert!(answered || shown, "an old picture");
        let first = self
            .model
            .probes
            .iter()
            .rev()
            .find(|p| p.answered_us == Some(now));
        self.tally.waited_for_probe += u32::from(first.is_some());
        Ok(())
    }
}

fn modifiers(held: &BTreeSet<Part>) -> BTreeSet<u16> {
    let usages = held.iter().filter_map(|part| match part {
        Part::Key(usage) => Some(*usage),
        _ => None,
    });
    usages
        .filter(|usage| (0xE0..=0xE7).contains(usage))
        .collect()
}
