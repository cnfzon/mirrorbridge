//! CR-67B: what a time with only relative input leaves behind for the positions after it.
//!
//! A backend can change between abilities in one session. While it takes no positions, nobody looks
//! at the direction of the snapshot. When positions come back, the snapshot, the picture and the
//! report that the state still holds decide where a tap lands. These orders were found by the third
//! independent review of this correction. In each of them an exception for relative input moved the
//! time at which a barrier used up the report, and that decided about positions later.
//!
//! The state takes its events in a given order here. `stale_picture.rs` has the same subject with
//! the actor and a phone. Virtual time only, nothing here measures a real phone.

mod support;

use mirrorbridge_contracts::{BackendEventKind, CoordinateMode, Delivery, Orientation};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    CommandOutcome, ControlEvent, Crop, Effect, Event, Frame, PipelineHealth, PresentationRequest,
    StreamEvent,
};
use support::{capabilities, landscape, portrait, tap, Sim, LANDSCAPE_FRAME, MS, PORTRAIT_FRAME};
use CoordinateMode::{Both, Relative};
use Orientation::{LandscapeLeft, LandscapeRight, Portrait};

const S: u64 = 1_000 * MS;
const WITH_POSITIONS: [CoordinateMode; 2] = [CoordinateMode::Absolute, Both];

/// A session whose backend changes its abilities and reports its turns. The test answers the
/// checks, at most one in 20 ms.
struct Scene {
    sim: Sim,
    reports: BackendEventSender,
    watcher: BackendEventReceiver,
    /// How much of the log the answers have seen.
    seen: usize,
}

impl Scene {
    /// The first connection, open since a millisecond.
    fn new(mode: CoordinateMode) -> Self {
        let mut sim = Sim::active(mode);
        sim.wait(MS);
        let (reports, watcher) = backend_events(sim.session, sim.control_epoch());
        sim.auto.read_state = false;
        Self {
            sim,
            reports,
            watcher,
            seen: 0,
        }
    }

    /// Positions in landscape left, and then only relative input in portrait. Both turns were
    /// reported, and a picture came after each of them.
    fn without_positions(mode: CoordinateMode) -> Self {
        let mut scene = Self::new(mode);
        scene.turns_and_shows_it_later(LandscapeLeft);
        assert_eq!(scene.position(), Some(LandscapeLeft));
        scene.changes_mode(Relative);
        scene.passes(200 * MS);
        scene.turns_and_shows_it_later(Portrait);
        assert!(scene.sim.is_open());
        scene
    }

