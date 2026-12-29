//! Liveness and stream eligibility (ADR-0002). A scripted receiver in virtual
//! time, which is no evidence for real timing.

mod support;

use mirrorbridge_contracts::{
    ControlState, CoordinateMode, DisplayAvailability, InputGate, StreamEligibility, StreamState,
};
use mirrorbridge_orchestrator::{
    ClosingCause, Effect, OtherTraffic, PipelineHealth, Refusal, StreamAssessment,
    StreamConditions, StreamEvent, Subsystem, TransportEvidence,
};
use support::{motion, tap, target, Sim, E1, E2, MS, NO_EVIDENCE};

const TRANSPORTS: [TransportEvidence; 4] = [
    TransportEvidence::Alive,
    TransportEvidence::Slow,
    TransportEvidence::Dead,
    TransportEvidence::Unknown,
];
const PIPELINES: [PipelineHealth; 3] = [
    PipelineHealth::Healthy,
    PipelineHealth::Impaired,
    PipelineHealth::Unknown,
];

const OTHER_TRAFFIC: [OtherTraffic; 4] = [
    OtherTraffic::PartialData,
    OtherTraffic::Audio,
    OtherTraffic::KeepAlive,
    OtherTraffic::ReceiverAnswer,
];

/// The rows of ADR-0002, point 4 that hold for an input, in their order.
fn rows(c: StreamConditions) -> Vec<(u8, StreamAssessment)> {
    use DisplayAvailability::{NotShowing, Showing, ShowingOld};
    use StreamEligibility::{Closed, Full, Limited};
    use StreamState::{Handshaking, Live, Stalled};
    let unknown = c.transport == TransportEvidence::Unknown;
    let shown = c.frame_valid.is_some();
    let old_or_none = if shown { ShowingOld } else { NotShowing };
    let by_age = if c.fresh { Showing } else { ShowingOld };
    let broken = c.pipeline != PipelineHealth::Healthy || c.frame_valid == Some(false);
    [
        (
            1,
            c.transport == TransportEvidence::Dead,
            (Closed, Stalled, old_or_none),
        ),
        (2, !shown, (Closed, Handshaking, NotShowing)),
        (3, broken, (Closed, Stalled, ShowingOld)),
        (
            4,
            c.transport == TransportEvidence::Slow,
            (Closed, Stalled, ShowingOld),
        ),
        (
            5,
            c.transport == TransportEvidence::Alive,
            (Full, Live, Showing),
        ),
        (6, unknown && c.provides_evidence, (Closed, Stalled, by_age)),
        (
            7,
            unknown && !c.provides_evidence && c.fresh,
            (Limited, Live, Showing),
        ),
        (
            8,
            unknown && !c.provides_evidence && !c.fresh,
            (Closed, Stalled, ShowingOld),
        ),
    ]
    .into_iter()
    .filter(|(_, applies, _)| *applies)
    .map(|(row, _, (eligibility, state, display))| {
        (
            row,
            StreamAssessment {
                eligibility,
                state,
                display,
            },
        )
    })
    .collect()
}

#[test]
fn rt_02_12_every_combination_matches_one_row() {
    let mut used = [0; 9];
    let mut inputs = 0;
    for transport in TRANSPORTS {
        for provides_evidence in [false, true] {
            for pipeline in PIPELINES {
                for frame_valid in [None, Some(false), Some(true)] {
                    for fresh in [false, true] {
                        let conditions = StreamConditions {
                            transport,
                            provides_evidence,
                            pipeline,
                            frame_valid,
                            fresh,
                        };
                        let rows = rows(conditions);
                        let (row, expected) = *rows.first().expect("a row applies");
                        assert_eq!(conditions.assess(), expected, "row {row}: {conditions:?}");
                        used[usize::from(row)] += 1;
                        inputs += 1;
                    }
                }
            }
        }
    }
    assert_eq!(inputs, 144);
    assert!(used[1..].iter().all(|count| *count > 0), "{used:?}");
}

