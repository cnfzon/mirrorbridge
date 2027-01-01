//! Identities, event snapshots and mirror-only sessions (ADR-0004, ADR-0006).
//!
//! The snapshots come from the real event channel. Nothing here is a device.

mod support;

use std::collections::BTreeSet;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, ControlState, CoordinateMode, Delivery, ErrorKind, InputGate,
    OperationIsolation, RecoveryReason, SessionState,
};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, Effect, Event, GeometryReading, PartState,
    PipelineHealth, PipelineReport, StreamEvent, Subsystem, TargetConfirmation, UiEvent, UserEvent,
};
use support::{connect_failed, empty_snapshot, key, other_target, target, Sim, MS, SESSION};

fn channel(sim: &Sim) -> (BackendEventSender, BackendEventReceiver) {
    backend_events(sim.session, sim.control_epoch())
}

/// Every kind that a backend can report.
const KINDS: [BackendEventKind; 8] = [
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
];

#[test]
fn rt_04_09_a_disconnect_closes_input_at_once_while_idle_and_while_busy() {
    for busy in [false, true] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let sequence = busy.then(|| sim.dispatch(None, key(true)));
        let (sender, mut receiver) = channel(&sim);
        sim.clear();
        sender.send(BackendEventKind::Disconnected, sim.now);
        // Neither time passes nor does the command end.
        sim.observe(receiver.read());
        assert!(!sim.is_open(), "busy: {busy}");
        assert!(sim.has(ClosingCause::ControlUnavailable));
        assert!(sim.has(ClosingCause::ReleasePending));
        assert_eq!(sim.view().control.state, ControlState::Recovering);
        assert_eq!(sim.releases(), 0, "nothing can release on a lost link");
        assert!(sim.reconnects(Subsystem::Control));
        if let Some(sequence) = sequence {
            sim.finish(sequence, Delivery::Unknown);
            assert!(sim.state.doubt().is_some());
        }
    }
}

#[test]
fn rt_04_10_notices_cannot_hide_a_lock_or_a_disconnect() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let (sender, mut receiver) = channel(&sim);
    let size = |sim: &Sim| format!("{:?}", sim.state).len();
    for at in 0..10_000 {
        sender.send(
            BackendEventKind::Notice {
                diagnostic_code: "NONE",
            },
            at,
        );
    }
    let mut only_notices = sim.clone();
    let (more, mut other) = channel(&sim);
    for at in 0..10_000 {
        more.send(
            BackendEventKind::Notice {
                diagnostic_code: "NONE",
            },
            at,
        );
    }
    only_notices.observe(other.read());
    assert!(only_notices.is_open(), "notices have no effect");
    assert_eq!(only_notices.state.counters().dropped_notices, 10_000 - 32);
    assert!(size(&only_notices) < size(&sim) + 64, "no notice is stored");

    sender.send(BackendEventKind::DeviceLocked, 10_000);
    sender.send(BackendEventKind::Disconnected, 10_001);
    sim.observe(receiver.read());
    assert!(sim.has(ClosingCause::DeviceLocked));
    assert_eq!(sim.view().control.state, ControlState::Recovering);
    assert!(sim.has(ClosingCause::ReleasePending));
    assert_eq!(sim.state.counters().dropped_notices, 10_000 - 32);
    assert_eq!(sim.state.counters().lost, 0);
}

