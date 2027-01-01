//! CR-67A: a picture from before the state heard of a turn gives no positions.
//!
//! The phone turns, the backend reports it, and one picture comes. Before the state has read the new
//! direction, the phone makes a half turn that nobody reports, and it sends no picture. Both
//! landscape directions have the same size, so the picture, the report and every later reading are
//! the same as after one turn. Whoever takes the picture for the direction of the readings sends a
//! tap to the wrong end of the phone.
//!
//! ADR-0034 did that. ADR-0035 withdrew it: in every mode, input waits for a picture from after the
//! state heard of the turn. CR-67B is the second half of the finding, and the second half of this
//! file: what a time with only relative input leaves behind for the positions after it. See also
//! `mode_changes.rs`.
//!
//! The tests know the truth, which the product cannot know: the direction of the phone, and the
//! direction that the picture on the screen shows. They look at the snapshot, the gate, the result
//! of the command and what the backend received. Mock phone and virtual time only. Nothing here
//! measures where a finger lands on a real phone.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    Contact, ControlCommand, CoordinateMode, DeviceMetrics, NormalizedPoint, Orientation, Phase,
    Rotation,
};
use mirrorbridge_control::mock::{Fault, ScrollKind, TraceStep};
use mirrorbridge_coord::{PhysicalPoint, PixelSize};
use mirrorbridge_orchestrator::{
    admit, ClosingCause, CommandOutcome, Crop, Event, EvidenceSupport, Frame, OrientationRecords,
    Refusal, StreamEvent, Subsystem, UiEvent, UserEvent,
};
use rig::{Method, Rig};
use support::{
    area, button, capabilities, dpi, key, landscape, motion, portrait, scroll, second_target,
    E1_ON_REQUEST, LANDSCAPE_FRAME, MS, NO_EVIDENCE, PORTRAIT_FRAME, VERSIONS,
};
use Orientation::{LandscapeLeft, LandscapeRight, Portrait};

const S: u64 = 1_000 * MS;
const WITH_POSITIONS: [CoordinateMode; 2] = [CoordinateMode::Absolute, CoordinateMode::Both];
/// The phone answers from 1 to 60 more checks in this time. None of them proves anything.
const WAITS: [u64; 3] = [300 * MS, 4 * S, 60 * S];
/// Where the user points, from the top left corner of the picture. None of them is the center,
/// which every direction would hit.
const POINTS: [(f64, f64); 3] = [(0.9, 0.1), (0.25, 0.25), (0.1, 0.6)];

/// Every direction was tested with another rotation, so a wrong one cannot pass unnoticed.
const fn rotation(orientation: Orientation) -> Rotation {
    match orientation {
        Orientation::PortraitUpsideDown => Rotation::R180,
        LandscapeLeft => Rotation::R90,
        LandscapeRight => Rotation::R270,
        _ => Rotation::R0,
    }
}

/// Where a place of the picture is on the phone, if the picture shows this direction. Written down
/// by hand, without the product: the picture is the phone, turned clockwise.
fn on_the_phone((x, y): (f64, f64), shown: Orientation) -> NormalizedPoint {
    let (x, y) = match rotation(shown) {
        Rotation::R0 => (x, y),
        Rotation::R90 => (y, 1.0 - x),
        Rotation::R180 => (1.0 - x, 1.0 - y),
        Rotation::R270 => (1.0 - y, x),
    };
    NormalizedPoint { x, y }
}

fn window(orientation: Orientation) -> DeviceMetrics {
    let size = match orientation {
        LandscapeLeft | LandscapeRight => landscape(),
        _ => portrait(),
    };
    DeviceMetrics {
        rotation: rotation(orientation),
        ..size
    }
}

/// How the state hears of the report and of the picture, which arrived before.
#[derive(Debug, Clone, Copy)]
enum Hears {
    /// Both in one turn of its loop.
    AtOnce,
    /// The report, and so much later the picture that had arrived before the report was heard.
    ReportFirst(u64),
}

const ORDERS: [Hears; 4] = [
    Hears::AtOnce,
    Hears::ReportFirst(0),
    Hears::ReportFirst(10 * MS),
    Hears::ReportFirst(200 * MS),
];

/// What happens how much later.
#[derive(Debug, Clone, Copy)]
struct Pauses {
    /// The picture after the turn.
    picture_us: u64,
    /// The state hears of the turn so much after the picture arrived.
    heard_us: u64,
    /// The phone turns again, after the state has heard of everything. The first reading comes
    /// after 50 ms.
    turn_us: u64,
}

/// A session with open input in portrait, and the truth about its phone.
struct Scene {
    rig: Rig,
    mode: CoordinateMode,
    pauses: Pauses,
    phone: Orientation,
    shown: Orientation,
    size: PixelSize,
    revision: u64,
    /// A gesture never uses a number again.
    gesture: u64,
    /// How often the backend got other abilities.
    abilities: u64,
}

impl Scene {
    fn new(mode: CoordinateMode) -> Self {
        Self::with(mode, E1_ON_REQUEST)
    }