#[test]
fn rt_02_09_other_traffic_is_no_evidence() {
    // A new epoch: the picture never opens input, and the stream dies.
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    sim.confirm();
    assert_eq!(sim.view().control.state, ControlState::Ready, "healthy");
    for _ in 0..15 {
        sim.wait(100 * MS);
        for traffic in OTHER_TRAFFIC {
            sim.stream(StreamEvent::Other(traffic));
        }
        assert_eq!(
            sim.view().control.stream_eligibility,
            StreamEligibility::Closed
        );
        assert!(sim.has(ClosingCause::StreamStale));
    }
    assert_eq!(sim.view().presentation.stream, StreamState::Stalled);

    // An open session closes after 1,000 ms, although traffic goes on and control
    // stays healthy.
    for support in [E1, E2] {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.support = support;
        sim.start(Some(target()));
        sim.go_live();
        sim.confirm();
        assert!(sim.is_open());
        sim.prove(1);
        let start = sim.now - if support == E1 { 10 * MS } else { 0 };
        for step in 1..=19 {
            sim.wait(start + step * 100 * MS - sim.now);
            for traffic in OTHER_TRAFFIC {
                sim.stream(StreamEvent::Other(traffic));
            }
            assert_eq!(sim.is_open(), step < 10, "after {step}00 ms");
            assert_eq!(sim.view().control.state, ControlState::Ready);
        }
    }
}

/// A session with a receiver that has neither E1 nor E2, and a moving picture.
fn limited(mode: CoordinateMode) -> Sim {
    let mut sim = Sim::new(mode);
    sim.support = NO_EVIDENCE;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim
}

#[test]
fn rt_02_13_limited_control_needs_every_condition() {
    let mut sim = limited(CoordinateMode::Both);
    assert_eq!(
        sim.view().control.stream_eligibility,
        StreamEligibility::Limited
    );
    assert_eq!(sim.accepts(None, motion()), Ok(()));
    assert_eq!(sim.accepts(None, tap()), Ok(()));

    // Current stream epoch. The old picture stays visible.
    let mut other = sim.clone();
    other.stream(StreamEvent::TransportClosed);
    other.attempt(Subsystem::Stream);
    assert!(!other.is_open());
    assert_eq!(
        other.view().presentation.display,
        DisplayAvailability::ShowingOld
    );
    assert!(other.accepts(None, motion()).is_err());
    let old = sim.stream_epoch();
    assert_ne!(other.stream_epoch(), old);

    // Complete frame.
    let mut other = sim.clone();
    other.stream(StreamEvent::FramesMissing);
    assert_eq!(other.gate(), InputGate::StreamStale);
    assert!(other.accepts(None, motion()).is_err());

    // Fresh frame. The dispatch check refuses at 250 ms, also without an event.
    let received = sim.last_frame.expect("a frame").received_us;
    let mut other = sim.clone();
    other.now = received + 249 * MS + 999;
    let envelope = other.envelope(None, motion());
    assert_eq!(other.admit(&envelope), Ok(()));
    other.now += 1;
    assert_eq!(other.admit(&envelope), Err(Refusal::StreamUnsafe));
    other.wait(0);
    assert_eq!(other.gate(), InputGate::StreamStale);

    // Healthy pipeline.
    for health in [PipelineHealth::Impaired, PipelineHealth::Unknown] {
        let mut other = sim.clone();
        other.pipeline(health);
        assert_eq!(other.gate(), InputGate::StreamStale);
        assert!(other.accepts(None, motion()).is_err());
    }

    // Geometry that is valid for the command.
    let mut other = limited(CoordinateMode::Both);
    other.verify([None; 4]);
    other.run(400 * MS);
    assert!(other.is_open());
    assert_eq!(other.accepts(None, motion()), Ok(()));
    assert!(other.accepts(None, tap()).is_err());

    // Confirmed target.
    let mut other = Sim::new(CoordinateMode::Both);
    other.support = NO_EVIDENCE;
    other.start(Some(target()));
    other.go_live();
    other.run(400 * MS);
    assert_eq!(
        other.causes().iter().collect::<Vec<_>>(),
        [ClosingCause::TargetUnconfirmed]
    );
    assert!(other.accepts(None, motion()).is_err());

    // No other closing cause.
    sim.auto.release = false;
    sim.ui(mirrorbridge_orchestrator::UiEvent::DpiChanged(
        support::dpi(144),
    ));
    assert_eq!(sim.gate(), InputGate::ReleasePending);
    assert!(sim.accepts(None, motion()).is_err());
}

#[test]
fn rt_02_15_frames_before_the_first_answer_never_give_limited() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    for _ in 0..20 {
        sim.frame();
        sim.confirm();
        let view = sim.view();
        assert_eq!(view.control.stream_eligibility, StreamEligibility::Closed);
        assert_eq!(view.presentation.stream, StreamState::Stalled);
        assert_eq!(view.presentation.display, DisplayAvailability::Showing);
        assert!(!sim.is_open());
        sim.wait(50 * MS);
    }
    sim.prove(2);
    sim.run(300 * MS);
    assert_eq!(
        sim.view().control.stream_eligibility,
        StreamEligibility::Full
    );
    assert!(sim.is_open());
}

