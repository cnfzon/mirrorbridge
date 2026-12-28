//! Geometry barrier, transform validity and command admission (ADR-0005,
//! ADR-0010 and D3 in the design record).
//!
//! The W4 records are test fixtures. No orientation is verified on a device.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlCommand, ControlState, CoordinateMode, Delivery, DeviceMetrics,
    ErrorKind, InputGate, NormalizedPoint, Orientation, Reliability, Rotation, SessionState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_coord::PixelSize;
use mirrorbridge_orchestrator::{
    may_dispatch, ClosingCause, ControlEvent, Crop, Effect, Event, GeometryReading,
    OrientationRecords, PipelineHealth, Refusal, Report, StreamEvent, Subsystem, TransformValidity,
    UiEvent, UserEvent, Versions,
};
use support::{
    acknowledgement, area, button, dpi, key, landscape, metrics, motion, other_target, portrait,
    scroll, size, tap, target, Sim, ALL_VERIFIED, CENTER, LANDSCAPE_FRAME, MS, NO_EVIDENCE,
    ORIENTATIONS, PORTRAIT_FRAME, VERSIONS,
};
use TransformValidity::{Ambiguous, Invalid, Valid};

const STALE_GEOMETRY: Result<(), Refusal> = Err(Refusal::Rejected(ErrorKind::StaleGeometry));

fn unsupported() -> Result<(), Refusal> {
    Err(Refusal::Rejected(ErrorKind::UnsupportedOperation))
}

fn is_landscape(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::LandscapeLeft | Orientation::LandscapeRight
    )
}

/// The phone, its picture and its window have this orientation from the start.
fn hold(sim: &mut Sim, orientation: Orientation) {
    let (picture, window) = if is_landscape(orientation) {
        (LANDSCAPE_FRAME, landscape())
    } else {
        (PORTRAIT_FRAME, portrait())
    };
    show(sim, picture, window);
    sim.orientation = Some(orientation);
}

fn show(sim: &mut Sim, picture: PixelSize, window: DeviceMetrics) {
    sim.frame_size = picture;
    sim.crop = Crop {
        left_px: 0,
        top_px: 0,
        size: picture,
    };
    sim.metrics = Some(window);
}

/// A live session with a confirmed target. The barrier had time to complete.
fn begin(sim: &mut Sim) {
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.run(200 * MS);
}

fn session(mode: CoordinateMode, records: [Option<Rotation>; 4], orientation: Orientation) -> Sim {
    let mut sim = Sim::new(mode);
    sim.verify(records);
    hold(&mut sim, orientation);
    begin(&mut sim);
    sim
}

/// The backend reports that the size or the orientation changed.
fn report_geometry(sim: &mut Sim) {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    // The sequence continues over several reports of one connection.
    for _ in 0..=sim.log.len() {
        sender.send(BackendEventKind::GeometryChanged, sim.now);
    }
    sim.observe(receiver.read());
}

fn assert_absolute_closed(sim: &mut Sim) {
    assert!(sim.has(ClosingCause::GeometryPending));
    assert!(sim.accepts(None, tap()).is_err());
    assert!(!sim.view().control.absolute_input);
}

#[test]
fn rt_05_01_a_portrait_picture_and_a_landscape_window_are_invalid() {
    let mut sim = Sim::new(CoordinateMode::Absolute);
    sim.verify(ALL_VERIFIED);
    show(&mut sim, PORTRAIT_FRAME, landscape());
    sim.orientation = Some(Orientation::LandscapeLeft);
    begin(&mut sim);
    assert_eq!(sim.validity(), Some(Invalid));
    assert_eq!(sim.reports(Report::GeometryMismatch), 1);
    assert_eq!(Report::GeometryMismatch.code(), "GEO-001");
    assert_absolute_closed(&mut sim);
}

/// The part of UT-C12 that the orchestrator decides: no second rotation.
#[test]
fn rt_05_02_an_upright_landscape_picture_is_not_rotated_again() {
    for orientation in [Orientation::LandscapeLeft, Orientation::LandscapeRight] {
        let mut sim = session(CoordinateMode::Absolute, ALL_VERIFIED, orientation);
        let snapshot = *sim.state.geometry().expect("committed");
        assert_eq!(snapshot.validity(), Valid);
        assert_eq!(snapshot.orientation(), Some(orientation));
        let transform = snapshot.transform().expect("valid");
        assert_eq!(transform.rotation(), Rotation::R0);
        let content = snapshot.content();
        let corner = mirrorbridge_coord::PhysicalPoint {
            x_px: content.left(),
            y_px: content.top(),
        };
        let mapped = transform.physical_to_device(corner).expect("inside");
        assert_eq!((mapped.x, mapped.y), (0.0, 0.0));
        assert_eq!(sim.accepts(None, tap()), Ok(()));
    }
}

#[test]
fn rt_05_03_left_and_right_without_a_record_are_ambiguous() {
    for orientation in [Orientation::LandscapeLeft, Orientation::LandscapeRight] {
        let mut sim = session(CoordinateMode::Absolute, [None; 4], orientation);
        assert_eq!(sim.validity(), Some(Ambiguous));
        assert_eq!(sim.state.geometry().and_then(|g| g.transform()), None);
        assert_absolute_closed(&mut sim);
    }
}

#[test]
fn rt_05_04_upside_down_does_not_follow_from_the_other_three() {
    let records = [
        Some(Rotation::R0),
        None,
        Some(Rotation::R0),
        Some(Rotation::R0),
    ];
    let mut sim = session(
        CoordinateMode::Absolute,
        records,
        Orientation::PortraitUpsideDown,
    );
    assert_eq!(sim.validity(), Some(Ambiguous));
    assert_absolute_closed(&mut sim);
    let sim = session(CoordinateMode::Absolute, records, Orientation::Portrait);
    assert_eq!(sim.validity(), Some(Valid));
}

/// A direct turn that the stream does not see.
fn turn_left_to_right(sim: &mut Sim) {
    sim.wait(1);
    sim.orientation = Some(Orientation::LandscapeRight);
    report_geometry(sim);
}

#[test]
fn rt_05_05_the_control_reading_starts_the_barrier_after_a_direct_turn() {
    let mut sim = session(
        CoordinateMode::Absolute,
        ALL_VERIFIED,
        Orientation::LandscapeLeft,
    );
    let old = sim.envelope(None, tap());
    assert_eq!(sim.admit(&old), Ok(()));
    let epoch = sim.state.geometry_epoch();
    turn_left_to_right(&mut sim);
    assert!(sim.has(ClosingCause::GeometryPending));
    assert!(sim.state.geometry_epoch() > epoch);
    assert_eq!(sim.admit(&old), STALE_GEOMETRY);

    sim.run(1_000 * MS);
    assert!(!sim.is_open(), "the picture may be older than the turn");
    sim.frame();
    sim.run(100 * MS);
    assert_eq!(sim.validity(), Some(Valid));
    let orientation = sim.state.geometry().and_then(|g| g.orientation());
    assert_eq!(orientation, Some(Orientation::LandscapeRight));
    assert!(sim.is_open());
    assert_eq!(sim.admit(&old), STALE_GEOMETRY);
}

#[test]
fn rt_05_06_a_matching_shape_with_an_unknown_orientation_is_ambiguous() {
    for orientation in [None, Some(Orientation::Unknown)] {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        sim.orientation = orientation;
        begin(&mut sim);
        assert_eq!(sim.validity(), Some(Ambiguous));
        assert_absolute_closed(&mut sim);
    }
}

