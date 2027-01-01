//! CR-67, RT-02-05, ADR-0034 and ADR-0035: when the picture on a static screen shows a turn of the
//! phone.
//!
//! Four times belong to one turn: when the backend saw it, when the state heard of that, when the
//! picture arrived, and when it was presented. A picture from between the first two opens relative
//! input. It never gives positions, because a second turn can hide behind it (CR-67A). So every case
//! in which it proves the first turn ends with [`Story::shows_the_turn`], which says what follows.
//!
//! Some tests tell the same story with and without a second turn that an answer of the phone gives
//! away. With positions, both end alike since ADR-0035: closed until the next picture. These tests hold
//! that result. They do not show any more that the second turn was noticed, because nothing depends on
//! it. Mock data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CoordinateMode, Delivery, DeviceMetrics, ErrorKind, Orientation, Rotation,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_coord::{aspect_fit, PhysicalPoint, PixelSize};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, ControlEvent, Crop, Effect, Event, Frame, PipelineHealth, Report,
    StreamEvent, Subsystem, TransformValidity, UiEvent, UserEvent,
};
use rig::Rig;
use support::{
    area, button, capabilities, dpi, landscape, metrics, motion, portrait, scroll, second_target,
    size, tap, Sim, LANDSCAPE_FRAME, MS, PORTRAIT_FRAME,
};

const S: u64 = 1_000 * MS;
/// From the change that the backend saw to its picture.
const LATER: u64 = 20 * MS;
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];
const WITH_POSITIONS: [CoordinateMode; 2] = [CoordinateMode::Absolute, CoordinateMode::Both];

/// A session with open input, and the event channel of its connection.
struct Story {
    sim: Sim,
    mode: CoordinateMode,
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
    /// A report that the test has taken out of its batch.
    report_later: Option<Event>,
    /// The last question to the phone before the turn.
    old_request: u64,
}

impl Story {
    fn new(mode: CoordinateMode) -> Self {
        let mut sim = Sim::active(mode);
        sim.wait(MS);
        let old_request = if mode == CoordinateMode::Relative {
            0 // Nobody asks without positions.
        } else {
            sim.geometry_request()
        };
        let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
        Self {
            sim,
            mode,
            sender,
            receiver,
            report_later: None,
            old_request,
        }
    }

    /// The backend sees a change at this time.
    fn sees_change(&self, at_us: u64) {
        self.sender.send(BackendEventKind::GeometryChanged, at_us);
    }

    /// The window of the phone is landscape now, for everybody who reads it.
    fn turn_window(&mut self, orientation: Orientation) {
        let is_landscape = matches!(
            orientation,
            Orientation::LandscapeLeft | Orientation::LandscapeRight
        );
        let window = if is_landscape {
            landscape()
        } else {
            portrait()
        };
        self.sim.metrics = self.sim.metrics.map(|_| window);
        self.sim.orientation = Some(orientation);
    }

    /// Everything that the channel has now, in one read.
    fn report(&mut self) -> Event {
        Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(self.receiver.read())),
        }
    }

    fn stream(&self, event: StreamEvent) -> Event {
        Event::Stream {
            session_id: self.sim.session,
            stream_epoch: self.sim.stream_epoch(),
            event,
        }
    }

    /// A picture of this size that arrived then. The first event announces it, and the second one
    /// says that it was presented.
    fn picture(&mut self, picture: PixelSize, received_us: u64) -> [Event; 2] {
        let sim = &mut self.sim;
        sim.revision += 1;
        sim.frame_size = picture;
        sim.crop = Crop {
            left_px: 0,
            top_px: 0,
            size: picture,
        };
        let frame = Frame {
            received_us,
            ..sim.next_frame()
        };
        sim.last_frame = Some(frame);
        let revision = frame.geometry_revision;
        [
            self.stream(StreamEvent::GeometryRevised { revision }),
            self.stream(StreamEvent::FramePresented(frame)),
        ]
    }

    /// One turn to landscape: the window turns, the backend sees it, and the picture arrives so
    /// much later. Nothing is heard yet.
    fn turn(&mut self, after_us: u64) -> Vec<Event> {
        let seen_us = self.sim.now;
        self.sees_change(seen_us);
        self.turn_window(Orientation::LandscapeLeft);
        self.sim.wait(after_us);
        let [revised, presented] = self.picture(LANDSCAPE_FRAME, seen_us + after_us);
        self.sim.wait(5 * MS);
        vec![self.report(), revised, presented]
    }

    /// The backend refuses a command, because the geometry is not the one of the phone.
    fn command_says_stale(&mut self) {
        let command = if self.mode == CoordinateMode::Relative {
            scroll(None)
        } else {
            tap()
        };
        let sequence = self.sim.dispatch(None, command);
        self.sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::NotSent,
            error: Some(ErrorKind::StaleGeometry.into()),
            longest_us: None,
        });
    }

    /// The screen is static from here on. Every probe of the connection is answered.
    fn rests(&mut self) {
        self.sim.run(60 * S);
    }

    /// Input is open with the geometry of the picture on the screen, and it arrives where the
    /// user points.
    #[track_caller]
    fn is_right(&mut self, context: &str) {
        let mode = self.mode;
        let sim = &mut self.sim;
        assert!(sim.is_open(), "{mode:?}, {context}: {:?}", sim.causes());
        let snapshot = *sim.state.geometry().expect("a snapshot");
        let frame = sim.last_frame.expect("a picture");
        assert_eq!(snapshot.frame_size(), frame.size, "{mode:?}, {context}");
        let window = area(800.0, 1_200.0);
        let content = aspect_fit(&window, frame.crop.size).expect("it fits");
        assert_eq!(snapshot.content(), content, "{mode:?}, {context}");
        if mode == CoordinateMode::Relative {
            assert_eq!(snapshot.transform(), None);
            assert!(sim.accepts(None, tap()).is_err(), "no positions");
            let input = sim.submit(None, scroll(None));
            assert!(sim.was_dispatched(input), "{context}");
            sim.answer_command();
            return;
        }
        assert_eq!(snapshot.validity(), TransformValidity::Valid, "{context}");
        assert_eq!(snapshot.orientation(), sim.orientation, "{context}");
        assert_eq!(snapshot.metrics(), sim.metrics, "{context}");
        let transform = snapshot.transform().expect("positions");
        for (x, y) in [(0.25, 0.25), (0.5, 0.5), (0.9, 0.1)] {
            let point = PhysicalPoint {
                x_px: content.left() + x * content.width(),
                y_px: content.top() + y * content.height(),
            };
            let device = transform.physical_to_device(point).expect("inside");
            let is_close = (device.x - x).abs() < 1e-9 && (device.y - y).abs() < 1e-9;
            assert!(is_close, "{mode:?}, {context}: {device:?}");
        }
        let input = sim.submit(None, tap());
        assert!(sim.was_dispatched(input), "{context}");
        sim.answer_command();
        let (_, sent) = sim.sent.last().expect("a command");
        assert_eq!(sent.geometry_epoch, snapshot.geometry_epoch());
    }

    /// Nothing proves that the picture shows the turn. So input stays closed, and the next
    /// picture opens it.
    #[track_caller]
    fn is_closed_until_the_next_picture(&mut self, context: &str) {
        let mode = self.mode;
        assert!(!self.sim.is_open(), "{mode:?}, {context}");
        let has_cause = self.sim.has(ClosingCause::GeometryPending);
        assert!(has_cause, "{mode:?}, {context}: {:?}", self.sim.causes());
        self.sim.frame();
        self.sim.run(300 * MS);
        self.is_right(context);
    }
}

impl Story {
    /// The picture turned after the change that the backend saw, and nothing speaks against it. So
    /// relative input is open. Positions wait for the next picture, because the phone could have
    /// turned again without a report, and everything would look the same (ADR-0035).
    ///
    /// The contract asks for positions too (RT-02-05). That is not met, see `open_findings.rs`.
    #[track_caller]
    fn shows_the_turn(&mut self, context: &str) {
        if self.mode == CoordinateMode::Relative {
            self.is_right(context);
        } else {
            self.is_closed_until_the_next_picture(context);
        }
    }
}

fn permutations(events: &[Event]) -> Vec<Vec<Event>> {
    if events.len() < 2 {
        return vec![events.to_vec()];
    }
    let mut result = Vec::new();
    for first in 0..events.len() {
        let mut rest = events.to_vec();
        let event = rest.remove(first);
        for mut order in permutations(&rest) {
            order.insert(0, event.clone());
            result.push(order);
        }
    }
    result
}

// --- The turn and its only picture ---------------------------------------------------------------

/// The state hears everything in one turn, in every order.
#[test]
fn rt_02_05_every_order_in_one_batch() {
    for mode in MODES {
        let orders = permutations(&Story::new(mode).turn(LATER)).len();
        assert_eq!(orders, 6);
        for order in 0..orders {
            let mut story = Story::new(mode);
            let old = story.sim.envelope(None, tap());
            let events = story.turn(LATER);
            story.sim.send_batch(permutations(&events).remove(order));
            assert!(!story.sim.is_open(), "the barrier runs");
            story.rests();
            story.shows_the_turn(&format!("order {order}"));
            assert!(story.sim.admit(&old).is_err(), "from before the turn");
        }
    }
}

