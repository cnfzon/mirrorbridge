//! Cleanup requests (ADR-0003, and CL and P-08 in the design record).

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, Delivery, ErrorKind, InputGate, RecoveryReason,
    StreamState,
};
use mirrorbridge_control::{backend_events, EventSnapshot};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, GeometryReading, OtherTraffic, PipelineHealth,
    Report, StreamEvent, Subsystem, TargetConfirmation, UiEvent, UserEvent,
};
use support::{area, button, dpi, key, motion, other_target, Auto, Sim, MS};

/// What a new channel of the current connection shows after these events.
fn snapshot(sim: &Sim, kinds: &[BackendEventKind]) -> EventSnapshot {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    for kind in kinds {
        sender.send(*kind, sim.now);
    }
    receiver.read()
}

/// Input was open, and a DPI change closed it. The release has not returned.
fn pending() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.clear();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    assert_eq!(sim.gate(), InputGate::ReleasePending);
    assert_eq!(sim.releases(), 1);
    sim
}

#[test]
fn rt_03_02_no_ordinary_event_removes_a_pending_release() {
    let base = pending();
    let user = |event| Event::User {
        session_id: base.session,
        event,
    };
    let ui = |event| Event::Ui {
        session_id: base.session,
        event,
    };
    let stream = |event| Event::Stream {
        session_id: base.session,
        stream_epoch: base.stream_epoch(),
        event,
    };
    let control = |event| Event::Control {
        session_id: base.session,
        control_epoch: base.control_epoch(),
        event,
    };
    let mut events = vec![
        Event::Tick,
        Event::RecordsChanged(None),
        Event::VersionsChanged(None),
        Event::TargetConfirmed(TargetConfirmation::for_test(
            base.session,
            base.stream_epoch(),
            base.control_epoch(),
        )),
        Event::Start {
            session_id: 7,
            control: None,
            retry_seed: 0x4D42_0B35,
        },
        user(UserEvent::Stop),
        user(UserEvent::RetryControl),
        user(UserEvent::Reauthorized),
        user(UserEvent::SelectControl(other_target())),
        ui(UiEvent::AreaChanged(Some(area(400.0, 400.0)))),
        ui(UiEvent::DpiChanged(dpi(96))),
        stream(StreamEvent::PeriodicMessage {
            received_us: base.now,
        }),
        stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy)),
        stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired)),
        stream(StreamEvent::FramesMissing),
        stream(StreamEvent::GeometryRevised { revision: 9 }),
        stream(StreamEvent::Other(OtherTraffic::Audio)),
        stream(StreamEvent::TransportClosed),
        stream(StreamEvent::Fatal),
        control(ControlEvent::CommandDispatched(Box::new(
            base.envelope(None, motion()),
        ))),
        control(ControlEvent::CommandFinished {
            sequence: 1,
            delivery: Delivery::BackendAcknowledged,
            error: None,
            longest_us: None,
        }),
        control(ControlEvent::GeometryRead {
            request_id: 1,
            reading: GeometryReading::default(),
        }),
        control(ControlEvent::StateRead {
            request_id: 1,
            began_us: 1,
            result: Err(ErrorKind::Timeout.into()),
        }),
        control(ControlEvent::Disconnected),
    ];
    let mut with_frame = base.clone();
    events.push(stream(StreamEvent::FramePresented(with_frame.next_frame())));
    for kind in [
        BackendEventKind::Disconnected,
        BackendEventKind::DeviceLocked,
        BackendEventKind::DeviceUnlocked,
        BackendEventKind::AuthorizationLost,
        BackendEventKind::CapabilitiesChanged {
            capability_revision: 2,
        },
        BackendEventKind::GeometryChanged,
        BackendEventKind::OperationEnded {
            command_sequence: 1,
        },
        BackendEventKind::Notice {
            diagnostic_code: "NONE",
        },
    ] {
        events.push(control(ControlEvent::Observed(Box::new(snapshot(
            &base,
            &[kind],
        )))));
    }
    assert!(events.len() > 30);
    for event in events {
        let mut sim = base.clone();
        sim.send(event.clone());
        assert!(sim.has(ClosingCause::ReleasePending), "{event:?}");
        assert!(!sim.is_open(), "{event:?}");
        sim.run(500 * MS);
        assert!(sim.has(ClosingCause::ReleasePending), "{event:?}");
    }
    // Only the matching result does.
    let mut sim = base;
    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert!(!sim.has(ClosingCause::ReleasePending));
}