#[test]
fn rt_05_07_a_square_picture_is_ambiguous() {
    for orientation in ORIENTATIONS {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        // With a phone-shaped window, the shape would already be wrong (P-12).
        show(&mut sim, size(1000, 1000), metrics(500.0, 500.0));
        sim.orientation = Some(orientation);
        begin(&mut sim);
        assert_eq!(sim.validity(), Some(Ambiguous), "{orientation:?}");
        assert_absolute_closed(&mut sim);
    }
}

#[test]
fn rt_05_08_the_ratio_may_differ_by_two_percent() {
    // The window is 1:2. A width of 1020 differs by exactly 2.0%.
    for (width, expected) in [
        (1019, Valid),
        (1020, Valid),
        (1021, Invalid),
        (981, Valid),
        (980, Valid),
        (979, Invalid),
    ] {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        show(&mut sim, size(width, 2000), metrics(400.0, 800.0));
        begin(&mut sim);
        assert_eq!(sim.validity(), Some(expected), "width {width}");
        assert_eq!(sim.is_open(), expected == Valid);
        assert_eq!(sim.reports(Report::GeometryMismatch), 0, "same class");
    }
}

#[test]
fn rt_05_09_two_different_readings_are_not_used() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    sim.auto.present = false;
    sim.clear();
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    sim.run(60 * MS);
    let request = sim.presentation();
    sim.orientation = Some(Orientation::PortraitUpsideDown);
    sim.acknowledge(&request);
    let restarted = sim.now;
    assert!(sim.state.geometry().is_none());
    assert_eq!(sim.reports(Report::GeometryDelayed), 0);
    sim.run(499 * MS);
    assert_eq!(sim.reports(Report::GeometryDelayed), 0);
    sim.run(restarted + 500 * MS - sim.now);
    assert_eq!(sim.reports(Report::GeometryDelayed), 1);
    assert!(sim.has(ClosingCause::GeometryPending));
    sim.run(5_000 * MS);
    assert!(sim.has(ClosingCause::GeometryPending));
    assert_eq!(sim.reports(Report::GeometryDelayed), 1);
}

#[test]
fn rt_05_09_a_reading_from_before_the_change_is_not_used() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    sim.auto.read_geometry = false;
    let mut before = sim.geometry_reading();
    sim.clear();
    sim.wait(1);
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    let changed = sim.now;
    sim.wait(50 * MS);
    for _ in 0..10 {
        let request_id = sim.geometry_request();
        for reading in before.orientations.iter_mut().flatten() {
            assert!(reading.observed_us < changed);
        }
        sim.control(ControlEvent::GeometryRead {
            request_id,
            reading: before,
        });
    }
    let reads = sim.count(|e| matches!(e, Effect::ReadGeometry { .. }));
    assert_eq!(reads, 4, "one read and three repetitions");
    sim.wait(changed + 500 * MS - sim.now - 1);
    assert_eq!(sim.reports(Report::GeometryDelayed), 0);
    sim.wait(1);
    assert_eq!(sim.reports(Report::GeometryDelayed), 1);
    assert!(sim.has(ClosingCause::GeometryPending));
    // The next change starts a new barrier.
    sim.auto.read_geometry = true;
    sim.prove(2);
    sim.run(300 * MS);
    sim.ui(UiEvent::AreaChanged(Some(area(500.0, 900.0))));
    sim.run(100 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// Check 5 needs a value before and after the presentation.
#[test]
fn one_reading_without_an_orientation_gives_no_transform() {
    for missing in [0, 1] {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.auto.read_geometry = false;
        sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
        sim.wait(50 * MS);
        for index in 0..2 {
            let mut reading = sim.geometry_reading();
            if index == missing {
                reading.orientations = [None; 2];
            }
            let request_id = sim.geometry_request();
            sim.control(ControlEvent::GeometryRead {
                request_id,
                reading,
            });
        }
        assert_eq!(sim.validity(), Some(Ambiguous), "{missing}");
        assert_absolute_closed(&mut sim);
    }
}

#[test]
fn a_reading_from_the_future_is_not_used() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    sim.auto.read_geometry = false;
    sim.clear();
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    sim.wait(50 * MS);
    let mut reading = sim.geometry_reading();
    for reading in reading.orientations.iter_mut().flatten() {
        reading.observed_us += 1;
    }
    let request_id = sim.geometry_request();
    sim.control(ControlEvent::GeometryRead {
        request_id,
        reading,
    });
    let reads = sim.count(|e| matches!(e, Effect::ReadGeometry { .. }));
    let presented = sim.count(|e| matches!(e, Effect::PresentGeometry(_)));
    assert_eq!((reads, presented), (2, 0), "read again");
}

/// `Unknown` is no orientation, so it does not look like a turn either.
#[test]
fn an_unknown_orientation_is_no_turn_and_forgets_nothing() {
    let mut sim = session(
        CoordinateMode::Both,
        ALL_VERIFIED,
        Orientation::LandscapeLeft,
    );
    sim.orientation = Some(Orientation::Unknown);
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    sim.run(100 * MS);
    let snapshot = sim.state.geometry().expect("no new frame is needed");
    assert_eq!(snapshot.orientation(), None);
    assert_eq!(snapshot.validity(), Ambiguous);

    // The last known direction still shows the turn after it.
    sim.orientation = Some(Orientation::LandscapeRight);
    sim.ui(UiEvent::AreaChanged(Some(area(500.0, 900.0))));
    sim.run(100 * MS);
    assert_eq!(sim.state.geometry(), None, "the picture may be old");
    sim.frame();
    sim.run(100 * MS);
    assert_eq!(sim.validity(), Some(Valid));
}

/// The picture and the window agree, but the backend reports another direction.
#[test]
fn a_reported_direction_that_fits_neither_shape_is_invalid() {
    for orientation in [Orientation::LandscapeLeft, Orientation::LandscapeRight] {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        sim.orientation = Some(orientation);
        begin(&mut sim);
        assert_eq!(sim.validity(), Some(Invalid), "{orientation:?}");
        assert_eq!(sim.reports(Report::GeometryMismatch), 1);
        assert_absolute_closed(&mut sim);
    }
}

/// The W4 record tells which rotation was tested. Another one was not.
#[test]
fn a_rotation_that_differs_from_the_record_is_ambiguous() {
    for (rotation, expected) in [
        (Rotation::R0, Valid),
        (Rotation::R90, Ambiguous),
        (Rotation::R180, Ambiguous),
        (Rotation::R270, Ambiguous),
    ] {
        let mut sim = Sim::new(CoordinateMode::Both);
        sim.verify(ALL_VERIFIED);
        sim.metrics = Some(mirrorbridge_contracts::DeviceMetrics {
            rotation,
            ..portrait()
        });
        begin(&mut sim);
        assert_eq!(sim.validity(), Some(expected), "{rotation:?}");
    }
}

#[test]
fn rt_05_10_only_the_interface_orientation_counts() {
    let mut sim = Sim::new(CoordinateMode::Absolute);
    sim.verify(ALL_VERIFIED);
    sim.orientation = Some(Orientation::Portrait);
    sim.device_orientation = Some(Orientation::LandscapeLeft); // Rotation lock.
    begin(&mut sim);
    assert_eq!(sim.validity(), Some(Valid));
    let orientation = sim.state.geometry().and_then(|g| g.orientation());
    assert_eq!(orientation, Some(Orientation::Portrait));

    // The device orientation alone proves nothing, also if it would fit.
    let mut sim = Sim::new(CoordinateMode::Absolute);
    sim.verify(ALL_VERIFIED);
    sim.orientation = None;
    sim.device_orientation = Some(Orientation::Portrait);
    begin(&mut sim);
    assert_eq!(sim.validity(), Some(Ambiguous));
    assert_absolute_closed(&mut sim);
}

