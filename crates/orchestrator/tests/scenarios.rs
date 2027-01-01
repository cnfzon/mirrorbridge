//! Situations in which several things go wrong together, one test for each.
//!
//! They cover what the reducer can express. Faults across the whole pipeline belong
//! to P1B-4.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, Delivery, ErrorKind, InputGate,
    SessionLifecycle, SessionState, StreamState,
};
use mirrorbridge_control::{backend_events, EventSnapshot};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, Refusal, Report, SameDeviceProof, StreamEvent,
    Subsystem, TestCounter, UiEvent, UserEvent, STOP_LIMIT_US,
};
use support::{
    acknowledgement, area, button, connect_failed, dpi, key, landscape, motion, target, Auto, Sim,
    LANDSCAPE_FRAME, MS,
};

const PROOF: Option<SameDeviceProof> = Some(SameDeviceProof::for_test());

fn snapshot(sim: &Sim, kinds: &[BackendEventKind]) -> EventSnapshot {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    for kind in kinds {
        sender.send(*kind, sim.now);
    }
    receiver.read()
}

fn report(sim: &mut Sim, kind: BackendEventKind) -> Vec<Effect> {
    let event = snapshot(sim, &[kind]);
    sim.observe(event)
}

#[test]
fn stream_live_and_control_disconnected() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let stream_epoch = sim.stream_epoch();
    sim.clear();
    sim.auto.connect = false;
    report(&mut sim, BackendEventKind::Disconnected);
    sim.run(5_000 * MS);
    let view = sim.view();
    assert_eq!(view.presentation.stream, StreamState::Live);
    assert_eq!(view.state, SessionState::Degraded);
    assert_eq!(sim.stream_epoch(), stream_epoch);
    let touches_control =
        |e: &Effect| matches!(e, Effect::Disconnect { .. } | Effect::Connect { .. });
    assert_eq!(sim.log.len(), 1, "the stream is not touched: {:?}", sim.log);
    assert_eq!(sim.count(touches_control), 1);
}

#[test]
fn control_ready_and_stream_stale() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let control_epoch = sim.control_epoch();
    sim.clear();
    sim.wait(1_000 * MS); // No frame, no answer.
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert_eq!(sim.gate(), InputGate::StreamStale);
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.accepts(None, key(true)).err(), Some(closed(&sim)));
    sim.prove(2);
    sim.run(300 * MS);
    assert!(sim.is_open());
    assert_eq!(sim.control_epoch(), control_epoch);
    assert_eq!(sim.connects(), 0);
}

fn closed(sim: &Sim) -> Refusal {
    Refusal::GateClosed(sim.gate())
}

#[test]
fn orientation_change_during_a_gesture() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    let old = sim.envelope(Some(1), motion());
    sim.clear();
    report(&mut sim, BackendEventKind::GeometryChanged);
    sim.set_picture(LANDSCAPE_FRAME);
    assert_eq!(sim.releases(), 1, "one cleanup for both signals");
    assert!(sim.has(ClosingCause::GeometryPending));
    sim.wait(1);
    sim.frame();
    sim.run(300 * MS);
    assert!(sim.is_open());
    assert_eq!(
        sim.admit(&old),
        Err(Refusal::Rejected(ErrorKind::StaleGeometry))
    );
    // The gesture is over. Nothing continues it.
    let up = sim.accepts(Some(1), button(false));
    assert_eq!(up, Err(Refusal::Rejected(ErrorKind::InvalidSequence)));
}

#[test]
fn resize_during_a_cleanup() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.clear();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    let (epoch, id, attempt) = sim.release();
    sim.wait(20 * MS);
    sim.ui(UiEvent::AreaChanged(Some(area(500.0, 900.0))));
    assert_eq!(sim.releases(), 1);
    sim.run(200 * MS);
    assert!(!sim.has(ClosingCause::GeometryPending));
    assert_eq!(sim.gate(), InputGate::ReleasePending);
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert!(sim.is_open());
}