    fn with(mode: CoordinateMode, support: EvidenceSupport) -> Self {
        let mut rig = Rig::new(mode, |_| {});
        (rig.is_strict, rig.support) = (true, support);
        rig.send(Event::VersionsChanged(Some(VERSIONS)));
        let passed = [
            Portrait,
            Orientation::PortraitUpsideDown,
            LandscapeLeft,
            LandscapeRight,
        ];
        let records = OrientationRecords::for_test(VERSIONS, passed.map(|o| Some(rotation(o))));
        rig.send(Event::RecordsChanged(Some(records)));
        let mut scene = Self {
            rig,
            mode,
            pauses: Pauses {
                picture_us: 20 * MS,
                heard_us: 5 * MS,
                turn_us: 0,
            },
            phone: Portrait,
            shown: Portrait,
            size: PORTRAIT_FRAME,
            revision: 1,
            gesture: 0,
            abilities: 0,
        };
        scene.turns(Portrait);
        scene.rig.start();
        scene.rig.go_live();
        for _ in 0..30 {
            scene.rig.run(30 * MS);
            scene.shows_a_picture();
        }
        scene.rig.confirm();
        scene.rig.run(MS);
        assert!(scene.rig.is_open(), "{}", scene.rig.story());
        scene
    }

    /// The phone turns, and no event says so.
    fn turns(&mut self, to: Orientation) {
        self.phone = to;
        let mut stage = self.rig.stage();
        stage.orientation = Some(to);
        stage.metrics_are = Some(window(to));
    }

    /// The backend has other abilities. It reports them, if it is connected.
    fn changes_mode(&mut self, mode: CoordinateMode) {
        let mut new = capabilities(mode);
        self.abilities += 1;
        new.capability_revision += self.abilities;
        self.rig.fault(Fault::CapabilitiesChanged(Box::new(new)));
        self.rig.settle();
        self.mode = mode;
    }

    /// The phone turns, and the backend reports it.
    fn turns_and_reports(&mut self, to: Orientation) {
        self.turns(to);
        self.rig.fault(Fault::GeometryChanged(Some(window(to))));
    }

    /// A picture of the phone as it is now. It arrives now.
    fn draw(&mut self) -> Frame {
        self.shown = self.phone;
        let size = match self.phone {
            LandscapeLeft | LandscapeRight => LANDSCAPE_FRAME,
            _ => PORTRAIT_FRAME,
        };
        if self.size != size {
            self.size = size;
            self.revision += 1; // The stream sees another size, and no direction.
        }
        Frame {
            geometry_revision: self.revision,
            size,
            crop: Crop {
                left_px: 0,
                top_px: 0,
                size,
            },
            ..self.rig.next_frame()
        }
    }

    fn shows_a_picture(&mut self) {
        let frame = self.draw();
        self.rig.stream(StreamEvent::FramePresented(frame));
        self.rig.settle();
    }

    /// One turn that the backend reports, and its picture. The state hears of both only after that.
    /// Then the phone may turn again. Nobody reports that, and no picture comes.
    fn turns_once_or_twice(&mut self, first: Orientation, then: Orientation, hears: Hears) {
        self.turns_and_reports(first);
        self.rig.clock.advance_by(self.pauses.picture_us);
        let frame = self.draw();
        let presented = StreamEvent::FramePresented(frame);
        if let Hears::ReportFirst(pause_us) = hears {
            self.rig.stall(self.pauses.heard_us);
            self.rig.run(pause_us);
            self.rig.stream(presented);
            self.rig.settle();
        } else {
            self.rig.stream(presented);
            self.rig.stall(self.pauses.heard_us);
        }
        self.rig.run(self.pauses.turn_us);
        self.turns(then);
    }

    /// Every command that carries a position, for one place of the picture. The window uses the
    /// transform of the snapshot. If there is none, a broken window sends the place as it is.
    fn positions(&mut self, place: (f64, f64)) -> Vec<(Option<u64>, ControlCommand)> {
        let snapshot = self.rig.state().geometry().copied();
        let transform = snapshot.and_then(|snapshot| snapshot.transform());
        let at = transform.map_or_else(
            || NormalizedPoint {
                x: place.0,
                y: place.1,
            },
            |transform| {
                let content = transform.content();
                let point = PhysicalPoint {
                    x_px: content.left() + place.0 * content.width(),
                    y_px: content.top() + place.1 * content.height(),
                };
                transform.physical_to_device(point).expect("inside")
            },
        );
        let contact = |phase, offset_ms| Contact {
            id: 0,
            point: at,
            phase,
            offset_ms,
        };
        let first = self.gesture;
        self.gesture += 4;
        let touch = |phase| ControlCommand::Touch {
            gesture_id: first,
            contact: contact(phase, 0),
        };
        let swipe = ControlCommand::Swipe {
            from: at,
            to: at,
            duration_ms: 50,
        };
        let long_press = ControlCommand::LongPress {
            at,
            duration_ms: 50,
        };
        let multi_touch = ControlCommand::MultiTouch {
            contacts: vec![contact(Phase::Down, 0), contact(Phase::Up, 20)],
        };
        vec![
            (None, ControlCommand::Tap { at }),
            (None, scroll(Some(at))),
            (Some(first), touch(Phase::Down)),
            (Some(first), touch(Phase::Move)),
            (Some(first), touch(Phase::Up)),
            (Some(first + 1), swipe),
            (Some(first + 2), long_press),
            (Some(first + 3), multi_touch),
        ]
    }

    fn received(&self) -> usize {
        self.rig.phone().received().len()
    }

