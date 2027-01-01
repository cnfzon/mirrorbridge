//! Random disturbances between a turn of the phone and its positions (CR-67, ADR-0034), on the
//! reducer alone.
//!
//! The phone turns to landscape left, and one picture shows that. The state hears of the turn
//! together with the picture or later, so the picture counts only by its turn. Nothing else arrives on
//! the screen. At a random moment, the phone makes a half turn that nobody reports. Before and after
//! that, windows change, values are missing or old, the link ends, or the stream is not proven for a
//! while. Every answer and every presentation takes time.
//!
//! G5, as long as this picture is on the screen:
//!
//! - After **any** answer that the state waited for has said "landscape left", whatever else was wrong
//!   with it, no position uses the other direction.
//! - The picture supports one barrier with positions. If that barrier has asked the phone and ends
//!   without them, or only relative input opened, no later one gives positions.
//! - No position comes after an answer that still showed the old window 50 ms after the turn was
//!   known.
//!
//! G6: when the disturbances are over, one more picture opens input with the right direction.
//! `RETRY_CASES` and `RETRY_SEED` change the number of cases and the seed.
//!
//! A half turn before the state has heard the new direction looks exactly like the turn itself. It is
//! counted and not judged (ADR-0034, limits; KI-31 and KI-33). An answer that nobody waits for any
//! more changes nothing, as everywhere.

#[path = "support/runner.rs"]
mod runner;
mod support;

use mirrorbridge_contracts::{BackendEventKind, CoordinateMode, Orientation};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    ControlEvent, Crop, Effect, Event, Frame, PresentationRequest, StreamEvent, Subsystem,
    TransformValidity, UiEvent,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use runner::{check_in_parts, Counts};
use support::{area, capabilities, dpi, landscape, portrait, tap, Sim, LANDSCAPE_FRAME, MS};

/// The barrier waits for a quiet moment.
const SETTLE: u64 = 50 * MS;
const STEP: u64 = 5 * MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// The window has another height, or the old one again.
    Resize,
    Scale,
    Minimize,
    Restore,
    /// What the phone does not know from here on: the metrics, the direction, or both.
    Forget(bool, bool),
    /// The phone still answers as before its turn.
    OldWindow,
    /// It knows everything again.
    Recover,
    /// For a while, nothing proves the stream.
    Starve,
    Disconnect,
    /// The user drags the edge of the window for a while.
    Drag,
    /// A backend with relative input only can do positions from here on.
    GainPositions,
    /// Nobody reports it.
    HalfTurn,
}

#[derive(Debug, Clone)]
struct Case {
    starts_relative: bool,
    mode: CoordinateMode,
    is_minimized: bool,
    /// The state hears of the turn this long after its picture.
    report_us: u64,
    /// How long the answers take, and how old the direction in them is.
    read_us: u64,
    check_us: u64,
    present_us: u64,
    age_us: u64,
    acts: Vec<(u64, Act)>,
}

fn pause() -> impl Strategy<Value = u64> {
    prop_oneof![
        4 => (0..40_u64).prop_map(|steps| steps * STEP),
        1 => select(vec![1_200 * MS, 2_500 * MS]),
    ]
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        2 => Just(Act::Resize),
        1 => Just(Act::Scale),
        1 => Just(Act::Minimize),
        2 => Just(Act::Restore),
        2 => (any::<bool>(), any::<bool>()).prop_map(|(a, b)| Act::Forget(a, b)),
        1 => Just(Act::OldWindow),
        3 => Just(Act::Recover),
        1 => Just(Act::Starve),
        1 => Just(Act::Disconnect),
        1 => Just(Act::Drag),
        1 => Just(Act::GainPositions),
        3 => Just(Act::HalfTurn),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    let steps = |most: u64| (0..most).prop_map(|steps| steps * STEP);
    let report = prop_oneof![3 => Just(0), 1 => steps(140)];
    let age = prop_oneof![4 => Just(0), 1 => select(vec![1, MS, 20 * MS, 100 * MS])];
    let times = (report, steps(12), steps(40), steps(12), age);
    let mode = select(vec![CoordinateMode::Absolute, CoordinateMode::Both]);
    let acts = vec((pause(), act()), 0..8);
    let is = prop::bool::weighted;
    (is(0.15), mode, is(0.15), times, acts).prop_map(
        |(starts_relative, mode, is_minimized, times, acts)| Case {
            starts_relative,
            mode,
            is_minimized,
            report_us: times.0,
            read_us: times.1,
            check_us: times.2,
            present_us: times.3,
            age_us: times.4,
            acts,
        },
    )
}

