//! Delivery, operations and faults of the mock backend, in virtual time.
//!
//! These tests show that the mock provides the evidence that later phases need.
//! They do not test an orchestrator, and they are no device evidence.

mod support;

use std::future::{poll_fn, Future};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, BackendKind, Capabilities, Clock, CommandAck, CommandIdentity,
    ConnectContext, ControlCommand, ControlError, CoordinateMode, Delivery, DeviceMetrics,
    ErrorKind, OperationIsolation, Rotation,
};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockBackend, MockHandle, MockScript, Outcome, RemoteBehavior,
    ScheduledFault, ScrollKind, TraceEntry, TraceStep, VirtualClock, RECORD_CAPACITY,
};
use mirrorbridge_control::{BackendEventReceiver, ControlBackend};
use support::*;

const TAP_TIMEOUT_US: u64 = 1_500_000;

fn script_for(sequence: u64, command: CommandScript) -> MockScript {
    let mut script = MockScript::default();
    script
        .commands
        .insert(envelope(sequence, None, tap()).identity(), command);
    script
}

fn answering(answer: Answer) -> CommandScript {
    CommandScript {
        answer,
        ..CommandScript::default()
    }
}

fn unknown(kind: ErrorKind) -> ControlError {
    ControlError {
        kind,
        delivery: Delivery::Unknown,
        diagnostic_code: "CTL-001",
        retry_after_ms: None,
    }
}

/// Runs until the command ends or an event arrives, whichever is first. An actor
/// does the same.
fn race<F: Future>(
    clock: &VirtualClock,
    receiver: &mut BackendEventReceiver,
    command: std::pin::Pin<&mut F>,
) -> Option<F::Output> {
    let mut command = command;
    clock.block_on(poll_fn(|cx| {
        if let Poll::Ready(output) = command.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        receiver.poll_changed(cx).map(|()| None)
    }))
}

#[test]
fn a_backend_can_be_replaced_at_run_time() {
    let clock = VirtualClock::new();
    let relative_only = MockScript {
        capabilities: Capabilities::none(4),
        reports_events: false,
        ..MockScript::default()
    };
    let (first, first_handle) = MockBackend::new(MockScript::default(), &clock);
    let (second, second_handle) = MockBackend::new(relative_only, &clock);

    let mut active: Box<dyn ControlBackend> = Box::new(first);
    clock.block_on(active.connect(context(1))).unwrap();
    clock
        .block_on(active.execute(envelope(1, None, tap())))
        .unwrap();
    clock.block_on(active.disconnect()).unwrap();

    active = Box::new(second);
    assert_eq!(active.kind(), BackendKind::Mock);
    let capabilities = clock.block_on(active.connect(context(2))).unwrap();
    assert_eq!(capabilities.capability_revision, 4);
    assert!(active.take_events().is_none());
    assert_eq!(first_handle.counters().dispatched, 1);
    assert_eq!(second_handle.counters().received, 0);
}

#[test]
fn every_stage_of_a_command_is_separate() {
    let script = MockScript {
        latency_us: 1_000,
        ..script_for(
            1,
            CommandScript {
                dispatch_delay_us: 50,
                submit_delay_us: 200,
                remote: RemoteBehavior::ExecuteAfterUs(30),
                answer: Answer::DelayedUs(7),
            },
        )
    };
    let (clock, mut backend, handle) = connected(script);
    let start = clock.now_us();
    let ack = clock
        .block_on(backend.execute(envelope(1, Some(1), swipe(100))))
        .unwrap();
    assert_eq!(
        ack,
        CommandAck {
            sequence: 1,
            control_epoch: 1,
            delivery: Delivery::BackendAcknowledged,
            completed_us: start + 102_287,
            clipboard_text: None,
        }
    );
    let steps: Vec<(u64, TraceStep)> = handle
        .trace()
        .iter()
        .filter(|entry| entry.sequence == Some(1))
        .map(|entry| (entry.at_us - start, entry.step))
        .collect();
    assert_eq!(
        steps,
        [
            (0, TraceStep::Received),
            (0, TraceStep::Accepted),
            (50, TraceStep::Dispatched),
            (250, TraceStep::Submitted),
            (1_280, TraceStep::RemoteStarted),
            (101_280, TraceStep::RemoteExecuted),
            (102_287, TraceStep::Acknowledged),
        ]
    );
}

#[test]
fn an_acknowledgement_is_not_the_end_of_the_operation() {
    let (clock, mut backend, handle) = connected(script_for(1, answering(Answer::OnArrival)));
    let ack = clock
        .block_on(backend.execute(envelope(1, Some(1), swipe(5_000))))
        .unwrap();
    assert_eq!(ack.delivery, Delivery::BackendAcknowledged);
    assert_eq!(handle.counters().acknowledgements, 1);
    assert_eq!(handle.counters().remote_executions, 0, "still running");
    clock.advance_by(5_000_000);
    assert_eq!(handle.counters().remote_executions, 1);
}