#[test]
fn rt_04_12_events_of_an_old_session_or_epoch_are_discarded_and_counted() {
    // The old connection, seen from a session with another backend.
    let mut sim = Sim::active(CoordinateMode::Relative);
    let old_epoch = sim.control_epoch();
    sim.user(UserEvent::SelectControl(other_target()));
    sim.confirm();
    sim.wait(1);
    sim.frame();
    sim.run(400 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert!(sim.control_epoch() > old_epoch);

    for kind in KINDS {
        for (session_id, control_epoch) in [
            (SESSION + 1, sim.control_epoch()),
            (SESSION, old_epoch),
            (SESSION + 1, old_epoch),
        ] {
            // A whole read of an old receiver.
            let (sender, mut receiver) = backend_events(session_id, control_epoch);
            sender.send(kind, sim.now);
            let before = sim.state.clone();
            let effects = sim.send(Event::Control {
                session_id,
                control_epoch,
                event: ControlEvent::Observed(Box::new(receiver.read())),
            });
            assert!(effects.is_empty(), "{kind:?}");
            assert!(sim.state.same_core(&before), "{kind:?}");
            assert_eq!(sim.state.counters().stale, before.counters().stale + 1);

            // A single old event that reaches the current receiver.
            let (sender, mut receiver) = channel(&sim);
            sender.forward_stale(BackendEvent {
                session_id,
                control_epoch,
                sequence: 1,
                observed_us: sim.now,
                kind,
            });
            let mut other = sim.clone();
            let effects = other.observe(receiver.read());
            assert!(effects.is_empty(), "{kind:?}");
            assert!(other.is_open());
            assert_eq!(
                other.state.counters().stale,
                sim.state.counters().stale + 1,
                "{kind:?}"
            );

            // Defense in depth: an old event in a slot of the current read.
            let (sender, mut receiver) = backend_events(session_id, control_epoch);
            sender.send(kind, sim.now);
            let mut snapshot = receiver.read();
            snapshot.last_sequence = 0;
            let mut other = sim.clone();
            other.observe(snapshot);
            assert!(other.is_open(), "{kind:?}");
        }
    }
}

#[test]
fn rt_04_24_an_empty_receiver_says_nothing() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let (sender, mut receiver) = channel(&sim);
    let before = sim.state.clone();
    assert!(sim.observe(receiver.read()).is_empty());
    assert!(sim.state.same_core(&before));
    drop(sender);

    // Not even that a locked phone is unlocked, or that a link is open.
    let mut sim = Sim::active(CoordinateMode::Relative);
    let (sender, mut receiver) = channel(&sim);
    sender.send(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(receiver.read());
    assert!(sim.has(ClosingCause::DeviceLocked));
    for _ in 0..10 {
        sim.observe(empty_snapshot());
        sim.run(100 * MS);
    }
    // Neither does a heartbeat, because this backend reports the unlock (ADR-0018).
    assert!(sim.has(ClosingCause::DeviceLocked));
    assert_eq!(sim.count(|e| matches!(e, Effect::ReadState { .. })), 2);
}

#[test]
fn rt_04_27_the_last_events_before_the_end_are_processed() {
    for events in [
        &[
            BackendEventKind::DeviceLocked,
            BackendEventKind::Disconnected,
        ][..],
        &[
            BackendEventKind::Disconnected,
            BackendEventKind::DeviceLocked,
        ],
        &[BackendEventKind::DeviceLocked], // Closed without `Disconnected`.
    ] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let (sender, mut receiver) = channel(&sim);
        for kind in events {
            sender.send(*kind, sim.now);
        }
        drop(sender);
        sim.observe(receiver.read());
        assert!(sim.has(ClosingCause::DeviceLocked), "{events:?}");
        assert_eq!(sim.view().control.state, ControlState::Recovering);
        assert!(sim.reconnects(Subsystem::Control));
        assert!(!sim.is_open());
    }
}

#[test]
fn rt_06_08_mirror_only_ignores_every_control_event() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(None);
    sim.go_live();
    assert_eq!(sim.view().state, SessionState::Active);
    assert_eq!(sim.view().control.state, ControlState::Disabled);
    assert_eq!(sim.gate(), InputGate::Closed);
    sim.clear();
    let before = sim.state.clone();
    for control_epoch in [0, 1, 2] {
        for event in control_events(&sim) {
            let effects = sim.send(Event::Control {
                session_id: sim.session,
                control_epoch,
                event,
            });
            assert!(effects.is_empty());
            assert!(sim.state.same_core(&before));
        }
    }
    sim.user(UserEvent::RetryControl);
    sim.user(UserEvent::Reauthorized);
    sim.run(5_000 * MS);
    assert_eq!(sim.view().state, SessionState::Active);
    assert!(sim.log.is_empty(), "{:?}", sim.log);
}

