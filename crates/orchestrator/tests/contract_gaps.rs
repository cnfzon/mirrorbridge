//! Parts of accepted contracts that no test asserted before the audit of Master Task 007.6.2
//! (`docs/testing-matrix-audit.md`).
//!
//! The product was right in every case. Each test here fails with the change to the product that
//! the whole suite had let through before. All of it is simulated, in virtual time.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CoordinateMode, ErrorKind, InputGate, Orientation, SessionLifecycle,
    SessionState, StreamEligibility, StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    ClosingCause, Crop, Effect, Event, PartState, PipelineHealth, PipelineReport, Refusal, Report,
    SameDeviceProof, StreamEvent, Subsystem, TransformValidity, UiEvent, UserEvent,
};
use rig::Rig;
use support::{
    button, connect_failed, dpi, landscape, metrics, motion, other_target, size, tap, target, Auto,
    Sim, ALL_VERIFIED, LANDSCAPE_FRAME, MS, PORTRAIT_FRAME,
};

const PROOF: Option<SameDeviceProof> = Some(SameDeviceProof::for_test());
const STALE: Result<(), Refusal> = Err(Refusal::Rejected(ErrorKind::StaleGeometry));
const ABSOLUTE: [CoordinateMode; 2] = [CoordinateMode::Absolute, CoordinateMode::Both];

fn back_to_live(sim: &mut Sim) {
    sim.attempt(Subsystem::Stream);
    sim.connect_sender(PROOF);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
}

// --- ADR-0002 --------------------------------------------------------------------------------

/// The evidence of the old epoch proves nothing about the new one.
#[test]
fn rt_02_15_a_later_epoch_has_to_prove_itself_as_well() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.stream(StreamEvent::TransportClosed);
    sim.attempt(Subsystem::Stream);
    sim.connect_sender(PROOF);
    sim.pipeline(PipelineHealth::Healthy);
    for _ in 0..19 {
        sim.frame();
        let view = sim.view();
        assert_eq!(view.control.stream_eligibility, StreamEligibility::Closed);
        assert_eq!(view.presentation.stream, StreamState::Stalled);
        assert!(!sim.is_open());
        sim.wait(50 * MS);
    }
    sim.prove(2);
    sim.run(300 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

// --- ADR-0003 --------------------------------------------------------------------------------

fn pending() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.clear();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    assert_eq!(sim.gate(), InputGate::ReleasePending);
    sim
}

fn stays(sim: &Sim, event: &str) {
    assert!(sim.has(ClosingCause::ReleasePending), "{event}");
    assert!(!sim.is_open(), "{event}");
}

/// The events that the list of `rt_03_02` in `cleanup.rs` leaves out. Each one is current.
#[test]
fn rt_03_02_the_other_events_keep_a_pending_release_too() {
    let mut sim = pending();
    let session_id = sim.session;
    sim.send(Event::InputLost { session_id });
    stays(&sim, "lost input");

    for (gesture_id, command) in [
        (None, tap()),
        (Some(1), button(true)),
        (Some(1), button(false)),
        (None, motion()),
    ] {
        let mut sim = pending();
        sim.submit(gesture_id, command);
        stays(&sim, "a command");
    }

    for decoder in [PartState::Working, PartState::Failed] {
        let mut sim = pending();
        sim.stream(StreamEvent::PipelineReported(PipelineReport {
            decoder,
            renderer: PartState::Working,
            ..PipelineReport::default()
        }));
        stays(&sim, "a report of the decoder");
        sim.run(500 * MS);
        stays(&sim, "500 ms after the report");
    }

    // A new receiver and a new sender.
    let mut sim = pending();
    sim.stream(StreamEvent::TransportClosed);
    sim.reconnect_stream(PROOF);
    stays(&sim, "a new sender");

    // A new connection that fails first. Its own release is still to come.
    let mut sim = pending();
    sim.auto.connect = false;
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::Disconnected, sim.now);
    sim.observe(receiver.read());
    stays(&sim, "the end of the connection");
    sim.wait(700 * MS);
    sim.control(connect_failed(ErrorKind::Transient));
    stays(&sim, "a failed connection");
    sim.wait(2_000 * MS);
    sim.connected();
    stays(&sim, "a new connection");

    let mut sim = pending();
    sim.user(UserEvent::RetryControl);
    stays(&sim, "a retry by the user");
}

// --- ADR-0005 --------------------------------------------------------------------------------

/// The same as `rt_05_05` in `geometry.rs`, but nobody reports the turn. Only the next look at the
/// phone shows it. The old transform is wrong by 180 degrees.
#[test]
fn rt_05_05_a_reading_alone_shows_a_direct_turn() {
    for mode in ABSOLUTE {
        let mut sim = Sim::active_with(mode, |sim| {
            sim.frame_size = LANDSCAPE_FRAME;
            sim.crop.size = LANDSCAPE_FRAME;
            sim.metrics = Some(landscape());
            sim.orientation = Some(Orientation::LandscapeLeft);
        });
        let old = sim.envelope(None, tap());
        let epoch = sim.state.geometry_epoch();
        sim.orientation = Some(Orientation::LandscapeRight);
        // One interval of the health check, and the step of this loop.
        sim.run(1_100 * MS);
        assert!(sim.state.geometry_epoch() > epoch, "{mode:?}");
        assert!(!sim.is_open(), "{mode:?}");
        assert_eq!(sim.admit(&old), STALE, "{mode:?}");
        sim.run(1_000 * MS);
        assert!(!sim.is_open(), "{mode:?}: the picture may be older");
        sim.frame();
        sim.run(200 * MS);
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
    }
}

