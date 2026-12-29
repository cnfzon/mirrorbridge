//! The findings of the review of step S3, each with the sequence that showed it. Most of them
//! need two things in one batch, or something that arrives while a call runs.
//! `docs/phase-1b3-s3-design.md` lists them.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{ControlState, CoordinateMode, Delivery, ErrorKind};
use mirrorbridge_control::mock::{Fault, Outcome};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, Event, OrientationRecords, PartState, PipelineHealth,
    PipelineReport, Refusal, SameDeviceProof, SenderAppearance, StreamEvent, Subsystem,
    TargetConfirmation, UiEvent, UserEvent,
};
use rig::{finish, Mark, Method, Point, Rig, Stuck};
use support::{
    capabilities, dpi, other_target, portrait, tap, target, ALL_VERIFIED, E1_ON_REQUEST, MS,
    SESSION, VERSIONS,
};

fn open() -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.run(10 * MS);
    rig.clear();
    rig
}

/// Refused in the queue, or taken back by the actor before the call.
fn was_never_sent(rig: &Rig, id: u64) -> bool {
    match rig.outcome(id).expect("every command has a result") {
        CommandOutcome::Dispatched(_) => rig.delivery(id) == Some(Delivery::NotSent),
        _ => true,
    }
}

/// Submits a command that goes to the backend in the next turn.
fn submit(rig: &mut Rig) -> u64 {
    rig.frame(); // A fresh picture (ADR-0002, D4).
    rig.run(1);
    rig.submit(None, tap()).expect("room")
}

/// One after another, or all of them in one batch.
fn play(rig: &mut Rig, together: bool, events: Vec<Event>) {
    for event in events {
        rig.send(event);
        if !together {
            rig.settle();
        }
    }
    rig.settle();
}

fn user(event: UserEvent) -> Event {
    Event::User {
        session_id: SESSION,
        event,
    }
}

fn stream(rig: &Rig, event: StreamEvent) -> Event {
    Event::Stream {
        session_id: SESSION,
        stream_epoch: rig.state().stream_epoch().expect("a stream"),
        event,
    }
}

fn confirmation(rig: &Rig) -> Event {
    let state = rig.state();
    Event::TargetConfirmed(TargetConfirmation::for_test(
        SESSION,
        state.stream_epoch().expect("a stream"),
        state.control_epoch().expect("a connection"),
    ))
}

/// C-2, D-1: the user confirmed the old target. Another one was chosen, so nothing may be
/// sent to it.
#[test]
fn a_confirmation_of_the_old_target_does_not_count_for_the_new_one() {
    for together in [false, true] {
        for is_late in [false, true] {
            let mut rig = open();
            // The release of the old connection takes a moment, so its epoch is still valid.
            let confirm = confirmation(&rig);
            let select = user(UserEvent::SelectControl(other_target()));
            let events = if is_late {
                vec![select, confirm]
            } else {
                vec![confirm, select]
            };
            play(&mut rig, together, events);
            rig.run(20 * MS);
            rig.frame();
            rig.run(1_000 * MS);
            assert_eq!(
                rig.stage().phones.len(),
                2,
                "the other backend is connected"
            );
            assert!(rig.has(ClosingCause::TargetUnconfirmed));
            let id = rig.give(None, tap());
            assert!(rig.refusal(id).is_some());
            assert_eq!(rig.executions(), 0);
            rig.confirm();
            rig.run(MS);
            assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
            rig.check();
            rig.check_replay();
        }
    }
}

/// D-2: the reducer takes the first sender of a connection. A second one with a proof cannot
/// hide it.
#[test]
fn a_sender_without_a_proof_is_not_hidden_by_another_one() {
    for together in [false, true] {
        let mut rig = open();
        rig.stream(StreamEvent::TransportClosed);
        rig.settle();
        let attempt_id = rig.state().needed_attempt(Subsystem::Stream);
        rig.send(Event::AttemptDue {
            session_id: SESSION,
            subsystem: Subsystem::Stream,
            attempt_id: attempt_id.expect("the stream has to come back"),
        });
        rig.run(MS);
        let sender = |same_device| StreamEvent::SenderConnected {
            support: E1_ON_REQUEST,
            same_device,
            appearance: SenderAppearance::default(),
        };
        let first = stream(&rig, sender(None));
        let second = stream(&rig, sender(Some(SameDeviceProof::for_test())));
        play(&mut rig, together, vec![first, second]);
        rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
        rig.frame();
        rig.run(1_500 * MS);
        assert!(rig.has(ClosingCause::TargetUnconfirmed), "{together}");
        assert!(!rig.is_open());
        rig.check();
    }
}