/// A new variant does not compile here until it has an entry in `control_events`.
fn place_of_control(event: &ControlEvent) -> usize {
    match event {
        ControlEvent::Connected { .. } => 0,
        ControlEvent::ConnectFailed { .. } => 1,
        ControlEvent::ConnectWithheld => 2,
        ControlEvent::Observed(_) => 3,
        ControlEvent::HealthChecked { .. } => 4,
        ControlEvent::StateRead { .. } => 5,
        ControlEvent::GeometryRead { .. } => 6,
        ControlEvent::CleanupFinished { .. } => 7,
        ControlEvent::CommandDispatched(_) => 8,
        ControlEvent::CommandFinished { .. } => 9,
        ControlEvent::Disconnected => 10,
    }
}

/// The same for `stream_events`.
fn place_of_stream(event: &StreamEvent) -> usize {
    match event {
        StreamEvent::SenderConnected { .. } => 0,
        StreamEvent::ProbeSent { .. } => 1,
        StreamEvent::ProbeAnswered { .. } => 2,
        StreamEvent::PeriodicMessage { .. } => 3,
        StreamEvent::FramePresented(_) => 4,
        StreamEvent::PipelineChanged(_) => 5,
        StreamEvent::PipelineReported(_) => 6,
        StreamEvent::FramesMissing => 7,
        StreamEvent::GeometryRevised { .. } => 8,
        StreamEvent::Other(_) => 9,
        StreamEvent::TransportClosed => 10,
        StreamEvent::Fatal => 11,
        StreamEvent::Stopped => 12,
    }
}

#[test]
fn the_lists_of_events_are_complete() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let control: BTreeSet<usize> = control_events(&sim).iter().map(place_of_control).collect();
    assert!(control.into_iter().eq(0..11));
    let stream: BTreeSet<usize> = stream_events(&mut sim)
        .iter()
        .map(place_of_stream)
        .collect();
    assert!(stream.into_iter().eq(0..13));
}

/// One event for every variant of `ControlEvent`, and for `Observed` one for
/// every kind of backend event.
fn control_events(sim: &Sim) -> Vec<ControlEvent> {
    let mut bad_health = sim.state_reading().health;
    bad_health.connected = false;
    let mut events = vec![
        ControlEvent::Connected {
            capabilities: Box::new(sim.capabilities.clone()),
            reports_events: true,
            called_us: 0,
            isolation: OperationIsolation::NotGuaranteed,
        },
        connect_failed(ErrorKind::Timeout),
        ControlEvent::ConnectWithheld,
        ControlEvent::HealthChecked {
            request_id: 1,
            began_us: sim.now,
            health: bad_health,
            capability_revision: 9,
        },
        ControlEvent::StateRead {
            request_id: 1,
            began_us: sim.now,
            result: Ok(Box::new(sim.state_reading())),
        },
        ControlEvent::StateRead {
            request_id: 1,
            began_us: sim.now,
            result: Err(ErrorKind::AuthExpired.into()),
        },
        ControlEvent::GeometryRead {
            request_id: 1,
            reading: GeometryReading::default(),
        },
        ControlEvent::CleanupFinished {
            cleanup_id: 1,
            attempt: 1,
            began_us: sim.now,
            result: Ok(()),
        },
        ControlEvent::CleanupFinished {
            cleanup_id: 1,
            attempt: 1,
            began_us: sim.now,
            result: Err(ErrorKind::Timeout.into()),
        },
        ControlEvent::CommandDispatched(Box::new(sim.envelope(None, key(true)))),
        ControlEvent::CommandFinished {
            sequence: 1,
            delivery: Delivery::Unknown,
            error: None,
            longest_us: None,
        },
        ControlEvent::Disconnected,
    ];
    for kind in KINDS {
        let (sender, mut receiver) = channel(sim);
        sender.send(kind, sim.now);
        events.push(ControlEvent::Observed(Box::new(receiver.read())));
    }
    events
}