    /// No position reaches the backend, whatever the window sends.
    #[track_caller]
    fn sends_no_position(&mut self, context: &str) {
        let context = format!("{:?}, {context}", self.mode);
        for place in POINTS {
            for (gesture, command) in self.positions(place) {
                let (executions, received) = (self.rig.executions(), self.received());
                let state = self.rig.state();
                let has_transform = state.geometry().is_some_and(|g| g.transform().is_some());
                let mut envelope = self.rig.envelope(gesture, command.clone());
                envelope.sequence = u64::MAX; // The state numbers a command only when it sends it.
                let gate = admit(&state, &envelope, self.rig.now());
                let is_admitted = !matches!(gate, Err(Refusal::GateClosed(_)));
                let input = self.rig.give(gesture, command.clone());
                self.rig.run(MS);
                let outcome = self.rig.outcome(input);
                let is_sent = !matches!(
                    outcome,
                    Some(CommandOutcome::NotSent(Refusal::GateClosed(_)))
                );
                let is_executed = self.rig.executions() > executions;
                let has_arrived = self.received() > received;
                assert_eq!(
                    (
                        has_transform,
                        is_admitted,
                        is_sent,
                        is_executed,
                        has_arrived
                    ),
                    (false, false, false, false, false),
                    "{context}: transform, gate, result, execute, backend for {command:?}"
                );
            }
        }
        assert!(!self.rig.is_open(), "{context}");
        assert!(self.rig.has(ClosingCause::GeometryPending), "{context}");
    }

    /// New commands arrive where the user points, each one once, and nothing else arrives.
    #[track_caller]
    fn sends_every_position(&mut self, context: &str) {
        let context = format!("{:?}, {context}", self.mode);
        assert_eq!(self.phone, self.shown, "{context}: the test itself");
        assert!(self.rig.is_open(), "{context}");
        for place in POINTS {
            let expected = on_the_phone(place, self.shown);
            for (gesture, command) in self.positions(place) {
                let received = self.received();
                self.rig.begin(gesture, command.clone());
                self.rig.run(60 * MS); // It ends before the next one.
                let arrived = self.rig.phone().received().split_off(received);
                assert_eq!(arrived.len(), 1, "{context}: {command:?}");
                for at in places(&arrived[0].command) {
                    let is_right =
                        (at.x - expected.x).abs() < 1e-9 && (at.y - expected.y).abs() < 1e-9;
                    assert!(is_right, "{context}: {command:?} at a wrong place");
                }
            }
        }
    }

    /// Nothing was sent before the picture of the phone came. That picture opens input, and nothing
    /// that was refused before is sent then.
    #[track_caller]
    fn needs_the_next_picture(&mut self, context: &str) {
        self.sends_no_position(context);
        let received = self.received();
        self.shows_a_picture();
        self.rig.run(S);
        assert_eq!(self.received(), received, "{context}: an old command");
        self.sends_every_position(context);
    }
}

/// All the places of a command.
fn places(command: &ControlCommand) -> Vec<NormalizedPoint> {
    match command {
        ControlCommand::Tap { at } | ControlCommand::LongPress { at, .. } => vec![*at],
        ControlCommand::Swipe { from, to, .. } => vec![*from, *to],
        ControlCommand::MultiTouch { contacts } => contacts.iter().map(|c| c.point).collect(),
        ControlCommand::Touch { contact, .. } => vec![contact.point],
        ControlCommand::Scroll { at, .. } => vec![at.expect("a place")],
        other => panic!("{other:?} has no place"),
    }
}

/// The finding. The picture shows one landscape direction, and the phone has the other one. The
/// answers of the phone agree with each other, for a minute and through 60 checks, and the picture
/// is still wrong.
#[test]
fn a_half_turn_that_nobody_reports_sends_no_position() {
    for mode in WITH_POSITIONS {
        for (first, then) in [
            (LandscapeLeft, LandscapeRight),
            (LandscapeRight, LandscapeLeft),
        ] {
            for hears in ORDERS {
                for wait_us in WAITS {
                    let mut scene = Scene::new(mode);
                    let checks = scene.rig.calls(Method::Health);
                    scene.turns_once_or_twice(first, then, hears);
                    scene.rig.run(wait_us);
                    let checks = scene.rig.calls(Method::Health) - checks;
                    assert!(wait_us < 60 * S || checks >= 59, "{checks} checks");
                    let context = format!("{first:?}, {then:?}, {hears:?}, {wait_us} us");
                    scene.needs_the_next_picture(&context);
                }
            }
        }
    }
}

/// It does not depend on how long anything takes.
#[test]
fn no_pause_makes_the_old_picture_right() {
    for mode in WITH_POSITIONS {
        for (first, then) in [
            (LandscapeLeft, LandscapeRight),
            (LandscapeRight, LandscapeLeft),
        ] {
            for picture_us in [1, 60 * MS, 500 * MS] {
                for heard_us in [1, 49 * MS, 51 * MS, 400 * MS] {
                    for turn_us in [0, 25 * MS, 49 * MS] {
                        for hears in [Hears::AtOnce, Hears::ReportFirst(0)] {
                            let mut scene = Scene::new(mode);
                            scene.pauses = Pauses {
                                picture_us,
                                heard_us,
                                turn_us,
                            };
                            let context = format!("{first:?}, {hears:?}, {:?}", scene.pauses);
                            scene.turns_once_or_twice(first, then, hears);
                            scene.rig.run(S);
                            scene.needs_the_next_picture(&context);
                        }
                    }
                }
            }
        }
    }
}