/// D-3: whatever was wrong in a report that another one replaced.
#[test]
fn a_fault_between_two_good_reports_closes_input() {
    let good = PipelineReport {
        decoder: PartState::Working,
        renderer: PartState::Working,
        ..PipelineReport::default()
    };
    let faults: [fn(&mut PipelineReport, u64); 8] = [
        |r, _| r.decoder = PartState::Unknown,
        |r, _| r.decoder = PartState::Failed,
        |r, _| r.renderer = PartState::Unknown,
        |r, _| r.renderer = PartState::Failed,
        |r, _| r.queue_over_limit = true,
        |r, now| r.partial_since_us = Some(now - 400 * MS),
        |r, now| r.undecoded_since_us = Some(now - 400 * MS),
        |r, now| r.unpresented_since_us = Some(now - 400 * MS),
    ];
    for fault in faults {
        for together in [false, true] {
            let mut rig = open();
            let mut bad = good;
            fault(&mut bad, rig.now());
            let reports = [good, bad, good, good];
            let events = reports.map(|report| stream(&rig, StreamEvent::PipelineReported(report)));
            let start = rig.now();
            play(&mut rig, together, events.to_vec());
            assert!(rig.has(ClosingCause::StreamStale), "{bad:?} {together}");
            rig.run(10 * MS);
            assert_eq!(rig.cleanups(start).len(), 1, "{bad:?} {together}");
            rig.check();
        }
    }
}

/// D-4: only `Impaired` asks for a new frame while the stream opens again.
#[test]
fn an_impaired_pipeline_is_not_hidden_by_an_unknown_one() {
    use PipelineHealth::{Healthy, Impaired, Unknown};
    for together in [false, true] {
        let mut rig = open();
        for health in [Impaired, Healthy] {
            rig.stream(StreamEvent::PipelineChanged(health));
            rig.settle();
        }
        rig.frame();
        rig.run(20 * MS);
        let healths = [Impaired, Unknown, Healthy];
        let events = healths.map(|health| stream(&rig, StreamEvent::PipelineChanged(health)));
        play(&mut rig, together, events.to_vec());
        rig.run(2_000 * MS);
        assert!(rig.has(ClosingCause::StreamStale), "no frame came since");
        rig.frame();
        rig.run(100 * MS);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
    }
}

/// D-5: there and back is a change.
#[test]
fn another_target_and_back_closes_input() {
    for together in [false, true] {
        let mut rig = open();
        let select = |target| user(UserEvent::SelectControl(target));
        let events = vec![select(other_target()), select(target())];
        play(&mut rig, together, events);
        rig.run(50 * MS);
        assert!(rig.has(ClosingCause::TargetUnconfirmed));
        assert_eq!(rig.calls(Method::Connect), 1, "{together}");
        assert_eq!(rig.phone().pressed(), 0);
        rig.check();
    }
}

/// C-1: the channel exists while `connect` runs, so it can hold something when `Connected`
/// is reported. It belongs to the new connection and counts.
#[test]
fn what_happens_during_a_connection_attempt_counts() {
    let connecting = |fault: Option<Vec<Fault>>, at: u64| {
        let mut rig = Rig::new(CoordinateMode::Absolute, |script| {
            script.connects.push_back(Outcome::SucceedAfterUs(500 * MS));
        });
        rig.send(Event::VersionsChanged(Some(VERSIONS)));
        let records = OrientationRecords::for_test(VERSIONS, ALL_VERIFIED);
        rig.send(Event::RecordsChanged(Some(records)));
        rig.start();
        rig.go_live();
        rig.run(at);
        for fault in fault.into_iter().flatten() {
            rig.fault(fault);
        }
        rig.run(1_500 * MS);
        if rig.state().control_epoch().is_some() && rig.has(ClosingCause::TargetUnconfirmed) {
            rig.confirm();
        }
        rig.run(MS);
        rig
    };
    let (during, after) = (200 * MS, 502 * MS);
    assert!(connecting(None, during).is_open());
    let cases = [
        (
            vec![Fault::AuthenticationExpired, Fault::Reauthorized],
            Some(ClosingCause::AuthorizationRequired),
        ),
        (
            vec![Fault::GeometryChanged(Some(portrait()))],
            Some(ClosingCause::GeometryPending),
        ),
        (
            vec![Fault::EventsLost(1)],
            Some(ClosingCause::GeometryPending),
        ),
        (vec![Fault::DeviceLocked], Some(ClosingCause::DeviceLocked)),
    ];
    for (faults, cause) in cases {
        for at in [during, after] {
            let rig = connecting(Some(faults.clone()), at);
            let cause = cause.expect("a cause");
            assert!(
                rig.has(cause),
                "{faults:?} at {at}: {:?}",
                rig.state().closing_causes()
            );
            rig.check();
            rig.check_replay();
        }
    }
    // The end of the connection, as if it came right after it was made.
    let rig = connecting(Some(vec![Fault::Disconnect]), during);
    assert!(rig.has(ClosingCause::ControlUnavailable));
    rig.check();
    // A revision that the health check cannot know yet.
    let mut newer = capabilities(CoordinateMode::Absolute);
    newer.capability_revision += 1;
    let rig = connecting(
        Some(vec![Fault::CapabilitiesChanged(Box::new(newer))]),
        during,
    );
    assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
}