#[test]
fn rt_03_06_a_second_cleanup_and_a_cleanup_without_a_press_end_the_same_way() {
    let mut results = Vec::new();
    for pressed in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        if pressed {
            sim.perform(Some(1), button(true));
        } else {
            sim.perform(None, motion());
        }
        sim.clear();
        sim.ui(UiEvent::DpiChanged(dpi(144)));
        assert_eq!(sim.releases(), 1, "one cleanup, also with nothing pressed");
        let (epoch, id, attempt) = sim.release();
        assert!(!sim.has(ClosingCause::ReleasePending));
        // The same result again.
        let before = sim.state.clone();
        sim.finish_cleanup(epoch, id, attempt, Ok(()));
        assert!(sim.state.same_core(&before));
        sim.run(100 * MS);
        assert!(sim.is_open());
        results.push(sim.state);
        // And another complete cleanup.
        let mut sim = Sim {
            state: results[0].clone(),
            ..sim
        };
        sim.ui(UiEvent::DpiChanged(dpi(96)));
        sim.run(100 * MS);
        assert!(sim.is_open());
    }
    // The gestures are forgotten in both cases, so nothing else differs.
    assert!(results[0].same_core(&results[1]));
}

/// P1B2-CL-01 is a parameter of this contract.
#[test]
fn rt_03_07_a_foreign_cleanup_result_is_ignored() {
    let base = pending();
    let (epoch, id, attempt) = base.release();
    for (session_id, control_epoch, cleanup_id, attempt) in [
        (base.session - 1, epoch, id, attempt),
        (base.session + 1, epoch, id, attempt),
        (base.session, epoch - 1, id, attempt),
        (base.session, epoch + 1, id, attempt),
        (base.session, epoch, id - 1, attempt),
        (base.session, epoch, id + 1, attempt),
        (base.session, epoch, id, attempt + 1),
        (base.session, epoch, id, 0),
    ] {
        for result in [Ok(()), Err(ErrorKind::Timeout), Err(ErrorKind::AuthExpired)] {
            let mut sim = base.clone();
            sim.send(Event::Control {
                session_id,
                control_epoch,
                event: ControlEvent::CleanupFinished {
                    cleanup_id,
                    attempt,
                    began_us: sim.now,
                    result: result.map_err(Into::into),
                },
            });
            assert!(sim.state.same_core(&base.state));
            assert_eq!(sim.state.counters().stale, base.state.counters().stale + 1);
            assert_eq!(sim.gate(), InputGate::ReleasePending);
        }
    }
}

#[test]
fn rt_04_11_a_lock_and_an_unlock_between_two_reads_count_as_a_lock() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.auto.read_state = false;
    sim.clear();
    let events = [
        BackendEventKind::DeviceLocked,
        BackendEventKind::DeviceUnlocked,
    ];
    sim.observe(snapshot(&sim, &events));
    assert!(sim.has(ClosingCause::DeviceLocked));
    assert_eq!(sim.gate(), InputGate::ReleasePending);
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.reports(Report::DeviceLocked), 1);

    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert_eq!(sim.gate(), InputGate::DeviceLocked, "not checked yet");
    let reads = |sim: &Sim| sim.count(|e| matches!(e, Effect::ReadState { .. }));
    assert_eq!(reads(&sim), 1);
    sim.run(200 * MS);
    assert!(!sim.is_open());

    let request_id = sim.state_request();
    let result = Ok(Box::new(sim.state_reading()));
    let began_us = sim.state_request_us();
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result,
    });
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!((sim.releases(), reads(&sim)), (1, 1));
}