#[test]
fn rt_05_11_a_relative_backend_needs_no_metrics() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    assert_eq!(sim.metrics, None);
    begin(&mut sim);
    assert_eq!(sim.view().state, SessionState::Active);
    assert!(sim.is_open());
    assert_eq!(
        sim.count(|e| matches!(e, Effect::ReadGeometry { .. })),
        0,
        "nothing to read"
    );
    assert_eq!(sim.accepts(None, motion()), Ok(()));
    assert_eq!(sim.accepts(None, tap()), unsupported());
    // ADR-0010: the position is ignored, and no valid transform is needed.
    assert_eq!(sim.accepts(None, scroll(None)), Ok(()));
    assert_eq!(sim.accepts(None, scroll(Some(CENTER))), Ok(()));
    // It still needs the current epoch and a point inside the range.
    let mut old = sim.envelope(None, scroll(Some(CENTER)));
    old.geometry_epoch -= 1;
    assert_eq!(sim.admit(&old), STALE_GEOMETRY);
    let outside = NormalizedPoint { x: 1.5, y: 0.5 };
    assert_eq!(
        sim.accepts(None, scroll(Some(outside))),
        Err(Refusal::Rejected(ErrorKind::InvalidArgument))
    );
}

#[test]
fn rt_05_12_both_is_limited_to_relative_commands_without_a_valid_transform() {
    let ambiguous = session(CoordinateMode::Both, [None; 4], Orientation::Portrait);
    assert_eq!(ambiguous.validity(), Some(Ambiguous));
    let mut failing = Sim::new(CoordinateMode::Both);
    failing.verify(ALL_VERIFIED);
    failing.metrics = None;
    begin(&mut failing);
    assert_eq!(failing.validity(), Some(Ambiguous));
    for mut sim in [ambiguous, failing] {
        assert!(sim.is_open(), "{:?}", sim.causes());
        for (gesture, command) in relative_commands() {
            assert_eq!(sim.accepts(gesture, command.clone()), Ok(()), "{command:?}");
        }
        for (gesture, command) in absolute_commands() {
            assert_eq!(
                sim.accepts(gesture, command.clone()),
                STALE_GEOMETRY,
                "{command:?}"
            );
        }
    }
}

/// KI-26, a record of today and no rule. The barrier completes without metrics, and nothing
/// starts it again when the same metrics come back. Input at a position stays closed until
/// another change. S4 has to start the barrier then (ADR-0005, point 7).
#[test]
fn ki_26_metrics_that_come_back_do_not_start_the_barrier_again() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        let mut sim = Sim::active(mode);
        let known = sim.metrics;
        let epoch = sim.control_epoch();
        let (sender, mut receiver) = backend_events(sim.session, epoch);
        let mut read_again = |sim: &mut Sim, kind| {
            sender.send(kind, sim.now);
            sim.observe(receiver.read());
            sim.run(100 * MS);
            sim.frame();
            sim.run(2_000 * MS);
        };
        sim.metrics = None;
        read_again(&mut sim, BackendEventKind::GeometryChanged);
        let is_open = mode == CoordinateMode::Both;
        assert_eq!((sim.validity(), sim.is_open()), (Some(Ambiguous), is_open));

        sim.metrics = known;
        sim.capabilities.capability_revision = 2;
        let kind = BackendEventKind::CapabilitiesChanged {
            capability_revision: 2,
        };
        read_again(&mut sim, kind);
        assert_eq!(sim.view().control.state, ControlState::Ready);
        assert_eq!((sim.validity(), sim.is_open()), (Some(Ambiguous), is_open));
        assert!(sim.accepts(None, tap()).is_err(), "{mode:?}");
    }
}

fn relative_commands() -> Vec<(Option<u64>, ControlCommand)> {
    vec![
        (None, motion()),
        (Some(1), button(true)),
        (None, scroll(None)),
        (None, key(true)),
    ]
}

fn absolute_commands() -> Vec<(Option<u64>, ControlCommand)> {
    vec![
        (None, tap()),
        (
            Some(1),
            ControlCommand::Swipe {
                from: CENTER,
                to: CENTER,
                duration_ms: 100,
            },
        ),
        (
            Some(1),
            ControlCommand::LongPress {
                at: CENTER,
                duration_ms: 600,
            },
        ),
        (None, scroll(Some(CENTER))),
    ]
}

#[test]
fn rt_05_15_time_never_makes_an_ambiguous_transform_valid() {
    for orientation in ORIENTATIONS {
        let mut sim = session(CoordinateMode::Absolute, [None; 4], orientation);
        for _ in 0..60 {
            sim.run(60_000 * MS);
            assert_eq!(sim.validity(), Some(Ambiguous));
            assert!(!sim.is_open());
        }
    }
}

#[test]
fn rt_05_16_only_the_orchestrator_counts_the_epoch() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let mut epochs = vec![sim.state.geometry_epoch().expect("a session")];
    for round in 0..200_u64 {
        // The stream uses numbers of its own, some of them far ahead of ours.
        sim.revision += 1 + round * 1_000;
        let revision = sim.revision;
        if round % 2 == 0 {
            sim.ui(UiEvent::DpiChanged(dpi(96 + (round as u32 % 4) * 24 + 1)));
            epochs.extend(sim.state.geometry_epoch());
            sim.stream(StreamEvent::GeometryRevised { revision });
        } else {
            sim.stream(StreamEvent::GeometryRevised { revision });
            epochs.extend(sim.state.geometry_epoch());
            sim.ui(UiEvent::DpiChanged(dpi(96 + (round as u32 % 4) * 24 + 1)));
        }
        epochs.extend(sim.state.geometry_epoch());
        let before = sim.state.geometry_epoch();
        sim.stream(StreamEvent::GeometryRevised { revision }); // Repeated.
        assert_eq!(sim.state.geometry_epoch(), before);
        sim.wait(1);
        sim.frame();
        assert_eq!(sim.state.geometry_epoch(), before, "announced already");
        sim.wait(10 * MS);
    }
    assert!(epochs.windows(2).all(|pair| pair[1] == pair[0] + 1));
    assert_eq!(epochs.len(), 401);
}

#[test]
fn rt_05_17_exactly_the_tested_orientations_can_be_valid() {
    for subset in 0..16 {
        let records: [_; 4] =
            std::array::from_fn(|index| (subset & (1 << index) != 0).then_some(Rotation::R0));
        for (index, orientation) in ORIENTATIONS.into_iter().enumerate() {
            let sim = session(CoordinateMode::Absolute, records, orientation);
            let expected = if records[index].is_some() {
                Valid
            } else {
                Ambiguous
            };
            assert_eq!(
                sim.validity(),
                Some(expected),
                "{subset:04b} {orientation:?}"
            );
            assert_eq!(sim.is_open(), expected == Valid);
        }
    }
}