fn connect_again(rig: &Rig) {
    let attempt_id = rig.state().needed_attempt(Subsystem::Control);
    rig.send(Event::AttemptDue {
        session_id: SESSION,
        subsystem: Subsystem::Control,
        attempt_id: attempt_id.expect("the state asks for one"),
    });
}

/// `connect` hangs for 5 s and is given up.
fn half_a_link(disconnect_us: u64) -> Rig {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    rig.stage().stuck = Stuck {
        connect: true,
        ..Stuck::default()
    };
    rig.stage().disconnect_us = disconnect_us;
    rig.start();
    rig.go_live();
    rig.stream(StreamEvent::TransportClosed); // No deadline of the stream wakes the actor.
    rig.run(4_999 * MS);
    rig.clear();
    rig.run(2 * MS);
    rig.stage().stuck = Stuck::default();
    rig
}

/// B, P1: nobody hears of the disconnect that clears up, but the next call has to follow.
#[test]
fn the_connection_after_a_slow_clearing_up_starts_at_once() {
    let mut rig = half_a_link(600 * MS);
    connect_again(&rig);
    rig.run(1_000 * MS);
    let cleared = rig.times(|m| m == Method::Disconnect, Mark::Returned);
    assert_eq!(cleared.len(), 1);
    assert_eq!(rig.times(|m| m == Method::Connect, Mark::Called), cleared);
    rig.check();
}

/// A4, B, E1: nobody connects again, so nothing else would close the half link.
#[test]
fn a_stop_after_a_failed_attempt_closes_half_a_link() {
    let mut rig = half_a_link(0);
    rig.user(UserEvent::Stop);
    rig.run(3_000 * MS);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    assert!(!rig.is_live());
    rig.check();
}

/// E2: a link that is gone needs no release, and nobody waits for one.
#[test]
fn a_stuck_release_ends_with_its_link() {
    let mut rig = open();
    rig.stage().stuck.release = true;
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(MS);
    assert_eq!(rig.calls(Method::Release), 1);
    rig.fault(Fault::Disconnect);
    rig.settle();
    let now = rig.now();
    assert_eq!(rig.times(|m| m == Method::Release, Mark::Dropped), [now]);
    connect_again(&rig);
    rig.settle();
    assert_eq!(rig.calls(Method::Connect), 1);
    rig.check();
}

/// E3: the PC slept. The time for the release is over when it could begin, so the backend
/// gets one chance, and the disconnect does not wait.
#[test]
fn a_release_after_its_time_does_not_delay_the_disconnect() {
    let mut rig = open();
    rig.stage().is_manual = true;
    rig.begin(None, tap());
    rig.stage().stuck.release = true;
    rig.clear();
    let start = rig.now();
    let clock = rig.clock.clone();
    let mut is_done = false;
    // Between the turn that takes the stop and the next one.
    rig.stage().hook = Some(Box::new(move |point, _| {
        if point == Point::Transitioned && !is_done {
            is_done = true;
            clock.advance_by(1_500 * MS);
        }
    }));
    rig.user(UserEvent::Stop);
    rig.run(MS);
    rig.stage().hook = None;
    rig.run(10 * MS); // The clock has passed the first deadline of the test already.
    let called = rig.times(|m| m == Method::Disconnect, Mark::Called);
    assert_eq!(called, [start + 1_500 * MS], "{}", rig.story());
    assert!(!rig.is_live(), "{}", rig.story());
    rig.check();
}

/// B, P2: the last sender is gone, which means `UserStop`.
#[test]
fn no_command_starts_after_the_last_sender_is_gone() {
    let mut rig = open();
    let id = submit(&mut rig);
    rig.stage().hook = Some(Box::new(|point, shared| {
        if point == Point::Transitioned {
            let mut stage = shared.lock().expect("no panic");
            let outbox = stage.outbox.take();
            drop(stage);
            drop(outbox);
        }
    }));
    // The sender of the rig goes too.
    let (other, _inbox) = mirrorbridge_orchestrator::inbox();
    drop(std::mem::replace(&mut rig.outbox, other));
    rig.run(3_000 * MS);
    assert_eq!(rig.executions(), 0);
    assert!(was_never_sent(&rig, id));
}