#[test]
fn a_backend_without_answers_reports_only_the_submission() {
    let (clock, mut backend, handle) = connected(script_for(1, answering(Answer::NotExpected)));
    let ack = clock
        .block_on(backend.execute(envelope(1, None, tap())))
        .unwrap();
    assert_eq!(ack.delivery, Delivery::Submitted);
    let counters = handle.counters();
    assert_eq!((counters.submitted, counters.remote_executions), (1, 0));
    assert_eq!(counters.acknowledgements, 0, "no answer came");
}

/// Neither time, a cleanup, a health check nor a new connection makes the
/// backend send the command again.
#[test]
fn rt_04_02_a_lost_answer_is_unknown_and_the_command_ran_once() {
    let (clock, mut backend, handle) = connected(script_for(1, answering(Answer::Lost)));
    let start = clock.now_us();
    let result = clock.block_on(backend.execute(envelope(1, None, tap())));
    assert_eq!(result, Err(unknown(ErrorKind::Timeout)));
    assert_eq!(clock.now_us() - start, TAP_TIMEOUT_US);

    clock.advance_by(3_600_000_000);
    clock.block_on(backend.release_all()).unwrap();
    clock.block_on(backend.health_check()).unwrap();
    clock.block_on(backend.disconnect()).unwrap();
    clock.block_on(backend.connect(context(2))).unwrap();
    clock.advance_by(3_600_000_000);
    let counters = handle.counters();
    assert_eq!((counters.dispatched, counters.remote_executions), (1, 1));
    assert_eq!(counters.acknowledgements, 0);
}

#[test]
fn a_command_that_never_arrived_is_also_unknown() {
    let script = CommandScript {
        remote: RemoteBehavior::NeverArrives,
        ..CommandScript::default()
    };
    let (clock, mut backend, handle) = connected(script_for(1, script));
    let result = clock.block_on(backend.execute(envelope(1, None, tap())));
    assert_eq!(result, Err(unknown(ErrorKind::Timeout)));
    assert_eq!(handle.counters().remote_executions, 0);
}

/// What RT-04-03 needs from a backend. The trait has no way to ask for a proof
/// after the future is gone, so the actor has to record `Unknown` in all cases.
#[test]
fn rt_04_03_a_dropped_future_stops_nothing_that_was_dispatched() {
    let delays = CommandScript {
        dispatch_delay_us: 1_000,
        submit_delay_us: 1_000,
        ..CommandScript::default()
    };
    // Dropped while the backend waits, during the submission, and while the
    // command is on its way.
    for (dropped_after_us, dispatched) in [(500, 0), (1_500, 1), (2_500, 1)] {
        let (clock, mut backend, handle) = connected(script_for(1, delays));
        let mut receiver = backend.take_events().unwrap();
        {
            let mut call = pin!(backend.execute(envelope(1, None, tap())));
            let until = clock.now_us() + dropped_after_us;
            assert!(clock.poll_until(until, call.as_mut()).is_pending());
        }
        assert_eq!(handle.counters().dispatched, dispatched);
        clock.advance_by(10_000_000);
        let counters = handle.counters();
        assert_eq!(counters.dispatched, dispatched, "no new I/O after the drop");
        assert_eq!(counters.remote_executions, dispatched);
        assert_eq!(counters.acknowledgements, 0, "nobody waits any more");

        // The late answer proves that the operation ended.
        let ended = receiver.read().operation.latest.map(|event| event.kind);
        let expected = BackendEventKind::OperationEnded {
            command_sequence: 1,
        };
        assert_eq!(ended, (dispatched == 1).then_some(expected));
        // The backend still works.
        clock
            .block_on(backend.execute(envelope(2, None, tap())))
            .unwrap();
    }
}

/// The backend's part of RT-04-17. Ending the doubt belongs to the orchestrator.
#[test]
fn a_late_answer_reports_the_end_and_not_a_result() {
    let late = answering(Answer::DelayedUs(2 * TAP_TIMEOUT_US));
    let (clock, mut backend, handle) = connected(script_for(7, late));
    let mut receiver = backend.take_events().unwrap();
    let result = clock.block_on(backend.execute(envelope(7, None, tap())));
    assert_eq!(result, Err(unknown(ErrorKind::Timeout)));
    assert_eq!(handle.counters().remote_executions, 1);
    assert_eq!(receiver.read().operation.latest, None, "not known yet");

    clock.block_on(receiver.changed());
    let event = receiver.read().operation.latest.unwrap();
    assert_eq!(
        event.kind,
        BackendEventKind::OperationEnded {
            command_sequence: 7
        }
    );
    assert!(event.belongs_to(SESSION, 1));
    assert_eq!(handle.counters().acknowledgements, 0);
    assert_eq!(steps(&handle, 7).last(), Some(&TraceStep::LateAnswer));
}

/// The answer proves only that the phone received the command.
#[test]
fn a_late_answer_during_the_operation_does_not_report_its_end() {
    let (clock, mut backend, handle) = connected(script_for(1, answering(Answer::OnArrival)));
    let mut receiver = backend.take_events().unwrap();
    {
        let mut call = pin!(backend.execute(envelope(1, Some(1), swipe(5_000))));
        let until = clock.now_us() + 500;
        assert!(clock.poll_until(until, call.as_mut()).is_pending());
    }
    clock.advance_by(10_000);
    assert_eq!(steps(&handle, 1).last(), Some(&TraceStep::LateAnswer));
    assert_eq!(handle.counters().remote_executions, 0, "still running");
    assert_eq!(receiver.read().operation.latest, None);
}