#[test]
fn rt_05_18_a_record_ends_with_its_versions_or_a_failed_run() {
    let changes = [
        Event::VersionsChanged(Some(Versions {
            receiver: 2,
            ..VERSIONS
        })),
        Event::VersionsChanged(Some(Versions {
            backend: 2,
            ..VERSIONS
        })),
        Event::VersionsChanged(Some(Versions {
            ios_major: 19,
            ..VERSIONS
        })),
        Event::VersionsChanged(Some(Versions {
            model_class: 2,
            ..VERSIONS
        })),
        Event::VersionsChanged(None),
        // A later run failed for this orientation, or for all.
        Event::RecordsChanged(Some(OrientationRecords::for_test(
            VERSIONS,
            [None, None, Some(Rotation::R0), Some(Rotation::R0)],
        ))),
        Event::RecordsChanged(None),
    ];
    for change in changes {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.wait(1);
        let old = sim.envelope(None, tap());
        assert_eq!(sim.admit(&old), Ok(()));
        sim.wait(1);
        sim.send(change.clone());
        assert_eq!(sim.state.geometry(), None, "{change:?}");
        assert_eq!(sim.admit(&old), STALE_GEOMETRY);
        assert!(!sim.is_open());
        sim.run(10 * MS);
        sim.frame();
        sim.run(200 * MS);
        assert_eq!(sim.validity(), Some(Ambiguous), "{change:?}");
        assert_absolute_closed(&mut sim);
        // The old versions again: the record counts again, after a new barrier.
        sim.verify(ALL_VERIFIED);
        sim.run(10 * MS);
        sim.frame();
        sim.run(200 * MS);
        assert_eq!(sim.validity(), Some(Valid), "{change:?}");
    }
}

#[test]
fn rt_05_27_an_equal_frame_size_does_not_hide_a_turn() {
    for (from, to) in [
        (Orientation::LandscapeLeft, Orientation::LandscapeRight),
        (Orientation::LandscapeRight, Orientation::LandscapeLeft),
        (Orientation::Portrait, Orientation::PortraitUpsideDown),
    ] {
        let mut sim = session(CoordinateMode::Absolute, ALL_VERIFIED, from);
        let old = sim.envelope(None, tap());
        sim.wait(1);
        sim.orientation = Some(to);
        sim.clear();
        report_geometry(&mut sim);
        assert!(sim.has(ClosingCause::GeometryPending));
        assert_eq!(sim.admit(&old), STALE_GEOMETRY);
        assert_eq!(sim.releases(), 1);
    }
}

#[test]
fn rt_05_28_a_move_between_monitors_during_a_press_mixes_no_values() {
    for moving in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.perform(Some(1), button(true));
        sim.clear();
        let change = |sim: &mut Sim, scale: u32, width: f64| {
            sim.ui(UiEvent::DpiChanged(dpi(scale)));
            sim.ui(UiEvent::AreaChanged(Some(area(width, width * 1.5))));
            if moving {
                sim.frame();
            }
            sim.wait(10 * MS);
        };
        change(&mut sim, 144, 1_200.0);
        change(&mut sim, 96, 800.0);
        change(&mut sim, 144, 1_200.0);
        sim.run(100 * MS);
        assert_eq!(sim.releases(), 1, "one cleanup request");
        let snapshot = sim.state.geometry().expect("committed");
        assert_eq!(snapshot.dpi(), dpi(144));
        assert!(snapshot.content().height() <= 1_800.0);
        assert!(snapshot.content().height() > 1_200.0);
        assert_eq!(snapshot.transform().map(|t| t.dpi()), Some(dpi(144)));
        for (_, effect) in &sim.log {
            if let Effect::PresentGeometry(request) = effect {
                assert_eq!(request.dpi, dpi(144), "only the last values");
                assert!(request.content.height() > 1_200.0);
            }
        }
        assert!(sim.is_open());
        // The old press is over.
        assert_eq!(
            sim.accepts(Some(1), button(false)),
            Err(Refusal::Rejected(ErrorKind::InvalidSequence))
        );
    }
}

#[test]
fn rt_05_29_a_resize_during_a_drag_cancels_it_at_once() {
    for moving in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.perform(Some(7), button(true));
        sim.perform(Some(7), motion());
        let drag = sim.envelope(Some(7), motion());
        assert_eq!(sim.admit(&drag), Ok(()));
        sim.clear();
        sim.wait(1);
        sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
        let resized = sim.now;
        assert!(!sim.is_open());
        assert_eq!(sim.log.len(), 1, "{:?}", sim.log);
        assert_eq!(sim.releases(), 1);
        assert_eq!(sim.admit(&drag), STALE_GEOMETRY);
        if moving {
            sim.frame();
        }
        sim.wait(50 * MS - 1);
        assert!(!sim.is_open());
        sim.wait(1);
        assert_eq!(sim.now, resized + 50 * MS);
        assert!(sim.is_open(), "{:?}", sim.causes());
        // Later moves of the same drag stay out until a new press.
        assert_eq!(
            sim.accepts(Some(7), motion()),
            Err(Refusal::Rejected(ErrorKind::InvalidSequence))
        );
        assert_eq!(sim.admit(&drag), STALE_GEOMETRY);
        assert_eq!(sim.accepts(Some(8), button(true)), Ok(()));
        assert_eq!(sim.releases(), 1);
    }
}

#[test]
fn rt_05_30_another_crop_needs_a_new_snapshot() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let old = *sim.state.geometry().expect("committed");
    let command = sim.envelope(None, tap());
    sim.wait(1);
    // The same visible size at another place in a larger frame.
    sim.frame_size = size(1_400, 2_600);
    sim.crop.left_px = 100;
    sim.frame();
    assert_eq!(sim.state.geometry(), None);
    assert_eq!(sim.admit(&command), STALE_GEOMETRY);
    sim.run(100 * MS);
    let new = *sim.state.geometry().expect("committed");
    assert_eq!(new.crop().size, old.crop().size);
    assert_eq!(new.crop().left_px, 100);
    assert_eq!(new.content(), old.content());
    assert!(new.geometry_epoch() > old.geometry_epoch());
    assert!(sim.is_open());
}

#[test]
fn rt_05_32_a_late_acknowledgement_of_an_older_layout_is_ignored() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    let mut old = Vec::new();
    for width in [600.0, 500.0] {
        sim.ui(UiEvent::AreaChanged(Some(area(width, 900.0))));
        sim.run(60 * MS);
        old.push(sim.presentation());
    }
    sim.ui(UiEvent::AreaChanged(Some(area(400.0, 900.0))));
    // Before the newest layout was requested (P1B2-D3-08 looks at this moment),
    // and after it. P1B2-D3-10: both orders. P1B2-D3-11: repeated.
    let late = [&old[0], &old[1], &old[1], &old[0], &old[0]];
    for wait in [0, 60 * MS] {
        sim.run(wait);
        for request in late {
            let before = sim.state.clone();
            sim.send(acknowledgement(request));
            assert!(sim.state.same_core(&before));
            assert_eq!(sim.state.counters().stale, before.counters().stale + 1);
            assert!(!sim.is_open());
        }
    }
    let newest = sim.presentation();
    sim.acknowledge(&newest);
    assert!(sim.is_open());
    let before = sim.state.clone();
    sim.acknowledge(&newest);
    assert!(sim.state.same_core(&before), "repeated");
}

#[test]
fn rt_05_33_both_rejects_everything_during_the_barrier() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let all: Vec<_> = relative_commands()
        .into_iter()
        .chain(absolute_commands())
        .collect();
    for (gesture, command) in &all {
        assert_eq!(
            sim.accepts(*gesture, command.clone()),
            Ok(()),
            "{command:?}"
        );
    }
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    for (gesture, command) in &all {
        assert_eq!(
            sim.accepts(*gesture, command.clone()),
            Err(Refusal::GateClosed(InputGate::GeometryPending)),
            "{command:?}"
        );
    }
    sim.run(100 * MS);
    assert_eq!(sim.validity(), Some(Valid));
    for (gesture, command) in &all {
        assert_eq!(
            sim.accepts(*gesture, command.clone()),
            Ok(()),
            "{command:?}"
        );
    }
    sim.send(Event::RecordsChanged(None));
    sim.run(10 * MS);
    sim.frame();
    sim.run(100 * MS);
    assert_eq!(sim.validity(), Some(Ambiguous));
    for (gesture, command) in relative_commands() {
        assert_eq!(sim.accepts(gesture, command.clone()), Ok(()), "{command:?}");
    }
    for (gesture, command) in absolute_commands() {
        assert_eq!(sim.accepts(gesture, command.clone()), STALE_GEOMETRY);
    }
}