/// A2, F5: news that change nothing hold a command back, but never for ever, and a lock
/// behind them still counts.
#[test]
fn a_lock_behind_a_stream_of_news_stops_the_command() {
    for quiet_turns in 0..12_u32 {
        let mut rig = open();
        let id = submit(&mut rig);
        let mut turn = 0;
        rig.stage().hook = Some(Box::new(move |point, shared| {
            if point != Point::Transitioned {
                return;
            }
            let (outbox, phone) = {
                let stage = shared.lock().expect("no panic");
                let phone = stage.phones.last().expect("a backend").clone();
                (stage.outbox.clone().expect("a sender"), phone)
            };
            if turn == quiet_turns {
                phone.inject(Fault::DeviceLocked);
            } else if turn < quiet_turns {
                let event = UiEvent::DpiChanged(dpi(96)); // It is 96 already.
                let session_id = SESSION;
                outbox.send(Event::Ui { session_id, event }).expect("room");
            }
            turn += 1;
        }));
        rig.settle();
        rig.stage().hook = None;
        assert_eq!(rig.executions(), 0, "{quiet_turns}");
        let was_dispatched = rig.identity(id).is_some();
        assert!(was_dispatched, "{quiet_turns}");
        assert!(was_never_sent(&rig, id), "{quiet_turns}");
        rig.run(100 * MS);
        rig.check();
    }
}