fn stream_events(sim: &mut Sim) -> Vec<StreamEvent> {
    let frame = sim.next_frame();
    vec![
        StreamEvent::SenderConnected {
            support: sim.support,
            same_device: None,
            appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
        },
        StreamEvent::ProbeSent {
            probe_id: 1_000,
            sent_us: sim.now,
        },
        StreamEvent::ProbeAnswered { probe_id: 1_000 },
        StreamEvent::PeriodicMessage {
            received_us: sim.now,
        },
        StreamEvent::FramePresented(frame),
        StreamEvent::PipelineChanged(PipelineHealth::Impaired),
        StreamEvent::PipelineReported(PipelineReport {
            decoder: PartState::Failed,
            renderer: PartState::Failed,
            ..PipelineReport::default()
        }),
        StreamEvent::FramesMissing,
        StreamEvent::GeometryRevised { revision: 1_000 },
        StreamEvent::Other(mirrorbridge_orchestrator::OtherTraffic::Audio),
        StreamEvent::TransportClosed,
        StreamEvent::Fatal,
        StreamEvent::Stopped,
    ]
}

/// P1B2-D2-04, -D4-02, -D4-05 and -CL-01 are parameters of this contract.
#[test]
fn rt_06_10_every_callback_with_an_old_identity_changes_nothing() {
    let mut sim = Sim::active(CoordinateMode::Both);
    // Everything gets a second epoch, so that old values exist.
    sim.stream(StreamEvent::TransportClosed);
    sim.reconnect_stream(None);
    let (sender, mut receiver) = channel(&sim);
    sender.send(BackendEventKind::Disconnected, sim.now);
    sim.observe(receiver.read());
    sim.attempt(Subsystem::Control);
    sim.run(400 * MS);
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());

    let (session, stream, control) = (sim.session, sim.stream_epoch(), sim.control_epoch());
    let geometry = sim.state.geometry_epoch().expect("a session");
    let mut stale = Vec::new();
    for event in control_events(&sim) {
        for (session_id, control_epoch) in [
            (session - 1, control),
            (session, control - 1),
            (session, control + 1),
            (session, 0),
        ] {
            stale.push(Event::Control {
                session_id,
                control_epoch,
                event: event.clone(),
            });
        }
    }
    for event in stream_events(&mut sim) {
        for (session_id, stream_epoch) in [
            (session - 1, stream),
            (session, stream - 1),
            (session, stream + 1),
        ] {
            stale.push(Event::Stream {
                session_id,
                stream_epoch,
                event,
            });
        }
    }
    for (stream_epoch, control_epoch, geometry_epoch) in [
        (stream - 1, control, geometry),
        (stream, control - 1, geometry),
        (stream, control, geometry - 1),
        (stream, control, geometry + 1),
    ] {
        stale.push(Event::Ui {
            session_id: session,
            event: UiEvent::GeometryPresented {
                stream_epoch,
                control_epoch,
                geometry_epoch,
                geometry_revision: sim.revision,
                frame_id: sim.frame_id,
            },
        });
    }
    for event in [
        UiEvent::AreaChanged(None),
        UiEvent::DpiChanged(support::dpi(192)),
    ] {
        stale.push(Event::Ui {
            session_id: session - 1,
            event,
        });
    }
    for event in [
        UserEvent::Stop,
        UserEvent::SelectControl(other_target()),
        UserEvent::RetryControl,
        UserEvent::Reauthorized,
    ] {
        stale.push(Event::User {
            session_id: session - 1,
            event,
        });
    }
    for (session, stream, control) in [
        (session - 1, stream, control),
        (session, stream - 1, control),
        (session, stream, control - 1),
    ] {
        stale.push(Event::TargetConfirmed(TargetConfirmation::for_test(
            session, stream, control,
        )));
    }
    for subsystem in [Subsystem::Stream, Subsystem::Control] {
        for (session_id, attempt_id) in [(session - 1, 1), (session, 1)] {
            stale.push(Event::AttemptDue {
                session_id,
                subsystem,
                attempt_id,
            });
        }
    }
    assert!(stale.len() > 100);

    let later = sim.now + 60_000 * MS;
    for event in stale {
        let before = sim.state.clone();
        // Not even the time of a stale event counts.
        let result = mirrorbridge_orchestrator::reduce(&before, event.clone(), later);
        assert!(result.effects.is_empty(), "{event:?}");
        assert!(result.next.same_core(&before), "{event:?}");
        assert_eq!(result.next.counters().stale, before.counters().stale + 1);
    }

    // Requests of the current connection with an old or unknown ID.
    for event in [
        ControlEvent::StateRead {
            request_id: sim.state_request(),
            began_us: sim.now,
            result: Err(ErrorKind::AuthExpired.into()),
        },
        ControlEvent::GeometryRead {
            request_id: sim.geometry_request(),
            reading: GeometryReading::default(),
        },
        ControlEvent::CleanupFinished {
            cleanup_id: sim.release().1,
            attempt: 1,
            began_us: sim.now,
            result: Err(ErrorKind::AuthExpired.into()),
        },
        ControlEvent::CommandFinished {
            sequence: 1,
            delivery: Delivery::Unknown,
            error: None,
            longest_us: None,
        },
    ] {
        let before = sim.state.clone();
        assert!(sim.control(event).is_empty());
        assert!(sim.state.same_core(&before));
        assert_eq!(sim.state.counters().stale, before.counters().stale + 1);
    }

    // And after the end of the session.
    let ended = sim.session;
    sim.user(UserEvent::Stop);
    let before = sim.state.clone();
    sim.send(Event::User {
        session_id: ended,
        event: UserEvent::Stop,
    });
    assert!(sim.state.same_core(&before));
}

