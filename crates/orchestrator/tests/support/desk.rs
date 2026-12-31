//! A user at a window, a scripted iPhone and backend, and a judge.
//!
//! The judge keeps its own books about every submitted command. It uses only what goes
//! into the reducer and what comes out, so no rule of the queue is repeated here in the
//! same words. Everything is virtual time and never evidence about a real device.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::{BTreeMap, BTreeSet};

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, CommandIdentity, Contact, ControlCommand, CoordinateMode,
    Delivery, ErrorKind, NormalizedPoint, Phase, PointerButton, RelativeMotion,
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
    dpi, other_target, tap, target, Moment, Sim, BOTH, CENTER, E1_ON_REQUEST, E2, MS, NO_EVIDENCE,
};

pub const RATES: [u16; 9] = [1, 7, 30, 60, 90, 119, 120, 121, 1_000];
pub const RECEIVERS: [EvidenceSupport; 4] = [E1_ON_REQUEST, BOTH, E2, NO_EVIDENCE];
/// Left Shift, left Control, right Shift and two letters.
const USAGES: [u16; 5] = [0xE1, 0xE0, 0xE5, 4, 5];
const POINTER_GESTURES: u64 = 1_000;
const TOUCH_GESTURES: u64 = 2_000_000_000;
const WHOLE_GESTURES: u64 = 4_000_000_000;

// --- Input --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Tap,
    Free(i32, i32),
    Drag(i32, i32),
    /// The second button, and whether it goes down.
    Press(bool, bool),
    /// Which key, and whether it goes down.
    Key(u8, bool),
    /// Horizontal, vertical, and which position.
    Wheel(i32, i32, u8),
    /// Finger, phase, position.
    Touch(u8, Phase, u8),
    Text(u16),
    ClipboardWrite(u16),
    ClipboardRead,
    Swipe,
    LongPress,
    /// A finished gesture of this many fingers.
    MultiTouch(u8),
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
    /// A command while a key is held. The last one is for the end of the key.
    Chord(u8, What, Odd),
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

fn second() -> impl Strategy<Value = bool> {
    select(vec![false, false, false, true])
}