/// A command is `Unknown`, its cleanup runs, and then its end is reported.
fn repeated() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.clear();
    let sequence = sim.lose_a_command();
    assert_eq!(sim.release().2, 1);
    let ended = BackendEventKind::OperationEnded {
        command_sequence: sequence,
    };
    sim.observe(snapshot(&sim, &[ended]));
    assert!(sim.state.doubt().expect("a doubt").end_reported());
    assert_eq!(sim.releases(), 1, "never two calls at once");
    sim
}

#[test]
fn p1b2_cl_02_only_the_newest_attempt_ends_a_request() {
    let mut sim = repeated();
    let (epoch, id, _) = sim.release();
    sim.finish_cleanup(epoch, id, 1, Ok(()));
    assert!(sim.has(ClosingCause::ReleasePending), "released too early");
    assert_eq!(sim.release(), (epoch, id, 2), "the same request");
    sim.finish_cleanup(epoch, id, 1, Ok(()));
    assert!(sim.has(ClosingCause::ReleasePending));
    sim.finish_cleanup(epoch, id, 2, Ok(()));
    assert!(!sim.has(ClosingCause::ReleasePending));
    assert_eq!(sim.releases(), 2);
    // The counting release has succeeded, and the check after it ends the doubt (path A).
    assert_eq!(sim.state.doubt(), None);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

#[test]
fn p1b2_cl_03_a_late_failure_of_an_older_attempt_has_no_effect() {
    // The first call fails before the second one starts.
    let mut sim = repeated();
    let (epoch, id, _) = sim.release();
    sim.finish_cleanup(epoch, id, 1, Err(ErrorKind::Timeout));
    assert_eq!(sim.release(), (epoch, id, 2));
    assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
    sim.finish_cleanup(epoch, id, 2, Ok(()));
    assert!(!sim.has(ClosingCause::ReleasePending));

    // The same failure arrives once more, during and after the second call.
    let mut sim = repeated();
    let (epoch, id, _) = sim.release();
    sim.finish_cleanup(epoch, id, 1, Ok(()));
    sim.finish_cleanup(epoch, id, 1, Err(ErrorKind::Timeout));
    assert!(sim.has(ClosingCause::ReleasePending));
    sim.finish_cleanup(epoch, id, 2, Ok(()));
    let before = sim.state.clone();
    sim.finish_cleanup(epoch, id, 1, Err(ErrorKind::Timeout));
    assert!(sim.state.same_core(&before));
    assert!(!sim.has(ClosingCause::ReleasePending));
    assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
}

#[test]
fn p1b2_p08_01_the_kind_of_a_failed_cleanup_decides_what_follows() {
    use ControlState::{Failed, Recovering, Unauthorized, Unsupported};
    use RecoveryReason::{Reconnecting, WaitingForUnlock};
    // Kind, state, reason, reconnect needed, reported as a defect.
    let table = [
        (
            ErrorKind::Timeout,
            Recovering,
            Some(Reconnecting),
            true,
            false,
        ),
        (
            ErrorKind::Transient,
            Recovering,
            Some(Reconnecting),
            true,
            false,
        ),
        (
            ErrorKind::TransportLost,
            Recovering,
            Some(Reconnecting),
            true,
            false,
        ),
        (
            ErrorKind::Cancelled,
            Recovering,
            Some(Reconnecting),
            true,
            false,
        ),
        (
            ErrorKind::Internal,
            Recovering,
            Some(Reconnecting),
            true,
            false,
        ),
        (
            ErrorKind::InvalidArgument,
            Recovering,
            Some(Reconnecting),
            true,
            true,
        ),
        (
            ErrorKind::InvalidSequence,
            Recovering,
            Some(Reconnecting),
            true,
            true,
        ),
        (
            ErrorKind::StaleSession,
            Recovering,
            Some(Reconnecting),
            true,
            true,
        ),
        (
            ErrorKind::StaleGeometry,
            Recovering,
            Some(Reconnecting),
            true,
            true,
        ),
        (
            ErrorKind::CapabilityChanged,
            Recovering,
            Some(Reconnecting),
            true,
            true,
        ),
        (
            ErrorKind::DeviceLocked,
            Recovering,
            Some(WaitingForUnlock),
            false,
            false,
        ),
        (ErrorKind::AuthExpired, Unauthorized, None, false, false),
        (ErrorKind::PermissionDenied, Failed, None, false, false),
        (
            ErrorKind::HardwareUnsupported,
            Unsupported,
            None,
            false,
            false,
        ),
        (ErrorKind::ProtocolMismatch, Unsupported, None, false, false),
        (
            ErrorKind::UnsupportedOperation,
            Unsupported,
            None,
            false,
            false,
        ),
    ];
    for (kind, state, reason, reconnect, defect) in table {
        let mut sim = pending();
        let (epoch, id, attempt) = sim.release();
        sim.clear();
        sim.finish_cleanup(epoch, id, attempt, Err(kind));
        let view = sim.view();
        assert_eq!(view.control.state, state, "{kind:?}");
        assert_eq!(view.control.recovery, reason, "{kind:?}");
        assert!(sim.has(ClosingCause::ReleasePending), "{kind:?}");
        let needed = sim.state.needed_attempt(Subsystem::Control);
        assert_eq!(needed.is_some(), reconnect, "{kind:?}");
        assert_eq!(sim.state.automatic_starts(Subsystem::Control), 0);
        assert_eq!(sim.reports(Report::InternalDefect) == 1, defect, "{kind:?}");
        assert_eq!(view.presentation.stream, StreamState::Live, "{kind:?}");
        assert_eq!(sim.connects(), 0, "only the scheduler starts it");
        sim.run(399 * MS);
        assert_eq!(sim.state.needed_attempt(Subsystem::Control), needed);
        assert_eq!(sim.view().presentation.stream, StreamState::Live);

        if kind == ErrorKind::DeviceLocked {
            assert!(sim.has(ClosingCause::DeviceLocked));
            sim.observe(snapshot(&sim, &[BackendEventKind::DeviceUnlocked]));
            assert!(sim.reconnects(Subsystem::Control));
        }
        if reconnect {
            // The new epoch cleans up before control is ready.
            sim.auto.release = true;
            sim.clear();
            sim.attempt(Subsystem::Control);
            assert_eq!(sim.state.automatic_starts(Subsystem::Control), 1);
            let position = |found: &dyn Fn(&Effect) -> bool| {
                sim.effects().iter().position(found).expect("an effect")
            };
            assert!(
                position(&|e| matches!(e, Effect::Release { .. }))
                    < position(&|e| matches!(e, Effect::ReadState { .. }))
            );
            sim.run(100 * MS);
            assert!(sim.is_open(), "{kind:?}: {:?}", sim.causes());
        }
    }
}

/// The heartbeat itself belongs to P1B-3. Here, a failed read of the state stands
/// for it. The backend reports the end of the link, or only its channel ends (ADR-0030).
#[test]
fn p1b2_p08_02_several_failure_signals_ask_for_one_reconnect() {
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for (reading, is_reported) in [(false, true), (false, false), (true, true), (true, false)] {
        for order in orders {
            let context = format!("reading: {reading}, reported: {is_reported}, {order:?}");
            let mut sim = pending();
            let sequence_before = sim.sequence;
            if reading {
                // The release succeeded, and the state is being read.
                let (epoch, id, attempt) = sim.release();
                sim.finish_cleanup(epoch, id, attempt, Ok(()));
                sim.auto.read_state = false;
                let changed = BackendEventKind::CapabilitiesChanged {
                    capability_revision: 2,
                };
                sim.observe(snapshot(&sim, &[changed]));
            }
            let (epoch, id, attempt) = sim.release();
            // Request 1 is the read of the first connection, which has ended.
            let request_id = if reading { sim.state_request() } else { 1 };
            sim.clear();
            let mut needed = Vec::new();
            for signal in order {
                match signal {
                    0 => sim.finish_cleanup(epoch, id, attempt, Err(ErrorKind::Timeout)),
                    1 => {
                        sim.control(ControlEvent::StateRead {
                            request_id,
                            began_us: sim.now,
                            result: Err(ErrorKind::Timeout.into()),
                        });
                    }
                    _ => {
                        let events: &[_] = match is_reported {
                            true => &[BackendEventKind::Disconnected],
                            false => &[],
                        };
                        let mut ended = snapshot(&sim, events);
                        ended.closed = true;
                        sim.observe(ended);
                    }
                }
                needed.extend(sim.state.needed_attempt(Subsystem::Control));
            }
            needed.dedup();
            assert_eq!(needed.len(), 1, "{context}");
            assert_eq!(sim.view().control.state, ControlState::Recovering);
            assert_eq!(sim.state.automatic_starts(Subsystem::Control), 0);
            assert_eq!(sim.sequence, sequence_before);
            let closes = |e: &Effect| matches!(e, Effect::Disconnect { .. });
            // A link that is reported as gone already needs no request. Any other is closed once.
            let place = |signal| order.iter().position(|s| *s == signal);
            let ends = if reading { place(1) } else { place(0) };
            let is_open_yet = usize::from(!is_reported || ends < place(2));
            assert_eq!(sim.count(closes), is_open_yet, "{context}");
            assert_eq!(sim.log.len(), is_open_yet, "nothing is sent: {:?}", sim.log);
        }
    }
}

// --- Supporting tests --------------------------------------------------------

#[test]
fn a_press_that_failed_to_release_blocks_the_new_connection_until_it_cleaned_up() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    sim.auto.release = false;
    sim.observe(snapshot(&sim, &[BackendEventKind::Disconnected]));
    let owner = sim.state.release_owner().expect("something may be pressed");
    assert_eq!(owner.control_epoch, sim.control_epoch());
    sim.attempt(Subsystem::Control);
    sim.run(500 * MS);
    assert_eq!(sim.gate(), InputGate::ReleasePending);
    assert_ne!(sim.view().control.state, ControlState::Ready);
    assert_eq!(sim.state.release_owner(), Some(owner));
    let (epoch, id, attempt) = sim.release();
    assert_eq!(epoch, sim.control_epoch());
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    sim.run(100 * MS);
    assert!(sim.is_open());
    assert_eq!(sim.state.release_owner(), None);
}