/// The backend's part of RT-04-22.
#[test]
fn an_answer_at_the_same_moment_wins_over_a_timeout_and_a_disconnect() {
    let at_timeout = answering(Answer::DelayedUs(TAP_TIMEOUT_US - 2_000));
    let (clock, mut backend, _handle) = connected(script_for(1, at_timeout));
    let start = clock.now_us();
    let ack = clock
        .block_on(backend.execute(envelope(1, None, tap())))
        .unwrap();
    assert_eq!(ack.completed_us, start + TAP_TIMEOUT_US);

    let (clock, mut backend, handle) = connected(MockScript::default());
    let mut call = pin!(backend.execute(envelope(1, None, tap())));
    let answer_at = clock.now_us() + 2_000;
    assert!(clock.poll_until(answer_at - 1, call.as_mut()).is_pending());
    // Created after the answer, so it happens after it at the same moment.
    let faulty = handle.clone();
    clock.schedule(answer_at - 1, move |clock| {
        clock.schedule(answer_at, move |_| faulty.inject(Fault::Disconnect));
    });
    let ack = clock.block_on(call).unwrap();
    assert_eq!(ack.delivery, Delivery::BackendAcknowledged);
    assert_eq!(handle.counters().acknowledgements, 1);
}

/// The backend's part of RT-04-09 and RT-04-07: events arrive while `execute`
/// still runs.
#[test]
fn events_arrive_while_a_command_runs() {
    let (clock, mut backend, handle) = connected(MockScript::default());
    let mut receiver = backend.take_events().unwrap();
    let start = clock.now_us();
    for (at_us, fault) in [
        (1_000_000, Fault::DeviceLocked),
        (2_000_000, Fault::Disconnect),
    ] {
        let handle = handle.clone();
        clock.schedule(start + at_us, move |_| handle.inject(fault));
    }
    let mut call = pin!(backend.execute(envelope(1, Some(1), swipe(5_000))));

    assert!(race(&clock, &mut receiver, call.as_mut()).is_none());
    assert_eq!(clock.now_us(), start + 1_000_000);
    let snapshot = receiver.read();
    assert!(snapshot.lock_occurred() && !snapshot.connection_ended());

    let result = race(&clock, &mut receiver, call.as_mut());
    assert_eq!(result, Some(Err(unknown(ErrorKind::TransportLost))));
    assert_eq!(clock.now_us(), start + 2_000_000);
    assert!(receiver.read().connection_ended());
}

#[test]
fn a_silent_disconnect_closes_only_the_channel() {
    let (_clock, mut backend, handle) = connected(MockScript::default());
    let mut receiver = backend.take_events().unwrap();
    handle.inject(Fault::SilentDisconnect);
    let snapshot = receiver.read();
    assert_eq!(snapshot.connection.latest, None);
    assert!(snapshot.closed && snapshot.connection_ended());
}

/// The backend sends the command, because only the caller could know better. The
/// phone refuses it.
#[test]
fn a_locked_or_unauthorized_phone_refuses_commands() {
    for (fault, undo, kind) in [
        (
            Fault::DeviceLocked,
            Fault::DeviceUnlocked,
            ErrorKind::DeviceLocked,
        ),
        (
            Fault::AuthenticationExpired,
            Fault::Reauthorized,
            ErrorKind::AuthExpired,
        ),
    ] {
        let (clock, mut backend, handle) = connected(MockScript::default());
        let mut receiver = backend.take_events().unwrap();
        handle.inject(fault);
        let snapshot = receiver.read();
        let event = if kind == ErrorKind::DeviceLocked {
            snapshot.lock.latest
        } else {
            snapshot.authorization.latest
        };
        assert!(event.is_some());
        let health = clock.block_on(backend.health_check()).unwrap();
        assert_eq!(
            (health.device_locked, health.authenticated),
            (
                Some(kind == ErrorKind::DeviceLocked),
                kind != ErrorKind::AuthExpired
            )
        );

        let error = clock
            .block_on(backend.execute(envelope(1, None, tap())))
            .unwrap_err();
        assert_eq!(
            (error.kind, error.delivery),
            (kind, Delivery::BackendAcknowledged)
        );
        let counters = handle.counters();
        assert_eq!((counters.dispatched, counters.remote_executions), (1, 0));

        handle.inject(undo);
        clock
            .block_on(backend.execute(envelope(2, None, tap())))
            .unwrap();
    }
}

#[test]
fn an_expired_authorization_also_blocks_a_reconnect() {
    let (clock, mut backend, handle) = connected(MockScript::default());
    handle.inject(Fault::AuthenticationExpired);
    clock.block_on(backend.disconnect()).unwrap();
    let error = clock.block_on(backend.connect(context(2))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::AuthExpired);
    handle.inject(Fault::Reauthorized);
    clock.block_on(backend.connect(context(3))).unwrap();
}

