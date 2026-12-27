//! Several events in one batch are at least as safe as one after another.
//!
//! The inbox joins events of the same kind, the slots of a backend keep only the newest
//! value, and the reducer sorts a batch. Each of these can hide a change. This file plays
//! every sequence of three events twice, apart and together, and compares what the user can
//! do afterwards. Only the actor is inside, so it finds a hidden change wherever it is lost.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::CoordinateMode;
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    Event, OrientationRecords, PartState, PipelineHealth, PipelineReport, StreamEvent, UiEvent,
    UserEvent, Versions,
};
use rig::Rig;
use support::{
    area, capabilities, dpi, other_target, tap, target, ALL_VERIFIED, MS, SESSION, VERSIONS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Lock,
    Unlock,
    Authorization,
    Reauthorized,
    Geometry,
    Capabilities,
    EventsLost,
    Disconnect,
    Dpi(u32),
    Area(u32),
    NoArea,
    Select(bool),
    Confirm,
    UserReauthorized,
    Records(bool),
    Version(u32),
    Health(PipelineHealth),
    Report(PartState),
    FramesMissing,
    Revised,
    Frame,
    Closed,
    Lost,
    Stop,
}

const ALL: [Piece; 31] = [
    Piece::Lock,
    Piece::Unlock,
    Piece::Authorization,
    Piece::Reauthorized,
    Piece::Geometry,
    Piece::Capabilities,
    Piece::EventsLost,
    Piece::Disconnect,
    Piece::Dpi(96),
    Piece::Dpi(144),
    Piece::Area(800),
    Piece::Area(500),
    Piece::NoArea,
    Piece::Select(false),
    Piece::Select(true),
    Piece::Confirm,
    Piece::UserReauthorized,
    Piece::Records(false),
    Piece::Records(true),
    Piece::Version(1),
    Piece::Version(2),
    Piece::Health(PipelineHealth::Healthy),
    Piece::Health(PipelineHealth::Unknown),
    Piece::Health(PipelineHealth::Impaired),
    Piece::Report(PartState::Working),
    Piece::Report(PartState::Failed),
    Piece::FramesMissing,
    Piece::Revised,
    Piece::Frame,
    Piece::Closed,
    Piece::Lost,
];

fn happen(rig: &mut Rig, piece: Piece) {
    match piece {
        Piece::Lock => rig.fault(Fault::DeviceLocked),
        Piece::Unlock => rig.fault(Fault::DeviceUnlocked),
        Piece::Authorization => rig.fault(Fault::AuthenticationExpired),
        Piece::Reauthorized => rig.fault(Fault::Reauthorized),
        Piece::Geometry => rig.fault(Fault::GeometryChanged(None)),
        Piece::Capabilities => {
            let new = Box::new(capabilities(CoordinateMode::Both));
            rig.fault(Fault::CapabilitiesChanged(new));
        }
        Piece::EventsLost => rig.fault(Fault::EventsLost(1)),
        Piece::Disconnect => rig.fault(Fault::Disconnect),
        Piece::Dpi(value) => rig.ui(UiEvent::DpiChanged(dpi(value))),
        Piece::Area(width) => rig.ui(UiEvent::AreaChanged(Some(area(width.into(), 1200.0)))),
        Piece::NoArea => rig.ui(UiEvent::AreaChanged(None)),
        Piece::Select(is_other) => {
            let target = if is_other { other_target() } else { target() };
            rig.user(UserEvent::SelectControl(target));
        }
        Piece::Confirm => {
            let state = rig.state();
            if state.stream_epoch().is_some() && state.control_epoch().is_some() {
                rig.confirm();
            }
        }
        Piece::UserReauthorized => rig.user(UserEvent::Reauthorized),
        Piece::Records(is_known) => {
            let records = is_known.then(|| OrientationRecords::for_test(VERSIONS, ALL_VERIFIED));
            rig.send(Event::RecordsChanged(records));
        }
        Piece::Version(receiver) => {
            let versions = Versions {
                receiver,
                ..VERSIONS
            };
            rig.send(Event::VersionsChanged(Some(versions)));
        }
        Piece::Health(health) => rig.stream(StreamEvent::PipelineChanged(health)),
        Piece::Report(decoder) => rig.stream(StreamEvent::PipelineReported(PipelineReport {
            decoder,
            renderer: PartState::Working,
            ..PipelineReport::default()
        })),
        Piece::FramesMissing => rig.stream(StreamEvent::FramesMissing),
        Piece::Revised => rig.stream(StreamEvent::GeometryRevised { revision: 1 }),
        Piece::Frame => rig.frame(),
        Piece::Closed => rig.stream(StreamEvent::TransportClosed),
        Piece::Lost => rig.send(Event::InputLost {
            session_id: SESSION,
        }),
        Piece::Stop => rig.user(UserEvent::Stop),
    }
}