#[test]
fn rt_06_12_a_second_ready_in_one_epoch_has_no_effect() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.auto.read_state = false;
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    let request_id = sim.state_request();
    let ready = ControlEvent::StateRead {
        request_id,
        began_us: sim.now,
        result: Ok(Box::new(sim.state_reading())),
    };
    sim.control(ready.clone());
    assert!(sim.is_open());
    let before = sim.state.clone();
    assert!(sim.control(ready).is_empty());
    assert!(sim.state.same_core(&before));

    // A second "connected" neither.
    let connected = ControlEvent::Connected {
        capabilities: Box::new(sim.capabilities.clone()),
        reports_events: true,
        called_us: 0,
        isolation: OperationIsolation::NotGuaranteed,
    };
    assert!(sim.control(connected).is_empty());
    assert!(sim.state.same_core(&before));
    assert_eq!(sim.connects(), 1);
    assert!(sim.is_open());
}

// --- Supporting tests --------------------------------------------------------

#[test]
fn a_snapshot_that_was_seen_before_has_no_effect() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let (sender, mut receiver) = channel(&sim);
    sender.send(BackendEventKind::GeometryChanged, sim.now);
    sender.send(BackendEventKind::DeviceLocked, sim.now);
    let locked = receiver.read();
    sim.locked = Some(false);
    sender.send(BackendEventKind::DeviceUnlocked, sim.now);
    let unlocked = receiver.read();
    sim.observe(locked.clone());
    assert!(sim.has(ClosingCause::DeviceLocked));
    sim.observe(unlocked);
    assert!(!sim.has(ClosingCause::DeviceLocked), "checked again");
    let before = sim.state.clone();
    // Delivered twice, and after a newer one.
    sim.observe(locked);
    assert!(sim.state.same_core(&before));
}

#[test]
fn lost_events_close_input_and_the_state_is_read_again() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let (sender, mut receiver) = channel(&sim);
    sim.auto.read_state = false;
    sim.clear();
    sender.report_lost(3);
    let lost = receiver.read();
    sim.observe(lost.clone());
    assert!(!sim.is_open());
    assert_eq!(sim.view().control.state, ControlState::Recovering);
    assert_eq!(sim.view().control.recovery, None, "no reconnect");
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.count(|e| matches!(e, Effect::ReadState { .. })), 1);
    assert_eq!(sim.state.counters().lost, 3);
    assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
    // The same snapshot again.
    let before = sim.state.clone();
    sim.observe(lost);
    assert!(sim.state.same_core(&before));
    assert_eq!(sim.state.counters().lost, 3);
}