/// What the phone answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    Known,
    Without { metrics: bool, orientation: bool },
    Old,
}

/// Something that the phone or the screen still has to answer.
enum Question {
    Barrier(u64),
    /// A check, and when it began.
    Check(u64, u64),
    Presentation(PresentationRequest),
}

struct World {
    sim: Sim,
    case: Case,
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
    control_epoch: u64,
    window: Window,
    height: f64,
    scaling: u32,
    is_minimized: bool,
    starves: bool,
    drags: bool,
    /// How much of the log the phone and the screen have seen.
    seen: usize,
    /// When each one is answered, and on which connection it was asked.
    questions: Vec<(u64, u64, Question)>,

    /// The turn, the arrival of its picture, the moment of hearing of it, and the half turn.
    turn_us: u64,
    arrived_us: u64,
    heard_us: Option<u64>,
    half_turn_us: Option<u64>,

    /// An answer said "landscape left".
    was_left: bool,
    /// An answer still showed the old window, although the turn was known for a while.
    was_old: bool,
    /// The barrier that asked the phone first after the report, or relative input that opened then.
    first_epoch: Option<u64>,
    /// The last snapshot with positions.
    valid_epoch: Option<u64>,
    was_right: bool,
    was_wrong: bool,
}

impl World {
    fn new(case: &Case) -> Self {
        let mode = if case.starts_relative {
            CoordinateMode::Relative
        } else {
            case.mode
        };
        let mut sim = Sim::active(mode);
        sim.wait(MS);
        let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
        if case.is_minimized {
            sim.ui(UiEvent::AreaChanged(None));
        }
        sim.auto.read_geometry = false;
        sim.auto.read_state = false;
        sim.auto.present = false;
        Self {
            case: case.clone(),
            sender,
            receiver,
            control_epoch: sim.control_epoch(),
            window: Window::Known,
            height: 1_200.0,
            scaling: 0,
            is_minimized: case.is_minimized,
            starves: false,
            drags: false,
            seen: 0,
            questions: Vec::new(),
            turn_us: sim.now,
            arrived_us: u64::MAX,
            heard_us: None,
            half_turn_us: None,
            was_left: false,
            was_old: false,
            first_epoch: None,
            valid_epoch: None,
            was_right: false,
            was_wrong: false,
            sim,
        }
    }

    /// Where the phone was at this time.
    fn at(&self, at_us: u64) -> Orientation {
        if at_us < self.turn_us {
            Orientation::Portrait
        } else if self.half_turn_us.is_some_and(|us| at_us >= us) {
            Orientation::LandscapeRight
        } else {
            Orientation::LandscapeLeft
        }
    }