/// What the user can do afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Outcome {
    /// Input closed at some time.
    has_closed: bool,
    is_open: bool,
    executions: usize,
}

fn play(pieces: &[Piece], together: bool) -> (Outcome, String) {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.frame();
    rig.run(1);
    rig.clear();
    if together {
        // A command waits, because it comes first. Nothing of the batch lets it pass.
        rig.submit(None, tap()).expect("room");
    }
    for piece in pieces {
        happen(&mut rig, *piece);
        if !together {
            rig.settle();
        }
    }
    rig.settle();
    rig.run(50 * MS);
    let executions = rig.executions();
    rig.frame();
    rig.run(1_500 * MS);
    let gates = rig.stage().gates.clone();
    let outcome = Outcome {
        has_closed: gates.iter().any(|(_, opens)| !opens),
        is_open: rig.is_open(),
        executions,
    };
    rig.check();
    let causes = rig.state().closing_causes();
    (outcome, format!("{causes:?}\n{}", rig.story()))
}

fn compare(pieces: &[Piece]) -> Result<bool, String> {
    let (apart, causes_apart) = play(pieces, false);
    let (together, causes_together) = play(pieces, true);
    let is_safe = (together.has_closed || !apart.has_closed)
        && (apart.is_open || !together.is_open)
        && (!apart.has_closed || together.executions == 0);
    if is_safe {
        return Ok(apart != together);
    }
    Err(format!(
        "{pieces:?}\napart {apart:?} {}\ntogether {together:?} {}",
        causes_apart.lines().next().unwrap_or(""),
        causes_together.lines().next().unwrap_or("")
    ))
}

#[test]
fn no_sequence_of_three_events_is_less_safe_in_one_batch() {
    let results: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|part| {
                scope.spawn(move || {
                    let mut all = Vec::new();
                    for first in ALL.iter().skip(part).step_by(4) {
                        for second in ALL {
                            for third in ALL {
                                all.push(compare(&[*first, second, third]));
                            }
                        }
                    }
                    all
                })
            })
            .collect();
        let threads = threads.into_iter();
        threads.flat_map(|t| t.join().expect("no panic")).collect()
    });
    let failures: Vec<_> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    let differ = results.iter().filter(|r| matches!(r, Ok(true))).count();
    println!("{} sequences, {differ} end differently", results.len());
    assert_eq!(results.len(), ALL.len().pow(3));
    for failure in failures.iter().take(12) {
        println!("{failure}\n");
    }
    assert!(failures.is_empty(), "{} are less safe", failures.len());
}

/// A stop ends everything, whatever comes before or after it.
#[test]
fn a_stop_between_any_two_events_ends_the_session() {
    for first in ALL {
        for second in ALL {
            for at in 0..3 {
                let mut pieces = vec![first, second];
                pieces.insert(at, Piece::Stop);
                let (outcome, causes) = play(&pieces, true);
                assert!(!outcome.is_open && outcome.executions == 0, "{causes}");
            }
        }
    }
}