/// Why the next tests keep input closed after a turn in which nothing was hidden. Everything that
/// the actor and the reducer get is the same in both stories, at the same microsecond: the report
/// with its time, the picture with its size, crop, revision and arrival, and every answer of the
/// phone, as long as none of them was read between the two turns. So no rule can open input after the one and keep it closed after the other.
#[test]
fn one_turn_and_a_hidden_half_turn_look_the_same() {
    for mode in WITH_POSITIONS {
        for last in [LandscapeLeft, LandscapeRight] {
            // The last order has an answer of the phone between the two turns.
            for hears in &ORDERS[..3] {
                let other = match last {
                    LandscapeLeft => LandscapeRight,
                    _ => LandscapeLeft,
                };
                let [one, two] = [last, other].map(|first| {
                    let mut scene = Scene::new(mode);
                    scene.turns_once_or_twice(first, last, *hears);
                    scene.rig.run(60 * S);
                    let stage = scene.rig.stage();
                    let calls = stage.calls.clone();
                    (stage.batches.clone(), stage.performed.clone(), calls)
                });
                let context = format!("{mode:?}, {last:?}, {hears:?}");
                assert!(one.0.len() > 200, "{context}: a minute of events");
                assert!(one.0 == two.0, "{context}: what the reducer hears");
                assert!(one.1 == two.1, "{context}: what it asks for");
                assert!(one.2 == two.2, "{context}: what the backend is asked");
            }
        }
    }
}

/// The price: after a single turn, the one picture that arrived before the state heard of it gives
/// no positions either. The next picture does.
#[test]
fn a_single_turn_waits_for_the_next_picture_too() {
    for mode in WITH_POSITIONS {
        for to in [LandscapeLeft, LandscapeRight] {
            for hears in ORDERS {
                for wait_us in WAITS {
                    let mut scene = Scene::new(mode);
                    scene.turns_once_or_twice(to, to, hears);
                    scene.rig.run(wait_us);
                    scene.needs_the_next_picture(&format!("{to:?}, {hears:?}, {wait_us} us"));
                }
            }
        }
    }
}

/// The other side: a picture that arrives after the state has heard of the turn opens input, with
/// and without the hidden half turn, and every command arrives at the right place.
#[test]
fn a_picture_from_after_the_report_gives_positions() {
    for mode in WITH_POSITIONS {
        for first in [LandscapeLeft, LandscapeRight] {
            for last in [LandscapeLeft, LandscapeRight] {
                for hears in ORDERS {
                    for (picture_us, wait_us) in [(1, S), (10 * MS, 300 * MS), (70 * MS, 60 * S)] {
                        let mut scene = Scene::new(mode);
                        scene.turns_once_or_twice(first, last, hears);
                        scene.rig.run(picture_us);
                        scene.shows_a_picture();
                        scene.rig.run(wait_us);
                        let context = format!("{first:?}, {last:?}, {hears:?}, {picture_us} us");
                        scene.sends_every_position(&context);
                    }
                }
            }
        }
    }
}

/// One session, six turns. Each time, input is refused until a picture of the phone comes, and then
/// new commands arrive. What was refused is never sent, also not rounds later.
#[test]
fn one_session_refuses_and_opens_again_and_again() {
    for mode in WITH_POSITIONS {
        let mut scene = Scene::new(mode);
        scene.sends_every_position("before the first turn");
        for (round, (first, last)) in [
            (LandscapeLeft, LandscapeRight),
            (Portrait, Orientation::PortraitUpsideDown),
            (LandscapeRight, LandscapeRight),
            (Portrait, Portrait),
            (LandscapeRight, LandscapeLeft),
            (Orientation::PortraitUpsideDown, Portrait),
        ]
        .into_iter()
        .enumerate()
        {
            scene.turns_once_or_twice(first, last, Hears::AtOnce);
            scene.rig.run(2 * S);
            scene.needs_the_next_picture(&format!("turn {round}"));
        }
        let taps = POINTS.len() * scene.positions(POINTS[0]).len();
        assert_eq!(scene.received(), 7 * taps, "{mode:?}: only what was sent");
    }
}

/// The barrier begins again for another reason, or control connects again, before and after the
/// phone was read. The picture on the screen does not become newer by that.
#[test]
fn a_barrier_that_begins_again_gives_no_position() {
    type Restart = fn(&mut Scene);
    let restarts: [(&str, Restart); 5] = [
        ("the window is resized", |scene| {
            let window = Some(area(800.0, 1_100.0));
            scene.rig.ui(UiEvent::AreaChanged(window));
        }),
        ("another scaling", |scene| {
            scene.rig.ui(UiEvent::DpiChanged(dpi(144)));
        }),
        ("the window was minimized", |scene| {
            scene.rig.ui(UiEvent::AreaChanged(None));
            scene.rig.run(3 * S);
            let window = Some(area(800.0, 1_200.0));
            scene.rig.ui(UiEvent::AreaChanged(window));
        }),
        ("control connects again", |scene| {
            scene.rig.fault(Fault::Disconnect);
            scene.rig.attempt(Subsystem::Control);
        }),
        ("the stream was not proven for a while", |scene| {
            scene.rig.stage().probe_latency = None;
            scene.rig.run(900 * MS);
            assert!(scene.rig.has(ClosingCause::StreamStale));
            scene.rig.stage().probe_latency = Some(20 * MS);
        }),
    ];
    for mode in WITH_POSITIONS {
        for (what, restart) in restarts {
            for at_us in [10 * MS, 52 * MS, 300 * MS, 2_500 * MS] {
                let mut scene = Scene::new(mode);
                let first = (LandscapeLeft, LandscapeRight);
                scene.turns_once_or_twice(first.0, first.1, Hears::AtOnce);
                scene.rig.run(at_us);
                restart(&mut scene);
                scene.rig.run(5 * S);
                scene.needs_the_next_picture(&format!("{what} after {at_us} us"));
            }
        }
    }
}