#[test]
fn a_refusal_is_an_answer_and_no_execution() {
    let script = CommandScript {
        remote: RemoteBehavior::Refuse(ErrorKind::PermissionDenied),
        ..CommandScript::default()
    };
    let (clock, mut backend, handle) = connected(script_for(1, script));
    let error = clock
        .block_on(backend.execute(envelope(1, None, tap())))
        .unwrap_err();
    assert_eq!(
        (error.kind, error.delivery),
        (ErrorKind::PermissionDenied, Delivery::BackendAcknowledged)
    );
    assert_eq!(handle.counters().remote_executions, 0);
}

#[test]
fn capability_and_geometry_changes_are_reported_and_readable() {
    let (clock, mut backend, handle) = connected(MockScript::default());
    let mut receiver = backend.take_events().unwrap();
    // The revision in the new value is ignored, so it can only increase.
    handle.inject(Fault::CapabilitiesChanged(Box::new(Capabilities::none(0))));
    assert_eq!(backend.capabilities(), Capabilities::none(2));
    let turned = DeviceMetrics {
        width_pt: 844.0,
        height_pt: 390.0,
        scale: 3.0,
        rotation: Rotation::R0,
    };
    handle.inject(Fault::GeometryChanged(Some(turned)));
    let snapshot = receiver.read();
    assert_eq!(
        snapshot.capabilities.latest.unwrap().kind,
        BackendEventKind::CapabilitiesChanged {
            capability_revision: 2
        }
    );
    assert!(snapshot.geometry.latest.is_some());
    // Without `viewport_report` there are no metrics, and that is no error.
    assert_eq!(clock.block_on(backend.device_metrics()), Ok(None));
    handle.inject(Fault::CapabilitiesChanged(Box::new(
        MockScript::full_capabilities(),
    )));
    assert_eq!(clock.block_on(backend.device_metrics()), Ok(Some(turned)));
}

#[test]
fn a_change_while_the_backend_waits_is_noticed_before_the_dispatch() {
    let delayed = CommandScript {
        dispatch_delay_us: 1_000,
        ..CommandScript::default()
    };
    let changed = Fault::CapabilitiesChanged(Box::new(MockScript::full_capabilities()));
    for (fault, kind) in [
        (changed, ErrorKind::CapabilityChanged),
        (Fault::Disconnect, ErrorKind::TransportLost),
    ] {
        let (clock, mut backend, handle) = connected(script_for(1, delayed));
        let injector = handle.clone();
        clock.schedule(clock.now_us() + 500, move |_| injector.inject(fault));
        let result = clock.block_on(backend.execute(envelope(1, None, tap())));
        assert_eq!(result, Err(ControlError::not_sent(kind)));
        assert_eq!(handle.counters().dispatched, 0);
    }
}

#[test]
fn an_exhausted_capability_revision_ends_the_connection() {
    let mut script = MockScript::default();
    script.capabilities.capability_revision = u64::MAX;
    let (_clock, mut backend, handle) = connected(script);
    let mut receiver = backend.take_events().unwrap();
    handle.inject(Fault::CapabilitiesChanged(Box::new(
        MockScript::full_capabilities(),
    )));
    assert_eq!(backend.capabilities().capability_revision, u64::MAX);
    assert!(receiver.read().connection_ended());
}

/// The mock passes on what the script declares, also a limit that no caller can add to a time.
/// Whoever writes the script answers for it: the simulated phone does not look at it.
#[test]
fn the_script_declares_how_long_an_operation_can_still_act() {
    for declared in [
        None,
        Some(Duration::ZERO),
        Some(Duration::from_micros(1)),
        Some(Duration::MAX),
    ] {
        let (_, backend, _) = connected(MockScript {
            longest_operation: declared,
            ..MockScript::default()
        });
        for (_, command) in every_command() {
            assert_eq!(backend.longest_operation(&command), declared);
        }
    }
}

/// The backend's part of RT-04-18, RT-04-12 and CT-07: an operation of an old
/// connection ends after the reconnect.
#[test]
fn an_old_operation_never_reports_to_the_new_connection() {
    for (isolation, executions, last_step) in [
        (OperationIsolation::NotGuaranteed, 1, TraceStep::StaleAnswer),
        (OperationIsolation::Verified, 0, TraceStep::RemoteAborted),
    ] {
        let script = MockScript {
            isolation,
            ..MockScript::default()
        };
        let (clock, mut backend, handle) = connected(script);
        assert_eq!(backend.operation_isolation(), isolation);
        {
            let mut call = pin!(backend.execute(envelope(1, Some(1), swipe(5_000))));
            let until = clock.now_us() + 100_000;
            assert!(clock.poll_until(until, call.as_mut()).is_pending());
        }
        clock.block_on(backend.disconnect()).unwrap();
        clock.block_on(backend.connect(context(2))).unwrap();
        let mut receiver = backend.take_events().unwrap();
        clock.advance_by(10_000_000);

        assert_eq!(handle.counters().remote_executions, executions);
        assert_eq!(steps(&handle, 1).last(), Some(&last_step));
        let snapshot = receiver.read();
        assert_eq!(snapshot.last_sequence, 0, "the new connection saw nothing");
        assert_eq!(snapshot.stale.counter, 0);
    }
}