#[test]
fn lock_during_a_gesture() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let sequence = sim.dispatch(Some(1), button(true));
    sim.auto.release = false;
    sim.locked = Some(true);
    sim.clear();
    report(&mut sim, BackendEventKind::DeviceLocked);
    assert!(sim.has(ClosingCause::DeviceLocked));
    assert_eq!(sim.reports(Report::DeviceLocked), 1);
    sim.finish(sequence, Delivery::BackendAcknowledged);
    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Err(ErrorKind::DeviceLocked));
    // Waiting for the unlock uses no attempt.
    sim.run(60_000 * MS);
    assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
    assert_eq!(sim.state.automatic_starts(Subsystem::Control), 0);
    assert!(sim.has(ClosingCause::ReleasePending));
    sim.locked = Some(false);
    let both = snapshot(
        &sim,
        &[
            BackendEventKind::DeviceLocked,
            BackendEventKind::DeviceUnlocked,
        ],
    );
    sim.auto.release = true;
    sim.observe(both);
    assert_eq!(sim.state.automatic_starts(Subsystem::Control), 1);
    sim.run(300 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

#[test]
fn authorization_loss_during_a_reconnect() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.stream(StreamEvent::TransportClosed);
    report(&mut sim, BackendEventKind::Disconnected);
    sim.auto.connect = false;
    sim.attempt(Subsystem::Control);
    sim.control(connect_failed(ErrorKind::AuthExpired));
    assert_eq!(sim.view().control.state, ControlState::Unauthorized);
    assert_eq!(sim.view().state, SessionState::Reconnecting);
    sim.reconnect_stream(PROOF);
    assert_eq!(sim.view().presentation.stream, StreamState::Live);
    assert_eq!(sim.gate(), InputGate::AuthorizationRequired);
    assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
}

#[test]
fn capability_change_during_a_pending_command() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let old = sim.envelope(None, key(true));
    let sequence = sim.dispatch(None, key(true));
    sim.capabilities = support::capabilities(CoordinateMode::Relative);
    sim.capabilities.capability_revision = 2;
    sim.clear();
    report(
        &mut sim,
        BackendEventKind::CapabilitiesChanged {
            capability_revision: 2,
        },
    );
    assert!(!sim.is_open());
    assert_eq!(
        sim.count(|e| matches!(e, Effect::DropCommand(_))),
        0,
        "the command keeps running"
    );
    sim.finish(sequence, Delivery::BackendAcknowledged);
    sim.run(300 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.state.capability_revision(), Some(2));
    assert!(matches!(sim.admit(&old), Err(Refusal::Rejected(_))));
    assert!(sim.state.doubt().is_none());
}

#[test]
fn duplicate_readiness_notifications() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let request_id = sim.state_request();
    let before = sim.state.clone();
    for _ in 0..3 {
        sim.connected();
        let result = Ok(Box::new(sim.state_reading()));
        let began_us = sim.now;
        sim.control(ControlEvent::StateRead {
            request_id,
            began_us,
            result,
        });
        assert!(sim.state.same_core(&before));
    }
}

#[test]
fn old_callbacks_after_a_new_session() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let old = (sim.session, sim.stream_epoch(), sim.control_epoch());
    sim.user(UserEvent::Stop);
    sim.session += 1;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    let before = sim.state.clone();
    // Also with the epochs of the new session.
    for (stream_epoch, control_epoch) in [(old.1, old.2), (sim.stream_epoch(), sim.control_epoch())]
    {
        for event in [StreamEvent::Fatal, StreamEvent::Stopped] {
            sim.send(Event::Stream {
                session_id: old.0,
                stream_epoch,
                event,
            });
        }
        let lost = snapshot(&sim, &[BackendEventKind::AuthorizationLost]);
        for event in [
            ControlEvent::Observed(Box::new(lost)),
            connect_failed(ErrorKind::AuthExpired),
            ControlEvent::Disconnected,
        ] {
            sim.send(Event::Control {
                session_id: old.0,
                control_epoch,
                event,
            });
        }
    }
    assert!(sim.state.same_core(&before));
    assert!(sim.is_open());
}