// --- Supporting tests without a contract of their own in this phase ----------

#[test]
fn an_answer_reopens_input_only_if_its_probe_was_sent_after_the_closure() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    // Two probes are on their way when the first one becomes slow.
    let first = sim.probe_id + 1;
    sim.stream(StreamEvent::ProbeSent {
        probe_id: first,
        sent_us: sim.now,
    });
    sim.wait(200 * MS);
    sim.stream(StreamEvent::ProbeSent {
        probe_id: first + 1,
        sent_us: sim.now,
    });
    sim.wait(50 * MS);
    assert_eq!(sim.gate(), InputGate::StreamStale, "slow after 250 ms");
    sim.probe_id = first + 1;
    sim.stream(StreamEvent::ProbeAnswered {
        probe_id: first + 1,
    });
    sim.wait(300 * MS);
    sim.probe(10 * MS);
    assert!(!sim.is_open(), "only one probe was sent after the closure");
    sim.probe(10 * MS);
    assert!(!sim.has(ClosingCause::StreamStale));
}

/// ADR-0002, point 7: proof, 250 ms of a healthy pipeline, and a new frame. Each
/// condition is the last one to be met once.
#[test]
fn a_repaired_pipeline_needs_time_and_a_new_frame() {
    let repaired = || {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.pipeline(PipelineHealth::Impaired);
        assert_eq!(sim.gate(), InputGate::StreamStale);
        sim.wait(100 * MS);
        sim.pipeline(PipelineHealth::Healthy);
        sim
    };
    let mut time_last = repaired();
    let healthy = time_last.now;
    time_last.prove(2);
    time_last.frame();
    time_last.wait(healthy + 250 * MS - 1 - time_last.now);
    assert!(time_last.has(ClosingCause::StreamStale), "1 us too early");
    time_last.wait(1);
    assert!(!time_last.has(ClosingCause::StreamStale));

    let mut frame_last = repaired();
    frame_last.wait(300 * MS);
    frame_last.prove(2);
    assert!(frame_last.has(ClosingCause::StreamStale), "an old picture");
    frame_last.frame();
    assert!(!frame_last.has(ClosingCause::StreamStale));

    let mut proof_last = repaired();
    proof_last.wait(300 * MS);
    proof_last.frame();
    proof_last.prove(1);
    assert!(proof_last.has(ClosingCause::StreamStale));
    proof_last.prove(1);
    assert!(!proof_last.has(ClosingCause::StreamStale));
}

#[test]
fn a_quiet_screen_stays_open_and_a_cut_connection_asks_for_one_reconnect() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.clear();
    sim.run(10_000 * MS);
    assert!(sim.is_open());
    assert_eq!(sim.count(|e| matches!(e, Effect::ReadState { .. })), 10);
    assert_eq!(sim.log.len(), 10, "only the heartbeat: {:?}", sim.log);

    let evidence = sim.now;
    sim.wait(1_999 * MS + 999);
    assert_eq!(sim.state.needed_attempt(Subsystem::Stream), None);
    sim.wait(1);
    assert_eq!(sim.now, evidence + 2_000 * MS);
    assert_eq!(sim.view().presentation.stream, StreamState::Recovering);
    let attempt = sim.state.needed_attempt(Subsystem::Stream);
    assert!(attempt.is_some());
    sim.wait(60_000 * MS);
    assert_eq!(sim.state.needed_attempt(Subsystem::Stream), attempt);
    assert_eq!(sim.count(|e| matches!(e, Effect::StartReceiver { .. })), 0);
    assert_eq!(sim.view().control.state, ControlState::Ready, "untouched");
}

#[test]
fn a_damaged_picture_needs_a_random_access_point() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.stream(StreamEvent::FramesMissing);
    sim.run(1_000 * MS);
    let mut frame = sim.next_frame();
    frame.random_access = false;
    sim.present_frame(frame);
    sim.run(1_000 * MS);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    sim.frame();
    sim.run(400 * MS);
    assert!(sim.is_open());
}

#[test]
fn a_frame_from_the_future_is_no_evidence() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let ignored = sim.state.counters().ignored;
    let mut frame = sim.next_frame();
    frame.received_us = sim.now + 3_600_000 * MS;
    sim.stream(StreamEvent::FramePresented(frame));
    assert_eq!(sim.state.counters().ignored, ignored + 1);
    sim.wait(1_001 * MS);
    assert!(!sim.is_open());
}
