//! Random disturbances between a turn of the phone and its positions (CR-67, ADR-0034), on the
//! reducer alone.
//!
//! The state hears of a turn to landscape left and of its picture at once, so the picture counts only
//! by its turn. Nothing else arrives on the screen. Then the phone makes a half turn that nobody
//! reports, at a random moment. Before and after that, windows change, values are missing, the link
//! ends, or the stream is not proven for a while. Every answer and every presentation takes time.
//!
//! G5: if anything had read the phone since the report, and the half turn came after that, no
//! position ever uses the direction that the picture does not show. G6: when the disturbances are
//! over, one more picture opens input with the right direction. `RETRY_CASES` and `RETRY_SEED`
//! change the number of cases and the seed.
//!
//! A half turn before anything has read the phone looks exactly like the turn itself. It is counted
//! and not judged (ADR-0034, limits; KI-31 and KI-33).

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
    read_us: u64,
    present_us: u64,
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
        1 => Just(Act::GainPositions),
        3 => Just(Act::HalfTurn),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    let delay = || (0..12_u64).prop_map(|steps| steps * STEP);
    let mode = select(vec![CoordinateMode::Absolute, CoordinateMode::Both]);
    let acts = vec((pause(), act()), 0..8);
    let is = prop::bool::weighted;
    (is(0.15), mode, is(0.15), delay(), delay(), acts).prop_map(
        |(starts_relative, mode, is_minimized, read_us, present_us, acts)| Case {
            starts_relative,
            mode,
            is_minimized,
            read_us,
            present_us,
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

struct World {
    sim: Sim,
    mode: CoordinateMode,
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
    control_epoch: u64,
    read_us: u64,
    present_us: u64,
    window: Window,
    direction: Orientation,
    height: f64,
    scaling: u32,
    is_minimized: bool,
    starves: bool,
    /// How much of the log the phone and the screen have seen.
    seen: usize,
    reads: Vec<(u64, u64, u64)>,
    presentations: Vec<(u64, PresentationRequest)>,
    /// When the barrier could have begun, if a window had been there.
    quiet_us: u64,
    /// The first moment after the report at which something had read the phone, or a barrier that
    /// had asked it was given up. And the half turn.
    is_read_us: Option<u64>,
    asked: bool,
    turned_us: Option<u64>,
    /// There were positions with the direction of the picture, and with the other one.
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
        let mut world = Self {
            mode: case.mode,
            sender,
            receiver,
            control_epoch: sim.control_epoch(),
            read_us: case.read_us,
            present_us: case.present_us,
            window: Window::Known,
            direction: Orientation::LandscapeLeft,
            height: 1_200.0,
            scaling: 0,
            is_minimized: case.is_minimized,
            starves: false,
            seen: 0,
            reads: Vec::new(),
            presentations: Vec::new(),
            quiet_us: 0,
            is_read_us: None,
            asked: false,
            turned_us: None,
            was_right: false,
            was_wrong: false,
            sim,
        };
        if case.is_minimized {
            world.sim.ui(UiEvent::AreaChanged(None));
        }
        (world.sim.auto.read_geometry, world.sim.auto.present) = (false, false);
        world
    }

    fn heard(&mut self) -> Event {
        Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(self.receiver.read())),
        }
    }

    /// The turn, its picture 20 ms later, and both are heard at once.
    fn turn(&mut self) {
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
        let picture = self.picture();
        self.sim.wait(5 * MS);
        self.tells();
        let mut events = vec![self.heard()];
        events.extend(picture);
        self.sim.clear();
        self.seen = 0;
        self.sim.send_batch(events);
        self.quiet_us = self.sim.now + SETTLE;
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

    /// Sets what the phone answers from now on.
    fn tells(&mut self) {
        let (metrics, orientation) = match self.window {
            Window::Known => (Some(landscape()), Some(self.direction)),
            Window::Old => (Some(portrait()), Some(Orientation::Portrait)),
            Window::Without {
                metrics,
                orientation,
            } => (
                (!metrics).then(landscape),
                (!orientation).then_some(self.direction),
            ),
        };
        (self.sim.metrics, self.sim.orientation) = (metrics, orientation);
    }

    /// From here on, the phone cannot make another turn unnoticed.
    fn is_read(&mut self) {
        self.is_read_us.get_or_insert(self.sim.now);
    }

    /// A barrier that has asked the phone begins again.
    fn begins_again(&mut self) {
        if self.asked {
            self.is_read();
        }
        self.quiet_us = self.sim.now + SETTLE;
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
                    self.begins_again();
                    self.sim.ui(UiEvent::AreaChanged(shown(self.height)));
                }
            }
            Act::Scale => {
                self.begins_again();
                self.scaling = if self.scaling == 120 { 144 } else { 120 };
                self.sim.ui(UiEvent::DpiChanged(dpi(self.scaling)));
            }
            Act::Minimize if !self.is_minimized => {
                self.is_minimized = true;
                self.begins_again();
                self.sim.ui(UiEvent::AreaChanged(None));
            }
            Act::Restore if self.is_minimized => {
                self.is_minimized = false;
                self.begins_again();
                self.sim.ui(UiEvent::AreaChanged(shown(self.height)));
            }
            Act::Minimize | Act::Restore => {}
            Act::Forget(metrics, orientation) => {
                self.window = Window::Without {
                    metrics,
                    orientation,
                };
            }
            Act::OldWindow => self.window = Window::Old,
            Act::Recover => self.window = Window::Known,
            Act::Starve => {} // See `run`.
            Act::Disconnect => self.disconnects(),
            Act::GainPositions => self.gains_positions(),
            Act::HalfTurn => {
                if self.turned_us.is_none() {
                    self.turned_us = Some(self.sim.now);
                    self.direction = Orientation::LandscapeRight;
                }
            }
        }
        self.tells();
    }

    fn disconnects(&mut self) {
        if self.sim.state.needed_attempt(Subsystem::Control).is_some() {
            return;
        }
        // A new connection starts without the report (ADR-0034), so nothing is a limit any more.
        self.is_read();
        self.sender
            .send(BackendEventKind::Disconnected, self.sim.now);
        let end = self.heard();
        self.sim.send(end);
        self.reads.clear();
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
            self.quiet_us = self.sim.now + SETTLE;
        }
    }

    fn gains_positions(&mut self) {
        let revision = self.sim.capabilities.capability_revision + 1;
        self.sim.capabilities = capabilities(self.mode);
        self.sim.capabilities.capability_revision = revision;
        let changed = BackendEventKind::CapabilitiesChanged {
            capability_revision: revision,
        };
        self.sender.send(changed, self.sim.now);
        let event = self.heard();
        self.sim.send(event);
        self.quiet_us = self.sim.now + SETTLE;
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
            if !self.starves && self.sim.now % (100 * MS) < STEP {
                self.sim.probe(0);
            }
        }
    }

    fn look_at_the_log(&mut self) {
        while let Some((at_us, effect)) = self.sim.log.get(self.seen).cloned() {
            self.seen += 1;
            match effect {
                Effect::ReadGeometry {
                    control_epoch,
                    request_id,
                    ..
                } => {
                    self.asked = true;
                    self.reads
                        .push((at_us + self.read_us, control_epoch, request_id));
                }
                Effect::PresentGeometry(request) => {
                    self.presentations.push((at_us + self.present_us, request));
                }
                // The simulation has answered at once. A check in the quiet moment does not count,
                // and one that knows no direction proves nothing.
                Effect::ReadState { .. } => {
                    let is_told = self.sim.orientation.is_some() && at_us >= self.quiet_us;
                    if is_told && !self.asked {
                        self.is_read();
                    }
                }
                _ => {}
            }
        }
    }

    fn answers(&mut self) {
        let now = self.sim.now;
        while let Some(index) = self.reads.iter().position(|(at, ..)| *at <= now) {
            let (_, control_epoch, request_id) = self.reads.remove(index);
            self.is_read();
            let reading = self.sim.geometry_reading();
            self.sim.send(Event::Control {
                session_id: self.sim.session,
                control_epoch,
                event: ControlEvent::GeometryRead {
                    request_id,
                    reading,
                },
            });
        }
        while let Some(index) = self.presentations.iter().position(|(at, _)| *at <= now) {
            let (_, request) = self.presentations.remove(index);
            self.sim.acknowledge(&request);
        }
    }

    /// G5. The picture on the screen shows landscape left.
    fn check(&mut self) -> Result<(), TestCaseError> {
        let Some(snapshot) = self.sim.state.geometry().copied() else {
            return Ok(());
        };
        if self.mode_now() == Some(CoordinateMode::Relative) {
            self.is_read(); // Input is open with this picture.
        }
        if snapshot.validity() != TransformValidity::Valid {
            return Ok(());
        }
        let is_wrong = snapshot.orientation() != Some(Orientation::LandscapeLeft);
        self.was_right |= !is_wrong;
        self.was_wrong |= is_wrong;
        if is_wrong {
            let turned_us = self.turned_us.expect("only a half turn does that");
            prop_assert!(
                self.is_read_us.is_none_or(|read_us| turned_us <= read_us),
                "turned at {turned_us}, and the phone was read at {:?}, now {}",
                self.is_read_us,
                self.sim.now
            );
        }
        Ok(())
    }

    fn mode_now(&self) -> Option<CoordinateMode> {
        Some(self.sim.capabilities.coordinate_mode)
    }
}