#[test]
fn stop_during_a_cleanup() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.clear();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    let (epoch, id, attempt) = sim.release();
    sim.wait(400 * MS);
    sim.user(UserEvent::Stop);
    assert_eq!(sim.releases(), 1, "the running release is enough");
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopping);
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(sim.reports(Report::ReleaseUnconfirmed), 0);
}

#[test]
fn stop_during_an_unknown_operation() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.lose_a_command();
    let doubt = *sim.state.doubt().expect("a doubt");
    sim.auto = Auto::NONE;
    sim.clear();
    sim.user(UserEvent::Stop);
    sim.wait(STOP_LIMIT_US);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(sim.state.doubt(), Some(&doubt));
}

#[test]
fn lost_events_during_a_pending_release() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let sequence = sim.lose_a_command();
    // Losing the command closed the gate, and its release already succeeded.
    // The next change of the geometry cannot start another one, so begin again.
    sim.auto.release = false;
    sim.user(UserEvent::RetryControl);
    assert!(sim.has(ClosingCause::ReleasePending));
    let (epoch, id, attempt) = sim.release();

    // The end of the old command belongs to the old connection.
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.report_lost(3);
    sender.send(
        BackendEventKind::OperationEnded {
            command_sequence: sequence,
        },
        sim.now,
    );
    sim.observe(receiver.read());
    assert!(sim.has(ClosingCause::ReleasePending));
    assert!(sim.state.doubt().is_some_and(|d| !d.end_reported()));
    assert_eq!(sim.state.counters().lost, 3);
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert!(!sim.has(ClosingCause::ReleasePending));
    assert!(!sim.is_open(), "the doubt stays");
}

#[test]
fn a_counter_ends() {
    let counters = [
        TestCounter::StreamEpoch,
        TestCounter::ControlEpoch,
        TestCounter::GeometryEpoch,
        TestCounter::CleanupId,
        TestCounter::RequestId,
        TestCounter::Revision,
    ];
    for counter in counters {
        for remaining in 0..3 {
            let mut sim = Sim::active(CoordinateMode::Relative);
            sim.state = sim.state.clone().with_remaining(counter, remaining);
            // Uses every counter again and again. `Sim` checks that none goes back.
            for round in 0..4 {
                sim.stream(StreamEvent::TransportClosed);
                if sim.reconnects(Subsystem::Stream) {
                    sim.reconnect_stream(PROOF);
                }
                sim.ui(UiEvent::DpiChanged(dpi(100 + round)));
                report(&mut sim, BackendEventKind::Disconnected);
                if sim.reconnects(Subsystem::Control) {
                    sim.attempt(Subsystem::Control);
                }
                sim.run(300 * MS);
                sim.confirm();
            }
            assert!(!sim.is_open(), "{counter:?} with {remaining}");
            assert_eq!(sim.view().control.state, ControlState::Failed);
            sim.clear();
            sim.user(UserEvent::RetryControl);
            sim.wait(1_000 * MS);
            assert_eq!(sim.connects(), 0);
            assert!(!sim.is_open());

            // A new session cannot reuse the numbers either.
            sim.user(UserEvent::Stop);
            assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
            sim.clear();
            sim.session += 1;
            sim.start(Some(target()));
            assert!(sim.log.is_empty());
            assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        }
    }
}