/// A stream that proves nothing by itself needs three pictures (`Limited`). None of them counts that
/// arrived before the state had heard of the turn, however many there were. After that, the third
/// one opens input, and not the first one that makes three.
#[test]
fn a_stream_without_evidence_needs_three_pictures_from_after_the_report() {
    for mode in WITH_POSITIONS {
        for first in [LandscapeLeft, LandscapeRight] {
            for last in [LandscapeLeft, LandscapeRight] {
                for before in 1..=5 {
                    let context = format!("{first:?}, {last:?}, {before} pictures");
                    let mut scene = Scene::with(mode, NO_EVIDENCE);
                    scene.turns_and_reports(first);
                    for _ in 0..before {
                        scene.rig.clock.advance_by(30 * MS);
                        let frame = scene.draw();
                        scene.rig.stream(StreamEvent::FramePresented(frame));
                    }
                    scene.rig.stall(5 * MS);
                    scene.turns(last);
                    scene.rig.run(80 * MS);
                    scene.sends_no_position(&context);
                    for _ in 0..2 {
                        scene.shows_a_picture();
                        scene.rig.run(30 * MS);
                        scene.sends_no_position(&context);
                    }
                    scene.shows_a_picture();
                    scene.rig.run(30 * MS);
                    let received = scene.received();
                    let tap = scene.positions(POINTS[0])[0].1.clone();
                    scene.rig.begin(None, tap);
                    let arrived = scene.rig.phone().received().split_off(received);
                    let expected = on_the_phone(POINTS[0], last);
                    let at = places(&arrived[0].command)[0];
                    assert!((at.x - expected.x).abs() < 1e-9, "{context}");
                    assert!((at.y - expected.y).abs() < 1e-9, "{context}");
                }
            }
        }
    }
}

/// Relative input has no exception there either.
#[test]
fn relative_input_without_evidence_needs_the_same_three_pictures() {
    for before in 1..=5 {
        let mut scene = Scene::with(CoordinateMode::Relative, NO_EVIDENCE);
        scene.turns_and_reports(LandscapeLeft);
        for _ in 0..before {
            scene.rig.clock.advance_by(30 * MS);
            let frame = scene.draw();
            scene.rig.stream(StreamEvent::FramePresented(frame));
        }
        scene.rig.stall(5 * MS);
        for after in 0..=3 {
            scene.rig.run(80 * MS);
            let context = format!("{before} pictures before, {after} after");
            assert_eq!(scene.rig.is_open(), after == 3, "{context}");
            scene.shows_a_picture();
        }
        scene.rig.begin(None, motion());
    }
}

/// What a closed gate still owes. The turn ends a drag and releases what is pressed, once, and the
/// user can end the session. The picture has no say in any of it.
#[test]
fn releases_and_the_end_of_the_session_need_no_picture() {
    for mode in WITH_POSITIONS {
        for does_stop in [false, true] {
            let mut scene = Scene::new(mode);
            let (gesture, down) = if mode == CoordinateMode::Both {
                (Some(1_000), button(true))
            } else {
                scene.positions(POINTS[0])[2].clone()
            };
            scene.rig.begin(gesture, down);
            scene.rig.run(20 * MS);
            assert_eq!(scene.rig.phone().pressed(), 1, "{mode:?}");
            let releases = scene.rig.calls(Method::Release);
            scene.turns_once_or_twice(LandscapeLeft, LandscapeRight, Hears::AtOnce);
            scene.rig.run(10 * MS);
            assert_eq!(scene.rig.calls(Method::Release), releases + 1, "{mode:?}");
            assert_eq!(scene.rig.phone().pressed(), 0, "{mode:?}");
            scene.rig.run(2 * S);
            assert_eq!(scene.rig.calls(Method::Release), releases + 1, "{mode:?}");
            if does_stop {
                scene.rig.user(UserEvent::Stop);
                // Far below the 2 s after which a stop ends whatever it still waits for.
                scene.rig.run(200 * MS);
                assert!(
                    !scene.rig.is_live(),
                    "{mode:?}: the stop waits for a picture"
                );
                assert_eq!(scene.rig.calls(Method::Disconnect), 1, "{mode:?}");
            } else {
                scene.needs_the_next_picture("after a drag");
            }
        }
    }
}

/// In `Both`, the gate knows one geometry for the whole backend, so relative input and keys wait for
/// the same picture. They are refused and not sent later.
#[test]
fn relative_input_of_both_waits_for_the_same_picture() {
    let mut scene = Scene::new(CoordinateMode::Both);
    scene.turns_once_or_twice(LandscapeLeft, LandscapeRight, Hears::AtOnce);
    scene.rig.run(4 * S);
    let received = scene.received();
    for (gesture, command) in [
        (None, motion()),
        (None, scroll(None)),
        (None, key(true)),
        (Some(1_000), button(true)),
    ] {
        let input = scene.rig.give(gesture, command.clone());
        scene.rig.run(50 * MS);
        let outcome = scene.rig.outcome(input);
        let is_refused = matches!(outcome, Some(CommandOutcome::NotSent(_)));
        assert!(is_refused, "{command:?} ended with {outcome:?}");
    }
    scene.shows_a_picture();
    scene.rig.run(S);
    assert_eq!(scene.received(), received, "nothing old is sent");
    scene.rig.begin(None, motion());
    assert_eq!(scene.received(), received + 1);
}