#[test]
fn rt_05_34_a_backend_switch_discards_the_pending_snapshot() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    sim.auto.present = false;
    sim.auto.read_geometry = false;
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    sim.run(60 * MS);
    let old_epoch = sim.control_epoch();
    let old_read = sim.geometry_request();
    let reading = sim.geometry_reading();
    sim.control(ControlEvent::GeometryRead {
        request_id: old_read,
        reading,
    });
    let old_layout = sim.presentation();

    // The new backend has no metrics.
    sim.metrics = None;
    sim.orientation = None;
    sim.user(UserEvent::SelectControl(other_target()));
    assert!(sim.control_epoch() > old_epoch);
    let before = sim.state.clone();
    sim.acknowledge(&old_layout);
    sim.send_control(
        old_epoch,
        ControlEvent::GeometryRead {
            request_id: old_read,
            reading,
        },
    );
    assert!(sim.state.same_core(&before));

    sim.auto.present = true;
    sim.auto.read_geometry = true;
    sim.run(500 * MS);
    assert_eq!(sim.state.geometry(), None, "an old picture is not enough");
    assert_ne!(
        sim.view().control.state,
        ControlState::Ready,
        "an absolute backend needs metrics"
    );
    sim.frame();
    sim.confirm();
    sim.run(200 * MS);
    let snapshot = sim.state.geometry().expect("committed");
    assert_eq!(snapshot.metrics(), None, "nothing of the old backend");
    assert_eq!(snapshot.orientation(), None);
    assert_eq!(snapshot.validity(), Ambiguous);
    assert!(!sim.is_open());
}

#[test]
fn rt_02_05_one_frame_after_a_rotation_is_enough_with_evidence() {
    let rotate = |sim: &mut Sim| {
        sim.wait(1);
        sim.metrics = sim.metrics.map(|_| landscape());
        sim.orientation = sim.orientation.map(|_| Orientation::LandscapeLeft);
        sim.set_picture(LANDSCAPE_FRAME);
        assert!(!sim.is_open());
        sim.frame();
    };
    for mode in [CoordinateMode::Relative, CoordinateMode::Absolute] {
        let mut sim = Sim::active(mode);
        rotate(&mut sim);
        sim.run(100 * MS);
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
    }
    // Without E1 and E2, a static screen is not enough.
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = NO_EVIDENCE;
    begin(&mut sim);
    assert!(sim.is_open());
    rotate(&mut sim);
    sim.wait(10_000 * MS);
    assert!(!sim.is_open());
    // Three good frames are (ADR-0002, point 7).
    for expected in [false, false, true] {
        sim.wait(20 * MS);
        sim.frame();
        assert_eq!(sim.is_open(), expected, "{:?}", sim.causes());
    }
    // On a moving picture, they must span at least 50 ms (point 9).
    rotate(&mut sim);
    for expected in [false, false, true] {
        sim.wait(20 * MS);
        sim.frame();
        assert_eq!(sim.is_open(), expected, "{:?}", sim.causes());
    }
}

#[test]
fn rt_03_03_a_geometry_change_during_a_drag_causes_one_cleanup() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.perform(Some(3), button(true));
    let next_move = sim.envelope(Some(3), motion());
    assert_eq!(sim.admit(&next_move), Ok(()));
    sim.clear();
    sim.wait(1);
    sim.metrics = Some(landscape());
    sim.orientation = Some(Orientation::LandscapeRight);
    sim.set_picture(LANDSCAPE_FRAME);
    report_geometry(&mut sim);
    sim.wait(1);
    sim.frame();
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.admit(&next_move), STALE_GEOMETRY);
    sim.run(200 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.admit(&next_move), STALE_GEOMETRY);
    assert_eq!(sim.releases(), 1);
}

#[test]
fn rt_03_08_several_causes_during_one_press_share_one_cleanup() {
    let locked = |sim: &mut Sim| {
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        sender.send(BackendEventKind::DeviceLocked, sim.now);
        sim.observe(receiver.read());
    };
    let stale = |sim: &mut Sim| sim.pipeline(PipelineHealth::Impaired);
    let moved = |sim: &mut Sim| {
        sim.ui(UiEvent::DpiChanged(dpi(144)));
    };
    let causes: [&dyn Fn(&mut Sim); 3] = [&locked, &stale, &moved];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.perform(Some(1), button(true));
        sim.auto.release = false;
        sim.clear();
        for index in order {
            causes[index](&mut sim);
            assert!(sim.has(ClosingCause::ReleasePending));
        }
        assert_eq!(sim.releases(), 1, "{order:?}");
        for cause in [
            ClosingCause::ReleasePending,
            ClosingCause::DeviceLocked,
            ClosingCause::StreamStale,
            ClosingCause::GeometryPending,
        ] {
            assert!(sim.has(cause), "{order:?}: {cause:?}");
        }
    }
}

// --- P1B2-D1 -----------------------------------------------------------------

#[test]
fn p1b2_d1_01_a_rotation_is_no_orientation() {
    for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify([Some(rotation); 4]);
        sim.metrics = Some(DeviceMetrics {
            rotation,
            ..portrait()
        });
        sim.orientation = None;
        begin(&mut sim);
        assert_eq!(sim.validity(), Some(Ambiguous), "{rotation:?}");
        assert_eq!(sim.state.geometry().and_then(|g| g.orientation()), None);
        assert_absolute_closed(&mut sim);
    }
}

#[test]
fn p1b2_d1_02_a_reading_without_reliability_is_not_used() {
    for (reliability, expected) in [
        (Reliability::None, Ambiguous),
        (Reliability::Inferred, Ambiguous),
        (Reliability::Reported, Valid),
        (Reliability::Verified, Valid),
    ] {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        sim.auto.read_geometry = false;
        sim.start(Some(target()));
        sim.go_live();
        sim.confirm();
        for _ in 0..2 {
            let mut reading = sim.geometry_reading();
            for orientation in reading.orientations.iter_mut().flatten() {
                orientation.reliability = reliability;
            }
            let request_id = sim.geometry_request();
            sim.control(ControlEvent::GeometryRead {
                request_id,
                reading,
            });
        }
        assert_eq!(sim.validity(), Some(expected), "{reliability:?}");
        assert_eq!(sim.is_open(), expected == Valid);
    }
}

// --- P1B2-D3 -----------------------------------------------------------------

fn lose_control(sim: &mut Sim) {
    let mut ended = support::empty_snapshot();
    ended.closed = true;
    sim.observe(ended);
}

#[test]
fn p1b2_d3_01_and_02_a_control_reconnect_needs_no_new_frame() {
    for mode in [CoordinateMode::Relative, CoordinateMode::Absolute] {
        let mut sim = Sim::active(mode);
        let old = *sim.state.geometry().expect("committed");
        let frames = sim.frame_id;
        sim.run(5_000 * MS);
        lose_control(&mut sim);
        sim.run(1_000 * MS);
        sim.attempt(Subsystem::Control);
        sim.run(100 * MS);
        assert_eq!(sim.frame_id, frames, "a static screen");
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
        let new = *sim.state.geometry().expect("committed");
        assert!(new.geometry_epoch() > old.geometry_epoch());
        assert!(new.control_epoch() > old.control_epoch());
        assert_eq!(new.validity(), old.validity());
        if mode == CoordinateMode::Absolute {
            assert_eq!(new.validity(), Valid);
        }
    }
}