/// RO-01 (ADR-0012), the scenario of KI-18. Until S6, the success of the new backend ended what
/// the old one owed.
#[test]
fn ro_01_the_new_backend_does_not_end_what_the_old_one_owes() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.perform(Some(1), button(true));
    let old = sim.control_epoch();
    sim.auto.release = false;
    sim.user(UserEvent::SelectControl(other_target()));
    let (epoch, id, attempt) = sim.release();
    assert_eq!(epoch, old, "the old backend tries first");
    sim.finish_cleanup(epoch, id, attempt, Err(ErrorKind::Timeout));
    assert!(sim.control_epoch() > old);
    let owner = sim.state.release_owner().expect("still pressed");
    assert_eq!(owner.control_epoch, old, "the old backend holds the button");
    let (epoch, id, attempt) = sim.release();
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert!(sim.has(ClosingCause::ReleasePending));
    assert_eq!(sim.state.release_owner(), Some(owner));
    sim.auto = Auto::ALL;
    sim.run(500 * MS);
    sim.confirm();
    sim.frame();
    sim.run(3_600_000 * MS);
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert_eq!(sim.gate(), InputGate::ReleasePending, "no time ends it");
    assert_eq!(sim.state.release_owner(), Some(owner));
}

#[test]
fn a_command_that_was_not_admitted_is_a_reported_defect() {
    let mut sim = pending();
    sim.clear();
    let envelope = sim.envelope(None, key(true));
    sim.control(ControlEvent::CommandDispatched(Box::new(envelope)));
    assert_eq!(sim.reports(Report::InternalDefect), 1);
}