/// The same events, one after another, in every order and with every pause. The report is heard
/// less than a second after the change.
#[test]
fn rt_02_05_every_order_one_after_another() {
    for mode in MODES {
        for order in 0..6 {
            for pause_us in [0, 1, 10 * MS, 49 * MS, 51 * MS, 200 * MS, 480 * MS] {
                let mut story = Story::new(mode);
                let events = story.turn(LATER);
                for event in permutations(&events).remove(order) {
                    story.sim.send(event);
                    story.sim.run(pause_us);
                }
                story.rests();
                story.shows_the_turn(&format!("order {order}, {pause_us} us"));
            }
        }
    }
}

/// The same again, and the phone makes a half turn that nobody reports, before anything has read its
/// direction. All later answers agree with each other, and the picture shows the other end
/// (CR-67A). The tests of the actor are in `stale_picture.rs`.
#[test]
fn every_order_hides_a_half_turn() {
    for mode in WITH_POSITIONS {
        for order in 0..6 {
            for pause_us in [0, 1, 10 * MS, 16 * MS] {
                for turns_after in 0..=3 {
                    let mut story = Story::new(mode);
                    let events = permutations(&story.turn(LATER)).remove(order);
                    story.sim.clear();
                    for (index, event) in events.into_iter().enumerate() {
                        if index == turns_after {
                            story.turn_window(Orientation::LandscapeRight);
                        }
                        story.sim.send(event);
                        story.sim.run(pause_us);
                    }
                    let context = format!("order {order}, {pause_us} us, {turns_after} before");
                    assert_eq!(story.readings() + story.checks(), 0, "{context}");
                    story.turn_window(Orientation::LandscapeRight);
                    for _ in 0..20 {
                        story.sim.run(200 * MS);
                        let input = story.sim.submit(None, tap());
                        assert!(!story.sim.was_dispatched(input), "{mode:?}, {context}");
                    }
                    story.is_closed_until_the_next_picture(&context);
                }
            }
        }
    }
}

/// The picture has to be later than the change that the backend saw. One microsecond decides, and
/// the same moment is not later.
#[test]
fn the_picture_has_to_come_after_the_change() {
    for mode in MODES {
        for is_first in [true, false] {
            for by in [-1_i64, 0, 1] {
                let mut story = Story::new(mode);
                let arrived_us = story.sim.now;
                story.sees_change(arrived_us.strict_sub_signed(by));
                story.turn_window(Orientation::LandscapeLeft);
                story.sim.wait(LATER);
                let [revised, presented] = story.picture(LANDSCAPE_FRAME, arrived_us);
                let report = story.report();
                let mut events = vec![revised, presented];
                events.insert(if is_first { 0 } else { 2 }, report);
                story.sim.send_batch(events);
                story.rests();
                let context = format!("{by} us, the report first: {is_first}");
                if by > 0 {
                    story.shows_the_turn(&context);
                } else {
                    story.is_closed_until_the_next_picture(&context);
                }
            }
        }
    }
}