    fn observed(&mut self) -> Event {
        Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(self.watcher.read())),
        }
    }

    /// The backend answers every check that it has not answered yet.
    fn answers(&mut self) {
        while let Some((began_us, effect)) = self.sim.log.get(self.seen).cloned() {
            self.seen += 1;
            if let Effect::ReadState { request_id, .. } = effect {
                let reading = self.sim.state_reading();
                self.sim.control(ControlEvent::StateRead {
                    request_id,
                    began_us,
                    result: Ok(Box::new(reading)),
                });
            }
        }
    }

    fn passes(&mut self, us: u64) {
        let end_us = self.sim.now + us;
        while self.sim.now < end_us {
            self.sim.probe(0);
            self.sim.wait((20 * MS).min(end_us - self.sim.now));
            self.answers();
        }
    }

    fn changes_mode(&mut self, mode: CoordinateMode) {
        let capability_revision = self.sim.capabilities.capability_revision + 1;
        self.sim.capabilities = capabilities(mode);
        self.sim.capabilities.capability_revision = capability_revision;
        self.reports.send(
            BackendEventKind::CapabilitiesChanged {
                capability_revision,
            },
            self.sim.now,
        );
        let event = self.observed();
        self.sim.send(event);
        self.answers();
    }

    /// The phone turns. Nobody says so.
    fn turns(&mut self, to: Orientation) {
        let is_portrait = to == Portrait;
        self.sim.metrics = Some(if is_portrait { portrait() } else { landscape() });
        self.sim.orientation = Some(to);
    }

    fn turns_and_reports(&mut self, to: Orientation) {
        self.turns(to);
        let now_us = self.sim.now;
        self.reports.send(BackendEventKind::GeometryChanged, now_us);
    }

    /// The pictures have the shape of this direction from now on.
    fn has_the_shape_of(&mut self, to: Orientation) {
        let size = if to == Portrait {
            PORTRAIT_FRAME
        } else {
            LANDSCAPE_FRAME
        };
        if self.sim.frame_size != size {
            self.sim.revision += 1;
            self.sim.frame_size = size;
            self.sim.crop = Crop {
                left_px: 0,
                top_px: 0,
                size,
            };
        }
    }

    /// A picture that came now, `older` geometry revisions before the newest one.
    fn picture(&mut self, older: u64) -> Event {
        let frame = self.sim.next_frame();
        let geometry_revision = frame.geometry_revision - older;
        Event::Stream {
            session_id: self.sim.session,
            stream_epoch: self.sim.stream_epoch(),
            event: StreamEvent::FramePresented(Frame {
                geometry_revision,
                ..frame
            }),
        }
    }

    fn shows(&mut self, older: u64) {
        let picture = self.picture(older);
        self.sim.send(picture);
    }

    /// The state hears of the turn, and the picture comes 10 ms after that.
    fn turns_and_shows_it_later(&mut self, to: Orientation) {
        self.turns_and_reports(to);
        let event = self.observed();
        self.sim.send(event);
        self.sim.wait(10 * MS);
        self.has_the_shape_of(to);
        self.shows(0);
        self.passes(300 * MS);
    }

    /// The state hears of the turn and of a picture that is 5 ms old at the same time.
    fn turns_and_shows_it_at_once(&mut self, to: Orientation) {
        self.turns_and_reports(to);
        self.sim.wait(20 * MS);
        self.has_the_shape_of(to);
        let picture = self.picture(0);
        self.sim.wait(5 * MS);
        let report = self.observed();
        self.sim.send_batch(vec![report, picture]);
        self.sim.probe(0);
    }

    fn layouts(&self) -> Vec<(u64, PresentationRequest)> {
        let layouts = self.sim.log.iter().filter_map(|(at_us, effect)| {
            let Effect::PresentGeometry(request) = effect else {
                return None;
            };
            Some((*at_us, *request))
        });
        layouts.collect()
    }

    /// The direction with which a tap goes out, if it does.
    fn position(&mut self) -> Option<Orientation> {
        let input = self.sim.submit(None, tap());
        let Some(CommandOutcome::Dispatched(command)) = self.sim.outcome(input) else {
            return None;
        };
        let geometry = self.sim.state.geometry();
        let direction = geometry.and_then(|snapshot| snapshot.orientation());
        self.sim
            .finish(command.sequence, Delivery::BackendAcknowledged);
        direction
    }
}

/// The phone turns to landscape left with only relative input. `then` something happens to the
/// stream. A current picture shows landscape left, and the phone makes a half turn that nobody
/// reports. Then positions come back. The picture still shows landscape left.
fn a_hidden_half_turn_after(present: bool, then: fn(&mut Scene)) {
    for mode in WITH_POSITIONS {
        let mut scene = Scene::without_positions(mode);
        scene.sim.auto.present = present;
        scene.turns_and_shows_it_at_once(LandscapeLeft);
        then(&mut scene);
        scene.shows(0);
        scene.sim.wait(20 * MS);
        scene.turns(LandscapeRight);
        scene.changes_mode(mode);
        for waited_us in [0, 300 * MS, 5 * S] {
            scene.passes(waited_us);
            assert_eq!(scene.position(), None, "{mode:?}, {waited_us} us later");
        }
        // The next report and the picture after it are enough.
        scene.turns_and_shows_it_later(LandscapeRight);
        assert_eq!(scene.position(), Some(LandscapeRight), "{mode:?}");
    }
}

#[test]
fn a_picture_of_an_older_shape_moves_no_barrier() {
    a_hidden_half_turn_after(true, |scene| {
        scene.sim.wait(60 * MS);
        scene.shows(1);
        scene.sim.wait(5 * MS);
    });
}