/// Each condition of D3 is broken alone. Condition 1 is RT-05-32 and RT-06-10.
#[test]
fn p1b2_d3_04_every_condition_of_the_barrier_is_needed() {
    type Break = fn(&mut Sim);
    let cases: [(&str, Break, Break); 6] = [
        (
            "2: the frame is valid",
            |sim| {
                sim.stream(StreamEvent::FramesMissing);
            },
            |sim| {
                sim.frame();
                sim.run(300 * MS);
            },
        ),
        (
            "3: a needed new frame arrived",
            |sim| sim.set_picture(PORTRAIT_FRAME),
            |sim| sim.frame(),
        ),
        (
            "4: the stream allows it",
            |sim| sim.pipeline(PipelineHealth::Unknown),
            |sim| {
                sim.pipeline(PipelineHealth::Healthy);
                sim.run(300 * MS);
                sim.frame();
            },
        ),
        (
            "5: the window can show the picture",
            |sim| {
                sim.ui(UiEvent::AreaChanged(None));
            },
            |sim| {
                sim.ui(UiEvent::AreaChanged(Some(area(500.0, 900.0))));
            },
        ),
        (
            "6: both readings are there",
            |sim| sim.auto.read_geometry = false,
            |sim| {
                sim.auto.read_geometry = true;
                sim.ui(UiEvent::DpiChanged(dpi(120)));
            },
        ),
        (
            "7: the phone is the same as before",
            |sim| sim.orientation = Some(Orientation::PortraitUpsideDown),
            |sim| sim.frame(),
        ),
    ];
    for (name, break_it, repair_it) in cases {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.wait(1);
        sim.ui(UiEvent::DpiChanged(dpi(144)));
        break_it(&mut sim);
        sim.run(1_000 * MS);
        assert_eq!(sim.state.geometry(), None, "condition {name}");
        assert!(!sim.is_open(), "condition {name}");
        repair_it(&mut sim);
        sim.run(400 * MS);
        assert!(sim.is_open(), "condition {name}: {:?}", sim.causes());
    }
    // Condition 4 with `Limited`: three new frames instead of the current one.
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = NO_EVIDENCE;
    begin(&mut sim);
    sim.wait(1);
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    assert_eq!(sim.state.geometry(), None);
    for expected in [false, false, true] {
        sim.wait(30 * MS);
        sim.frame();
        assert_eq!(sim.state.geometry().is_some(), expected);
    }
}

#[test]
fn p1b2_d3_05_a_turn_while_control_was_away_needs_a_new_frame() {
    let mut sim = session(
        CoordinateMode::Absolute,
        ALL_VERIFIED,
        Orientation::LandscapeLeft,
    );
    lose_control(&mut sim);
    sim.run(100 * MS);
    sim.orientation = Some(Orientation::LandscapeRight); // The picture is static.
    sim.attempt(Subsystem::Control);
    sim.run(1_000 * MS);
    assert_eq!(sim.state.geometry(), None);
    assert!(!sim.is_open());
    sim.frame();
    sim.run(100 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

#[test]
fn p1b2_d3_06_presenting_a_frame_again_is_no_evidence() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let evidence = sim.now;
    let received = sim.last_frame.expect("a frame").received_us;
    // A resize every 60 ms, each of them presented and acknowledged.
    let mut presented = 0;
    for step in 0..16 {
        sim.clear();
        sim.ui(UiEvent::AreaChanged(Some(area(
            500.0 + f64::from(step),
            900.0,
        ))));
        sim.wait(60 * MS);
        presented += sim.count(|e| matches!(e, Effect::PresentGeometry(_)));
        assert!(sim.is_open(), "{step}");
    }
    assert_eq!(presented, 16);
    sim.wait(evidence + 1_000 * MS - sim.now - 1);
    assert!(!sim.has(ClosingCause::StreamStale));
    sim.wait(1);
    assert!(sim.has(ClosingCause::StreamStale), "the time runs on");
    assert_eq!(sim.last_frame.expect("a frame").received_us, received);
    sim.wait(1_000 * MS);
    assert!(sim.state.needed_attempt(Subsystem::Stream).is_some());

    // It does not reopen a stale stream either.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let request = sim.presentation();
    sim.wait(1_100 * MS);
    for _ in 0..10 {
        sim.acknowledge(&request);
    }
    assert!(sim.has(ClosingCause::StreamStale));
}

#[test]
fn p1b2_d3_07_a_problem_during_the_presentation_prevents_the_commit() {
    // Slow, and Full again: the barrier starts again with a new epoch.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let old = sim.presentation();
    sim.probe(260 * MS);
    assert!(sim.has(ClosingCause::StreamStale));
    sim.acknowledge(&old);
    assert_eq!(sim.state.geometry(), None);
    sim.prove(2);
    sim.run(300 * MS);
    let new = sim.presentation();
    assert!(new.geometry_epoch > old.geometry_epoch);
    let before = sim.state.clone();
    sim.acknowledge(&old);
    assert!(sim.state.same_core(&before));
    sim.acknowledge(&new);
    assert!(sim.is_open(), "{:?}", sim.causes());

    // Dead: only a new stream epoch with a new frame helps.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let old = sim.presentation();
    sim.wait(2_000 * MS);
    sim.acknowledge(&old);
    assert_eq!(sim.state.geometry(), None);
    sim.auto.present = true;
    sim.reconnect_stream(Some(mirrorbridge_orchestrator::SameDeviceProof::for_test()));
    assert!(sim.is_open(), "{:?}", sim.causes());

    // An invalid picture.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let old = sim.presentation();
    sim.stream(StreamEvent::FramesMissing);
    sim.acknowledge(&old);
    assert_eq!(sim.state.geometry(), None);
    assert!(!sim.is_open());
}

#[test]
fn p1b2_d3_08_an_acknowledgement_before_the_new_layout_exists_is_ignored() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let old = sim.presentation();
    sim.ui(UiEvent::DpiChanged(dpi(192)));
    sim.wait(20 * MS); // 50 ms are not over.
    let before = sim.state.clone();
    sim.acknowledge(&old);
    assert!(sim.state.same_core(&before));
    assert_eq!(sim.state.counters().stale, before.counters().stale + 1);
    // Not even one that guesses the new epoch.
    let mut early = old;
    early.geometry_epoch = sim.state.geometry_epoch().expect("a session");
    sim.acknowledge(&early);
    assert!(!sim.is_open());
    sim.wait(30 * MS);
    let new = sim.presentation();
    assert_eq!(new.dpi, dpi(192));
    sim.acknowledge(&new);
    assert!(sim.is_open());
}

#[test]
fn p1b2_d3_09_the_acknowledged_frame_must_fit() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    for _ in 0..5 {
        sim.wait(10 * MS);
        sim.frame();
    }
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let request = sim.presentation();
    for (frame_id, geometry_revision) in [
        (request.frame_id - 1, request.geometry_revision),
        (request.frame_id, request.geometry_revision - 1),
        (request.frame_id, request.geometry_revision + 1),
    ] {
        let mut wrong = request;
        wrong.frame_id = frame_id;
        wrong.geometry_revision = geometry_revision;
        let before = sim.state.clone();
        sim.acknowledge(&wrong);
        assert!(sim.state.same_core(&before));
        assert!(!sim.is_open());
    }
    // A newer frame, which the window can show before the stream reports it.
    let mut newer = request;
    newer.frame_id += 1;
    sim.acknowledge(&newer);
    assert!(!sim.is_open(), "the stream does not know this frame yet");
    sim.frame();
    assert_eq!(sim.last_frame.map(|f| f.frame_id), Some(newer.frame_id));
    assert!(sim.is_open());
}

