//! What passes by between two looks at the backend still closes input (R3; ADR-0004,
//! point 7). The channel keeps only the latest state of each kind, and its counters show
//! what it does not keep.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{BackendEventKind, CommandIdentity, CoordinateMode, Delivery};
use mirrorbridge_control::mock::{Answer, CommandScript, Fault, RemoteBehavior};
use mirrorbridge_orchestrator::{ClosingCause, PipelineHealth, Refusal, StreamEvent, UiEvent};
use rig::{Mark, Method, Rig};
use support::{
    area, button, capabilities, dpi, key, landscape, portrait, reconnects, tap, MS, SESSION,
};

/// A key is down, and the tap of a user waits. Everything in `pass` happens before the
/// actor looks. The tap must not be sent, and the key must go up.
fn passes_by(pass: impl FnOnce(&mut Rig)) -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(None, key(true));
    rig.run(20 * MS);
    assert_eq!(rig.phone().pressed(), 1);
    rig.clear();
    let start = rig.now();
    let old = rig.submit(None, tap()).expect("room");
    pass(&mut rig);
    rig.run(1);
    assert!(!rig.is_open(), "the change is seen");
    rig.run(600 * MS);
    let refusal = rig.refusal(old);
    assert!(refusal.is_some(), "{:?}", rig.outcome(old));
    assert_eq!(rig.executions(), 0, "{}", rig.story());
    assert_eq!(rig.phone().pressed(), 0);
    let cleanups = rig.cleanups(start);
    let ids: std::collections::BTreeSet<_> = cleanups.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids.len(), 1, "{cleanups:?}");
    rig
}

/// Input works again after the pass.
fn recovers(mut rig: Rig) {
    rig.frame();
    rig.run(1_000 * MS);
    assert!(
        rig.is_open(),
        "{:?}\n{}",
        rig.state().closing_causes(),
        rig.story()
    );
    let id = rig.begin(None, tap());
    rig.run(20 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    rig.check();
    rig.check_replay();
}

#[test]
fn case_01_locked_and_unlocked() {
    recovers(passes_by(|rig| {
        rig.fault(Fault::DeviceLocked);
        rig.fault(Fault::DeviceUnlocked);
    }));
}

/// Only the user can go on after a lost authorization, even if the backend took it back.
#[test]
fn case_02_authorization_lost_and_restored() {
    let mut rig = passes_by(|rig| {
        rig.fault(Fault::AuthenticationExpired);
        rig.fault(Fault::Reauthorized);
    });
    rig.run(5_000 * MS);
    assert!(rig.has(ClosingCause::AuthorizationRequired));
    rig.check();
    rig.check_replay();
}

/// The backend reports a new connection right after the loss. The epoch is over anyway.
#[test]
fn case_03_disconnected_and_connected() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let epoch = rig.state().control_epoch();
    let old = rig.submit(None, tap()).expect("room");
    rig.fault(Fault::Disconnect);
    rig.run(1);
    assert!(!rig.is_open());
    rig.run(399 * MS);
    assert!(rig.refusal(old).is_some());
    assert!(reconnects(
        &rig.state(),
        mirrorbridge_orchestrator::Subsystem::Control
    ));
    assert_eq!(rig.state().control_epoch(), epoch, "the first delay");
    rig.run(4_600 * MS);
    assert_eq!(rig.state().control_epoch(), epoch.map(|epoch| epoch + 1));
    assert_eq!(rig.calls(Method::Connect), 2, "the first one, and one more");
    assert_eq!(rig.executions(), 0);
    rig.check();
    rig.check_replay();
}

#[test]
fn case_04_geometry_there_and_back() {
    recovers(passes_by(|rig| {
        rig.fault(Fault::GeometryChanged(Some(landscape())));
        rig.fault(Fault::GeometryChanged(Some(portrait())));
    }));
    recovers(passes_by(|rig| {
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        rig.ui(UiEvent::DpiChanged(dpi(96)));
    }));
    recovers(passes_by(|rig| {
        rig.ui(UiEvent::AreaChanged(None));
        rig.ui(UiEvent::AreaChanged(Some(area(800.0, 1200.0))));
    }));
}

#[test]
fn case_05_capabilities_there_and_back() {
    recovers(passes_by(|rig| {
        let mut less = capabilities(CoordinateMode::Both);
        less.tap = mirrorbridge_contracts::Support::Unsupported;
        rig.fault(Fault::CapabilitiesChanged(Box::new(less)));
        let full = Box::new(capabilities(CoordinateMode::Both));
        rig.fault(Fault::CapabilitiesChanged(full));
    }));
}