fn run(case: &Case, counts: &Counts) -> Result<(), TestCaseError> {
    let mut world = World::new(case);
    world.turn();
    for (pause_us, act) in &case.acts {
        world.run(*pause_us)?;
        world.connects();
        if *act == Act::Starve {
            world.starves = true;
            world.run(1_200 * MS)?;
            world.starves = false;
            world.sim.prove(2);
        }
        world.act(*act);
    }
    world.run(300 * MS)?;
    // G6.
    world.connects();
    for act in [Act::Recover, Act::Restore] {
        world.act(act);
    }
    if world.sim.capabilities.coordinate_mode == CoordinateMode::Relative {
        world.act(Act::GainPositions);
    }
    world.run(1_500 * MS)?;
    let was_open = world.sim.is_open();
    counts.count("stories", true);
    counts.count("stories with a half turn", world.turned_us.is_some());
    counts.count("positions by the turn", world.was_right);
    counts.count("half turns before anything was read", world.was_wrong);
    counts.count("stories that need another picture", !was_open);
    let picture = world.picture();
    world.sim.send_batch(picture.to_vec());
    // The new picture shows the phone as it is, so G5 has nothing more to say.
    let direction = world.direction;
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
        -50,
        case,
        |case, counts| run(&case, counts),
        &[
            ("stories", 50_000),
            ("stories with a half turn", 19_000),
            ("positions by the turn", 27_000),
            ("half turns before anything was read", 2_000),
            ("stories that need another picture", 26_000),
        ],
    );
}