#[test]
fn callbacks_of_an_old_epoch_or_session_can_be_injected() {
    let (_clock, mut backend, handle) = connected(MockScript::default());
    let mut receiver = backend.take_events().unwrap();
    for (session_id, control_epoch) in [(SESSION, 0), (SESSION + 1, 1)] {
        let old = BackendEvent {
            session_id,
            control_epoch,
            sequence: 3,
            observed_us: 1,
            kind: BackendEventKind::Disconnected,
        };
        handle.inject(Fault::StaleCallback(old));
        let snapshot = receiver.read();
        assert_eq!(snapshot.stale.latest, Some(old));
        assert!(!snapshot.connection_ended());
    }
}

#[test]
fn a_false_end_and_lost_events_can_be_injected() {
    let (_clock, mut backend, handle) = connected(MockScript::default());
    let mut receiver = backend.take_events().unwrap();
    handle.inject(Fault::OperationEnded {
        command_sequence: 99,
    });
    handle.inject(Fault::EventsLost(3));
    handle.inject(Fault::Notices {
        count: 40,
        diagnostic_code: "SYNTHETIC",
    });
    let snapshot = receiver.read();
    assert!(snapshot.operation.latest.is_some());
    assert_eq!((snapshot.lost_events, snapshot.dropped_notices), (3, 8));
}

#[test]
fn a_failed_cleanup_leaves_everything_pressed() {
    let script = MockScript {
        cleanups: [
            Outcome::Fail(ErrorKind::Transient),
            Outcome::Hang,
            Outcome::SucceedAfterUs(400_000),
        ]
        .into(),
        ..MockScript::default()
    };
    let (clock, mut backend, handle) = connected(script);
    clock
        .block_on(backend.execute(envelope(1, Some(1), button(true))))
        .unwrap();
    for (kind, duration_us) in [
        (ErrorKind::Transient, 1_000),
        (ErrorKind::Timeout, 1_000_000),
    ] {
        let start = clock.now_us();
        let error = clock.block_on(backend.release_all()).unwrap_err();
        assert_eq!(
            (error.kind, error.diagnostic_code),
            (kind, "CTL-002"),
            "{error}"
        );
        assert_eq!(clock.now_us() - start, duration_us);
        assert_eq!((handle.pressed(), handle.counters().releases), (1, 0));
    }
    let start = clock.now_us();
    clock.block_on(backend.release_all()).unwrap();
    assert_eq!(clock.now_us() - start, 400_000);
    assert_eq!((handle.pressed(), handle.counters().releases), (0, 1));
}

#[test]
fn a_disconnect_during_a_cleanup_leaves_it_unconfirmed() {
    let (clock, mut backend, handle) = connected(MockScript::default());
    let injector = handle.clone();
    clock.schedule(clock.now_us() + 500, move |_| {
        injector.inject(Fault::Disconnect);
    });
    let error = clock.block_on(backend.release_all()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::TransportLost);
    assert_eq!(handle.counters().releases, 0);
}

#[test]
fn connection_attempts_follow_the_script() {
    let clock = VirtualClock::new();
    let script = MockScript {
        connects: [
            Outcome::Fail(ErrorKind::PermissionDenied),
            Outcome::Hang,
            Outcome::SucceedAfterUs(300),
        ]
        .into(),
        ..MockScript::default()
    };
    let (mut backend, handle) = MockBackend::new(script, &clock);
    let fail = |kind| Err(ControlError::not_sent(kind));
    let mut connect = |epoch| clock.block_on(backend.connect(context(epoch))).map(|_| ());
    assert_eq!(
        connect(0),
        fail(ErrorKind::StaleSession),
        "epochs start at 1"
    );
    assert_eq!(connect(1), fail(ErrorKind::PermissionDenied));
    assert_eq!(connect(1), fail(ErrorKind::StaleSession), "epoch reused");
    let start = clock.now_us();
    assert_eq!(connect(2), fail(ErrorKind::Timeout));
    assert_eq!(clock.now_us() - start, 5_000_000);
    assert_eq!(connect(3), Ok(()));
    assert_eq!(connect(4), fail(ErrorKind::InvalidSequence), "already open");
    let attempts = handle
        .trace()
        .iter()
        .filter(|entry| entry.step == TraceStep::ConnectStarted)
        .count();
    assert_eq!(attempts, 3, "the backend does not retry by itself");
}

#[test]
fn a_dropped_connection_attempt_leaves_nothing_behind() {
    let clock = VirtualClock::new();
    let (mut backend, _handle) = MockBackend::new(MockScript::default(), &clock);
    {
        let mut attempt = pin!(backend.connect(context(1)));
        assert!(clock.poll_until(500, attempt.as_mut()).is_pending());
    }
    assert!(backend.take_events().is_none());
    let error = clock.block_on(backend.health_check()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::TransportLost);
    clock.block_on(backend.connect(context(2))).unwrap();
}