#[test]
fn case_06_pipeline_impaired_and_healthy() {
    recovers(passes_by(|rig| {
        rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired));
        rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
    }));
}

/// The sender is back before the actor looked. It is a new connection, and the target has
/// to be confirmed again.
#[test]
fn case_07_stream_closed_and_connected_again() {
    let rig = passes_by(|rig| {
        rig.stream(StreamEvent::TransportClosed);
        rig.stream(StreamEvent::SenderConnected {
            support: rig.support,
            same_device: None,
            appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
        });
    });
    assert!(!rig.is_open());
    rig.check();
    rig.check_replay();
}

/// The report of one end pushes out the report of another. The doubt stays, because the
/// slot does not name its command.
#[test]
fn case_08_an_overwritten_end_does_not_end_the_doubt() {
    for (first, second, ends) in [(1, 99, false), (99, 1, true)] {
        let mut rig = Rig::active(CoordinateMode::Both, |script| {
            let identity = CommandIdentity {
                session_id: SESSION,
                control_epoch: 1,
                sequence: 1,
            };
            let lost = CommandScript {
                remote: RemoteBehavior::NeverArrives,
                answer: Answer::Lost,
                ..CommandScript::default()
            };
            script.commands.insert(identity, lost);
        });
        let id = rig.begin(Some(7), button(true));
        rig.run(2_000 * MS);
        assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
        let doubt = *rig.state().doubt().expect("a doubt");
        assert!(!doubt.end_reported(), "nobody knows the end yet");
        // The backend only claims it. The phone never saw the command.
        rig.stage().is_untrue = true;
        rig.fault(Fault::OperationEnded {
            command_sequence: first,
        });
        rig.fault(Fault::OperationEnded {
            command_sequence: second,
        });
        rig.run(500 * MS);
        // Path A begins only with the report about this command.
        assert_eq!(rig.state().doubt().is_none(), ends);
        assert_eq!(rig.is_open(), ends);
        rig.check();
        rig.check_replay();
    }
}

/// 2^32 events between two looks are out of reach, so the count of lost events is tested.
#[test]
fn case_09_lost_events_count_as_a_change() {
    recovers(passes_by(|rig| rig.fault(Fault::EventsLost(1))));
    recovers(passes_by(|rig| rig.fault(Fault::EventsLost(u64::MAX))));
}

/// Only the channel closes. Nobody says why.
#[test]
fn case_10_the_channel_closes_without_an_event() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let old = rig.submit(None, tap()).expect("room");
    rig.fault(Fault::SilentDisconnect);
    rig.run(1);
    assert!(rig.has(ClosingCause::ControlUnavailable));
    let polls = rig.polls;
    rig.run(1_000 * MS);
    assert!(
        rig.polls - polls < 60,
        "a closed channel does not keep the actor busy"
    );
    assert!(matches!(rig.refusal(old), Some(Refusal::GateClosed(_))));
    assert_eq!(rig.executions(), 0);
    rig.check();
    rig.check_replay();
}

/// A flood of notices reaches nobody but the counters.
#[test]
fn a_flood_of_notices_does_not_delay_a_lock() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let turns = rig.stage().turns.len();
    rig.fault(Fault::Notices {
        count: 10_000,
        diagnostic_code: "SYN-001",
    });
    rig.fault(Fault::DeviceLocked);
    rig.settle();
    assert!(rig.has(ClosingCause::DeviceLocked));
    assert!(rig.stage().turns.len() - turns <= 3);
    rig.check();
}

/// A callback of an old connection changes nothing.
#[test]
fn an_event_of_an_old_epoch_only_counts() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let stale = mirrorbridge_contracts::BackendEvent {
        session_id: rig.session,
        control_epoch: 0,
        sequence: 1,
        observed_us: rig.now(),
        kind: BackendEventKind::DeviceLocked,
    };
    let before = rig.state().counters().stale;
    rig.fault(Fault::StaleCallback(stale));
    rig.settle();
    assert!(rig.is_open());
    assert_eq!(rig.state().counters().stale, before + 1);
    assert!(rig.times(|m| m == Method::Release, Mark::Called).len() == 1);
    rig.check();
}