/// A backend without positions reads no direction. It waits for the same picture all the same, so that
/// nothing can depend on the mode when its abilities change. With the picture, it takes relative input,
/// and it still refuses every position.
#[test]
fn a_relative_backend_waits_and_takes_no_position() {
    for (first, last) in [
        (LandscapeLeft, LandscapeLeft),
        (LandscapeLeft, LandscapeRight),
    ] {
        let mut scene = Scene::new(CoordinateMode::Relative);
        scene.turns_once_or_twice(first, last, Hears::AtOnce);
        scene.rig.run(4 * S);
        let received = scene.received();
        for is_open in [false, true] {
            assert_eq!(scene.rig.is_open(), is_open);
            for place in POINTS {
                for (gesture, command) in scene.positions(place) {
                    if is_open && matches!(command, ControlCommand::Scroll { .. }) {
                        continue; // It ignores the place. See the next test.
                    }
                    let input = scene.rig.give(gesture, command.clone());
                    scene.rig.run(50 * MS);
                    let outcome = scene.rig.outcome(input);
                    let is_refused = matches!(outcome, Some(CommandOutcome::NotSent(_)));
                    assert!(is_refused, "{command:?} ended with {outcome:?}");
                }
            }
            if !is_open {
                let input = scene.rig.give(None, motion());
                scene.rig.run(50 * MS);
                let outcome = scene.rig.outcome(input);
                let is_refused = matches!(outcome, Some(CommandOutcome::NotSent(_)));
                assert!(is_refused, "motion ended with {outcome:?}");
                scene.shows_a_picture();
                scene.rig.run(S);
            }
        }
        assert_eq!(scene.received(), received);
        scene.rig.begin(None, motion());
        assert_eq!(scene.received(), received + 1);
    }
}

/// A wheel has no place (ADR-0010). So a scroll that carries one is sent, and the phone scrolls where
/// its pointer is. The place moves nothing.
#[test]
fn a_relative_backend_scrolls_without_the_place() {
    let mut scene = Scene::new(CoordinateMode::Relative);
    scene.turns_once_or_twice(LandscapeLeft, LandscapeRight, Hears::AtOnce);
    scene.rig.run(4 * S);
    scene.shows_a_picture();
    scene.rig.run(S);
    for (x, y) in POINTS {
        scene
            .rig
            .begin(None, scroll(Some(NormalizedPoint { x, y })));
        scene.rig.run(50 * MS);
    }
    let steps = scene
        .rig
        .phone()
        .trace()
        .into_iter()
        .map(|entry| entry.step);
    let moves =
        steps.filter(|step| matches!(step, TraceStep::Scrolled(_) | TraceStep::PointerMoved));
    let expected = vec![TraceStep::Scrolled(ScrollKind::Relative); POINTS.len()];
    assert_eq!(moves.collect::<Vec<_>>(), expected);
}

/// What happens to the picture of the first turns before the backend can do positions again.
const DISTURBANCES: [Option<Disturb>; 3] = [
    None,
    Some(|scene| {
        let window = Some(area(800.0, 1_100.0));
        scene.rig.ui(UiEvent::AreaChanged(window));
    }),
    Some(|scene| {
        scene.rig.fault(Fault::Disconnect);
        scene.rig.attempt(Subsystem::Control);
    }),
];
type Disturb = fn(&mut Scene);

/// A session had positions in landscape left. Then the backend has relative input only, and the phone
/// turns to portrait and to a landscape. The state hears of each turn so much later than its picture
/// arrived, and no other picture comes.
fn two_turns_without_positions(mode: CoordinateMode, last: Orientation, heard_us: u64) -> Scene {
    let mut scene = Scene::new(mode);
    scene.turns_once_or_twice(LandscapeLeft, LandscapeLeft, Hears::AtOnce);
    scene.rig.run(10 * MS);
    scene.shows_a_picture();
    scene.rig.run(S);
    scene.sends_every_position("the first direction");
    scene.changes_mode(CoordinateMode::Relative);
    scene.rig.run(S);
    scene.pauses.heard_us = heard_us;
    for to in [Portrait, last] {
        scene.turns_once_or_twice(to, to, Hears::AtOnce);
        scene.rig.run(3 * S);
    }
    scene
}

/// Relative input waited with the picture of a turn, and nobody read the phone. That may not cost a
/// second picture when the backend can do positions again: one picture of the phone is enough then.
/// A static screen may never send another one.
#[test]
fn a_time_without_positions_costs_no_second_picture() {
    for mode in WITH_POSITIONS {
        for last in [LandscapeLeft, LandscapeRight] {
            for heard_us in [0, 5 * MS] {
                for (number, disturb) in DISTURBANCES.iter().enumerate() {
                    let mut scene = two_turns_without_positions(mode, last, heard_us);
                    if let Some(disturb) = disturb {
                        disturb(&mut scene);
                        scene.rig.run(3 * S);
                    }
                    scene.changes_mode(mode);
                    scene.rig.run(3 * S);
                    let context = format!("{last:?}, {heard_us} us, disturbance {number}");
                    scene.needs_the_next_picture(&context);
                }
            }
        }
    }
}