#[test]
fn a_short_problem_of_the_stream_moves_no_barrier() {
    a_hidden_half_turn_after(false, |scene| {
        scene.sim.wait(50 * MS);
        scene.sim.pipeline(PipelineHealth::Impaired);
        scene.sim.wait(5 * MS);
        scene.sim.auto.present = true;
        scene.sim.pipeline(PipelineHealth::Healthy);
    });
}

/// The other side: a current picture that no barrier has used yet. Positions open from it, without a
/// second picture. The window needs 16 ms for a layout.
#[test]
fn a_picture_that_waits_for_its_layout_gives_positions() {
    for mode in WITH_POSITIONS {
        let mut scene = Scene::without_positions(mode);
        scene.sim.auto.present = false;
        let earlier = scene.layouts().len();
        scene.turns_and_shows_it_at_once(LandscapeRight);
        scene.sim.wait(55 * MS);
        scene.shows(0);
        scene.sim.wait(11 * MS);
        let now_us = scene.sim.now;
        for (asked_us, request) in scene.layouts().split_off(earlier) {
            if asked_us + 16 * MS <= now_us {
                scene.sim.acknowledge(&request);
            }
        }
        scene.sim.wait(2 * MS);
        scene.sim.auto.present = true;
        scene.changes_mode(mode);
        scene.passes(5 * S);
        assert_eq!(scene.position(), Some(LandscapeRight), "{mode:?}");
    }
}

/// A current picture gives positions after a time without them, whatever the check that brought the
/// abilities said about the window.
#[test]
fn a_current_picture_gives_positions_after_a_time_without() {
    for mode in WITH_POSITIONS {
        for check in ["whole", "without metrics", "late metrics"] {
            let mut scene = Scene::new(mode);
            scene.passes(300 * MS);
            scene.changes_mode(Relative);
            scene.passes(300 * MS);
            scene.turns_and_shows_it_at_once(LandscapeLeft);
            scene.passes(300 * MS);
            let picture = scene.picture(0);
            scene.sim.wait(5 * MS);
            let capability_revision = scene.sim.capabilities.capability_revision + 1;
            scene.sim.capabilities = capabilities(mode);
            scene.sim.capabilities.capability_revision = capability_revision;
            let change = BackendEventKind::CapabilitiesChanged {
                capability_revision,
            };
            scene.reports.send(change, scene.sim.now);
            let event = scene.observed();
            scene.sim.send(event);
            let (began_us, request_id) = scene.sim.last_state_request();
            let mut reading = scene.sim.state_reading();
            match check {
                "whole" => {}
                "without metrics" => reading.metrics = None,
                _ => reading.are_metrics_late = true,
            }
            scene.seen = scene.sim.log.len();
            scene.sim.control(ControlEvent::StateRead {
                request_id,
                began_us,
                result: Ok(Box::new(reading)),
            });
            scene.sim.wait(5 * MS);
            scene.sim.send(picture);
            scene.passes(5 * S);
            let context = format!("{mode:?}, {check}");
            assert_eq!(scene.position(), Some(LandscapeLeft), "{context}");
        }
    }
}

/// One turn of the picture explains one report. A second one about a change before that turn needs
/// its own picture, also for relative input and also if a current picture came between them.
#[test]
fn one_turn_of_the_picture_explains_one_report() {
    let mut scene = Scene::new(Relative);
    scene.turns(LandscapeLeft);
    let first_us = scene.sim.now;
    scene.turns_and_shows_it_at_once(LandscapeLeft);
    scene.passes(200 * MS);
    scene.shows(0);
    scene.passes(200 * MS);
    assert!(scene.sim.is_open());
    let change = BackendEventKind::GeometryChanged;
    scene.reports.send(change, first_us + 10 * MS);
    let event = scene.observed();
    scene.sim.send(event);
    scene.passes(2 * S);
    assert!(!scene.sim.is_open());
    scene.shows(0);
    scene.passes(200 * MS);
    assert!(scene.sim.is_open());
}