/// The report can also come when the picture was already in use. It closes input, and the same
/// picture opens it again. A report that nobody read for a second counts as lost (ADR-0004).
#[test]
fn a_report_that_comes_late() {
    for mode in MODES {
        for (age_us, is_known) in [
            (100 * MS, true),
            (400 * MS, true),
            (S - 1, true),
            (S, false),
            (S + 1, false),
        ] {
            let mut story = Story::new(mode);
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.turn_window(Orientation::LandscapeLeft);
            story.sim.wait(LATER);
            let events = story.picture(LANDSCAPE_FRAME, seen_us + LATER);
            story.sim.send_batch(events.into());
            story.sim.run(seen_us + age_us - story.sim.now);
            let epoch = story.sim.state.geometry_epoch();
            let report = story.report();
            story.sim.send(report);
            assert!(!story.sim.is_open(), "a change always closes input");
            assert!(story.sim.state.geometry_epoch() > epoch);
            story.rests();
            let context = format!("{age_us} us");
            if is_known {
                story.shows_the_turn(&context);
            } else {
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

// --- What is missing keeps input closed ----------------------------------------------------------

/// Each case takes one piece of the evidence away.
#[test]
fn without_the_evidence_input_stays_closed() {
    type Change = fn(&mut Story) -> Vec<Event>;
    let cases: [(&str, Change); 10] = [
        ("events are lost in the same read", |story| {
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.sender.report_lost(1);
            story.sim.wait(LATER);
            let mut events = story.picture(LANDSCAPE_FRAME, seen_us + LATER).to_vec();
            events.push(story.report());
            events
        }),
        ("two changes in one read", |story| {
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.sees_change(seen_us + 1);
            story.sim.wait(LATER);
            let mut events = story.picture(LANDSCAPE_FRAME, seen_us + LATER).to_vec();
            events.push(story.report());
            events
        }),
        ("another change is heard before the barrier ends", |story| {
            let events = story.turn(LATER);
            story.sim.send_batch(events);
            story.sim.wait(10 * MS);
            story.sees_change(story.sim.now - 30 * MS);
            vec![story.report()]
        }),
        ("the time of the change is in the future", |story| {
            let now = story.sim.now;
            story.sees_change(now + LATER + 1);
            story.sim.wait(LATER);
            let mut events = story.picture(LANDSCAPE_FRAME, now + LATER).to_vec();
            events.push(story.report());
            events
        }),
        ("the picture was never presented", |story| {
            let mut events = story.turn(LATER);
            events.pop();
            events
        }),
        ("the stream has a newer revision", |story| {
            let mut events = story.turn(LATER);
            story.sim.revision += 1;
            let revision = story.sim.revision;
            events.push(story.stream(StreamEvent::GeometryRevised { revision }));
            events
        }),
        ("the next picture says that it is older", |story| {
            let mut events = story.turn(LATER);
            let received_us = story.sim.now - LATER - 6 * MS;
            let frame = Frame {
                received_us,
                ..story.sim.next_frame()
            };
            story.sim.last_frame = Some(frame);
            events.push(story.stream(StreamEvent::FramePresented(frame)));
            events
        }),
        ("the picture is square", |story| {
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.sim.wait(LATER);
            let mut events = story.picture(size(1_000, 1_000), seen_us + LATER).to_vec();
            events.push(story.report());
            events
        }),
        ("the picture has the same shape", |story| {
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.sim.wait(LATER);
            let mut events = story.picture(PORTRAIT_FRAME, seen_us + LATER).to_vec();
            events.push(story.report());
            events
        }),
        ("the picture only became smaller", |story| {
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.sim.wait(LATER);
            let mut events = story.picture(size(585, 1_266), seen_us + LATER).to_vec();
            events.push(story.report());
            events
        }),
    ];
    for mode in MODES {
        for (what, change) in cases {
            let mut story = Story::new(mode);
            let events = change(&mut story);
            story.sim.send_batch(events);
            story.rests();
            assert!(!story.sim.is_open(), "{mode:?}: {what}");
            assert!(story.sim.has(ClosingCause::GeometryPending), "{what}");
            // The next picture is enough, as always.
            story.turn_window(Orientation::LandscapeLeft);
            let now = story.sim.now;
            let events = story.picture(LANDSCAPE_FRAME, now);
            story.sim.send_batch(events.into());
            story.sim.run(300 * MS);
            // Without a report, the window of the phone is found with the next heartbeat.
            story.sim.run(2 * S);
            story.sim.frame();
            story.sim.run(300 * MS);
            story.is_right(what);
        }
    }
}

/// A half turn, or from one landscape direction to the other, looks the same in every size. Nobody
/// can tell whether the picture is from before it (KI-31, RT-05-27).
#[test]
fn a_half_turn_needs_a_picture_from_after_the_report() {
    for mode in MODES {
        for (from, to) in [
            (Orientation::LandscapeLeft, Orientation::LandscapeRight),
            (Orientation::LandscapeRight, Orientation::LandscapeLeft),
            (Orientation::Portrait, Orientation::PortraitUpsideDown),
        ] {
            let mut story = Story::new(mode);
            if from != Orientation::Portrait {
                // The turn before this one was seen and heard in good order.
                let events = story.turn(LATER);
                story.turn_window(from);
                story.sim.send_batch(events);
                story.sim.run(S);
                story.sim.frame();
                story.sim.run(S);
                story.is_right("the turn before");
            }
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.turn_window(to);
            story.sim.wait(LATER);
            let frame = Frame {
                received_us: seen_us + LATER,
                ..story.sim.next_frame()
            };
            story.sim.last_frame = Some(frame);
            let presented = story.stream(StreamEvent::FramePresented(frame));
            story.sim.wait(5 * MS);
            let report = story.report();
            story.sim.send_batch(vec![presented, report]);
            story.rests();
            story.is_closed_until_the_next_picture(&format!("{from:?} to {to:?}"));
        }
    }
}

/// An implausible crop is no picture of the phone, whatever size it has.
#[test]
fn a_picture_with_an_impossible_crop_shows_nothing() {
    for mode in MODES {
        let mut story = Story::new(mode);
        let mut events = story.turn(LATER);
        let Some(Event::Stream {
            event: StreamEvent::FramePresented(frame),
            ..
        }) = events.last_mut()
        else {
            panic!("the picture is the last event");
        };
        frame.crop.left_px = 1;
        story.sim.send_batch(events);
        story.sim.run(S);
        assert!(story.sim.has(ClosingCause::GeometryPending), "{mode:?}");
        assert!(!story.sim.is_open(), "{mode:?}");
        // A whole picture of the same size comes later. Its arrival counts, not its shape.
        story.sim.frame();
        story.sim.run(300 * MS);
        story.is_right("the next picture");
    }
}

/// The picture is the right one, but the stream is not live. Input opens only with the stream.
#[test]
fn an_expired_picture_opens_nothing() {
    for mode in MODES {
        let mut story = Story::new(mode);
        let events = story.turn(LATER);
        story.sim.pipeline(PipelineHealth::Impaired);
        story.sim.send_batch(events);
        story.sim.run(300 * MS);
        assert!(!story.sim.is_open(), "{mode:?}: the pipeline");
        story.sim.pipeline(PipelineHealth::Healthy);
        // Nobody answers a probe.
        story.sim.wait(3 * S);
        assert!(!story.sim.is_open(), "{mode:?}: no evidence");
    }
}

/// The report belongs to a connection, and the picture to a stream. Neither counts for the next
/// one.
#[test]
fn another_connection_or_stream_has_no_such_evidence() {
    for mode in MODES {
        // The control connection ends between the report and the barrier.
        let mut story = Story::new(mode);
        let events = story.turn(LATER);
        story.sim.send_batch(events);
        story
            .sender
            .send(BackendEventKind::Disconnected, story.sim.now);
        let end = story.report();
        story.sim.send(end);
        story.sim.attempt(Subsystem::Control);
        story.rests();
        story.is_closed_until_the_next_picture("another control epoch");

        // A report of the old connection is no news for the new one.
        let mut story = Story::new(mode);
        let old_epoch = story.sim.control_epoch();
        story
            .sender
            .send(BackendEventKind::Disconnected, story.sim.now);
        let end = story.report();
        story.sim.send(end);
        story.sim.attempt(Subsystem::Control);
        story.sim.run(S);
        story.is_right("connected again");
        let (sender, mut receiver) = backend_events(story.sim.session, old_epoch);
        sender.send(BackendEventKind::GeometryChanged, story.sim.now);
        let session_id = story.sim.session;
        for control_epoch in [old_epoch, story.sim.control_epoch()] {
            let event = ControlEvent::Observed(Box::new(receiver.read()));
            story.sim.send(Event::Control {
                session_id,
                control_epoch,
                event,
            });
        }
        assert!(story.sim.is_open(), "{mode:?}: an old epoch says nothing");

        // The first picture of a new stream turned nowhere.
        let mut story = Story::new(mode);
        story.sim.stream(StreamEvent::TransportClosed);
        story.sim.attempt(Subsystem::Stream);
        story.sim.connect_sender(None);
        story.sim.confirm();
        story.sim.pipeline(PipelineHealth::Healthy);
        story.sim.revision = 0;
        story.sim.frame_id = 0;
        let events = story.turn(LATER);
        story.sim.send_batch(events);
        story.sim.prove(2);
        story.rests();
        story.is_closed_until_the_next_picture("the first picture of a stream");
    }
}

// --- One turn of the picture explains one report -------------------------------------------------

/// The next report is about something else, whatever its time is.
#[test]
fn the_same_turn_explains_no_second_report() {
    for mode in MODES {
        let mut story = Story::new(mode);
        let seen_us = story.sim.now;
        let events = story.turn(LATER);
        story.sim.send_batch(events);
        story.sim.run(300 * MS);
        story.shows_the_turn("the first report");
        story.sees_change(seen_us + 1);
        let report = story.report();
        story.sim.send(report);
        story.rests();
        story.is_closed_until_the_next_picture("the second report");
    }
}

/// Every turn of the picture counts anew, in both directions.
#[test]
fn every_turn_has_its_own_picture() {
    for mode in MODES {
        let mut story = Story::new(mode);
        for round in 0..6 {
            let is_landscape = round % 2 == 0;
            let (orientation, picture) = if is_landscape {
                (Orientation::LandscapeRight, LANDSCAPE_FRAME)
            } else {
                (Orientation::Portrait, PORTRAIT_FRAME)
            };
            let seen_us = story.sim.now;
            story.sees_change(seen_us);
            story.turn_window(orientation);
            story.sim.wait(LATER);
            let mut events = story.picture(picture, seen_us + LATER).to_vec();
            events.push(story.report());
            story.sim.send_batch(events);
            story.sim.run(2 * S);
            story.shows_the_turn(&format!("turn {round}"));
        }
    }
}

// --- The window of the phone turns later than its picture ----------------------------------------

/// Nobody reports the turn, and the window turns later than the picture. Until the first reading of
/// the barrier, both belong together. After that, the picture can also be from before another turn,
/// and it cannot show a direction. So it is not used again.
#[test]
fn a_window_that_turns_after_the_picture() {
    for mode in WITH_POSITIONS {
        for (later_us, is_in_time) in [
            (30 * MS, true),
            (60 * MS, false),
            (300 * MS, false),
            (700 * MS, false),
            (2_500 * MS, false),
            (60 * S, false),
        ] {
            let mut story = Story::new(mode);
            let now = story.sim.now;
            let events = story.picture(LANDSCAPE_FRAME, now);
            story.sim.send_batch(events.into());
            story.sim.run(later_us);
            story.turn_window(Orientation::LandscapeLeft);
            story.rests();
            let context = format!("{later_us} us later");
            if is_in_time {
                story.is_right(&context);
            } else {
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

/// The report is known, and the first reading of the barrier is still the old one. The orientation
/// can even be one reading later than the size. Two readings that contradict each other are a
/// change, and nobody knows whether the picture shows it.
#[test]
fn a_first_reading_that_is_still_the_old_one() {
    for mode in WITH_POSITIONS {
        for is_reported in [true, false] {
            for orientation_later in [false, true] {
                let mut story = Story::new(mode);
                let mut events = story.turn(LATER);
                story.turn_window(Orientation::Portrait);
                if !is_reported {
                    events.remove(0);
                }
                story.sim.auto.present = false;
                story.sim.clear();
                story.sim.send_batch(events);
                story.sim.wait(60 * MS);
                // With the report, the barrier does not begin with this picture at all.
                let asked = story.readings();
                assert_eq!(asked, usize::from(!is_reported), "{mode:?}");
                let request = (!is_reported).then(|| story.sim.presentation());
                story.turn_window(Orientation::LandscapeLeft);
                if orientation_later {
                    story.sim.orientation = Some(Orientation::Portrait);
                }
                if let Some(request) = request {
                    story.sim.acknowledge(&request);
                }
                story.turn_window(Orientation::LandscapeLeft);
                story.sim.auto.present = true;
                story.rests();
                let context = format!("reported: {is_reported}, {orientation_later}");
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

/// Why the two tests above ask for another picture. The phone turns to landscape, and its window
/// still says portrait. Then it makes a half turn, and the window says so at once. The picture on
/// the screen has the right size and the wrong end, until the next one arrives, if one does.
#[test]
fn a_half_turn_after_a_turn_is_no_late_window() {
    for mode in WITH_POSITIONS {
        for turned_us in [60 * MS, 600 * MS, 850 * MS, 990 * MS, 1_500 * MS] {
            let mut story = Story::new(mode);
            let now = story.sim.now;
            let events = story.picture(LANDSCAPE_FRAME, now);
            story.sim.send_batch(events.into());
            story.sim.run(turned_us);
            story.turn_window(Orientation::LandscapeRight);
            for _ in 0..600 {
                story.sim.run(100 * MS);
                let input = story.sim.submit(None, tap());
                assert!(!story.sim.was_dispatched(input), "{mode:?}, {turned_us}");
            }
            story.is_closed_until_the_next_picture(&format!("half a turn at {turned_us}"));
        }
    }
}

/// Between the two readings of a barrier, the phone turned from one landscape direction to the
/// other. The picture cannot show which one it is, also if it came after the report.
#[test]
fn two_directions_in_one_barrier_need_a_new_picture() {
    for mode in WITH_POSITIONS {
        for is_fresh in [false, true] {
            let mut story = Story::new(mode);
            let events = story.turn(LATER);
            story.sim.auto.present = false;
            story.sim.clear();
            story.sim.send_batch(events);
            story.sim.wait(5 * MS);
            if is_fresh {
                story.sim.frame();
            }
            story.sim.wait(55 * MS);
            assert_eq!(story.readings(), usize::from(is_fresh), "{mode:?}");
            let request = is_fresh.then(|| story.sim.presentation());
            story.turn_window(Orientation::LandscapeRight);
            if let Some(request) = request {
                story.sim.acknowledge(&request);
                assert_eq!(story.readings(), 2, "{mode:?}");
            }
            story.sim.auto.present = true;
            story.rests();
            let context = format!("left and then right, a picture after the report: {is_fresh}");
            story.is_closed_until_the_next_picture(&context);
        }
    }
}

// --- Exactly one reason to doubt the picture -----------------------------------------------------

/// Something happened before the change that was reported with its time. Then the picture that turned
/// can belong to either of them.
#[test]
fn an_earlier_doubt_takes_the_time_away() {
    for mode in MODES {
        for earlier in [
            "lost events",
            "two changes",
            "one change",
            "a stale command",
        ] {
            let mut story = Story::new(mode);
            match earlier {
                "lost events" => story.sender.report_lost(1),
                "two changes" => {
                    story.sees_change(story.sim.now);
                    story.sees_change(story.sim.now);
                }
                "one change" => story.sees_change(story.sim.now),
                _ => {
                    story.command_says_stale();
                }
            }
            let report = story.report();
            story.sim.send(report);
            story.sim.wait(5 * MS);
            let mut events = story.turn(LATER);
            events.rotate_left(1);
            story.sim.send_batch(events);
            story.rests();
            story.is_closed_until_the_next_picture(earlier);
        }
    }
}

/// The harm that this prevents. The event of a turn is lost, and the next one is reported with its
/// time. The picture that arrives after that is the one of the first turn.
#[test]
fn the_picture_of_a_turn_that_was_lost_proves_nothing() {
    for mode in MODES {
        let mut story = Story::new(mode);
        story.sender.report_lost(1);
        let report = story.report();
        story.sim.send(report);
        story.sim.wait(100 * MS);
        story.sees_change(story.sim.now);
        story.turn_window(Orientation::LandscapeRight);
        story.sim.wait(100 * MS);
        let now = story.sim.now;
        let mut events = story.picture(LANDSCAPE_FRAME, now).to_vec();
        events.push(story.report());
        story.sim.send_batch(events);
        story.rests();
        story.is_closed_until_the_next_picture("the picture of the turn before");
    }
}

/// The picture turned, and nobody reported it. Later a command says that the geometry is an old one.
/// It does not say since when.
#[test]
fn a_stale_command_has_no_time() {
    for mode in MODES {
        let mut story = Story::new(mode);
        let mut events = story.turn(LATER);
        events.remove(0);
        story.sim.send_batch(events);
        story.sim.run(300 * MS);
        story.is_right("nobody reported the turn");
        story.command_says_stale();
        story.rests();
        story.is_closed_until_the_next_picture("a stale command");
    }
}

/// The picture turned, and then it became a square. A report from before the turn is about one of
/// the two, and the square shows no direction.
#[test]
fn a_square_ends_the_turn() {
    for mode in MODES {
        let mut story = Story::new(mode);
        let mut events = story.turn(LATER);
        let report = events.remove(0);
        story.sim.send_batch(events);
        story.sim.wait(5 * MS);
        let now = story.sim.now;
        let square = PixelSize {
            width_px: LANDSCAPE_FRAME.height_px,
            height_px: LANDSCAPE_FRAME.height_px,
        };
        let mut events = story.picture(square, now).to_vec();
        story.sim.wait(5 * MS);
        events.push(report);
        story.sim.send_batch(events);
        story.rests();
        assert!(!story.sim.is_open(), "{mode:?}");
        let [revised, presented] = story.picture(LANDSCAPE_FRAME, story.sim.now);
        story.sim.send_batch(vec![revised, presented]);
        story.sim.run(300 * MS);
        story.is_right("a picture of the phone");
    }
}

// --- The picture from before the report leads to nothing -----------------------------------------

/// The picture turned in time, and the window of the phone follows later. Then the picture from
/// before the report is not enough. The next one is, as if the first one had never counted.
#[test]
fn a_late_window_is_right_with_the_next_picture() {
    for mode in WITH_POSITIONS {
        for (window_us, next_us) in [(60, 100), (200, 300), (500, 600)] {
            let mut story = Story::new(mode);
            let events = story.turn(LATER);
            story.turn_window(Orientation::Portrait);
            story.sim.send_batch(events);
            story.sim.run(window_us * MS);
            let context = format!("the window after {window_us} ms");
            assert!(!story.sim.is_open(), "{mode:?}, {context}");
            assert_eq!(story.sim.reports(Report::GeometryMismatch), 0, "{context}");
            story.turn_window(Orientation::LandscapeLeft);
            story.sim.run((next_us - window_us) * MS);
            assert!(!story.sim.is_open(), "{mode:?}, {context}: no new picture");
            story.sim.frame();
            story.sim.run(300 * MS);
            story.is_right(&context);
        }
    }
}

/// The backend would give an orientation from before the question. Nobody asks for it, because the
/// picture of the turn begins no barrier. The next one does.
#[test]
fn an_old_orientation_is_right_with_the_next_picture() {
    for mode in WITH_POSITIONS {
        let mut story = Story::new(mode);
        let events = story.turn(LATER);
        let read_us = story.sim.now - 30 * MS;
        story.sim.auto.read_geometry = false;
        story.sim.clear();
        story.sim.send_batch(events);
        let mut answered = None;
        for _ in 0..300 {
            story.sim.run(MS);
            let asked = story
                .sim
                .log
                .iter()
                .rev()
                .find_map(|(_, effect)| match effect {
                    Effect::ReadGeometry { request_id, .. } => Some(*request_id),
                    _ => None,
                });
            if asked == answered {
                continue;
            }
            answered = asked;
            let mut reading = story.sim.geometry_reading();
            for orientation in reading.orientations.iter_mut().flatten() {
                orientation.observed_us = read_us;
            }
            let request_id = asked.expect("a read");
            story.sim.control(ControlEvent::GeometryRead {
                request_id,
                reading,
            });
        }
        let reads = story
            .sim
            .count(|effect| matches!(effect, Effect::ReadGeometry { .. }));
        assert_eq!(reads, 0, "{mode:?}: the barrier waits for the next picture");
        story.sim.auto.read_geometry = true;
        story.rests();
        story.is_closed_until_the_next_picture("an old orientation");
    }
}

/// The same with values that fit each other only in part, or that are missing for a moment. None of
/// them gives a transform, so the next picture has to count, in `Both` for the relative part too.
/// Otherwise a second turn could hide behind what is missing.
#[test]
fn a_window_that_turns_in_steps_is_right_with_the_next_picture() {
    type Change = fn(&mut Sim);
    let steps: [(&str, Change); 5] = [
        ("the rotation is the old one", |sim| {
            let turned = |metrics| DeviceMetrics {
                rotation: Rotation::R90,
                ..metrics
            };
            sim.metrics = sim.metrics.map(turned);
        }),
        ("a size in between", |sim| {
            sim.metrics = Some(metrics(700.0, 500.0));
        }),
        ("no orientation yet", |sim| sim.orientation = None),
        ("no metrics yet", |sim| sim.metrics = None),
        ("nothing yet", |sim| {
            (sim.metrics, sim.orientation) = (None, None);
        }),
    ];
    for (what, change) in steps {
        for mode in WITH_POSITIONS {
            for has_next in [false, true] {
                let mut story = Story::new(mode);
                let events = story.turn(LATER);
                let (metrics, orientation) = (story.sim.metrics, story.sim.orientation);
                change(&mut story.sim);
                story.sim.send_batch(events);
                story.sim.run(100 * MS);
                assert!(!story.sim.is_open(), "{mode:?}, {what}");
                (story.sim.metrics, story.sim.orientation) = (metrics, orientation);
                story.sim.run(100 * MS);
                if has_next {
                    story.sim.frame();
                    story.sim.run(300 * MS);
                    story.is_right(what);
                }
                story.rests();
                if has_next {
                    story.is_right(what);
                } else {
                    story.is_closed_until_the_next_picture(what);
                }
            }
        }
    }
}

/// While the values are missing, the phone makes a half turn that nobody reports. Then they come
/// back, or control connects again. The picture still shows the first direction, so nothing opens.
#[test]
fn a_half_turn_behind_missing_values_opens_nothing() {
    type Change = fn(&mut Sim);
    let gaps: [(&str, Change); 3] = [
        ("no orientation", |sim| sim.orientation = None),
        ("no metrics", |sim| sim.metrics = None),
        ("nothing", |sim| {
            (sim.metrics, sim.orientation) = (None, None)
        }),
    ];
    for (what, change) in gaps {
        for mode in WITH_POSITIONS {
            for reconnects in [false, true] {
                let context = format!("{mode:?}, {what}, reconnects: {reconnects}");
                let mut story = Story::new(mode);
                let events = story.turn(LATER);
                let metrics = story.sim.metrics;
                change(&mut story.sim);
                story.sim.send_batch(events);
                story.sim.run(100 * MS);
                if reconnects {
                    story
                        .sender
                        .send(BackendEventKind::Disconnected, story.sim.now);
                    let end = story.report();
                    story.sim.send(end);
                }
                story.sim.metrics = metrics;
                story.turn_window(Orientation::LandscapeRight);
                if reconnects {
                    story.sim.attempt(Subsystem::Control);
                }
                for _ in 0..50 {
                    story.sim.run(100 * MS);
                    let input = story.sim.submit(None, tap());
                    assert!(!story.sim.was_dispatched(input), "{context}");
                }
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

/// What the phone says to one reading of the barrier, after its turn to landscape left.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Answer {
    Right,
    OldWindow,
    Nothing,
}

const ANSWERS: [Answer; 3] = [Answer::Right, Answer::OldWindow, Answer::Nothing];

impl Story {
    /// The state has heard of the turn and its picture at once. The barrier could ask the phone now,
    /// and it does not, because this picture gives no positions. From here on, the test answers, if
    /// only to the last question from before the turn.
    fn hears_of_a_turn(mode: CoordinateMode) -> Self {
        let mut story = Self::new(mode);
        let events = story.turn(LATER);
        story.sim.auto.read_geometry = false;
        story.sim.clear();
        story.sim.send_batch(events);
        story.sim.wait(55 * MS);
        assert_eq!(story.readings(), 0, "{mode:?}");
        story
    }

    fn checks(&self) -> usize {
        let is_check = |effect: &Effect| matches!(effect, Effect::ReadState { .. });
        self.sim.count(is_check)
    }

    /// The check answers with a direction from this time. Later ones answer by themselves.
    fn check_says(&mut self, began_us: u64, request_id: u64, observed_us: u64) {
        self.sim.auto.read_state = true;
        let mut reading = self.sim.state_reading();
        for orientation in reading.orientations.iter_mut().flatten() {
            orientation.observed_us = observed_us;
        }
        self.sim.control(ControlEvent::StateRead {
            request_id,
            began_us,
            result: Ok(Box::new(reading)),
        });
    }

    /// The same for the last question of a barrier, which has its answer already.
    #[track_caller]
    fn answers_an_old_question(&mut self, observed_us: u64) {
        let mut reading = self.sim.geometry_reading();
        for orientation in reading.orientations.iter_mut().flatten() {
            orientation.observed_us = observed_us;
        }
        let event = ControlEvent::GeometryRead {
            request_id: self.last_request(),
            reading,
        };
        self.nobody_hears(Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event,
        });
    }

    /// The state waits for no such answer any more, so it drops it.
    #[track_caller]
    fn nobody_hears(&mut self, answer: Event) {
        let stale = self.sim.state.counters().stale;
        self.sim.send(answer);
        assert_eq!(self.sim.state.counters().stale, stale + 1, "it was heard");
    }

    /// The newest question to the phone. It can be one that has its answer already.
    fn last_request(&self) -> u64 {
        if self.readings() > 0 {
            self.sim.geometry_request()
        } else {
            self.old_request
        }
    }

    fn readings(&self) -> usize {
        let is_reading = |effect: &Effect| matches!(effect, Effect::ReadGeometry { .. });
        self.sim.count(is_reading)
    }

    /// The answer to the newest reading.
    fn answer(&mut self, answer: Answer) -> Event {
        match answer {
            Answer::Right => self.turn_window(Orientation::LandscapeLeft),
            Answer::OldWindow => self.turn_window(Orientation::Portrait),
            Answer::Nothing => (self.sim.metrics, self.sim.orientation) = (None, None),
        }
        Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event: ControlEvent::GeometryRead {
                request_id: self.last_request(),
                reading: self.sim.geometry_reading(),
            },
        }
    }

    /// The phone makes a half turn that nobody reports, and answers the barrier by itself again.
    fn turns_upside_down(&mut self) {
        self.sim.metrics = Some(landscape());
        self.turn_window(Orientation::LandscapeRight);
        self.sim.auto.read_geometry = true;
    }

    /// The backend had relative input only, and can do positions from now on.
    fn gains_positions(&mut self, mode: CoordinateMode, reconnects: bool) {
        let revision = self.sim.capabilities.capability_revision + 1;
        self.sim.capabilities = capabilities(mode);
        self.sim.capabilities.capability_revision = revision;
        self.sim.metrics = Some(landscape());
        self.mode = mode;
        if reconnects {
            let end = self.is_disconnected();
            self.sim.send(end);
            self.sim.attempt(Subsystem::Control);
        } else {
            let changed = BackendEventKind::CapabilitiesChanged {
                capability_revision: revision,
            };
            self.sender.send(changed, self.sim.now);
            let changed = self.report();
            self.sim.send(changed);
        }
    }

    /// The link is gone. The event says so.
    fn is_disconnected(&mut self) -> Event {
        let now_us = self.sim.now;
        self.sender.send(BackendEventKind::Disconnected, now_us);
        self.report()
    }
}

/// The link ends together with the second of two answers that nobody waits for. Nobody may take the
/// picture for the direction that the next connection reads.
#[test]
fn a_link_that_ends_with_the_second_answer_leaves_no_picture_for_the_next() {
    for mode in WITH_POSITIONS {
        for (first, second) in permutations_of_answers() {
            for is_link_first in [false, true] {
                let context = format!("{first:?}, {second:?}, link first: {is_link_first}");
                let mut story = Story::hears_of_a_turn(mode);
                let answer = story.answer(first);
                story.nobody_hears(answer);
                story.sim.wait(MS);
                assert_eq!(story.readings(), 0, "{context}");
                let answer = story.answer(second);
                let end = story.is_disconnected();
                if is_link_first {
                    story.sim.send(end);
                    story.nobody_hears(answer);
                } else {
                    story.sim.send_batch(vec![answer, end]);
                }
                story.sim.wait(5 * MS);
                story.turns_upside_down();
                story.sim.attempt(Subsystem::Control);
                story.sim.run(3 * S);
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

fn permutations_of_answers() -> Vec<(Answer, Answer)> {
    let pairs = |first| ANSWERS.map(|second| (first, second));
    ANSWERS.into_iter().flat_map(pairs).collect()
}

/// The barrier waits for the next picture, and then it begins again. The picture of the turn does not
/// become newer by that, whatever an answer says that nobody had asked for.
#[test]
fn a_barrier_that_begins_again_needs_the_next_picture() {
    type Restart = fn(&mut Story);
    let restarts: [(&str, Restart); 4] = [
        ("the window is resized", |story| {
            for height in [1_100.0, 1_200.0] {
                let window = Some(area(800.0, height));
                story.sim.ui(UiEvent::AreaChanged(window));
            }
        }),
        ("another scaling", |story| {
            story.sim.ui(UiEvent::DpiChanged(dpi(120)));
        }),
        ("the window was minimized", |story| {
            story.sim.ui(UiEvent::AreaChanged(None));
            story.sim.wait(100 * MS);
            let window = Some(area(800.0, 1_200.0));
            story.sim.ui(UiEvent::AreaChanged(window));
        }),
        ("the stream was not proven for a while", |story| {
            while !story.sim.has(ClosingCause::StreamStale) {
                story.sim.wait(10 * MS);
            }
        }),
    ];
    for (what, restart) in restarts {
        for mode in WITH_POSITIONS {
            for answer in ANSWERS {
                for is_before in [false, true] {
                    let context = format!("{what}, {answer:?}, answered before: {is_before}");
                    let mut story = Story::hears_of_a_turn(mode);
                    story.sim.auto.present = false;
                    let answer = story.answer(answer);
                    if is_before {
                        story.nobody_hears(answer.clone());
                    }
                    restart(&mut story);
                    if !is_before {
                        story.nobody_hears(answer);
                    }
                    story.sim.auto.present = true;
                    story.turns_upside_down();
                    story.sim.prove(3);
                    story.sim.run(3 * S);
                    story.is_closed_until_the_next_picture(&context);
                }
            }
        }
    }
}

/// Without positions, nothing depends on the direction. So a window that is resized while the
/// barrier runs does not close relative input on a static screen.
#[test]
fn relative_input_may_use_the_picture_of_a_turn_again() {
    let mut story = Story::new(CoordinateMode::Relative);
    let events = story.turn(LATER);
    story.sim.auto.present = false;
    story.sim.send_batch(events);
    story.sim.wait(55 * MS);
    for height in [1_100.0, 1_200.0] {
        let window = Some(area(800.0, height));
        story.sim.ui(UiEvent::AreaChanged(window));
    }
    story.sim.auto.present = true;
    story.sim.run(300 * MS);
    story.is_right("resized");
}

/// The picture of the turn is enough for now, and the barrier waits for a current one (ADR-0035). That
/// one changes nothing that the user could notice: the geometry keeps its number, a button stays down,
/// and nothing is released. The window is asked to show the layout once more, and only once.
#[test]
fn a_current_picture_does_not_interrupt_relative_input() {
    let mut story = Story::new(CoordinateMode::Relative);
    let events = story.turn(LATER);
    story.sim.clear();
    story.sim.send_batch(events);
    let asked = |effect: &Effect| matches!(effect, Effect::PresentGeometry(_));
    story.rests();
    assert_eq!(
        story.sim.count(asked),
        1,
        "nothing goes on without a picture"
    );
    let snapshot = *story.sim.state.geometry().expect("relative input is open");
    let down = story.sim.submit(Some(7), button(true));
    assert!(story.sim.was_dispatched(down));
    story.sim.answer_command();
    story.sim.clear();
    for _ in 0..5 {
        story.sim.frame();
        story.sim.run(300 * MS);
        assert_eq!(story.sim.state.geometry(), Some(&snapshot));
    }
    assert_eq!(story.sim.count(asked), 1);
    let released = |effect: &Effect| matches!(effect, Effect::Release { .. });
    assert_eq!(story.sim.count(released), 0);
    let up = story.sim.submit(Some(7), button(false));
    assert!(story.sim.was_dispatched(up), "the button was still down");
}

/// What is enough for now stays enough when the window changes, and not when control connects again.
/// Then relative input waits for a current picture too, as before ADR-0034.
#[test]
fn what_is_enough_for_now_ends_with_its_connection() {
    for (reconnects, is_open) in [(false, true), (true, false)] {
        let mut story = Story::new(CoordinateMode::Relative);
        let events = story.turn(LATER);
        story.sim.send_batch(events);
        story.sim.run(300 * MS);
        story.is_right("the picture of the turn");
        if reconnects {
            let end = story.is_disconnected();
            story.sim.send(end);
            story.sim.attempt(Subsystem::Control);
        } else {
            let window = Some(area(800.0, 1_100.0));
            story.sim.ui(UiEvent::AreaChanged(window));
            let window = Some(area(800.0, 1_200.0));
            story.sim.ui(UiEvent::AreaChanged(window));
        }
        story.rests();
        if is_open {
            story.is_right("resized");
        } else {
            story.is_closed_until_the_next_picture("another connection");
        }
    }
}

/// The same report again, and the picture has not turned for it. So it is not even enough for now.
#[test]
fn one_turn_is_enough_for_now_only_once() {
    let mut story = Story::new(CoordinateMode::Relative);
    let events = story.turn(LATER);
    story.sim.send_batch(events);
    story.sim.run(300 * MS);
    story.is_right("the picture of the turn");
    story.sees_change(story.sim.now);
    let report = story.report();
    story.sim.send(report);
    story.rests();
    story.is_closed_until_the_next_picture("the second report");
}

/// Relative input opened with the picture of a turn, and nobody has read the phone. Then the
/// backend can do positions. They need a picture from after the report, as if it had been heard
/// before the picture.
#[test]
fn positions_that_come_later_need_the_next_picture() {
    for next in WITH_POSITIONS {
        for reconnects in [false, true] {
            let context = format!("then {next:?}, reconnects: {reconnects}");
            let mut story = Story::new(CoordinateMode::Relative);
            let events = story.turn(LATER);
            story.sim.send_batch(events);
            story.sim.run(300 * MS);
            story.is_right(&context);
            story.turns_upside_down();
            story.sim.run(5 * S);

            story.gains_positions(next, reconnects);
            story.sim.run(3 * S);
            story.is_closed_until_the_next_picture(&context);
        }
    }
}

/// No barrier can begin, because the window is minimized. The checks go on and read the phone. If
/// they saw a second turn, the picture of the first one gives no positions.
#[test]
fn checks_with_a_minimized_window_notice_a_second_turn() {
    let starts = WITH_POSITIONS.map(|mode| (mode, mode));
    let later = WITH_POSITIONS.map(|mode| (CoordinateMode::Relative, mode));
    for (first, mode) in starts.into_iter().chain(later) {
        for turns_again in [None, Some(false), Some(true)] {
            let context = format!("{first:?} first, second turn, seen by a check: {turns_again:?}");
            let mut story = Story::new(first);
            story.sim.ui(UiEvent::AreaChanged(None));
            let events = story.turn(LATER);
            story.sim.send_batch(events);
            story.sim.run(10 * S);
            if let Some(is_seen) = turns_again {
                story.turns_upside_down();
                if is_seen {
                    story.sim.run(10 * S);
                }
            }
            if first != mode {
                story.gains_positions(mode, false);
            }
            let window = Some(area(800.0, 1_200.0));
            story.sim.ui(UiEvent::AreaChanged(window));
            story.sim.run(900 * MS);
            if turns_again.is_some() {
                story.is_closed_until_the_next_picture(&context);
            } else {
                story.shows_the_turn(&context);
            }
        }
    }
}

/// Something has said "landscape left" after the turn, but nobody could use that answer, or nobody
/// waited for it. Then the phone makes a half turn that nobody reports, or it does not. The picture
/// gives no positions either way.
#[test]
fn an_answer_that_nobody_can_use_still_tells_the_direction() {
    type Answers = fn(&mut Story, Vec<Event>);
    let ways: [(&str, Answers); 8] = [
        ("the user drags the edge of the window", |story, events| {
            story.sim.send_batch(events);
            for step in 0..200 {
                let window = Some(area(800.0, 1_000.0 + f64::from(step)));
                story.sim.ui(UiEvent::AreaChanged(window));
                story.sim.wait(16 * MS);
                if step % 10 == 0 {
                    story.sim.probe(0);
                }
            }
            assert_eq!(story.readings(), 0, "no barrier could begin");
        }),
        ("a slow check", |story, events| {
            story.sim.auto.read_state = false;
            while story.checks() == 0 {
                story.sim.run(10 * MS);
            }
            let (began_us, request_id) = story.sim.last_state_request();
            story.sim.send_batch(events);
            story.sim.wait(143 * MS);
            story.check_says(began_us, request_id, story.sim.now);
        }),
        ("a check right after the report", |story, events| {
            story.sim.auto.read_state = false;
            while story.checks() == 0 {
                story.sim.run(10 * MS);
            }
            let (began_us, request_id) = story.sim.last_state_request();
            story.sim.send_batch(events);
            story.sim.wait(35 * MS);
            story.check_says(began_us, request_id, story.sim.now);
        }),
        (
            "an old question, and a value from the future",
            |story, events| {
                story.sim.send_batch(events);
                story.sim.wait(55 * MS);
                assert_eq!(story.readings(), 0);
                let observed_us = story.sim.now + 1;
                story.answers_an_old_question(observed_us);
            },
        ),
        ("an old question, and an old value", |story, events| {
            story.sim.send_batch(events);
            story.sim.wait(55 * MS);
            assert_eq!(story.readings(), 0);
            let observed_us = story.sim.now - 10 * MS;
            story.answers_an_old_question(observed_us);
        }),
        ("old values for the checks", |story, events| {
            story.sim.ui(UiEvent::AreaChanged(None));
            story.sim.send_batch(events);
            story.sim.auto.read_state = false;
            while story.checks() == 0 {
                story.sim.run(10 * MS);
            }
            let (began_us, request_id) = story.sim.last_state_request();
            story.check_says(began_us, request_id, began_us - MS);
        }),
        ("a check that brings new abilities", |story, events| {
            story.sim.ui(UiEvent::AreaChanged(None));
            story.sim.send_batch(events);
            story.sim.auto.read_state = false;
            while story.checks() == 0 {
                story.sim.run(10 * MS);
            }
            story.sim.capabilities.capability_revision += 1;
            let (began_us, request_id) = story.sim.last_state_request();
            story.check_says(began_us, request_id, story.sim.now);
        }),
        ("a check before the report", |story, mut events| {
            story.sim.ui(UiEvent::AreaChanged(None));
            let report = events.remove(0);
            story.sim.send_batch(events);
            story.sim.run(900 * MS);
            assert!(story.checks() > 0);
            story.report_later = Some(report);
        }),
    ];
    for (what, answers) in ways {
        for mode in WITH_POSITIONS {
            for turns_again in [false, true] {
                let context = format!("{what}, second turn: {turns_again}");
                let mut story = Story::new(mode);
                let events = story.turn(LATER);
                story.sim.clear();
                story.sim.auto.read_geometry = false;
                answers(&mut story, events);
                if turns_again {
                    story.turns_upside_down();
                }
                story.sim.auto.read_geometry = true;
                if let Some(report) = story.report_later.take() {
                    story.sim.send(report);
                }
                let window = Some(area(800.0, 1_200.0));
                story.sim.ui(UiEvent::AreaChanged(window));
                if story.readings() > 0 {
                    let (request_id, reading) =
                        (story.sim.geometry_request(), story.sim.geometry_reading());
                    story.sim.control(ControlEvent::GeometryRead {
                        request_id,
                        reading,
                    });
                }
                story.sim.run(2 * S);
                if turns_again {
                    story.is_closed_until_the_next_picture(&context);
                } else {
                    story.shows_the_turn(&context);
                }
            }
        }
    }
}

/// Two checks read the phone before the state hears the report, which is almost a second old. They
/// saw the second turn, which nobody reports, so the picture shows only the first one.
#[test]
fn two_directions_before_the_report_use_the_picture_up() {
    for mode in WITH_POSITIONS {
        for turns_again in [false, true] {
            let context = format!("second turn before the report: {turns_again}");
            let mut story = Story::new(mode);
            story.sim.ui(UiEvent::AreaChanged(None));
            story.sim.auto.read_state = false;
            story.sim.clear();
            while story.checks() == 0 {
                story.sim.run(MS);
            }
            let (began_us, request_id) = story.sim.last_state_request();
            // The next check comes a second after this one, so the phone turns while this one runs.
            story.sim.wait(5 * MS);
            let seen_us = story.sim.now;
            let mut events = story.turn(LATER);
            let report = events.remove(0);
            story.sim.send_batch(events);
            story.sim.clear();
            story.check_says(began_us, request_id, story.sim.now);
            if turns_again {
                story.turns_upside_down();
            }
            while story.checks() == 0 {
                story.sim.run(MS);
            }
            assert!(story.sim.now - seen_us < S, "{mode:?}, the report counts");
            story.sim.send(report);
            let window = Some(area(800.0, 1_200.0));
            story.sim.ui(UiEvent::AreaChanged(window));
            story.sim.run(800 * MS);
            if turns_again {
                story.is_closed_until_the_next_picture(&context);
            } else {
                story.shows_the_turn(&context);
            }
        }
    }
}

/// Nobody knows when metrics were read that come after their limit. So they contradict nothing that
/// was heard in time.
#[test]
fn metrics_that_come_too_late_show_no_second_turn() {
    for mode in WITH_POSITIONS {
        for is_late in [true, false] {
            let mut story = Story::new(mode);
            story.sim.ui(UiEvent::AreaChanged(None));
            let events = story.turn(LATER);
            story.sim.send_batch(events);
            story.sim.run(S);
            story.sim.auto.read_state = false;
            story.sim.clear();
            while story.checks() == 0 {
                story.sim.run(10 * MS);
            }
            let (began_us, request_id) = story.sim.last_state_request();
            let mut reading = story.sim.state_reading();
            (reading.metrics, reading.are_metrics_late) = (Some(portrait()), is_late);
            story.sim.auto.read_state = true;
            story.sim.control(ControlEvent::StateRead {
                request_id,
                began_us,
                result: Ok(Box::new(reading)),
            });
            let window = Some(area(800.0, 1_200.0));
            story.sim.ui(UiEvent::AreaChanged(window));
            story.sim.run(2 * S);
            if is_late {
                story.shows_the_turn("the old window came too late");
            } else {
                story.is_closed_until_the_next_picture("the window turned back");
            }
        }
    }
}

/// The report is heard long before the picture. 50 ms after it, the window of the phone is still the
/// old one, and later it is the new one. So the phone turned after the report, and the picture, which
/// had arrived before it, shows another turn.
#[test]
fn an_old_window_after_the_report_shows_a_second_turn() {
    for mode in WITH_POSITIONS {
        for (answer_us, is_known) in [(49 * MS, true), (51 * MS, false)] {
            let mut story = Story::new(mode);
            story.sim.auto.read_state = false;
            story.sim.clear();
            while story.checks() == 0 {
                story.sim.run(MS);
            }
            let (_, request_id) = story.sim.last_state_request();
            let mut events = story.turn(LATER);
            let pictures = events.split_off(1);
            story.sim.send_batch(events);
            story.sim.wait(answer_us);
            story.turn_window(Orientation::Portrait);
            let now_us = story.sim.now;
            story.check_says(now_us, request_id, now_us);
            story.turn_window(Orientation::LandscapeLeft);
            story.sim.run(S);
            story.sim.send_batch(pictures);
            story.sim.run(800 * MS);
            if is_known {
                story.shows_the_turn("the window was a little late");
            } else {
                story.is_closed_until_the_next_picture("the phone turned after the report");
            }
        }
    }
}

/// What the first backend said about the direction means nothing to the second one.
#[test]
fn another_backend_has_heard_no_direction() {
    for mode in WITH_POSITIONS {
        let mut story = Story::new(mode);
        let events = story.turn(LATER);
        story.sim.send_batch(events);
        story.sim.run(300 * MS);
        story.shows_the_turn("the first backend");

        // It is portrait again, and the second backend cannot tell a direction there.
        story.turn_window(Orientation::Portrait);
        story.sim.orientation = None;
        story.sim.user(UserEvent::SelectControl(second_target()));
        let now_us = story.sim.now;
        let events = story.picture(PORTRAIT_FRAME, now_us);
        story.sim.send_batch(events.into());
        story.sim.run(S);
        story.sim.frame();
        story.sim.run(S);
        story.sim.confirm();
        story.sim.run(S);
        assert_eq!(story.sim.validity(), Some(TransformValidity::Ambiguous));
        let (sender, receiver) = backend_events(story.sim.session, story.sim.control_epoch());
        (story.sender, story.receiver) = (sender, receiver);

        let seen_us = story.sim.now;
        story.sees_change(seen_us);
        story.turn_window(Orientation::LandscapeRight);
        story.sim.wait(LATER);
        let mut events = story.picture(LANDSCAPE_FRAME, seen_us + LATER).to_vec();
        story.sim.wait(5 * MS);
        events.push(story.report());
        story.sim.send_batch(events);
        story.sim.run(800 * MS);
        story.shows_the_turn("one turn with the second backend");
    }
}

/// A picture from the microsecond in which the state heard of the turn is not newer, because nobody
/// knows which one was first. One from a microsecond later is. An answer that nobody had asked for
/// comes later and changes nothing.
#[test]
fn a_picture_from_the_time_of_the_report_is_not_newer() {
    for mode in WITH_POSITIONS {
        for from_answer in [false, true] {
            for later_us in [0, 1] {
                let mut story = Story::hears_of_a_turn(mode);
                let answered_us = story.sim.now;
                story.answers_an_old_question(answered_us);
                story.sim.wait(5 * MS);
                let from_us = if from_answer {
                    answered_us
                } else {
                    answered_us - 55 * MS
                };
                let frame = Frame {
                    received_us: from_us + later_us,
                    ..story.sim.next_frame()
                };
                story.sim.last_frame = Some(frame);
                let presented = story.stream(StreamEvent::FramePresented(frame));
                story.sim.send(presented);
                story.sim.auto.read_geometry = true;
                let window = Some(area(900.0, 1_200.0));
                story.sim.ui(UiEvent::AreaChanged(window));
                let window = Some(area(800.0, 1_200.0));
                story.sim.ui(UiEvent::AreaChanged(window));
                story.sim.run(800 * MS);
                let context = format!("{later_us} us, from the answer: {from_answer}");
                if from_answer || later_us > 0 {
                    story.is_right(&context);
                } else {
                    story.is_closed_until_the_next_picture(&context);
                }
            }
        }
    }
}

/// Two checks differ while a barrier without positions waits for its picture. Nothing depends on
/// the direction, so the barrier goes on.
#[test]
fn a_second_turn_does_not_stop_relative_input() {
    let mut story = Story::new(CoordinateMode::Relative);
    let events = story.turn(LATER);
    story.sim.auto.present = false;
    story.sim.send_batch(events);
    story.sim.run(900 * MS);
    let request = story.sim.presentation();
    story.turns_upside_down();
    story.sim.run(900 * MS);
    assert!(story.checks() > 1 && !story.sim.is_open());
    story.sim.auto.present = true;
    story.sim.acknowledge(&request);
    story.sim.run(100 * MS);
    story.is_right("the checks saw two directions");
}

/// The picture is heard first, and its barrier gets answers without a direction, or from the old
/// window. Then the report comes. The picture had its chance, so it does not count by its turn.
#[test]
fn a_barrier_in_vain_before_the_report_uses_the_picture_up() {
    for mode in WITH_POSITIONS {
        for answer in [Answer::OldWindow, Answer::Nothing] {
            for answers in [1, 2] {
                let context = format!("{answer:?}, {answers} answers");
                let mut story = Story::new(mode);
                let mut events = story.turn(LATER);
                let report = events.remove(0);
                story.sim.clear();
                story.sim.auto.read_geometry = false;
                story.sim.send_batch(events);
                story.sim.wait(55 * MS);
                for _ in 0..answers {
                    let answer = story.answer(answer);
                    story.sim.send(answer);
                    story.sim.wait(5 * MS);
                }
                story.turns_upside_down();
                story.sim.send(report);
                story.sim.run(800 * MS);
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

/// A `Both` backend without a tested direction never has positions. Its relative part opens with the
/// next picture, and later pictures start no other barrier.
#[test]
fn relative_input_of_a_backend_without_directions_waits_for_the_next_picture() {
    for is_known in [false, true] {
        let mut story = Story::new(CoordinateMode::Both);
        if is_known {
            story.sim.verify([None; 4]);
        }
        let events = story.turn(LATER);
        if !is_known {
            story.sim.orientation = None;
        }
        story.sim.send_batch(events);
        story.rests();
        assert!(!story.sim.is_open(), "known: {is_known}");
        let mut epochs = Vec::new();
        for _ in 0..20 {
            story.sim.frame();
            story.sim.run(100 * MS);
            assert!(story.sim.is_open(), "{is_known}: {:?}", story.sim.causes());
            assert!(story.sim.accepts(None, tap()).is_err(), "no positions");
            epochs.push(story.sim.state.geometry().map(|s| s.geometry_epoch()));
        }
        let input = story.sim.submit(None, motion());
        assert!(story.sim.was_dispatched(input), "known: {is_known}");
        epochs.dedup();
        assert_eq!(epochs.len(), 1, "known: {is_known}");
    }
}

/// The next picture comes 55 ms after the report. The readings that come after it contradict it, or
/// they are too old. So it does not count either. Here the phone then makes a half turn that nobody
/// has reported yet, and that picture would show the wrong end.
#[test]
fn a_picture_from_during_the_barrier_counts_no_more_than_the_first() {
    for mode in WITH_POSITIONS {
        for is_old in [false, true] {
            let mut story = Story::new(mode);
            let events = story.turn(LATER);
            let read_us = story.sim.now - 30 * MS;
            if !is_old {
                story.turn_window(Orientation::Portrait);
            }
            story.sim.auto.read_geometry = false;
            story.sim.clear();
            story.sim.send_batch(events);
            let mut reads = 0;
            for elapsed in 1..=100 {
                story.sim.wait(MS);
                if elapsed == 55 {
                    story.sim.frame();
                }
                let asked = story
                    .sim
                    .count(|effect| matches!(effect, Effect::ReadGeometry { .. }));
                if elapsed % 10 == 0 && asked > reads {
                    reads = asked;
                    let request_id = story.sim.geometry_request();
                    let mut reading = story.sim.geometry_reading();
                    for orientation in reading.orientations.iter_mut().flatten() {
                        orientation.observed_us = if is_old { read_us } else { story.sim.now };
                    }
                    story.sim.control(ControlEvent::GeometryRead {
                        request_id,
                        reading,
                    });
                }
            }
            assert_eq!(reads, if is_old { 4 } else { 2 }, "{mode:?}: {is_old}");
            story.turn_window(Orientation::LandscapeRight);
            story.sim.auto.read_geometry = true;
            // Until the next check has read the phone.
            for _ in 0..100 {
                story.sim.run(20 * MS);
                let input = story.sim.submit(None, tap());
                assert!(!story.sim.was_dispatched(input), "{mode:?}: {is_old}");
            }
            if is_old {
                // After four answers from before their questions, a barrier waits for a change.
                story.sim.frame();
                story.sim.run(2 * S);
                assert!(!story.sim.is_open(), "{mode:?}");
                story.sees_change(story.sim.now);
                let report = story.report();
                story.sim.send(report);
                story.sim.run(300 * MS);
            }
            story.is_closed_until_the_next_picture("the picture of the first turn");
        }
    }
}

// --- A heartbeat or a new connection before the report -------------------------------------------

/// The phone turns just before a heartbeat reads it, and nobody has reported the turn yet. Returns
/// the time of the reading.
fn turned_before_a_heartbeat(story: &mut Story) -> u64 {
    story.sim.run(S);
    while story.sim.state_request_us() + 950 * MS != story.sim.now {
        story.sim.run(MS);
    }
    story.turn_window(Orientation::LandscapeLeft);
    assert!(story.sim.is_open(), "nobody knows of the turn");
    story.sim.run(50 * MS);
    assert!(!story.sim.is_open(), "the reading is another one");
    story.sim.now
}

/// From such a reading on, a picture has to be later than the reading, whatever the report says
/// about the time of the change (ADR-0034, condition 3).
#[test]
fn a_reading_before_the_report_is_a_doubt_too() {
    for mode in WITH_POSITIONS {
        for (arrived_us, is_enough) in [(-10, false), (0, false), (1, true)] {
            let mut story = Story::new(mode);
            let read_us = turned_before_a_heartbeat(&mut story);
            story.sees_change(read_us - 20 * MS);
            let at_us = read_us.strict_add_signed(arrived_us);
            let mut events = story.picture(LANDSCAPE_FRAME, at_us).to_vec();
            story.sim.wait(25 * MS);
            events.push(story.report());
            story.sim.send_batch(events);
            story.rests();
            let context = format!("the picture {arrived_us} us after the reading");
            if is_enough {
                story.shows_the_turn(&context);
            } else {
                story.is_closed_until_the_next_picture(&context);
            }
        }
    }
}

/// The heartbeat saw the first turn, and the report is about a half turn after it. The only picture
/// is the one of the first turn. It turned, but the readings of the barrier differ from the one of
/// the heartbeat in a way that no picture shows.
#[test]
fn a_report_explains_no_other_reading() {
    for mode in WITH_POSITIONS {
        let mut story = Story::new(mode);
        let read_us = turned_before_a_heartbeat(&mut story);
        story.turn_window(Orientation::LandscapeRight);
        story.sees_change(read_us + 10 * MS);
        let mut events = story.picture(LANDSCAPE_FRAME, read_us + 20 * MS).to_vec();
        story.sim.wait(25 * MS);
        events.push(story.report());
        story.sim.send_batch(events);
        story.rests();
        story.is_closed_until_the_next_picture("the picture of the first turn");
    }
}

/// The same with an answer of the barrier that came too late to count. It had no direction, but its
/// metrics showed the first turn.
#[test]
fn a_report_does_not_explain_late_metrics() {
    for mode in WITH_POSITIONS {
        let mut story = Story::new(mode);
        story.sim.auto.read_geometry = false;
        story.sim.clear();
        let window = Some(area(900.0, 1_200.0));
        story.sim.ui(UiEvent::AreaChanged(window));
        story.sim.wait(55 * MS);
        assert_eq!(story.readings(), 1);
        let mut reading = story.sim.geometry_reading();
        reading.metrics = Some(DeviceMetrics {
            rotation: Rotation::R90,
            ..landscape()
        });
        (reading.orientations, reading.is_late) = ([None; 2], true);
        let request_id = story.sim.geometry_request();
        story.sim.control(ControlEvent::GeometryRead {
            request_id,
            reading,
        });
        story.sim.wait(5 * MS);

        let events = story.turn(LATER);
        story.sim.auto.read_geometry = true;
        story.sim.send_batch(events);
        story.sim.run(800 * MS);
        let window = Some(area(800.0, 1_200.0));
        story.sim.ui(UiEvent::AreaChanged(window));
        story.sim.run(800 * MS);
        story.is_closed_until_the_next_picture("the phone turned twice");
    }
}

/// Nobody listened while the connection was away. So the first report of the next one may not be
/// the first change: here, the phone turned in between, its picture was not presented, and the one
/// that is reported is a half turn. A picture of the first turn arrives after that.
#[test]
fn a_new_connection_has_not_heard_of_everything() {
    for mode in MODES {
        let mut story = Story::new(mode);
        story
            .sender
            .send(BackendEventKind::Disconnected, story.sim.now);
        let end = story.report();
        story.sim.send(end);
        story.turn_window(Orientation::LandscapeLeft);
        story.sim.run(100 * MS);
        story.sim.auto.present = false;
        let old_epoch = story.sim.control_epoch();
        story.sim.attempt(Subsystem::Control);
        assert!(story.sim.control_epoch() > old_epoch, "{mode:?}");
        let (sender, receiver) = backend_events(story.sim.session, story.sim.control_epoch());
        (story.sender, story.receiver) = (sender, receiver);

        let seen_us = story.sim.now;
        story.sees_change(seen_us);
        story.turn_window(Orientation::LandscapeRight);
        story.sim.wait(LATER);
        let mut events = story.picture(LANDSCAPE_FRAME, seen_us + LATER).to_vec();
        story.sim.wait(5 * MS);
        events.push(story.report());
        story.sim.auto.present = true;
        story.sim.send_batch(events);
        story.rests();
        story.is_closed_until_the_next_picture("the picture of the turn that nobody reported");

        // After a snapshot of this connection, a report is the first sign again.
        story.turn_window(Orientation::Portrait);
        let seen_us = story.sim.now;
        story.sees_change(seen_us);
        story.sim.wait(LATER);
        let mut events = story.picture(PORTRAIT_FRAME, seen_us + LATER).to_vec();
        events.push(story.report());
        story.sim.send_batch(events);
        story.rests();
        story.shows_the_turn("the next turn");
    }
}

// --- The actor and the mock ----------------------------------------------------------------------

/// The actor hears the report of the mock and the picture in one turn of its loop.
#[test]
fn rt_02_05_the_actor_hears_both_at_once() {
    for mode in MODES {
        // The picture of the turn is enough without positions (ADR-0035).
        let has_no_positions = mode == CoordinateMode::Relative;
        for (stall_us, is_enough) in [(LATER, has_no_positions), (0, false)] {
            let mut rig = Rig::active(mode, |_| {});
            rig.is_strict = true;
            rig.run(MS);
            let before = rig.stage().batches.len();
            rig.fault(Fault::GeometryChanged(Some(landscape())));
            rig.stage().orientation = Some(Orientation::LandscapeLeft);
            rig.sleep(stall_us);
            let crop = Crop {
                left_px: 0,
                top_px: 0,
                size: LANDSCAPE_FRAME,
            };
            let turned = |frame: Frame| Frame {
                geometry_revision: 2,
                size: LANDSCAPE_FRAME,
                crop,
                ..frame
            };
            let frame = turned(rig.next_frame());
            rig.stream(StreamEvent::FramePresented(frame));
            rig.stall(5 * MS);
            let is_report = |event: &Event| {
                let Event::Control { event, .. } = event else {
                    return false;
                };
                matches!(event, ControlEvent::Observed(_))
            };
            let is_picture = |event: &Event| {
                let Event::Stream { event, .. } = event else {
                    return false;
                };
                matches!(event, StreamEvent::FramePresented(_))
            };
            let has_both = |(_, batch): &(u64, Vec<Event>)| {
                batch.iter().any(is_report) && batch.iter().any(is_picture)
            };
            assert!(rig.stage().batches[before..].iter().any(has_both));
            rig.run(60 * S);
            let causes = rig.state().closing_causes();
            assert_eq!(rig.is_open(), is_enough, "{mode:?}: {causes:?}");
            if !is_enough {
                let frame = turned(rig.next_frame());
                rig.stream(StreamEvent::FramePresented(frame));
                rig.run(300 * MS);
                assert!(rig.is_open(), "{mode:?}");
            }
            let snapshot = *rig.state().geometry().expect("a snapshot");
            assert_eq!(snapshot.frame_size(), LANDSCAPE_FRAME);
            let command = if mode == CoordinateMode::Relative {
                scroll(None)
            } else {
                assert_eq!(snapshot.orientation(), Some(Orientation::LandscapeLeft));
                tap()
            };
            let input = rig.give(None, command);
            rig.run(50 * MS);
            let outcome = rig.outcome(input);
            assert!(
                matches!(outcome, Some(CommandOutcome::Dispatched(_))),
                "{mode:?}: {outcome:?}"
            );
            rig.check();
            rig.check_replay();
        }
    }
}