/// The same, and a picture from after the last report comes while there are no positions. It answers
/// that report. After a half turn that nobody reports, the other direction has no explanation any
/// more, so the picture on the screen gives no positions.
#[test]
fn a_picture_from_a_time_without_positions_explains_no_later_turn() {
    for mode in WITH_POSITIONS {
        for (number, disturb) in DISTURBANCES.iter().enumerate() {
            for pictures in 1..=2 {
                let mut scene = two_turns_without_positions(mode, LandscapeLeft, 5 * MS);
                for _ in 0..pictures {
                    scene.shows_a_picture();
                    scene.rig.run(S);
                }
                scene.turns(LandscapeRight);
                if let Some(disturb) = disturb {
                    disturb(&mut scene);
                    scene.rig.run(3 * S);
                }
                scene.changes_mode(mode);
                scene.rig.run(3 * S);
                let context = format!("{pictures} pictures, disturbance {number}");
                scene.needs_the_next_picture(&context);
            }
        }
    }
}

/// The picture arrived in the very microsecond in which the state heard of the turn. It is not newer
/// then, also not for a backend that gets its positions later.
#[test]
fn a_picture_from_the_microsecond_of_the_report_gives_no_positions_later() {
    for mode in WITH_POSITIONS {
        for disturb in DISTURBANCES {
            let mut scene = Scene::new(CoordinateMode::Relative);
            scene.pauses.heard_us = 0;
            scene.turns_once_or_twice(LandscapeLeft, LandscapeRight, Hears::AtOnce);
            scene.rig.run(S);
            if let Some(disturb) = disturb {
                disturb(&mut scene);
                scene.rig.run(S);
            }
            scene.changes_mode(mode);
            scene.rig.run(3 * S);
            scene.needs_the_next_picture("the same microsecond");
        }
    }
}

/// A report explains another direction once, for the snapshot that follows it. Then the phone makes a
/// half turn that nobody reports, and something starts the barrier again before a check has read the
/// phone. The reading has no explanation, so the picture on the screen gives no positions.
#[test]
fn a_report_explains_only_the_next_snapshot() {
    for mode in WITH_POSITIONS {
        for during in [mode, CoordinateMode::Relative] {
            let mut scene = Scene::new(mode);
            scene.turns_once_or_twice(LandscapeLeft, LandscapeLeft, Hears::AtOnce);
            scene.rig.run(10 * MS);
            scene.shows_a_picture();
            scene.rig.run(S);
            scene.sends_every_position("the first direction");
            if during != mode {
                scene.changes_mode(during);
                scene.rig.run(S);
            }
            // The same picture again, and this time it is newer than the report.
            scene.turns_and_reports(LandscapeLeft);
            scene.rig.run(10 * MS);
            scene.shows_a_picture();
            scene.rig.run(200 * MS);
            assert!(scene.rig.is_open(), "{during:?}");

            scene.turns(LandscapeRight);
            if during == mode {
                let window = Some(area(800.0, 1_100.0));
                scene.rig.ui(UiEvent::AreaChanged(window));
            } else {
                scene.changes_mode(mode);
            }
            scene.rig.run(S);
            scene.needs_the_next_picture(&format!("{during:?} during the report"));
        }
    }
}

/// One picture from after the last report is enough for positions, also if it comes while there are
/// none and the barrier cannot use it yet: control is away, or the window has not shown it. Nobody
/// has read the phone by then, and a resting phone sends no other picture.
#[test]
fn a_picture_that_no_barrier_has_used_gives_positions_later() {
    for mode in WITH_POSITIONS {
        for last in [LandscapeLeft, LandscapeRight] {
            for is_away in [false, true] {
                let context = format!("{last:?}, control is away: {is_away}");
                let mut scene = two_turns_without_positions(mode, last, 5 * MS);
                if is_away {
                    scene.rig.fault(Fault::Disconnect);
                    scene.rig.settle();
                    scene.shows_a_picture();
                    scene.changes_mode(mode);
                    scene.rig.attempt(Subsystem::Control);
                } else {
                    scene.rig.stage().shows_geometry = false;
                    scene.shows_a_picture();
                    scene.rig.run(10 * MS);
                    scene.rig.stage().shows_geometry = true;
                    scene.changes_mode(mode);
                }
                scene.rig.run(60 * S);
                scene.sends_every_position(&context);
            }
        }
    }
}

/// A stream without evidence needs as many new pictures as ever after a time without positions, also
/// if some came during that time.
#[test]
fn a_time_without_positions_costs_a_stream_without_evidence_nothing() {
    for mode in WITH_POSITIONS {
        for during in 0..=2 {
            let mut scene = Scene::with(mode, NO_EVIDENCE);
            let shows = |scene: &mut Scene, pictures: u32| {
                for _ in 0..pictures {
                    scene.rig.run(30 * MS);
                    scene.shows_a_picture();
                }
            };
            scene.turns_and_reports(LandscapeLeft);
            shows(&mut scene, 4);
            scene.rig.run(MS);
            assert!(scene.rig.is_open());
            scene.changes_mode(CoordinateMode::Relative);
            shows(&mut scene, 4);
            scene.turns_and_reports(Portrait);
            shows(&mut scene, 8);

            // Three pictures arrive before the state hears of the last turn.
            scene.turns_and_reports(LandscapeRight);
            for _ in 0..3 {
                scene.rig.clock.advance_by(30 * MS);
                let frame = scene.draw();
                scene.rig.stream(StreamEvent::FramePresented(frame));
            }
            scene.rig.stall(5 * MS);
            scene.rig.run(60 * MS);
            for _ in 0..during {
                scene.shows_a_picture();
                scene.rig.run(15 * MS);
            }
            scene.changes_mode(mode);
            scene.sends_no_position(&format!("{during} pictures"));
            let mut pictures = 0;
            while !scene.rig.is_open() && pictures < 20 {
                shows(&mut scene, 1);
                scene.rig.run(MS);
                pictures += 1;
            }
            assert_eq!(pictures, 4, "{mode:?}, {during} pictures during that time");
            scene.rig.begin(None, key(true));
        }
    }
}