#[test]
fn events_during_the_connection_attempt_are_kept() {
    let clock = VirtualClock::new();
    let script = MockScript {
        faults: vec![ScheduledFault {
            at_us: 500,
            fault: Fault::DeviceLocked,
        }],
        ..MockScript::default()
    };
    let (mut backend, _handle) = MockBackend::new(script, &clock);
    clock.block_on(backend.connect(context(1))).unwrap();
    let snapshot = backend.take_events().unwrap().read();
    let event = snapshot.lock.latest.unwrap();
    assert_eq!((event.sequence, event.observed_us), (1, 500));
}

/// RT-04-13 for the trait method, and the life of the channel.
#[test]
fn every_connection_has_one_receiver_of_its_own() {
    let clock = VirtualClock::new();
    let (mut backend, handle) = MockBackend::new(MockScript::default(), &clock);
    assert!(backend.take_events().is_none(), "not connected");
    let mut old: Option<BackendEventReceiver> = None;
    for epoch in 1..=50 {
        clock.block_on(backend.connect(context(epoch))).unwrap();
        let mut receiver = backend.take_events().unwrap();
        assert!(backend.take_events().is_none(), "only once");
        handle.inject(Fault::GeometryChanged(None));
        let event = receiver.read().geometry.latest.unwrap();
        assert_eq!((event.control_epoch, event.sequence), (epoch, 1));
        if let Some(mut old) = old.replace(receiver) {
            assert_eq!(old.read().geometry.new_events, 0);
        }
        clock.block_on(backend.disconnect()).unwrap();
        assert!(backend.take_events().is_none());
        assert!(old.as_mut().unwrap().read().closed);
    }
}

#[test]
fn a_disconnect_ends_even_if_the_other_side_never_answers() {
    let script = MockScript {
        disconnects: [Outcome::Hang].into(),
        ..MockScript::default()
    };
    let (clock, mut backend, _handle) = connected(script);
    let start = clock.now_us();
    let error = clock.block_on(backend.disconnect()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert_eq!(clock.now_us() - start, 800_000);
    clock.block_on(backend.disconnect()).unwrap();
    clock.block_on(backend.connect(context(2))).unwrap();

    // A dropped call closes the connection as well.
    {
        let mut call = pin!(backend.disconnect());
        assert!(clock.poll_until(clock.now_us(), call.as_mut()).is_pending());
    }
    clock.block_on(backend.connect(context(3))).unwrap();
}

#[test]
fn health_checks_and_metrics_follow_the_script() {
    let failures = || [Outcome::Fail(ErrorKind::Transient), Outcome::Hang].into();
    let script = MockScript {
        health_checks: failures(),
        metrics_reads: failures(),
        ..MockScript::default()
    };
    let (clock, mut backend, _handle) = connected(script);
    for kind in [ErrorKind::Transient, ErrorKind::Timeout] {
        assert_eq!(
            clock.block_on(backend.health_check()).unwrap_err().kind,
            kind
        );
        assert_eq!(
            clock.block_on(backend.device_metrics()).unwrap_err().kind,
            kind
        );
    }
    assert!(clock.block_on(backend.health_check()).unwrap().connected);
    assert!(clock.block_on(backend.device_metrics()).unwrap().is_some());
}

/// A repeated or expired command is a mistake of the caller. The mock carries it
/// out and shows it.
#[test]
fn mistakes_of_the_caller_stay_visible() {
    let (clock, mut backend, handle) = connected(MockScript::default());
    let command = envelope(1, None, tap());
    for _ in 0..2 {
        clock.block_on(backend.execute(command.clone())).unwrap();
    }
    let mut expired = envelope(2, None, tap());
    expired.deadline_us = clock.now_us();
    clock.block_on(backend.execute(expired)).unwrap();
    let counters = handle.counters();
    assert_eq!(counters.remote_executions, 3);
    assert_eq!(counters.duplicate_dispatches, 1);
    assert_eq!(counters.expired_dispatches, 1);
}

#[test]
fn the_clipboard_is_simulated() {
    let script = MockScript {
        clipboard: "synthetic-one".into(),
        ..MockScript::default()
    };
    let (clock, mut backend, _handle) = connected(script);
    let mut read = |sequence, command| {
        clock
            .block_on(backend.execute(envelope(sequence, None, command)))
            .unwrap()
            .clipboard_text
    };
    let write = ControlCommand::ClipboardWrite {
        text: "synthetic-two".into(),
    };
    assert_eq!(
        read(1, ControlCommand::ClipboardRead).as_deref(),
        Some("synthetic-one")
    );
    assert_eq!(read(2, write), None);
    assert_eq!(
        read(3, ControlCommand::ClipboardRead).as_deref(),
        Some("synthetic-two")
    );
}

/// The parts of RT-04-14 and RT-04-30 for the mock, its trace and its errors.
#[test]
fn nothing_of_the_mock_prints_a_secret() {
    let clock = VirtualClock::new();
    let script = MockScript {
        clipboard: "canary-clipboard".into(),
        connects: [Outcome::Fail(ErrorKind::ProtocolMismatch)].into(),
        ..MockScript::default()
    };
    let script_output = format!("{script:?}");
    let (mut backend, handle) = MockBackend::new(script, &clock);
    let device = |control_epoch| ConnectContext {
        device_ref: "canary-device".into(),
        ..context(control_epoch)
    };
    let error = clock.block_on(backend.connect(device(1))).unwrap_err();
    clock.block_on(backend.connect(device(2))).unwrap();
    let mut command = envelope(
        1,
        None,
        ControlCommand::Text {
            text: "canary-text".into(),
        },
    );
    command.control_epoch = 2;
    clock.block_on(backend.execute(command.clone())).unwrap();
    command.command = ControlCommand::ClipboardRead;
    let ack = clock.block_on(backend.execute(command)).unwrap();
    assert_eq!(ack.clipboard_text.as_deref(), Some("canary-clipboard"));

    let output = format!(
        "{script_output} {error} {error:?} {ack:?} {backend:?} {handle:?} {:?} {:#?} {:?}",
        handle.trace(),
        handle.received(),
        backend.take_events(),
    );
    assert!(!output.contains("canary"), "{output}");
}

#[test]
fn records_are_bounded() {
    let (clock, mut backend, handle) = connected(MockScript::default());
    let mut invalid = envelope(1, None, tap());
    invalid.sequence = 0;
    for _ in 0..RECORD_CAPACITY {
        let error = clock
            .block_on(backend.execute(invalid.clone()))
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidSequence);
    }
    let error = clock
        .block_on(backend.execute(envelope(1, None, tap())))
        .unwrap_err();
    assert_eq!(error, ControlError::not_sent(ErrorKind::Internal));
    assert_eq!(handle.trace().len(), RECORD_CAPACITY);
    assert_eq!(handle.received().len(), RECORD_CAPACITY);
}