/// The deadline comes first (F, timer boundaries): a result that arrives at the same
/// moment finds the state after the deadline.
#[test]
fn a_deadline_and_a_completion_at_the_same_moment() {
    // The release limit of the teardown.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto = Auto::NONE;
    sim.clear();
    let stopped_at = sim.now;
    sim.user(UserEvent::Stop);
    let (epoch, id, attempt) = sim.release();
    sim.now = stopped_at + 1_000 * MS;
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    let disconnects = sim.count(|e| matches!(e, Effect::Disconnect { .. }));
    assert_eq!(disconnects, 1, "requested once, by the deadline");
    assert!(!sim.has(ClosingCause::ReleasePending));

    // The end of the session.
    sim.now = stopped_at + STOP_LIMIT_US;
    sim.control(ControlEvent::Disconnected);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(sim.reports(Report::ReleaseUnconfirmed), 0);

    // The answer of the sender and the end of its evidence.
    let mut sim = Sim::active(CoordinateMode::Relative);
    let answered_at = sim.now;
    sim.probe_id += 1;
    let probe_id = sim.probe_id;
    sim.stream(StreamEvent::ProbeSent {
        probe_id,
        sent_us: sim.now,
    });
    let mut stale = sim.clone();
    stale.wait(5_000 * MS);
    let closes_at = stale.log.iter().find_map(|(at, effect)| {
        (*at > answered_at && matches!(effect, Effect::Release { .. })).then_some(*at)
    });
    let closes_at = closes_at.expect("the stream became stale");
    for (at, open) in [(closes_at - 1, true), (closes_at, false)] {
        let mut sim = sim.clone();
        sim.now = at;
        sim.stream(StreamEvent::ProbeAnswered { probe_id });
        assert_eq!(sim.is_open(), open, "{at} of {closes_at}");
    }

    // A late acknowledgement at the moment of the diagnostic.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.present = false;
    sim.clear();
    let changed_at = sim.now;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    while sim.now < changed_at + 400 * MS {
        sim.run(100 * MS);
    }
    let request = sim.presentation();
    sim.now = changed_at + 500 * MS;
    sim.send(acknowledgement(&request));
    assert_eq!(sim.reports(Report::GeometryDelayed), 1);
    assert!(!sim.has(ClosingCause::GeometryPending));
}

/// Turning and resizing ten times in one second still ends in one valid state.
#[test]
fn many_changes_in_one_second() {
    let sim = many_changes();
    assert!(sim.is_open(), "{:?}", sim.causes());
    let snapshot = sim.state.geometry().expect("confirmed");
    assert_eq!(Some(snapshot.geometry_epoch()), sim.state.geometry_epoch());
}

/// Linux and Windows compute the same effects at the same times. A change of the reducer may
/// change these numbers on purpose. The second one also changes with every new field of the state,
/// and the first one only if the reducer does something else.
#[test]
fn a_recorded_trace_is_the_same_on_every_platform() {
    let sim = many_changes();
    // FNV-1a, because the hasher of the standard library may change.
    let hash = |trace: &str| {
        trace.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
        })
    };
    let effects = format!("{:?}", sim.log);
    let state = format!("{:?}", sim.state);
    let found = (hash(&effects), hash(&(effects + &state)));
    assert_eq!(
        found,
        (0x4EAF_999A_373C_D3CE, 0x5ACB_7A21_12A8_9778),
        "{found:#x?}, {} effects",
        sim.log.len()
    );
}

fn many_changes() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Both);
    for round in 0..10 {
        let turned = round % 2 == 0;
        sim.metrics = Some(if turned {
            landscape()
        } else {
            support::portrait()
        });
        sim.orientation = Some(support::ORIENTATIONS[if turned { 2 } else { 0 }]);
        sim.set_picture(if turned {
            LANDSCAPE_FRAME
        } else {
            support::PORTRAIT_FRAME
        });
        sim.ui(UiEvent::DpiChanged(dpi(96 + 24 * round)));
        sim.wait(20 * MS);
        sim.frame();
        sim.probe(10 * MS);
        sim.wait(70 * MS);
    }
    sim.run(500 * MS);
    sim
}