#[test]
fn p1b2_d3_12_a_late_acknowledgement_still_counts() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.clear();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.run(499 * MS);
    assert_eq!(sim.reports(Report::GeometryDelayed), 0);
    sim.run(MS);
    assert_eq!(sim.reports(Report::GeometryDelayed), 1);
    assert!(sim.has(ClosingCause::GeometryPending));
    sim.run(MS);
    let presentations = sim.count(|e| matches!(e, Effect::PresentGeometry(_)));
    assert_eq!(presentations, 1, "the request is not repeated");
    let request = sim.presentation();
    sim.acknowledge(&request);
    assert!(sim.is_open());
}

#[test]
fn p1b2_d3_14_control_can_start_on_a_static_screen() {
    for mode in [CoordinateMode::Relative, CoordinateMode::Absolute] {
        let mut sim = Sim::new(mode);
        sim.verify(ALL_VERIFIED);
        sim.start(None);
        sim.go_live();
        let frames = sim.frame_id;
        sim.run(10_000 * MS);
        sim.user(UserEvent::SelectControl(target()));
        sim.run(100 * MS);
        assert_eq!(sim.frame_id, frames);
        assert!(!sim.has(ClosingCause::GeometryPending), "{mode:?}");
        assert_eq!(
            sim.causes().iter().collect::<Vec<_>>(),
            [ClosingCause::TargetUnconfirmed]
        );
        sim.confirm();
        assert!(sim.is_open());
    }
}

#[test]
fn p1b2_d3_15_and_16_a_resize_and_a_dpi_change_need_no_new_frame() {
    let resize: fn(&mut Sim) = |sim| {
        sim.ui(UiEvent::AreaChanged(Some(area(400.0, 600.0))));
    };
    let rescale: fn(&mut Sim) = |sim| {
        // Windows changes the physical size together with the scaling.
        sim.ui(UiEvent::DpiChanged(dpi(192)));
        sim.ui(UiEvent::AreaChanged(Some(area(1_600.0, 2_400.0))));
    };
    for (change, height, scale) in [(resize, 600.0, 96), (rescale, 2_400.0, 192)] {
        for mode in [CoordinateMode::Relative, CoordinateMode::Absolute] {
            let mut sim = Sim::active(mode);
            sim.run(3_000 * MS);
            let old = *sim.state.geometry().expect("committed");
            let frames = sim.frame_id;
            change(&mut sim);
            let changed = sim.now;
            sim.wait(50 * MS - 1);
            assert_eq!(sim.state.geometry(), None);
            sim.wait(1);
            assert_eq!(sim.now, changed + 50 * MS);
            let new = *sim.state.geometry().expect("committed");
            assert_eq!(sim.frame_id, frames);
            assert_eq!(new.dpi(), dpi(scale));
            assert!((new.content().height() - height).abs() < 1.0);
            assert_ne!(new.content(), old.content());
            assert!(sim.is_open());
        }
    }
}

#[test]
fn p1b2_d3_17_two_monitors_within_50_ms_give_one_commit() {
    for size_first in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.clear();
        let mut change = |scale: u32, width: f64| {
            let resize = UiEvent::AreaChanged(Some(area(width, width * 1.5)));
            let rescale = UiEvent::DpiChanged(dpi(scale));
            let events = if size_first {
                [resize, rescale]
            } else {
                [rescale, resize]
            };
            for event in events {
                sim.ui(event);
                sim.wait(5 * MS);
            }
        };
        change(144, 1_200.0);
        change(96, 700.0);
        sim.run(200 * MS);
        assert_eq!(sim.count(|e| matches!(e, Effect::PresentGeometry(_))), 1);
        assert_eq!(sim.releases(), 1);
        let snapshot = sim.state.geometry().expect("committed");
        assert_eq!(snapshot.dpi(), dpi(96));
        assert!(snapshot.content().width() <= 700.0);
        assert!(sim.is_open());
    }
}

#[test]
fn p1b2_d3_18_twenty_resizes_give_one_cleanup_and_one_commit() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.clear();
    let mut epochs = vec![sim.state.geometry_epoch()];
    for step in 0..20 {
        sim.wait(10 * MS);
        sim.ui(UiEvent::AreaChanged(Some(area(
            500.0 + f64::from(step),
            900.0,
        ))));
        epochs.push(sim.state.geometry_epoch());
        assert!(!sim.is_open());
    }
    assert!(epochs.windows(2).all(|pair| pair[1] > pair[0]));
    let last = sim.now;
    sim.wait(50 * MS - 1);
    assert_eq!(sim.state.geometry(), None);
    sim.wait(1);
    assert_eq!(sim.now, last + 50 * MS);
    assert!(sim.is_open());
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.count(|e| matches!(e, Effect::PresentGeometry(_))), 1);
}

#[test]
fn p1b2_d3_19_a_dpi_change_discards_a_barrier_in_every_step() {
    // Before the layout was requested, after it, and after the window showed it
    // while the second reading is still missing.
    for step in 0..3 {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.auto.present = false;
        sim.ui(UiEvent::DpiChanged(dpi(144)));
        let mut old = None;
        if step > 0 {
            sim.wait(50 * MS);
            old = Some(sim.presentation());
        }
        if step > 1 {
            sim.auto.read_geometry = false;
            sim.acknowledge(&old.expect("requested"));
        }
        let old_read = sim.geometry_request();
        sim.wait(10 * MS);
        sim.clear();
        sim.ui(UiEvent::DpiChanged(dpi(192)));
        let reading = sim.geometry_reading();
        sim.control(ControlEvent::GeometryRead {
            request_id: old_read,
            reading,
        });
        if let Some(old) = old {
            sim.acknowledge(&old);
        }
        assert_eq!(sim.state.geometry(), None);
        sim.auto.read_geometry = true;
        sim.auto.present = true;
        sim.wait(50 * MS);
        let snapshot = sim.state.geometry().expect("committed");
        assert_eq!(snapshot.dpi(), dpi(192), "step {step}");
        assert!(sim.is_open());
    }
}

#[test]
fn p1b2_d3_20_a_later_change_does_not_forget_that_a_new_frame_is_needed() {
    type Change = fn(&mut Sim);
    let changes: [Change; 3] = [
        |sim| {
            sim.ui(UiEvent::AreaChanged(Some(area(500.0, 900.0))));
        },
        |sim| {
            sim.ui(UiEvent::DpiChanged(dpi(144)));
        },
        |sim| {
            lose_control(sim);
            sim.attempt(Subsystem::Control);
        },
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut sim = session(
            CoordinateMode::Absolute,
            ALL_VERIFIED,
            Orientation::LandscapeLeft,
        );
        turn_left_to_right(&mut sim);
        sim.run(10 * MS);
        change(&mut sim);
        sim.run(2_000 * MS);
        assert_eq!(sim.state.geometry(), None, "change {index}");
        // A frame that arrived before the turn but is reported now does not help.
        let mut late = sim.next_frame();
        late.received_us = sim.last_frame.expect("a frame").received_us + 1;
        sim.stream(StreamEvent::FramePresented(late));
        sim.run(500 * MS);
        assert_eq!(sim.state.geometry(), None, "change {index}");
        sim.frame();
        sim.run(100 * MS);
        assert!(sim.is_open(), "change {index}: {:?}", sim.causes());
    }
}