#[test]
fn the_seed_decides_the_latency() {
    let trace = |seed| -> Vec<TraceEntry> {
        let script = MockScript {
            seed,
            jitter_us: 10_000,
            ..MockScript::default()
        };
        let (clock, mut backend, handle): (_, _, MockHandle) = connected(script);
        for sequence in 1..=5 {
            clock
                .block_on(backend.execute(envelope(sequence, None, tap())))
                .unwrap();
        }
        handle.trace()
    };
    assert_eq!(trace(42), trace(42));
    assert_ne!(trace(42), trace(43));
}

fn identity(session_id: u128, control_epoch: u64, sequence: u64) -> CommandIdentity {
    CommandIdentity {
        session_id,
        control_epoch,
        sequence,
    }
}

/// CR-08: a late answer proves the end of its own operation and of no other. The
/// result that the caller got stays `Unknown`.
#[test]
fn a_late_answer_proves_only_the_end_of_its_own_command() {
    let mut script = MockScript::default();
    for (sequence, delay_us) in [(1, 4_000_000), (2, 2_000_000)] {
        script.commands.insert(
            identity(SESSION, 1, sequence),
            answering(Answer::DelayedUs(delay_us)),
        );
    }
    let (clock, mut backend, handle) = connected(script);
    let mut receiver = backend.take_events().unwrap();
    let [first, second] = [1, 2].map(|sequence| identity(SESSION, 1, sequence));
    for sequence in [1, 2] {
        let result = clock.block_on(backend.execute(envelope(sequence, None, tap())));
        assert_eq!(result, Err(unknown(ErrorKind::Timeout)));
    }
    // The answer to command 2 comes first.
    clock.block_on(receiver.changed());
    let snapshot = receiver.read();
    assert!(snapshot.proves_end_of(second) && !snapshot.proves_end_of(first));
    clock.block_on(receiver.changed());
    let snapshot = receiver.read();
    assert!(snapshot.proves_end_of(first) && !snapshot.proves_end_of(second));

    let counters = handle.counters();
    assert_eq!((counters.dispatched, counters.remote_executions), (2, 2));
    assert_eq!(counters.acknowledgements, 0, "no result was changed");
}

/// CR-08: the end of an operation and the end of the connection in both orders.
#[test]
fn an_end_and_a_disconnect_at_the_same_moment_follow_their_order() {
    for end_first in [true, false] {
        let (clock, mut backend, handle) = connected(MockScript::default());
        let mut receiver = backend.take_events().unwrap();
        let ended = Fault::OperationEnded {
            command_sequence: 1,
        };
        let mut faults = [ended, Fault::Disconnect];
        if !end_first {
            faults.reverse();
        }
        let at_us = clock.now_us() + 10;
        for fault in faults {
            let handle = handle.clone();
            clock.schedule(at_us, move |_| handle.inject(fault));
        }
        clock.advance_to(at_us);
        let snapshot = receiver.read();
        assert!(snapshot.connection_ended());
        // After the end of the connection, nothing can prove anything.
        assert_eq!(snapshot.proves_end_of(identity(SESSION, 1, 1)), end_first);
    }
}

