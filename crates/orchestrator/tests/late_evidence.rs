//! Review findings CR-10 and CR-11: a picture with an old geometry, and answers to
//! old probes. A scripted receiver in virtual time, which is no evidence for real
//! timing.

mod support;

use mirrorbridge_contracts::{CoordinateMode, InputGate, StreamEligibility, StreamState};
use mirrorbridge_coord::PixelSize;
use mirrorbridge_orchestrator::{
    next_deadline, ClosingCause, Crop, Effect, Event, EvidenceSupport, Frame, PipelineHealth,
    Refusal, Report, StreamEvent, Subsystem, UiEvent,
};
use support::{
    area, button, dpi, landscape, motion, tap, Sim, E1, E2, LANDSCAPE_FRAME, MS, NO_EVIDENCE,
    PORTRAIT_FRAME,
};

const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

// --- CR-10: a newer frame with an older geometry -----------------------------

/// Input is open. The picture has revision 11, and frames 100 (revision 10), 101
/// and 102 (revision 11) were presented.
fn after_a_turn(mode: CoordinateMode, support: EvidenceSupport) -> Sim {
    let mut sim = Sim::new(mode);
    sim.support = support;
    sim.revision = 10;
    sim.frame_id = 90;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(support::target()));
    sim.go_live();
    sim.confirm();
    sim.run(200 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.frame_id = sim.frame_id.max(99);
    sim.frame();

    sim.set_picture(LANDSCAPE_FRAME);
    if mode.accepts_absolute() {
        sim.metrics = Some(landscape());
        sim.orientation = Some(mirrorbridge_contracts::Orientation::LandscapeLeft);
    }
    assert!(sim.has(ClosingCause::GeometryPending));
    sim.wait(10 * MS);
    sim.frame();
    sim.wait(10 * MS);
    sim.frame();
    sim.run(400 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    let snapshot = sim.state.geometry().expect("committed");
    assert_eq!(snapshot.geometry_revision(), 11);
    assert_eq!(snapshot.frame_size(), LANDSCAPE_FRAME);
    sim
}

/// The next frame, but with the geometry from before the last change.
fn old_frame(sim: &mut Sim, size: PixelSize, crop: Crop) -> Frame {
    let revision = sim.revision - 1;
    Frame {
        geometry_revision: revision,
        size,
        crop,
        ..sim.next_frame()
    }
}

fn whole(size: PixelSize) -> Crop {
    Crop {
        left_px: 0,
        top_px: 0,
        size,
    }
}

/// The old picture differs in its size, only in its crop, or in nothing visible.
fn old_pictures() -> [(&'static str, PixelSize, Crop); 3] {
    let inner = Crop {
        left_px: 100,
        top_px: 0,
        size: support::size(2_332, 1_170),
    };
    [
        ("another size", PORTRAIT_FRAME, whole(PORTRAIT_FRAME)),
        ("another crop", LANDSCAPE_FRAME, inner),
        ("the same shape", LANDSCAPE_FRAME, whole(LANDSCAPE_FRAME)),
    ]
}

/// The minimal sequence of the finding: 100 (10), 101 (11), 102 (11), 103 (10).
#[test]
fn cr_10_an_old_picture_after_the_commit_closes_input() {
    for mode in MODES {
        for support in [E1, E2, NO_EVIDENCE] {
            for (name, size, crop) in old_pictures() {
                let case = format!("{mode:?}, {support:?}, {name}");
                let mut sim = after_a_turn(mode, support);
                let epoch = sim.state.geometry_epoch();
                sim.wait(1);
                let before = sim.envelope(None, command_for(mode));
                assert_eq!(sim.admit(&before), Ok(()), "{case}");
                sim.clear();

                let frame = old_frame(&mut sim, size, crop);
                sim.present_frame(frame);
                assert_eq!(sim.state.geometry(), None, "{case}: no valid geometry");
                assert!(sim.has(ClosingCause::GeometryPending), "{case}");
                assert!(!sim.is_open(), "{case}");
                assert!(sim.state.geometry_epoch() > epoch, "{case}");
                assert_eq!(sim.releases(), 1, "{case}: one invalidation");
                assert!(sim.admit(&before).is_err(), "{case}: created before");
                assert!(!sim.view().control.absolute_input, "{case}");

                // The old picture never completes the new barrier.
                for _ in 0..5 {
                    let frame = old_frame(&mut sim, size, crop);
                    sim.present_frame(frame);
                    sim.wait(20 * MS);
                    sim.prove(1);
                }
                assert!(sim.has(ClosingCause::GeometryPending), "{case}");
                let presented = |e: &Effect| matches!(e, Effect::PresentGeometry(_));
                assert_eq!(sim.count(presented), 0, "{case}: nothing to lay out");
                assert_eq!(sim.releases(), 1, "{case}: input was already closed");

                // The current picture does, and only a new command is accepted.
                sim.frame();
                sim.run(400 * MS);
                assert!(sim.is_open(), "{case}: {:?}", sim.causes());
                let snapshot = sim.state.geometry().expect("committed");
                assert_eq!(snapshot.geometry_revision(), 11, "{case}");
                assert_eq!(snapshot.frame_size(), LANDSCAPE_FRAME, "{case}");
                assert!(sim.admit(&before).is_err(), "{case}: too old");
                assert_eq!(sim.accepts(None, command_for(mode)), Ok(()), "{case}");
            }
        }
    }
}

fn command_for(mode: CoordinateMode) -> mirrorbridge_contracts::ControlCommand {
    if mode == CoordinateMode::Absolute {
        tap()
    } else {
        motion()
    }
}

/// An old picture during a press ends the gesture with one cleanup.
#[test]
fn cr_10_an_old_picture_during_a_press_causes_one_cleanup() {
    let mut sim = after_a_turn(CoordinateMode::Relative, E1);
    sim.perform(Some(1), button(true));
    sim.clear();
    let frame = old_frame(&mut sim, PORTRAIT_FRAME, whole(PORTRAIT_FRAME));
    sim.present_frame(frame);
    assert_eq!(sim.releases(), 1);
    assert!(sim.accepts(Some(1), motion()).is_err());
    let frame = old_frame(&mut sim, PORTRAIT_FRAME, whole(PORTRAIT_FRAME));
    sim.present_frame(frame);
    assert_eq!(sim.releases(), 1);
}

type Change = fn(&mut Sim);

/// While a barrier runs, an old frame does not start it again. Such frames are
/// normal directly after a turn, and they must not delay the commit.
#[test]
fn cr_10_old_pictures_during_a_barrier_neither_complete_nor_restart_it() {
    for mode in MODES {
        // A turn, a resize and a DPI change. The last two may use the frame that is
        // there, but not if it is an old one.
        let changes: [(&str, Change); 3] = [
            ("turn", |sim| {
                sim.revision += 1;
                let revision = sim.revision;
                sim.stream(StreamEvent::GeometryRevised { revision });
            }),
            ("resize", |sim| {
                sim.ui(UiEvent::AreaChanged(Some(area(700.0, 900.0))));
            }),
            ("DPI", |sim| {
                sim.ui(UiEvent::DpiChanged(dpi(144)));
            }),
        ];
        for (name, change) in changes {
            let mut sim = after_a_turn(mode, E1);
            change(&mut sim);
            let epoch = sim.state.geometry_epoch();
            for _ in 0..10 {
                let frame = old_frame(&mut sim, PORTRAIT_FRAME, whole(PORTRAIT_FRAME));
                sim.present_frame(frame);
                sim.wait(20 * MS);
                sim.prove(1);
                assert!(sim.has(ClosingCause::GeometryPending), "{mode:?}, {name}");
            }
            assert_eq!(sim.state.geometry_epoch(), epoch, "{mode:?}, {name}");
            sim.frame();
            sim.prove(1);
            assert!(sim.is_open(), "{mode:?}, {name}: {:?}", sim.causes());
        }
    }
}

/// An old frame that arrives between the presentation and the commit.
#[test]
fn cr_10_an_old_picture_between_presentation_and_commit_prevents_it() {
    let mut sim = after_a_turn(CoordinateMode::Absolute, E1);
    sim.auto.read_geometry = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(60 * MS);
    let answer = |sim: &mut Sim| {
        let request_id = sim.geometry_request();
        let reading = sim.geometry_reading();
        sim.control(mirrorbridge_orchestrator::ControlEvent::GeometryRead {
            request_id,
            reading,
        });
    };
    answer(&mut sim); // The first read. The UI presents at once.
    let frame = old_frame(&mut sim, PORTRAIT_FRAME, whole(PORTRAIT_FRAME));
    sim.present_frame(frame);
    answer(&mut sim); // The second read.
    assert_eq!(sim.state.geometry(), None);
    assert!(sim.has(ClosingCause::GeometryPending));
    sim.frame();
    assert!(sim.is_open(), "{:?}", sim.causes());
    let snapshot = sim.state.geometry().expect("committed");
    assert_eq!(snapshot.frame_size(), LANDSCAPE_FRAME);
}

/// The iPhone still sends, so an old picture is evidence for the transport. The
/// geometry is a question of its own (ADR-0002, point 1).
#[test]
fn cr_10_an_old_picture_is_still_evidence_for_the_transport() {
    let mut sim = after_a_turn(CoordinateMode::Relative, E1);
    sim.prove(1);
    sim.wait(900 * MS);
    let frame = old_frame(&mut sim, LANDSCAPE_FRAME, whole(LANDSCAPE_FRAME));
    let received = frame.received_us;
    sim.present_frame(frame);
    assert_eq!(
        sim.causes().iter().collect::<Vec<_>>(),
        [ClosingCause::GeometryPending]
    );
    assert_eq!(
        sim.view().control.stream_eligibility,
        StreamEligibility::Full
    );
    assert_eq!(sim.view().presentation.stream, StreamState::Live);
    sim.wait(received + 2_000 * MS - 1 - sim.now);
    assert_eq!(sim.state.needed_attempt(Subsystem::Stream), None);
    sim.wait(1);
    assert!(sim.state.needed_attempt(Subsystem::Stream).is_some());
}

/// A barrier that waits for the current picture is visible to the user.
#[test]
fn cr_10_a_lasting_old_picture_is_reported_once() {
    let mut sim = after_a_turn(CoordinateMode::Both, E1);
    sim.clear();
    let frame = old_frame(&mut sim, PORTRAIT_FRAME, whole(PORTRAIT_FRAME));
    sim.present_frame(frame);
    sim.run(5_000 * MS);
    assert_eq!(sim.reports(Report::GeometryDelayed), 1);
    assert_eq!(sim.gate(), InputGate::GeometryPending);
}

// --- CR-11: late answers to old probes ----------------------------------------

/// Sends the next probe and returns its ID.
fn send_probe(sim: &mut Sim) -> u64 {
    sim.probe_id += 1;
    let probe_id = sim.probe_id;
    sim.stream(StreamEvent::ProbeSent {
        probe_id,
        sent_us: sim.now,
    });
    probe_id
}

fn answer(sim: &mut Sim, probe_id: u64) {
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
}

/// Input is open, and the newest evidence is from this moment.
fn quiet(mode: CoordinateMode) -> (Sim, u64) {
    let mut sim = Sim::active(mode);
    sim.probe(0);
    let start = sim.now;
    (sim, start)
}

fn until(sim: &mut Sim, at_us: u64) {
    sim.wait(at_us - sim.now);
}

/// The baseline of the finding. The age of an answer counts from the moment when
/// its probe was sent (ADR-0002, point 2, E1), so a late answer cannot make the
/// connection look younger than that.
#[test]
fn cr_11_a_late_answer_never_opens_input_and_counts_from_its_sending() {
    for late in [250, 251, 400, 700, 999, 1_000, 1_400] {
        let (mut sim, start) = quiet(CoordinateMode::Relative);
        until(&mut sim, start + 500 * MS);
        let probe = send_probe(&mut sim);
        until(&mut sim, start + 750 * MS);
        assert_eq!(sim.gate(), InputGate::StreamStale);
        until(&mut sim, start + (500 + late) * MS);
        answer(&mut sim, probe);
        assert_eq!(sim.gate(), InputGate::StreamStale, "{late} ms");
        assert_eq!(
            sim.view().control.stream_eligibility,
            StreamEligibility::Closed
        );
        // A second delivery changes nothing.
        let once = sim.state.clone();
        answer(&mut sim, probe);
        assert!(sim.state.same_core(&once));

        until(&mut sim, start + 2_500 * MS - 1);
        assert_eq!(
            sim.state.needed_attempt(Subsystem::Stream),
            None,
            "{late} ms"
        );
        assert_eq!(next_deadline(&sim.state), Some(start + 2_500 * MS));
        assert!(!sim.is_open());
        sim.wait(1);
        assert!(sim.state.needed_attempt(Subsystem::Stream).is_some());
    }
}

#[test]
fn cr_11_the_answer_is_late_from_exactly_250_ms() {
    for (after_us, open) in [(249_999, true), (250_000, false), (250_001, false)] {
        let (mut sim, start) = quiet(CoordinateMode::Relative);
        until(&mut sim, start + 500 * MS);
        let probe = send_probe(&mut sim);
        until(&mut sim, start + 500 * MS + after_us);
        answer(&mut sim, probe);
        assert_eq!(sim.is_open(), open, "{after_us} us");
        until(&mut sim, start + 800 * MS);
        assert_eq!(sim.is_open(), open, "{after_us} us, later");
    }
}

/// After the closure, only two fast answers to probes that were sent after it
/// open input, whatever arrives in between.
#[test]
fn cr_11_answers_from_before_the_closure_never_count_for_the_reopening() {
    let (mut sim, start) = quiet(CoordinateMode::Relative);
    until(&mut sim, start + 500 * MS);
    let first = send_probe(&mut sim);
    until(&mut sim, start + 600 * MS);
    let second = send_probe(&mut sim);
    until(&mut sim, start + 750 * MS);
    assert!(!sim.is_open());
    answer(&mut sim, second); // Fast, but sent before the closure.
    answer(&mut sim, first); // Out of order.
    answer(&mut sim, second); // Again.
    sim.wait(300 * MS);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    sim.probe(MS);
    assert_eq!(sim.gate(), InputGate::StreamStale, "one");
    answer(&mut sim, first);
    answer(&mut sim, second);
    assert_eq!(sim.gate(), InputGate::StreamStale, "still one");
    sim.probe(MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// ADR-0002, point 7 asks for two probes that were sent after **the** closure. A
/// probe from an earlier closure is from before this one.
#[test]
fn cr_11_a_probe_from_an_earlier_closure_never_opens_a_later_one() {
    for closures in 1..=3 {
        let (mut sim, _) = quiet(CoordinateMode::Relative);
        let interrupt = |sim: &mut Sim| {
            sim.pipeline(PipelineHealth::Impaired);
            assert_eq!(sim.gate(), InputGate::StreamStale);
            sim.wait(MS);
            sim.pipeline(PipelineHealth::Healthy);
            sim.frame();
        };
        interrupt(&mut sim);
        let mut old = 0;
        for _ in 0..closures {
            sim.prove(2);
            sim.wait(220 * MS);
            assert!(!sim.is_open(), "the pipeline has not settled");
            old = send_probe(&mut sim);
            sim.wait(10 * MS);
            assert!(sim.is_open(), "{:?}", sim.causes());
            interrupt(&mut sim);
        }
        answer(&mut sim, old); // Within 250 ms.
        sim.probe(MS);
        sim.wait(300 * MS);
        assert_eq!(
            sim.gate(),
            InputGate::StreamStale,
            "{closures}: only one probe was sent after the last closure"
        );
        sim.probe(MS);
        assert!(sim.is_open(), "{:?}", sim.causes());
    }
}

#[test]
fn cr_11_answers_from_an_old_epoch_or_after_the_end_change_nothing() {
    let (mut sim, start) = quiet(CoordinateMode::Relative);
    until(&mut sim, start + 500 * MS);
    let probe = send_probe(&mut sim);
    let old_epoch = sim.stream_epoch();
    sim.stream(StreamEvent::TransportClosed);
    let attempt = sim.state.needed_attempt(Subsystem::Stream);
    assert!(attempt.is_some());
    let closed = sim.state.clone();
    answer(&mut sim, probe);
    assert!(sim.state.same_core(&closed), "after the end");

    sim.reconnect_stream(None);
    sim.confirm();
    sim.wait(240 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    let current = sim.state.clone();
    let stale = sim.state.counters().stale;
    sim.send(Event::Stream {
        session_id: sim.session,
        stream_epoch: old_epoch,
        event: StreamEvent::ProbeAnswered { probe_id: probe },
    });
    assert!(sim.state.same_core(&current), "from the old epoch");
    assert_eq!(sim.state.counters().stale, stale + 1);
}

/// A late answer during a barrier says nothing about the geometry.
#[test]
fn cr_11_a_late_answer_does_not_complete_a_barrier() {
    let (mut sim, start) = quiet(CoordinateMode::Both);
    until(&mut sim, start + 500 * MS);
    let probe = send_probe(&mut sim);
    sim.set_picture(LANDSCAPE_FRAME);
    until(&mut sim, start + 1_200 * MS);
    answer(&mut sim, probe);
    assert!(sim.has(ClosingCause::GeometryPending));
    assert!(sim.has(ClosingCause::StreamStale));
    assert_eq!(sim.state.geometry(), None);
    assert!(matches!(
        sim.accepts(None, motion()),
        Err(Refusal::GateClosed(_))
    ));
}