/// Without the missing events, or with a connection that is gone, nobody knows
/// what else happened. The report of an end is not used then.
#[test]
fn an_end_among_lost_events_or_on_a_lost_connection_proves_nothing() {
    for (lost, ended, expected) in [(0, false, true), (1, false, false), (0, true, false)] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let (sender, mut receiver) = channel(&sim);
        let sequence = sim.lose_a_command();
        sender.send(
            BackendEventKind::OperationEnded {
                command_sequence: sequence,
            },
            sim.now,
        );
        if lost > 0 {
            sender.report_lost(lost);
        }
        if ended {
            sender.send(BackendEventKind::Disconnected, sim.now);
        }
        sim.auto.release = false;
        sim.observe(receiver.read());
        let doubt = sim.state.doubt().expect("nothing ends it before a release");
        assert_eq!(doubt.end_reported(), expected, "{lost} {ended}");
    }
}

/// Sequences count within one control epoch.
#[test]
fn a_new_connection_accepts_the_first_sequence_again() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    for _ in 0..3 {
        sim.perform(None, key(true));
        sim.perform(None, key(false));
    }
    let old = sim.envelope(None, key(true));
    assert!(old.sequence > 1);
    let (sender, mut receiver) = channel(&sim);
    sender.send(BackendEventKind::Disconnected, sim.now);
    sim.observe(receiver.read());
    sim.attempt(Subsystem::Control);
    sim.run(400 * MS);
    sim.confirm();
    let mut first = sim.envelope(None, key(true));
    first.sequence = 1;
    assert_eq!(sim.admit(&first), Ok(()), "{:?}", sim.causes());
}

/// A reading of the state can be the first one to show that the phone turned.
#[test]
fn new_metrics_in_a_state_reading_end_the_geometry() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let old = sim.state.geometry_epoch();
    let (sender, mut receiver) = channel(&sim);
    sender.send(
        BackendEventKind::CapabilitiesChanged {
            capability_revision: 2,
        },
        sim.now,
    );
    sim.capabilities.capability_revision = 2;
    sim.metrics = Some(support::landscape());
    sim.auto.read_geometry = false;
    sim.observe(receiver.read());
    sim.run(200 * MS);
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert!(sim.state.geometry_epoch() > old);
    assert_eq!(sim.state.geometry(), None);
    assert!(sim.has(ClosingCause::GeometryPending));
}

/// Only the user can end a lost authorization, so a later failure of the same
/// connection must not replace it.
#[test]
fn a_later_failure_does_not_hide_a_lost_authorization() {
    for kind in [ErrorKind::PermissionDenied, ErrorKind::HardwareUnsupported] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto.release = false;
        let (sender, mut receiver) = channel(&sim);
        sender.send(BackendEventKind::AuthorizationLost, sim.now);
        sim.observe(receiver.read());
        let (epoch, id, attempt) = sim.release();
        sim.finish_cleanup(epoch, id, attempt, Err(kind));
        assert_eq!(sim.view().control.state, ControlState::Unauthorized);
        assert!(sim.has(ClosingCause::AuthorizationRequired));
        assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
    }
}

/// A backend that cannot read the lock says nothing about it in a health check.
/// Then only a reported unlock ends the lock.
#[test]
fn a_reading_without_a_word_about_the_lock_does_not_end_it() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.locked = None;
    let (sender, mut receiver) = channel(&sim);
    sender.send(BackendEventKind::DeviceLocked, sim.now);
    // Lost events ask for a new reading while the phone is still locked.
    sender.report_lost(1);
    sim.clear();
    sim.observe(receiver.read());
    sim.run(200 * MS);
    assert_eq!(sim.count(|e| matches!(e, Effect::ReadState { .. })), 1);
    assert_eq!(sim.view().control.state, ControlState::Ready);
    assert!(sim.has(ClosingCause::DeviceLocked), "nobody unlocked it");
    assert!(!sim.is_open());

    sender.send(BackendEventKind::DeviceUnlocked, sim.now);
    sim.observe(receiver.read());
    sim.frame(); // A turn could have been among the lost events.
    sim.run(200 * MS);
    assert_eq!(sim.count(|e| matches!(e, Effect::ReadState { .. })), 2);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