/// The same epoch and sequence in another session is another command.
#[test]
fn a_script_belongs_to_one_session() {
    let mut script = MockScript::default();
    script
        .commands
        .insert(identity(SESSION, 1, 1), answering(Answer::Lost));
    let (clock, mut backend, _handle) = connected(script);
    let result = clock.block_on(backend.execute(envelope(1, None, tap())));
    assert_eq!(result, Err(unknown(ErrorKind::Timeout)));
    clock.block_on(backend.disconnect()).unwrap();

    let other = ConnectContext {
        session_id: SESSION + 1,
        ..context(1)
    };
    clock.block_on(backend.connect(other)).unwrap();
    let mut command = envelope(1, None, tap());
    command.session_id = SESSION + 1;
    clock.block_on(backend.execute(command)).unwrap();
}

/// Session A, session B, and A again with an epoch that was used before.
///
/// Giving every connection a new identity is the task of the orchestrator. The
/// mock carries the mistake out and shows it as a duplicate dispatch. Like an
/// adapter whose callbacks hold the channel of their own connection, it still
/// does not report an old operation to the new connection.
#[test]
fn a_repeated_connection_identity_stays_visible_and_gets_no_old_evidence() {
    let mut script = MockScript::default();
    script.commands.insert(
        identity(SESSION, 1, 1),
        answering(Answer::DelayedUs(10_000_000)),
    );
    let (clock, mut backend, handle) = connected(script);
    let result = clock.block_on(backend.execute(envelope(1, None, tap())));
    assert_eq!(result, Err(unknown(ErrorKind::Timeout)));
    for session_id in [SESSION + 1, SESSION] {
        clock.block_on(backend.disconnect()).unwrap();
        let again = ConnectContext {
            session_id,
            ..context(1)
        };
        clock.block_on(backend.connect(again)).unwrap();
    }
    let mut receiver = backend.take_events().unwrap();
    clock.advance_by(20_000_000);
    assert_eq!(steps(&handle, 1).last(), Some(&TraceStep::StaleAnswer));
    let snapshot = receiver.read();
    assert!(!snapshot.proves_end_of(identity(SESSION, 1, 1)));
    assert_eq!(snapshot.last_sequence, 0);

    let _ = clock.block_on(backend.execute(envelope(1, None, tap())));
    assert_eq!(handle.counters().duplicate_dispatches, 1);
}

/// B2: a time limit near the end of the clock saturates and is never short.
#[test]
fn time_limits_at_the_boundary_are_never_extended_or_wrapped() {
    // `u64::MAX` milliseconds do not fit into microseconds.
    let clock = VirtualClock::new();
    let script = MockScript {
        connects: [Outcome::SucceedAfterUs(u64::MAX - 1)].into(),
        ..MockScript::default()
    };
    let (mut backend, _handle) = MockBackend::new(script, &clock);
    let patient = ConnectContext {
        timeout_ms: u64::MAX,
        ..context(1)
    };
    clock.block_on(backend.connect(patient)).unwrap();
    assert_eq!(clock.now_us(), u64::MAX - 1);

    // A deadline counts as expired in its own microsecond, not one later.
    for (deadline_us, expired) in [(999, 1), (1_000, 1), (1_001, 0), (u64::MAX, 0)] {
        let (clock, mut backend, handle) = connected(MockScript::default());
        assert_eq!(clock.now_us(), 1_000);
        let mut command = envelope(1, None, tap());
        command.deadline_us = deadline_us;
        clock.block_on(backend.execute(command)).unwrap();
        assert_eq!(handle.counters().expired_dispatches, expired);
    }
}

/// Part of P1B2-P14-01: the simulated phone behaves as ADR-0010 says, and shows it
/// without a position.
#[test]
fn the_trace_shows_how_a_command_moved_the_pointer_and_scrolled() {
    use TraceStep::{PointerMoved, Scrolled};
    let relative = Scrolled(ScrollKind::Relative);
    let at_position = Scrolled(ScrollKind::AtPosition);
    let cases = [
        (CoordinateMode::Relative, scroll(None), vec![relative]),
        (
            CoordinateMode::Relative,
            scroll(Some(CENTER)),
            vec![relative],
        ),
        (CoordinateMode::Both, scroll(None), vec![relative]),
        (
            CoordinateMode::Both,
            scroll(Some(CENTER)),
            vec![PointerMoved, at_position],
        ),
        (
            CoordinateMode::Absolute,
            scroll(Some(CENTER)),
            vec![PointerMoved, at_position],
        ),
        (CoordinateMode::Relative, motion(), vec![PointerMoved]),
        (CoordinateMode::Relative, button(true), vec![]),
    ];
    for (coordinate_mode, command, expected) in cases {
        let script = MockScript {
            capabilities: Capabilities {
                coordinate_mode,
                ..MockScript::full_capabilities()
            },
            ..MockScript::default()
        };
        let gesture_id = matches!(command, ControlCommand::PointerButton { .. }).then_some(1);
        let (clock, mut backend, handle) = connected(script);
        clock
            .block_on(backend.execute(envelope(1, gesture_id, command)))
            .unwrap();
        let steps: Vec<TraceStep> = handle
            .trace()
            .iter()
            .map(|entry| entry.step)
            .filter(|step| matches!(step, PointerMoved | Scrolled(_)))
            .collect();
        assert_eq!(steps, expected, "{coordinate_mode:?}");
    }
}