#[test]
fn p1b2_d3_21_a_turn_between_the_two_readings_prevents_the_commit() {
    let mut sim = session(
        CoordinateMode::Absolute,
        ALL_VERIFIED,
        Orientation::LandscapeLeft,
    );
    sim.auto.present = false;
    sim.wait(1);
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let request = sim.presentation();
    sim.orientation = Some(Orientation::LandscapeRight); // Not reported.
    sim.acknowledge(&request);
    assert_eq!(sim.state.geometry(), None);
    sim.auto.present = true;
    sim.run(1_000 * MS);
    assert_eq!(sim.state.geometry(), None, "the current frame is refused");
    sim.frame();
    sim.run(100 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

// --- P1B2-P14, the part of the orchestrator ----------------------------------

#[test]
fn p1b2_p14_a_scroll_is_admitted_as_adr_0010_says() {
    let point = Some(CENTER);
    let outside = Some(NormalizedPoint { x: 0.5, y: -0.1 });
    let invalid = Err(Refusal::Rejected(ErrorKind::InvalidArgument));
    for (mode, records, none, inside) in [
        (CoordinateMode::Relative, [None; 4], Ok(()), Ok(())),
        (CoordinateMode::Absolute, ALL_VERIFIED, invalid, Ok(())),
        (CoordinateMode::Both, ALL_VERIFIED, Ok(()), Ok(())),
        (CoordinateMode::Both, [None; 4], Ok(()), STALE_GEOMETRY),
    ] {
        let mut sim = session(mode, records, Orientation::Portrait);
        assert!(sim.is_open(), "{mode:?}");
        assert_eq!(sim.accepts(None, scroll(None)), none, "{mode:?}");
        assert_eq!(sim.accepts(None, scroll(point)), inside, "{mode:?}");
        assert_eq!(sim.accepts(None, scroll(outside)), invalid, "{mode:?}");
    }
    // `None` has no pointer commands at all, but keys work.
    let mut sim = Sim::new(CoordinateMode::None);
    begin(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.accepts(None, scroll(None)), unsupported());
    assert_eq!(sim.accepts(None, scroll(point)), unsupported());
    assert_eq!(sim.accepts(None, scroll(outside)), invalid);
    assert_eq!(sim.accepts(None, key(true)), Ok(()));
}

// --- Supporting tests --------------------------------------------------------

/// UT-C09, and the other parts of the frozen dispatch guard.
#[test]
fn ut_c09_every_part_of_the_dispatch_guard_is_checked() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.perform(None, key(true));
    sim.wait(1);
    let good = sim.envelope(None, tap());
    assert_eq!(sim.admit(&good), Ok(()));
    type Change = fn(&mut mirrorbridge_contracts::CommandEnvelope);
    let cases: [(Change, ErrorKind); 9] = [
        (|c| c.session_id += 1, ErrorKind::StaleSession),
        (|c| c.control_epoch -= 1, ErrorKind::StaleSession),
        (|c| c.control_epoch += 1, ErrorKind::StaleSession),
        (|c| c.geometry_epoch -= 1, ErrorKind::StaleGeometry),
        (|c| c.geometry_epoch += 1, ErrorKind::StaleGeometry),
        (|c| c.capability_revision += 1, ErrorKind::CapabilityChanged),
        (|c| c.sequence -= 1, ErrorKind::InvalidSequence),
        (|c| c.deadline_us = c.created_us, ErrorKind::Timeout),
        (
            |c| c.command = ControlCommand::ReleaseAll,
            ErrorKind::UnsupportedOperation,
        ),
    ];
    for (index, (change, kind)) in cases.iter().enumerate() {
        let mut command = good.clone();
        change(&mut command);
        assert_eq!(
            sim.admit(&command),
            Err(Refusal::Rejected(*kind)),
            "{index}"
        );
    }
    // The validation of `control` checks some of these again. The guard has to
    // refuse each of them alone.
    let guard = |c: &mirrorbridge_contracts::CommandEnvelope, now_us, last_sequence| {
        may_dispatch(
            c,
            good.session_id,
            good.control_epoch,
            good.geometry_epoch,
            good.capability_revision,
            now_us,
            last_sequence,
        )
    };
    let last = good.sequence - 1;
    assert!(guard(&good, good.deadline_us - 1, last));
    assert!(!guard(&good, good.deadline_us, last));
    assert!(!guard(&good, good.deadline_us + 1, last));
    assert!(!guard(&good, sim.now, good.sequence));
    for change in &cases[..6] {
        let mut command = good.clone();
        (change.0)(&mut command);
        assert!(!guard(&command, sim.now, last), "{command:?}");
    }
    let mut early = good.clone();
    early.created_us = 0;
    assert_eq!(sim.admit(&early), Err(Refusal::CreatedBeforeOpening));
    // Neither may a command from a closure be sent after it.
    let mut closed = sim.clone();
    closed.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    let created_us = closed.now;
    closed.run(100 * MS);
    assert!(closed.is_open());
    let mut waiting = closed.envelope(None, tap());
    assert_eq!(closed.admit(&waiting), Ok(()));
    waiting.created_us = created_us;
    assert_eq!(closed.admit(&waiting), Err(Refusal::CreatedBeforeOpening));
    let running = sim.dispatch(None, key(false));
    let mut next = sim.envelope(None, tap());
    next.created_us = sim.now;
    assert_eq!(sim.admit(&next), Err(Refusal::Busy));
    sim.finish(running, Delivery::BackendAcknowledged);
    assert_eq!(sim.admit(&next), Ok(()));
}

/// The part of UT-I10 that the orchestrator decides: refused before any I/O.
#[test]
fn ut_i10_multi_touch_is_refused_if_the_backend_does_not_support_it() {
    use mirrorbridge_contracts::{Contact, Phase, Support};
    let contact = |id, phase, offset_ms| Contact {
        id,
        point: CENTER,
        phase,
        offset_ms,
    };
    let pinch = ControlCommand::MultiTouch {
        contacts: vec![
            contact(0, Phase::Down, 0),
            contact(1, Phase::Down, 0),
            contact(0, Phase::Up, 100),
            contact(1, Phase::Up, 100),
        ],
    };
    for support in [Support::Unsupported, Support::Experimental] {
        let mut sim = Sim::new(CoordinateMode::Absolute);
        sim.verify(ALL_VERIFIED);
        sim.capabilities.multi_touch = support;
        begin(&mut sim);
        assert_eq!(sim.accepts(None, tap()), Ok(()));
        assert_eq!(sim.accepts(Some(1), pinch.clone()), unsupported());
    }
    let mut sim = Sim::active(CoordinateMode::Absolute);
    assert_eq!(sim.accepts(Some(1), pinch), Ok(()));
}

#[test]
fn a_failed_read_does_not_use_the_old_values() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.read_geometry = false;
    sim.wait(1);
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    for _ in 0..2 {
        let request_id = sim.geometry_request();
        sim.control(ControlEvent::GeometryRead {
            request_id,
            reading: GeometryReading::default(),
        });
    }
    assert_eq!(sim.validity(), Some(Ambiguous));
    let snapshot = sim.state.geometry().expect("committed");
    assert_eq!((snapshot.metrics(), snapshot.orientation()), (None, None));
    assert_eq!(sim.accepts(None, motion()), Ok(()));
    assert_eq!(sim.accepts(None, tap()), STALE_GEOMETRY);
}