// --- CR-70: the link that the user leaves still reports --------------------------------------------

/// Why an old link that still works is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaves {
    /// The phone is locked, and the user wants another attempt.
    Locked,
    /// The same, and the release of a key waits for the unlock, so the link stays (ADR-0031).
    LockedWithAKey,
    /// The user chooses the other backend of the same phone.
    Chooses,
}

/// When the phone makes the second turn. `None` means that it never does.
type SecondTurn = Option<Reported>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reported {
    /// Before the user acts.
    Before,
    /// So long after it, while the old link closes.
    Later(u64),
    /// In the very moment in which the old link is closed.
    AtTheEnd,
}

/// The old link needs so much time to close.
const CLOSING_US: u64 = 300 * MS;

/// The phone turns to landscape left. The backend reports it, and a picture from after the report
/// shows it. No barrier has used that picture yet. Then the user wants another connection, and the
/// phone makes a half turn that the backend reports too, without a picture.
fn the_user_leaves(mode: CoordinateMode, leaves: Leaves, waits: bool, second: SecondTurn) -> Scene {
    let mut scene = Scene::new(mode);
    scene.rig.stage().is_same_phone = true;
    if leaves == Leaves::LockedWithAKey {
        scene.rig.begin(None, key(true));
        scene.rig.run(50 * MS);
        scene.rig.stage().stuck.release = true;
    }
    if leaves != Leaves::Chooses {
        scene.rig.fault(Fault::DeviceLocked);
        scene.rig.run(3 * S);
    }
    if waits {
        // The barrier cannot end without a window, however long it takes.
        scene.rig.ui(UiEvent::AreaChanged(None));
        scene.rig.run(S);
    }
    scene.rig.stage().disconnect_us = CLOSING_US;
    scene.turns_and_reports(LandscapeLeft);
    scene.rig.run(2 * MS);
    if leaves != Leaves::Chooses {
        scene.shows_a_picture();
        scene.rig.run(if waits { 5 * S } else { 10 * MS });
    }
    if second == Some(Reported::Before) {
        scene.turns_and_reports(LandscapeRight);
        scene.rig.settle();
    }
    scene.rig.stage().stuck.release = false;
    if leaves == Leaves::Chooses {
        // Another backend needs a picture from after the choice anyway.
        scene.rig.user(UserEvent::SelectControl(second_target()));
        scene.rig.run(5 * MS);
        if second != Some(Reported::Before) {
            scene.shows_a_picture();
        }
    } else {
        scene.rig.user(UserEvent::RetryControl);
    }
    scene.rig.settle();
    match second {
        Some(Reported::Later(pause_us)) => {
            scene.rig.run(pause_us);
            scene.turns_and_reports(LandscapeRight);
            scene.rig.settle();
        }
        Some(Reported::AtTheEnd) => {
            scene.turns(LandscapeRight);
            let report = Fault::GeometryChanged(Some(window(LandscapeRight)));
            scene.rig.stage().last_words = Some(report);
        }
        Some(Reported::Before) | None => {}
    }
    scene.rig.run(S);
    assert!(scene.rig.stage().last_words.is_none(), "it was reported");
    if leaves != Leaves::Chooses {
        scene.rig.fault(Fault::DeviceUnlocked);
    }
    scene
        .rig
        .ui(UiEvent::AreaChanged(Some(area(800.0, 1_200.0))));
    scene.rig.run(2 * S);
    scene.rig.confirm();
    scene.rig.run(2 * S);
    scene
}

const LEAVES: [Leaves; 3] = [Leaves::Locked, Leaves::LockedWithAKey, Leaves::Chooses];

/// Every turn was reported, so the state has to know of every one. An event of an old connection
/// changes nothing (RT-06-10), and so the old link is closed before the new connection gets its
/// number. Otherwise the second report is lost, both directions have the same size, and the picture
/// of the first one sends a tap to the wrong end.
#[test]
fn a_turn_that_the_old_link_reports_while_it_closes_counts() {
    let whens = [
        Reported::Before,
        Reported::Later(0),
        Reported::Later(1),
        Reported::Later(150 * MS),
        Reported::Later(CLOSING_US - 1),
        Reported::AtTheEnd,
    ];
    for mode in WITH_POSITIONS {
        for leaves in LEAVES {
            for waits in [false, true] {
                for when in whens {
                    let mut scene = the_user_leaves(mode, leaves, waits, Some(when));
                    let context = format!("{leaves:?}, without a window {waits}, {when:?}");
                    assert_eq!(scene.shown == LandscapeLeft, when_shown(leaves, when));
                    scene.needs_the_next_picture(&context);
                }
            }
        }
    }
}

/// Whether the picture of the first landscape is on the screen. Only a choice of the user after both
/// turns leaves the one of portrait there.
fn when_shown(leaves: Leaves, when: Reported) -> bool {
    leaves != Leaves::Chooses || when != Reported::Before
}

/// Without a second turn, the same picture is right, and another connection costs no new one. A
/// phone that rests may never send one.
#[test]
fn another_connection_costs_no_picture() {
    for mode in WITH_POSITIONS {
        for leaves in LEAVES {
            for waits in [false, true] {
                let mut scene = the_user_leaves(mode, leaves, waits, None);
                scene.sends_every_position(&format!("{leaves:?}, without a window {waits}"));
            }
        }
    }
}