    fn heard(&mut self) -> Event {
        Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(self.receiver.read())),
        }
    }

    /// The turn and its picture 20 ms later. The state hears of the turn at the same time or later.
    fn turn(&mut self) -> Result<(), TestCaseError> {
        self.sim.clear();
        self.sender
            .send(BackendEventKind::GeometryChanged, self.sim.now);
        self.sim.wait(20 * MS);
        let sim = &mut self.sim;
        sim.revision += 1;
        sim.frame_size = LANDSCAPE_FRAME;
        sim.crop = Crop {
            left_px: 0,
            top_px: 0,
            size: LANDSCAPE_FRAME,
        };
        self.arrived_us = sim.now;
        let mut events = self.picture().to_vec();
        self.sim.wait(5 * MS);
        if self.case.report_us == 0 {
            events.insert(0, self.hears());
            self.sim.send_batch(events);
            return Ok(());
        }
        self.sim.send_batch(events);
        self.run(self.case.report_us)?;
        let report = self.hears();
        self.sim.send(report);
        Ok(())
    }

    fn hears(&mut self) -> Event {
        self.heard_us = Some(self.sim.now);
        self.valid_epoch = None;
        self.heard()
    }

    fn picture(&mut self) -> [Event; 2] {
        let sim = &mut self.sim;
        let frame = Frame {
            received_us: sim.now,
            ..sim.next_frame()
        };
        sim.last_frame = Some(frame);
        let revision = frame.geometry_revision;
        [
            StreamEvent::GeometryRevised { revision },
            StreamEvent::FramePresented(frame),
        ]
        .map(|event| Event::Stream {
            session_id: self.sim.session,
            stream_epoch: self.sim.stream_epoch(),
            event,
        })
    }

    /// What the phone answers now. A direction can be older than the answer.
    fn values(&mut self) -> Option<u64> {
        let from_us = self.sim.now - self.case.age_us;
        let (metrics, orientation) = match self.window {
            Window::Known => (Some(landscape()), Some(self.at(from_us))),
            Window::Old => (Some(portrait()), Some(Orientation::Portrait)),
            Window::Without {
                metrics,
                orientation,
            } => (
                (!metrics).then(landscape),
                (!orientation).then(|| self.at(from_us)),
            ),
        };
        (self.sim.metrics, self.sim.orientation) = (metrics, orientation);
        let heard_us = self.heard_us.unwrap_or(u64::MAX);
        let known_us = self.arrived_us.min(heard_us).saturating_add(SETTLE);
        self.was_left |= orientation == Some(Orientation::LandscapeLeft);
        self.was_old |= orientation == Some(Orientation::Portrait) && from_us >= known_us;
        orientation.map(|_| from_us)
    }

    fn act(&mut self, act: Act) {
        let shown = |height| Some(area(800.0, height));
        match act {
            Act::Resize => {
                self.height = if self.height > 1_150.0 {
                    1_100.0
                } else {
                    1_200.0
                };
                if !self.is_minimized {
                    self.sim.ui(UiEvent::AreaChanged(shown(self.height)));
                }
            }
            Act::Scale => {
                self.scaling = if self.scaling == 120 { 144 } else { 120 };
                self.sim.ui(UiEvent::DpiChanged(dpi(self.scaling)));
            }
            Act::Minimize => {
                self.is_minimized = true;
                self.sim.ui(UiEvent::AreaChanged(None));
            }
            Act::Restore => {
                self.is_minimized = false;
                self.sim.ui(UiEvent::AreaChanged(shown(self.height)));
            }
            Act::Forget(metrics, orientation) => {
                self.window = Window::Without {
                    metrics,
                    orientation,
                };
            }
            Act::OldWindow => self.window = Window::Old,
            Act::Recover => self.window = Window::Known,
            Act::Starve | Act::Drag => {} // See `run`.
            Act::Disconnect => self.disconnects(),
            Act::GainPositions => self.gains_positions(),
            Act::HalfTurn => {
                self.half_turn_us.get_or_insert(self.sim.now);
            }
        }
    }

    fn disconnects(&mut self) {
        if self.sim.state.needed_attempt(Subsystem::Control).is_some() {
            return;
        }
        self.sender
            .send(BackendEventKind::Disconnected, self.sim.now);
        let end = self.heard();
        self.sim.send(end);
    }

    fn connects(&mut self) {
        if self.sim.state.needed_attempt(Subsystem::Control).is_none() {
            return;
        }
        self.sim.attempt(Subsystem::Control);
    }

    /// Another connection has its own channel.
    fn follow_the_connection(&mut self) {
        if self.sim.control_epoch() != self.control_epoch {
            self.control_epoch = self.sim.control_epoch();
            (self.sender, self.receiver) = backend_events(self.sim.session, self.control_epoch);
        }
    }

    fn gains_positions(&mut self) {
        let revision = self.sim.capabilities.capability_revision + 1;
        self.sim.capabilities = capabilities(self.case.mode);
        self.sim.capabilities.capability_revision = revision;
        let changed = BackendEventKind::CapabilitiesChanged {
            capability_revision: revision,
        };
        self.sender.send(changed, self.sim.now);
        let event = self.heard();
        self.sim.send(event);
    }

    /// Time passes. The phone and the screen answer.
    fn run(&mut self, duration: u64) -> Result<(), TestCaseError> {
        let end = self.sim.now + duration;
        loop {
            self.look_at_the_log();
            self.answers();
            self.look_at_the_log();
            self.follow_the_connection();
            self.check()?;
            if self.sim.now >= end {
                return Ok(());
            }
            self.sim.wait(STEP);
            if self.drags && self.sim.now % (15 * MS) < STEP {
                self.act(Act::Resize);
            }
            if !self.starves && self.sim.now % (100 * MS) < STEP {
                self.sim.probe(0);
            }
        }
    }

    fn look_at_the_log(&mut self) {
        while let Some((at_us, effect)) = self.sim.log.get(self.seen).cloned() {
            self.seen += 1;
            let epoch = self.sim.control_epoch();
            match effect {
                Effect::ReadGeometry { request_id, .. } => {
                    if self.heard_us.is_some() && self.valid_epoch.is_none() {
                        let asks = self.sim.state.geometry_epoch();
                        self.first_epoch = self.first_epoch.or(asks);
                    }
                    let question = Question::Barrier(request_id);
                    self.questions
                        .push((at_us + self.case.read_us, epoch, question));
                }
                Effect::ReadState { request_id, .. } => {
                    let question = Question::Check(request_id, at_us);
                    self.questions
                        .push((at_us + self.case.check_us, epoch, question));
                }
                Effect::PresentGeometry(request) => {
                    let question = Question::Presentation(request);
                    self.questions
                        .push((at_us + self.case.present_us, epoch, question));
                }
                _ => {}
            }
        }
    }

    fn answers(&mut self) {
        let now = self.sim.now;
        while let Some(index) = self.questions.iter().position(|(at, ..)| *at <= now) {
            let (_, control_epoch, question) = self.questions.remove(index);
            // Nobody hears the answer of a connection that has ended.
            if control_epoch != self.sim.control_epoch() {
                continue;
            }
            let (was_left, was_old) = (self.was_left, self.was_old);
            let event = match question {
                Question::Presentation(request) => {
                    self.sim.acknowledge(&request);
                    continue;
                }
                Question::Barrier(request_id) => {
                    let from_us = self.values();
                    let mut reading = self.sim.geometry_reading();
                    for reading in reading.orientations.iter_mut().flatten() {
                        reading.observed_us = from_us.unwrap_or(now);
                    }
                    ControlEvent::GeometryRead {
                        request_id,
                        reading,
                    }
                }
                Question::Check(request_id, began_us) => {
                    let from_us = self.values();
                    let mut reading = self.sim.state_reading();
                    for reading in reading.orientations.iter_mut().flatten() {
                        reading.observed_us = from_us.unwrap_or(now);
                    }
                    ControlEvent::StateRead {
                        request_id,
                        began_us,
                        result: Ok(Box::new(reading)),
                    }
                }
            };
            let stale = self.sim.state.counters().stale;
            self.sim.control(event);
            if self.sim.state.counters().stale != stale {
                // Nobody waited for it any more, so it changes nothing.
                (self.was_left, self.was_old) = (was_left, was_old);
            }
            self.look_at_the_log();
        }
    }

    /// G5. The picture on the screen shows landscape left.
    fn check(&mut self) -> Result<(), TestCaseError> {
        let Some(snapshot) = self.sim.state.geometry().copied() else {
            return Ok(());
        };
        let epoch = snapshot.geometry_epoch();
        let mode = self.sim.capabilities.coordinate_mode;
        if mode == CoordinateMode::Relative && self.heard_us.is_some() {
            self.first_epoch.get_or_insert(epoch);
        }
        if snapshot.validity() != TransformValidity::Valid || self.valid_epoch == Some(epoch) {
            return Ok(());
        }
        let is_wrong = snapshot.orientation() != Some(Orientation::LandscapeLeft);
        prop_assert!(!is_wrong || !self.was_left, "the other direction was read");
        // Before the report, and after good positions, the picture counts like any other.
        if self.heard_us.is_some() && self.valid_epoch.is_none() {
            prop_assert_eq!(self.first_epoch, Some(epoch), "one barrier");
            prop_assert!(!self.was_old, "an answer still was the old one");
            self.was_right |= !is_wrong;
            self.was_wrong |= is_wrong;
        }
        self.valid_epoch = Some(epoch);
        Ok(())
    }
}