#[test]
fn changed_abilities_need_a_reading_that_is_new_enough() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let (sender, mut receiver) = channel(&sim);
    sim.auto.read_state = false;
    sender.send(
        BackendEventKind::CapabilitiesChanged {
            capability_revision: 5,
        },
        sim.now,
    );
    sim.observe(receiver.read());
    assert!(!sim.is_open());

    let mut old = sim.clone();
    old.capabilities.capability_revision = 4;
    let request_id = old.state_request();
    let result = Ok(Box::new(old.state_reading()));
    let began_us = old.now;
    old.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result,
    });
    assert_eq!(old.view().control.state, ControlState::Recovering);
    assert_eq!(
        old.view().control.recovery,
        Some(RecoveryReason::Reconnecting)
    );

    sim.capabilities = support::capabilities(CoordinateMode::Relative);
    sim.capabilities.capability_revision = 5;
    let before = sim.state.geometry_epoch();
    let request_id = sim.state_request();
    let result = Ok(Box::new(sim.state_reading()));
    let began_us = sim.now;
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result,
    });
    assert_eq!(sim.state.capability_revision(), Some(5));
    assert!(sim.state.geometry_epoch() > before, "another mode");
    sim.run(200 * MS);
}

/// A snapshot that was processed before is no gap, however old it is.
#[test]
fn an_old_snapshot_that_comes_twice_closes_nothing() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let (sender, mut receiver) = channel(&sim);
    let notice = BackendEventKind::OperationEnded {
        command_sequence: 99,
    };
    sender.send(notice, sim.now);
    let snapshot = receiver.read();
    sim.observe(snapshot.clone());
    assert!(sim.is_open(), "{:?}", sim.state.closing_causes());
    for _ in 0..15 {
        sim.wait(100 * MS);
        sim.frame();
    }
    sim.clear();
    sim.observe(snapshot);
    assert!(sim.is_open(), "{:?}", sim.state.closing_causes());
    assert_eq!(sim.releases(), 0);
}

/// I-1: a check can say "locked" from before the unlock. Whichever of the two comes first,
/// the unlock asks for a new check, or input would stay closed for ever.
#[test]
fn an_unlock_while_the_state_is_read_is_not_forgotten() {
    for order in [
        "read first",
        "unlock first",
        "one batch",
        "one batch, turned around",
    ] {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.start(Some(target()));
        sim.auto.read_state = false;
        sim.go_live();
        let (sender, mut receiver) = channel(&sim);
        let request_id = sim.state_request();
        let mut reading = sim.state_reading();
        reading.health.device_locked = Some(true);
        sender.send(BackendEventKind::DeviceUnlocked, sim.now);
        let control = |event| Event::Control {
            session_id: sim.session,
            control_epoch: sim.control_epoch(),
            event,
        };
        let result = Ok(Box::new(reading));
        let began_us = sim.state_request_us();
        let read = control(ControlEvent::StateRead {
            request_id,
            began_us,
            result,
        });
        let unlock = control(ControlEvent::Observed(Box::new(receiver.read())));
        let batches = match order {
            "read first" => vec![vec![read], vec![unlock]],
            "unlock first" => vec![vec![unlock], vec![read]],
            "one batch" => vec![vec![read, unlock]],
            _ => vec![vec![unlock, read]],
        };
        let mut requests = Vec::new();
        for batch in batches {
            let transition = reduce_batch(&sim.state, batch, sim.now);
            sim.state = transition.next;
            requests.extend(transition.effects.into_iter().filter_map(|effect| {
                let Effect::ReadState { request_id, .. } = effect else {
                    return None;
                };
                Some(request_id)
            }));
        }
        let request_id = *requests
            .last()
            .unwrap_or_else(|| panic!("no check: {order}"));
        let result = Ok(Box::new(sim.state_reading()));
        let began_us = sim.state_request_us();
        sim.control(ControlEvent::StateRead {
            request_id,
            began_us,
            result,
        });
        sim.confirm();
        sim.frame();
        sim.wait(100 * MS);
        assert!(sim.is_open(), "{order}: {:?}", sim.state.closing_causes());
    }
}