/// A1: the command ends first, and the stop comes after it. Both arrive between two looks of
/// the actor.
#[test]
fn a_command_that_ended_just_before_a_stop_keeps_its_result() {
    let mut rig = open();
    rig.stage().is_manual = true;
    let id = rig.begin(None, tap());
    rig.run(5 * MS);
    let mut is_done = false;
    rig.stage().hook = Some(Box::new(move |point, shared| {
        // The call was polled, and the inbox was not read yet.
        if point == Point::Polled && !is_done {
            is_done = true;
            finish(shared);
            let outbox = shared.lock().expect("no panic").outbox.clone();
            let stop = user(UserEvent::Stop);
            outbox.expect("a sender").send(stop).expect("room");
        }
    }));
    rig.ui(UiEvent::DpiChanged(dpi(96)));
    rig.settle();
    rig.stage().hook = None;
    rig.run(3_000 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert!(rig.state().doubt().is_none());
    rig.check();
}

/// A3: an event that nobody read for 1,000 ms counts like a gap (ADR-0004, point 7), so the
/// health is checked again.
#[test]
fn an_event_that_waited_for_a_second_counts_as_a_gap() {
    for (waited, state) in [
        (999, ControlState::Ready),
        (1_000, ControlState::Recovering),
    ] {
        let mut rig = open();
        rig.fault(Fault::GeometryChanged(None));
        rig.clock.advance_by(waited * MS);
        rig.settle();
        let control = rig.state().snapshot().expect("a session").control;
        assert_eq!(control.state, state, "after {waited} ms");
        rig.run(20 * MS);
        assert_eq!(rig.calls(Method::Health), 1, "the heartbeat or the proof");
        rig.check();
        rig.check_replay();
    }
}

/// Nobody connects after a stop, not even if the connection waited for its turn already.
#[test]
fn a_connection_that_waits_does_not_start_after_a_stop() {
    let mut rig = half_a_link(600 * MS);
    connect_again(&rig);
    rig.run(100 * MS);
    assert_eq!(rig.calls(Method::Disconnect), 1, "it clears up");
    assert_eq!(rig.calls(Method::Connect), 0, "it waits");
    rig.user(UserEvent::Stop);
    rig.run(3_000 * MS);
    assert_eq!(rig.calls(Method::Connect), 0);
    assert!(!rig.is_live());
    rig.check();
}

/// The receiver runs again, and nobody is connected to it.
fn discovering() -> Rig {
    let mut rig = open();
    rig.stream(StreamEvent::TransportClosed);
    rig.settle();
    let attempt_id = rig.state().needed_attempt(Subsystem::Stream);
    rig.send(Event::AttemptDue {
        session_id: SESSION,
        subsystem: Subsystem::Stream,
        attempt_id: attempt_id.expect("the stream has to come back"),
    });
    rig.run(MS);
    rig
}

fn sender(same_device: Option<SameDeviceProof>) -> StreamEvent {
    StreamEvent::SenderConnected {
        support: E1_ON_REQUEST,
        same_device,
        appearance: SenderAppearance::default(),
    }
}

/// H-F2: nobody was connected when the user confirmed the target.
#[test]
fn a_confirmation_does_not_count_for_a_phone_that_connects_after_it() {
    for together in [false, true] {
        let mut rig = discovering();
        let events = vec![confirmation(&rig), stream(&rig, sender(None))];
        play(&mut rig, together, events);
        rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
        rig.frame();
        rig.run(1_500 * MS);
        assert!(rig.has(ClosingCause::TargetUnconfirmed), "{together}");
        let id = submit(&mut rig);
        rig.settle();
        assert!(rig.refusal(id).is_some());
        rig.confirm();
        rig.run(MS);
        assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        rig.check();
    }
}

/// H-F2: the same while control is connecting.
#[test]
fn a_confirmation_does_not_count_for_a_backend_that_connects_after_it() {
    for together in [false, true] {
        let mut rig = Rig::new(CoordinateMode::Relative, |script| {
            script.connects.push_back(Outcome::SucceedAfterUs(500 * MS));
        });
        rig.start();
        rig.go_live();
        rig.run(499 * MS);
        rig.confirm();
        if together {
            rig.clock.advance_by(5 * MS);
        }
        rig.settle();
        rig.run(1_500 * MS);
        assert!(rig.has(ClosingCause::TargetUnconfirmed), "{together}");
        rig.check();
    }
}

/// H-F3: before the sender, the state of the pipeline means nothing. A fault after it must
/// not be added to a report from before.
#[test]
fn a_fault_after_the_sender_is_not_moved_before_it() {
    use PipelineHealth::{Healthy, Impaired};
    for together in [false, true] {
        let mut rig = discovering();
        let frame = StreamEvent::FramePresented(rig.next_frame());
        let events = [
            StreamEvent::PipelineChanged(Healthy),
            sender(Some(SameDeviceProof::for_test())),
            StreamEvent::PipelineChanged(Healthy),
            frame,
            StreamEvent::PipelineChanged(Impaired),
            StreamEvent::PipelineChanged(Healthy),
        ];
        let events = events.map(|event| stream(&rig, event));
        play(&mut rig, together, events.to_vec());
        rig.run(1_900 * MS);
        assert!(rig.has(ClosingCause::StreamStale), "no frame came since");
        rig.check();
    }
}

/// H-F1: the user answered a loss that the window showed. A lock in the same batch belongs to
/// the connection that the answer ends, and nothing else knows of it.
#[test]
fn an_authorization_does_not_hide_a_lock() {
    for together in [false, true] {
        let mut rig = open();
        rig.shared.lock().expect("no panic").hides_lock = true;
        rig.fault(Fault::AuthenticationExpired);
        rig.settle();
        rig.fault(Fault::Reauthorized);
        rig.fault(Fault::DeviceLocked);
        if !together {
            rig.settle();
        }
        play(&mut rig, together, vec![user(UserEvent::Reauthorized)]);
        rig.run(MS);
        rig.confirm();
        rig.frame();
        rig.run(200 * MS);
        assert!(!rig.is_open(), "together: {together}");
        assert!(rig.has(ClosingCause::DeviceLocked), "together: {together}");
        rig.check();
    }
}

/// H-F5: every command has exactly one result, also if its session never comes to be.
#[test]
fn a_command_before_its_session_runs_is_refused_at_once() {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    let start = |session_id| Event::Start {
        session_id,
        control: None,
    };
    rig.send(start(SESSION));
    let refused = rig.submit(None, tap());
    let stale = Refusal::Rejected(ErrorKind::StaleSession);
    assert_eq!(refused, Err(stale));
    rig.send(start(SESSION + 1));
    rig.run(MS);
    assert!(rig.shared.lock().expect("no panic").results.is_empty());
}

/// H-F1: the user cannot answer a loss that is in the same batch, because the window has not
/// shown it. So the loss still needs an answer.
#[test]
fn an_authorization_does_not_answer_a_loss_that_nobody_has_seen() {
    for together in [false, true] {
        let mut rig = open();
        if together {
            rig.fault(Fault::AuthenticationExpired);
            rig.fault(Fault::Reauthorized);
        }
        rig.user(UserEvent::Reauthorized);
        rig.settle();
        if !together {
            rig.fault(Fault::AuthenticationExpired);
            rig.fault(Fault::Reauthorized);
            rig.settle();
        }
        rig.confirm();
        rig.frame();
        rig.run(200 * MS);
        assert!(rig.has(ClosingCause::AuthorizationRequired), "{together}");
        rig.check();
    }
}