/// The same with the actor and the mock.
#[test]
fn rt_05_05_the_actor_notices_a_turn_that_nobody_reports() {
    for mode in ABSOLUTE {
        let mut rig = Rig::active(mode, |_| {});
        rig.run(20 * MS);
        let epoch = rig.state().geometry_epoch();
        rig.stage().orientation = Some(Orientation::PortraitUpsideDown);
        rig.run(1_100 * MS);
        assert!(rig.state().geometry_epoch() > epoch, "{mode:?}");
        assert!(!rig.is_open(), "{mode:?}");
        rig.check();
    }
}

/// One value at a time. In `rt_05_30` of `geometry.rs`, the crop and the frame change together.
#[test]
fn rt_05_30_each_value_of_the_crop_needs_a_new_snapshot() {
    type Change = fn(&mut Sim);
    let changes: [(&str, Change); 4] = [
        ("left", |sim| sim.crop.left_px = 100),
        ("top", |sim| sim.crop.top_px = 60),
        ("frame size", |sim| sim.frame_size = size(1_420, 2_620)),
        ("crop size", |sim| sim.crop.size = size(1_168, 2_528)),
    ];
    for (name, change) in changes {
        let mut sim = Sim::active_with(CoordinateMode::Both, |sim| {
            sim.frame_size = size(1_400, 2_600);
            sim.crop = Crop {
                left_px: 20,
                top_px: 20,
                size: PORTRAIT_FRAME,
            };
        });
        let old = *sim.state.geometry().expect("committed");
        let command = sim.envelope(None, tap());
        sim.wait(1);
        change(&mut sim);
        sim.frame();
        assert!(sim.state.geometry().is_none(), "{name}");
        assert_eq!(sim.admit(&command), STALE, "{name}");
        sim.run(100 * MS);
        let new = *sim.state.geometry().expect("committed");
        assert!(new.geometry_epoch() > old.geometry_epoch(), "{name}");
        assert_eq!(new.crop(), sim.crop, "{name}");
        assert!(sim.is_open(), "{name}");
    }
}

/// Without a reading of the orientation, only the shapes of the picture and the window disagree.
#[test]
fn rt_05_01_the_shapes_alone_are_a_mismatch() {
    let mut sim = Sim::new(CoordinateMode::Absolute);
    sim.verify(ALL_VERIFIED);
    sim.metrics = Some(landscape());
    sim.orientation = None;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.run(200 * MS);
    assert_eq!(sim.validity(), Some(TransformValidity::Invalid));
    assert_eq!(sim.reports(Report::GeometryMismatch), 1);
    assert!(sim.has(ClosingCause::GeometryPending));
}

/// In `geometry.rs` the picture and the window are both square. One of them is enough, because
/// nothing tells then how the picture is turned.
#[test]
fn rt_05_07_one_square_side_is_enough() {
    let cases = [
        ("the picture", size(1_000, 1_000), metrics(500.0, 505.0)),
        ("the window", size(1_000, 1_010), metrics(500.0, 500.0)),
    ];
    for (name, frame, window) in cases {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        sim.frame_size = frame;
        sim.crop.size = frame;
        sim.metrics = Some(window);
        sim.start(Some(target()));
        sim.go_live();
        sim.confirm();
        sim.run(200 * MS);
        assert_eq!(sim.validity(), Some(TransformValidity::Ambiguous), "{name}");
        assert!(sim.has(ClosingCause::GeometryPending), "{name}");
    }
}

/// Another phone with other metrics. Nothing of the old one is left, so the first picture is enough.
#[test]
fn rt_05_34_the_new_phone_starts_without_the_metrics_of_the_old_one() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    let other = metrics(393.0, 852.0);
    sim.metrics = Some(other);
    sim.wait(1);
    sim.user(UserEvent::SelectControl(other_target()));
    sim.run(300 * MS);
    sim.frame();
    sim.run(300 * MS);
    sim.confirm();
    sim.run(300 * MS);
    let new = sim.state.geometry().expect("committed");
    assert_eq!(new.metrics(), Some(other));
    assert_eq!(new.validity(), TransformValidity::Valid);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

// --- ADR-0006 --------------------------------------------------------------------------------

/// What the user sees after the fifth failure, and not only the state of the stream.
#[test]
fn rt_06_06_the_session_itself_is_faulted() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    for attempt in 1..=5 {
        sim.stream(StreamEvent::TransportClosed);
        assert_eq!(sim.view().state, SessionState::Reconnecting, "{attempt}");
        back_to_live(&mut sim);
    }
    sim.stream(StreamEvent::TransportClosed);
    for duration in [0, 3_600_000 * MS] {
        sim.wait(duration);
        assert_eq!(sim.view().presentation.stream, StreamState::Failed);
        assert_eq!(sim.view().state, SessionState::Faulted);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Running);
    }
}

/// A start of the receiver that waits for its time does not survive a stop.
#[test]
fn rt_06_09_no_receiver_starts_after_a_stop() {
    for failures in 1..=5 {
        let mut sim = Sim::active(CoordinateMode::Relative);
        for _ in 1..failures {
            sim.stream(StreamEvent::TransportClosed);
            back_to_live(&mut sim);
        }
        sim.stream(StreamEvent::TransportClosed);
        sim.auto = Auto::NONE;
        sim.clear();
        sim.user(UserEvent::Stop);
        for _ in 0..200 {
            assert!(!sim.reconnects(Subsystem::Stream), "{failures}");
            sim.wait(10 * MS);
        }
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        assert_eq!(sim.receiver_starts(), [], "{failures}");
        let connects = sim.count(|effect| matches!(effect, Effect::Connect { .. }));
        assert_eq!(connects, 0, "{failures}");
    }
}