fn run(case: &Case, counts: &Counts) -> Result<(), TestCaseError> {
    let mut world = World::new(case);
    world.turn()?;
    for (pause_us, act) in &case.acts {
        world.run(*pause_us)?;
        world.connects();
        match act {
            Act::Starve => {
                world.starves = true;
                world.run(1_200 * MS)?;
                world.starves = false;
                world.sim.prove(2);
            }
            Act::Drag => {
                world.drags = true;
                world.run(1_500 * MS)?;
                world.drags = false;
            }
            _ => {}
        }
        world.act(*act);
    }
    world.run(300 * MS)?;
    // G6.
    world.connects();
    world.case.age_us = 0;
    for act in [Act::Recover, Act::Restore] {
        world.act(act);
    }
    if world.sim.capabilities.coordinate_mode == CoordinateMode::Relative {
        world.act(Act::GainPositions);
    }
    world.run(1_500 * MS)?;
    let was_open = world.sim.is_open();
    counts.count("stories", true);
    counts.count("stories with a half turn", world.half_turn_us.is_some());
    counts.count("positions by the turn", world.was_right);
    counts.count(
        "half turns before the new direction was heard",
        world.was_wrong,
    );
    counts.count("stories that need another picture", !was_open);
    let picture = world.picture();
    world.sim.send_batch(picture.to_vec());
    // The new picture shows the phone as it is, so G5 has nothing more to say.
    let direction = world.at(world.sim.now);
    for _ in 0..200 {
        world.look_at_the_log();
        world.answers();
        world.sim.wait(STEP);
        if world.sim.now % (100 * MS) < STEP {
            world.sim.probe(0);
        }
    }
    prop_assert!(world.sim.is_open(), "{:?}", world.sim.causes());
    let snapshot = world.sim.state.geometry().expect("open");
    prop_assert_eq!(snapshot.validity(), TransformValidity::Valid);
    prop_assert_eq!(snapshot.orientation(), Some(direction));
    let input = world.sim.submit(None, tap());
    prop_assert!(world.sim.was_dispatched(input));
    Ok(())
}

#[test]
fn g5_and_g6_the_picture_of_a_turn_gives_positions_once() {
    check_in_parts(
        file!(),
        "G5 and G6",
        -75,
        case,
        |case, counts| run(&case, counts),
        &[
            ("stories", 25_000),
            ("stories with a half turn", 9_000),
            ("positions by the turn", 12_000),
            ("half turns before the new direction was heard", 700),
            ("stories that need another picture", 13_500),
        ],
    );
}