pub fn what(focus: Focus) -> impl Strategy<Value = What> {
    let drag = prop_oneof![
        3 => second().prop_map(|second| What::Press(second, true)),
        5 => (counts(), counts()).prop_map(|(x, y)| What::Drag(x, y)),
        3 => second().prop_map(|second| What::Press(second, false)),
        1 => Just(What::CancelDrag),
    ];
    let touch = prop_oneof![
        12 => (0..2_u8, phase(), 0..100_u8).prop_map(|(f, p, x)| What::Touch(f, p, x)),
        1 => Just(What::CancelTouch),
    ];
    // Every kind of command that is whole by itself.
    let whole = prop_oneof![
        6 => Just(What::Tap),
        1 => Just(What::Swipe),
        1 => Just(What::LongPress),
        1 => (1..5_u8).prop_map(What::MultiTouch),
    ];
    let text = prop_oneof![
        4 => (0..40_000_u16).prop_map(What::Text),
        2 => (0..40_000_u16).prop_map(What::ClipboardWrite),
        1 => Just(What::ClipboardRead),
    ];
    prop_oneof![
        focus.taps => whole,
        focus.free => (counts(), counts()).prop_map(|(x, y)| What::Free(x, y)),
        focus.drags => drag,
        focus.keys => (0..5_u8, any::<bool>()).prop_map(|(k, d)| What::Key(k, d)),
        focus.wheels => (-3..4_i32, -3..4_i32, 0..3_u8).prop_map(|(h, v, at)| What::Wheel(h, v, at)),
        focus.touches => touch,
        focus.texts => text,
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

fn end() -> impl Strategy<Value = Odd> {
    prop_oneof![6 => Just(Odd::Fine), 1 => odd()]
}

fn stroke(fingers: std::ops::Range<u8>) -> impl Strategy<Value = Step> {
    let gap = prop_oneof![4 => 0..10 * MS, 1 => 0..60 * MS];
    (fingers, 0..4_u8, gap, end()).prop_map(|(fingers, moves, gap, end)| Step::Stroke {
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
        8 * focus.keys => (0..5_u8, what(focus), end())
            .prop_map(|(key, what, end)| Step::Chord(key, what, end)),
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

/// The grace time of ADR-0004, point 3, written down again on purpose. The rules around it
/// are those of the ruling in ADR-0015.
const GRACE_US: u64 = 500 * MS;

// --- The books ----------------------------------------------------------------------

/// Something that stays pressed: a button (`true` is the second one) or a finger of a
/// gesture, or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Button(u64, bool),
    Finger(u64, u8),
    Key(u16),
}

impl Part {
    fn is_of(self, gesture: Option<u64>) -> bool {
        match self {
            Self::Button(id, _) | Self::Finger(id, _) => Some(id) == gesture,
            Self::Key(_) => false,
        }
    }

    /// What moves: every button of a pointer together, and each finger alone.
    const fn track(self) -> Self {
        match self {
            Self::Button(id, _) => Self::Button(id, false),
            other => other,
        }
    }
}

/// What a command does to a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Acts {
    Starts(Part),
    /// The track of the part.
    Moves(Part),
    Ends(Part),
    Cancels(u64),
    Nothing,
}

fn acts(envelope: &CommandEnvelope) -> Acts {
    match (&envelope.command, envelope.gesture_id) {
        (ControlCommand::PointerButton { button, pressed }, Some(id)) => {
            let part = Part::Button(id, *button != PointerButton::Primary);
            if *pressed {
                Acts::Starts(part)
            } else {
                Acts::Ends(part)
            }
        }
        (ControlCommand::MoveRelative { .. }, Some(id)) => Acts::Moves(Part::Button(id, false)),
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

/// It hits whatever is under the pointer, where earlier movements brought it.
fn is_aimed(command: &ControlCommand, mode: CoordinateMode) -> bool {
    match command {
        ControlCommand::PointerButton { pressed, .. } => *pressed,
        ControlCommand::Scroll { at, .. } => at.is_none() || mode == CoordinateMode::Relative,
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
    /// The modifiers that the user held with their fingers, whatever became of the keys.
    modifiers: BTreeSet<u16>,
    outcome: Option<CommandOutcome>,
    /// The backend proved that it did not send it.
    failed: bool,
    /// A movement that aimed it is lost.
    misses: bool,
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
    /// Commands that lost a movement that aimed them.
    pub misses: u32,
    /// Closures for the cleanup alone.
    pub cleanups: u32,
    /// Commands that wait while the user holds a modifier whose press is lost.
    pub lost_modifiers: u32,
    /// Running commands that were given up at their own limit, and after a grace time.
    pub timeouts: u32,
    pub grace_ends: u32,
    /// Running commands that ended at once, because something lost its end.
    pub urgent: u32,
}

/// Until when the running command may go on, by ADR-0004, points 1, 3 and 4.
#[derive(Debug, Clone, Copy)]
struct Limit {
    identity: CommandIdentity,
    own_us: u64,
    /// Input closes somewhere between two transitions, so its end is only known as a range.
    earliest_us: u64,
    latest_us: u64,
    is_dropped: bool,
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
    whole: u64,
    fingers: BTreeSet<u8>,
    buttons: BTreeSet<bool>,
    /// The next submission has the number of an earlier one.
    repeats: bool,
    /// The event loop also looks at the clock after each of these times.
    pub looks_every: Option<u64>,

    /// Number of the first command in `inputs`. A long run forgets the rest.
    first_id: u64,
    inputs: Vec<Input>,
    waiting: Vec<u64>,
    /// Which command does the work of a merged one.
    merged: BTreeMap<u64, Vec<u64>>,
    held: BTreeSet<Part>,
    /// The command that began what is pressed, for each track.
    began: BTreeMap<Part, u64>,
    /// The modifiers under the fingers of the user.
    modifiers: BTreeSet<u16>,
    epoch: Option<u64>,
    closures: u32,
    running: Option<u64>,
    limit: Option<Limit>,
    /// The time of the last judged transition.
    judged_us: u64,
    /// Something in this transition makes a cleanup necessary.
    needs_cleanup: bool,
    /// Something is pressed on the phone, and its end is lost in this transition. The first
    /// is the reason that the reducer sees, because it knows gestures only as a whole. The
    /// second one is certain.
    may_lose_end: bool,
    loses_end: bool,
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
            whole: WHOLE_GESTURES,
            fingers: BTreeSet::new(),
            buttons: BTreeSet::new(),
            repeats: false,
            looks_every: None,
            first_id: 1,
            inputs: Vec::new(),
            waiting: Vec::new(),
            merged: BTreeMap::new(),
            held: BTreeSet::new(),
            began: BTreeMap::new(),
            modifiers: BTreeSet::new(),
            closures: 0,
            running: None,
            limit: None,
            judged_us: 0,
            needs_cleanup: false,
            may_lose_end: false,
            loses_end: false,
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
        if self.waiting.is_empty() && self.held.is_empty() && self.running.is_none() {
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
            Step::Chord(key, what, end) => {
                self.submit(What::Key(key, true), Odd::Fine)?;
                self.submit(what, Odd::Fine)?;
                self.submit(What::Key(key, false), end)?;
            }
            Step::Wait(duration) => return self.pass(duration),
            Step::Latency(latency) => {
                self.model.connected = latency.is_some();
                self.model.latency = latency.unwrap_or(MS);
            }
            Step::Backend(time) => self.sim().backend_us = time,
            Step::Finish(delivery) => {
                if let Some((_, epoch, sequence)) = self.sim().answers_at.take() {
                    let event = ControlEvent::CommandFinished {
                        sequence,
                        delivery,
                        error: None,
                        longest_us: None,
                    };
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
        whats.extend((fingers == 0).then_some(What::Press(false, true)));
        for index in 0..moves {
            whats.extend(all(Phase::Move, index + 1));
            whats.extend((fingers == 0).then_some(What::Drag(5, -3)));
        }
        whats.extend(all(Phase::Up, moves));
        whats.extend((fingers == 0).then_some(What::Press(false, false)));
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
            self.run_until(at.max(self.model.now));
            self.sim().answer_command();
            self.model.settle();
            self.judge()?;
        }
        self.run_until(end);
        self.judge()
    }

    fn run_until(&mut self, end: u64) {
        while let Some(at) = self.looks_every.map(|every| self.model.now + every) {
            if at >= end {
                break;
            }
            self.model.run_until(at);
        }
        self.model.run_until(end);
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
            What::Press(second, pressed) => {
                self.pointer += u64::from(pressed && self.buttons.is_empty());
                if pressed {
                    self.buttons.insert(second);
                } else {
                    self.buttons.remove(&second);
                }
                let button = if second {
                    PointerButton::Secondary
                } else {
                    PointerButton::Primary
                };
                let command = ControlCommand::PointerButton { button, pressed };
                (Some(self.pointer), command)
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
            What::ClipboardWrite(length) => {
                let text = "x".repeat(usize::from(length));
                (None, ControlCommand::ClipboardWrite { text })
            }
            What::ClipboardRead => (None, ControlCommand::ClipboardRead),
            What::Swipe => {
                let swipe = ControlCommand::Swipe {
                    from: CENTER,
                    to: point(1),
                    duration_ms: 10,
                };
                (Some(self.whole_gesture()), swipe)
            }
            What::LongPress => {
                let press = ControlCommand::LongPress {
                    at: CENTER,
                    duration_ms: 10,
                };
                (Some(self.whole_gesture()), press)
            }
            What::MultiTouch(fingers) => {
                let all = |phase| {
                    (0..fingers).map(move |id| Contact {
                        id,
                        point: point(id),
                        phase,
                        offset_ms: 0,
                    })
                };
                let contacts = all(Phase::Down).chain(all(Phase::Up)).collect();
                (
                    Some(self.whole_gesture()),
                    ControlCommand::MultiTouch { contacts },
                )
            }
            What::CancelDrag => {
                self.buttons.clear();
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

    const fn whole_gesture(&mut self) -> u64 {
        self.whole += 1;
        self.whole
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
            // Never the last session: `review_properties.rs` covers that one.
            Odd::Session => envelope.session_id = !envelope.session_id,
            Odd::Stream => stream_epoch -= 1,
            Odd::Numbered => envelope.sequence = self.last_sequence + 1,
        }
        let first_id = self.first_id;
        let next_id = first_id + u64::try_from(self.inputs.len()).expect("few");
        let session = self.model.sim.session;
        let last = self.inputs.last();
        let same_session = last.is_some_and(|input| input.envelope.session_id == session);
        let input_id = if odd == Odd::Session {
            // Nobody knows this session, so the command gets no result (CR-12).
            self.repeats = true;
            next_id
        } else if odd == Odd::Repeated && same_session {
            self.repeats = true;
            next_id - 1
        } else {
            let limit = envelope.created_us + time_to_live(&envelope.command);
            self.inputs.push(Input {
                limit_us: limit.min(envelope.deadline_us),
                envelope: envelope.clone(),
                closures: self.closures,
                modifiers: self.modifiers.clone(),
                outcome: None,
                failed: false,
                misses: false,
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

    fn input_mut(&mut self, id: u64) -> &mut Input {
        let index = usize::try_from(id - self.first_id).expect("a known command");
        &mut self.inputs[index]
    }

    fn judge(&mut self) -> Result<(), TestCaseError> {
        let tape = self.model.sim.tape.as_mut().map(std::mem::take);
        for moment in tape.unwrap_or_default() {
            self.judge_moment(&moment)?;
        }
        let waiting = self.model.sim.state.queued();
        prop_assert_eq!(waiting.count(), self.waiting.len());
        Ok(())
    }

    fn judge_moment(&mut self, moment: &Moment) -> Result<(), TestCaseError> {
        if let Some(trace) = &mut self.trace {
            // FNV-1a, because the hasher of the standard library may change.
            for byte in format!("{moment:?}").bytes() {
                *trace = (*trace ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
            }
        }
        self.needs_cleanup = false;
        (self.may_lose_end, self.loses_end) = (false, false);
        let was_running = self.limit.is_some_and(|limit| !limit.is_dropped);
        let is_early = self.judge_limit(moment)?;
        if moment.control_epoch != self.epoch {
            self.epoch = moment.control_epoch;
            self.held.clear();
            self.modifiers.clear();
            self.running = None;
            self.last_sequence = 0;
            self.times.clear();
        }
        if let Some(delivery) = moment.finished {
            self.judge_delivery(moment, delivery)?;
        }
        let released = |e: &Effect| matches!(e, Effect::Release { .. });
        let releases = moment.effects.iter().any(released);
        let waited = self.waiting.clone();
        // A repetition or an unknown session gets no result.
        let submitted = moment.submitted.filter(|_| !self.repeats);
        self.repeats &= moment.submitted.is_none();
        self.waiting.extend(submitted);
        for result in &moment.results {
            prop_assert_eq!(result.input.session_id, self.model.sim.session);
            self.judge_result(moment, result.input.input_id, result.outcome)?;
        }
        if let Some(id) = submitted {
            self.note_modifier(id);
        }
        // The user cannot let go any more, so the release does not wait (ADR-0015).
        prop_assert!(!is_early || self.may_lose_end, "given up too early");
        let still_runs = self.limit.is_some_and(|limit| !limit.is_dropped);
        prop_assert!(
            !(self.loses_end && was_running && still_runs && moment.outgoing.is_none()),
            "a command delays the release"
        );
        self.tally.urgent += u32::from(is_early);
        if releases {
            self.held.clear();
        }
        if moment.was_open && !moment.is_open {
            self.closures += 1;
            // P10: no gesture is cancelled without a reason.
            let mut causes = moment.causes.iter();
            let alone = causes.all(|cause| cause == ClosingCause::ReleasePending);
            if alone && moment.routine {
                self.tally.cleanups += 1;
                prop_assert!(self.needs_cleanup, "a cleanup without a reason");
            }
            self.tally.closed_with_waiting += u32::from(waited.len() > 1);
            prop_assert!(self.waiting.is_empty(), "a closure ends every command");
        }
        if !moment.is_open {
            // The window begins again with nothing pressed.
            self.modifiers.clear();
            prop_assert!(self.waiting.is_empty());
        } else if !moment.was_open {
            prop_assert!(self.held.is_empty(), "input opens with a pressed part");
        }
        // P1: the number and the size of what waits.
        let bytes = |id: &u64| match &self.input(*id).envelope.command {
            ControlCommand::Text { text } | ControlCommand::ClipboardWrite { text } => text.len(),
            ControlCommand::MultiTouch { contacts } => contacts.len() * size_of::<Contact>(),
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
        // P8: one result for each command.
        let place = self.waiting.iter().position(|waiting| *waiting == id);
        prop_assert!(place.is_some(), "{} has no open result", id);
        self.waiting.remove(place.unwrap_or(0));
        let index = usize::try_from(id - self.first_id).expect("a known command");
        prop_assert!(self.inputs[index].outcome.replace(outcome).is_none());
        match outcome {
            CommandOutcome::NotSent(refusal) => self.judge_refusal(moment, id, refusal),
            CommandOutcome::MergedInto(into) => {
                prop_assert_eq!(into.session_id, self.model.sim.session);
                self.judge_merge(id, into.input_id)
            }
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
        let input = self.input(id).clone();
        let input = &input;
        if refusal == Refusal::Evicted {
            prop_assert!(is_movement(&input.envelope.command), "only movements go");
        }
        if !is_foreign(refusal) {
            self.lose_movement(id);
        }
        // P10: whatever is held on the phone and loses its end is released.
        let (gesture, loses) = match acts(&input.envelope) {
            Acts::Ends(part) => (input.envelope.gesture_id, self.held.contains(&part)),
            Acts::Cancels(id) => {
                let held = self.held.iter().any(|part| part.is_of(Some(id)));
                (Some(id), held)
            }
            _ => (None, false),
        };
        // The reducer knows a gesture only as a whole, so this is reason enough.
        let of_held = gesture.is_some() && self.held.iter().any(|part| part.is_of(gesture));
        self.may_lose_end |= of_held && !is_foreign(refusal);
        self.needs_cleanup |= of_held && !is_foreign(refusal);
        // An earlier end or a cancellation that still waits does its work.
        let ends = |part: Part| {
            self.waiting
                .iter()
                .any(|other| match acts(&self.input(*other).envelope) {
                    Acts::Ends(same) => part == same && *other < id,
                    Acts::Cancels(gesture) => part.is_of(Some(gesture)),
                    _ => false,
                })
        };
        let ended = match acts(&input.envelope) {
            Acts::Ends(part) => ends(part),
            Acts::Cancels(id) => {
                let mut held = self.held.iter().filter(|part| part.is_of(Some(id)));
                held.all(|part| ends(*part))
            }
            _ => false,
        };
        let loses = loses && !ended;
        if loses && !is_foreign(refusal) {
            self.tally.ends_lost += 1;
            self.needs_cleanup = true;
            (self.may_lose_end, self.loses_end) = (true, true);
            if refusal == Refusal::GestureEnded {
                let lost = match acts(&input.envelope) {
                    Acts::Ends(part) => self.lost_move(id, part).is_some(),
                    _ => false,
                };
                prop_assert!(lost, "a healthy gesture is cancelled");
            }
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

        // P5: nothing hits what the user did not aim at.
        prop_assert!(!input.misses, "the movement that aimed it is lost");

        // P8: one at a time, with numbers that only go up.
        prop_assert!(self.running.is_none(), "two commands at the same time");
        self.running = Some(id);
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
            let is_modifier = matches!(acts(sent), Acts::Starts(Part::Key(0xE0..=0xE7)));
            let held = modifiers(&self.held);
            let same = held == input.modifiers;
            prop_assert!(same || is_modifier, "the modifiers of the user");
        }
        match acts(sent) {
            Acts::Starts(part) => {
                // Its end was not already lost.
                let later = usize::try_from(id - self.first_id + 1).expect("few");
                for input in &self.inputs[later..] {
                    let ends = match acts(&input.envelope) {
                        // Another press. What follows belongs to that.
                        Acts::Starts(other) if other == part => match input.outcome {
                            Some(CommandOutcome::NotSent(refusal)) if is_foreign(refusal) => false,
                            _ => break,
                        },
                        Acts::Ends(other) => other == part,
                        Acts::Cancels(gesture) => part.is_of(Some(gesture)),
                        _ => false,
                    };
                    match input.outcome {
                        _ if !ends => {}
                        Some(CommandOutcome::NotSent(refusal)) => {
                            prop_assert!(is_foreign(refusal), "it can never end: {refusal:?}");
                        }
                        _ => break, // This one will end it.
                    }
                }
                let track = part.track();
                if !self.held.iter().any(|other| other.track() == track) {
                    self.began.insert(track, id);
                }
                prop_assert!(self.held.insert(part), "{part:?} is pressed already");
            }
            Acts::Moves(track) => {
                prop_assert!(self.held.iter().any(|part| part.track() == track));
            }
            Acts::Ends(part) => {
                prop_assert!(self.held.remove(&part), "{part:?} is not pressed");
                let lost = self.lost_move(id, part);
                prop_assert!(lost.is_none(), "a movement is lost: {lost:?}");
                let moved = self.moves_before(id, part).next().is_some();
                self.tally.ups_after_moves += u32::from(moved);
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

    /// The movements that the user made with this part before command `id`, from the
    /// newest one, since what is pressed went down.
    fn moves_before(&self, id: u64, part: Part) -> impl Iterator<Item = &Input> {
        let track = part.track();
        let began = self.began.get(&track).copied().unwrap_or(id);
        (began..id)
            .rev()
            .map(|id| self.input(id))
            .filter(move |input| {
                let foreign =
                    matches!(input.outcome, Some(CommandOutcome::NotSent(r)) if is_foreign(r));
                acts(&input.envelope) == Acts::Moves(track) && !foreign
            })
    }

    /// A movement that the end `id` needs and that did not go before it. A finger needs
    /// its last position, and a pointer all of its distances.
    fn lost_move(&self, id: u64, part: Part) -> Option<Option<CommandOutcome>> {
        if let ControlCommand::Touch { contact, .. } = &self.input(id).envelope.command {
            if contact.phase == Phase::Cancel {
                return None; // It needs no position.
            }
        }
        let needed = match part {
            Part::Button(..) => usize::MAX,
            _ => 1,
        };
        let mut moves = self.moves_before(id, part).take(needed).map(|input| {
            let mut last = input;
            while let Some(CommandOutcome::MergedInto(into)) = last.outcome {
                last = self.input(into.input_id);
            }
            let arrived = matches!(last.outcome, Some(CommandOutcome::Dispatched(_)));
            (arrived && !last.failed, last.outcome)
        });
        moves.find(|(arrived, _)| !arrived).map(|(_, why)| why)
    }

    /// Movement `id` never arrives, so whatever waits behind it misses its target.
    fn lose_movement(&mut self, id: u64) {
        self.note_lost_end(id);
        let ControlCommand::MoveRelative { .. } = self.input(id).envelope.command else {
            return;
        };
        for waiting in self.waiting.clone() {
            let mode = self.mode;
            let input = self.input_mut(waiting);
            if waiting > id && is_aimed(&input.envelope.command, mode) {
                input.misses = true;
                self.tally.misses += 1;
            }
        }
    }

    /// If the end of the drag waits already, only a cleanup can end the drag.
    fn note_lost_end(&mut self, id: u64) {
        let Acts::Moves(track) = acts(&self.input(id).envelope) else {
            return;
        };
        let gesture = self.input(id).envelope.gesture_id;
        let held = self.held.iter().any(|part| part.is_of(gesture));
        let mut waiting = self
            .waiting
            .iter()
            .map(|id| acts(&self.input(*id).envelope));
        let loses = held && waiting.any(|a| matches!(a, Acts::Ends(p) if p.track() == track));
        self.needs_cleanup |= loses;
        self.may_lose_end |= loses;
    }

    /// A command is given up at its limit: never before, never twice, and never when its
    /// result is there. Returns whether it ended without a grace time, and without a reason
    /// that is known here.
    fn judge_limit(&mut self, moment: &Moment) -> Result<bool, TestCaseError> {
        let now = moment.at_us;
        let mut drops = moment.effects.iter().filter_map(|effect| match effect {
            Effect::DropCommand(identity) => Some(*identity),
            _ => None,
        });
        let dropped = drops.next();
        prop_assert!(drops.next().is_none(), "given up twice");
        let zero = [
            ClosingCause::DeviceLocked,
            ClosingCause::AuthorizationRequired,
            ClosingCause::TargetUnconfirmed,
        ];
        let zero = zero.into_iter().any(|cause| moment.causes.contains(cause));
        let mut is_early = false;
        let ends = |e: &Effect| matches!(e, Effect::StopReceiver { .. });
        let gone = moment.control_epoch != self.epoch || moment.effects.iter().any(ends);
        let lost = moment.causes.contains(ClosingCause::ControlUnavailable);
        if let Some(identity) = dropped {
            let limit = self.limit.filter(|limit| !limit.is_dropped);
            prop_assert_eq!(limit.map(|limit| limit.identity), Some(identity));
            let limit = limit.expect("just compared");
            prop_assert!(moment.finished.is_none(), "its result is there");
            let earliest = if moment.is_open {
                limit.earliest_us
            } else {
                limit.earliest_us.min(self.judged_us + GRACE_US)
            };
            is_early = !(zero || gone || lost || now >= earliest);
            self.tally.timeouts += u32::from(now >= limit.own_us);
            self.tally.grace_ends += u32::from(now < limit.own_us && now >= earliest);
            self.needs_cleanup |= !is_early;
        } else if let Some(limit) = self.limit.filter(|limit| !limit.is_dropped) {
            let may_go_on = !zero && !gone && now < limit.latest_us;
            prop_assert!(
                moment.finished.is_some() || may_go_on,
                "it goes on too long"
            );
        }
        if moment.finished.is_some() || gone {
            self.limit = None;
        }
        if let Some(limit) = &mut self.limit {
            limit.is_dropped |= dropped.is_some();
            if !moment.is_open {
                limit.earliest_us = limit.earliest_us.min(self.judged_us + GRACE_US);
                limit.latest_us = limit.latest_us.min(now + GRACE_US);
            }
        }
        if let Some(sent) = &moment.outgoing {
            let gesture_ms = match &sent.command {
                ControlCommand::Swipe { duration_ms, .. }
                | ControlCommand::LongPress { duration_ms, .. } => u64::from(*duration_ms),
                ControlCommand::MultiTouch { contacts } => {
                    let offsets = contacts.iter().map(|contact| contact.offset_ms);
                    u64::from(offsets.max().unwrap_or(0))
                }
                _ => 0,
            };
            let own_us = now + (gesture_ms + 1_500) * MS;
            self.limit = Some(Limit {
                identity: sent.identity(),
                own_us,
                earliest_us: own_us,
                latest_us: own_us,
                is_dropped: false,
            });
        }
        self.judged_us = now;
        Ok(is_early)
    }

    /// The backend says what became of the running command.
    fn judge_delivery(&mut self, moment: &Moment, delivery: Delivery) -> Result<(), TestCaseError> {
        let Some(id) = self.running.take() else {
            return Ok(()); // It belonged to an older connection.
        };
        if delivery == Delivery::Unknown {
            prop_assert!(!moment.is_open, "input goes on in doubt");
        }
        if delivery != Delivery::NotSent {
            return Ok(());
        }
        self.input_mut(id).failed = true;
        match acts(&self.input(id).envelope) {
            Acts::Nothing | Acts::Moves(_) => {}
            _ => {
                self.needs_cleanup = true;
                prop_assert!(!moment.is_open, "the books about what is pressed are wrong");
            }
        }
        self.lose_movement(id);
        Ok(())
    }

    /// The fingers of the user, whatever became of the keys. A command of another
    /// session says nothing about them.
    fn note_modifier(&mut self, id: u64) {
        let input = self.input(id);
        let refusal = match input.outcome {
            Some(CommandOutcome::NotSent(refusal)) => Some(refusal),
            _ => None,
        };
        let not_there = refusal == Some(Refusal::Rejected(ErrorKind::InvalidSequence));
        let foreign = refusal.is_some_and(is_foreign);
        match acts(&input.envelope) {
            Acts::Starts(Part::Key(usage @ 0xE0..=0xE7)) if !foreign => {
                self.tally.lost_modifiers += u32::from(refusal.is_some());
                self.modifiers.insert(usage);
            }
            Acts::Ends(Part::Key(usage)) if !foreign || not_there => {
                self.modifiers.remove(&usage);
            }
            _ => {}
        }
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
