//! Whole sessions: recovery, authorization, stop, and a doubt that outlives its
//! session (ADR-0006, and D2, D4, P-10 and P-13 in the design record).

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, ControlState, CoordinateMode, Delivery, ErrorKind, InputGate,
    RecoveryReason, SessionLifecycle, SessionState, StreamEligibility, StreamState,
};
use mirrorbridge_control::{backend_events, EventSnapshot};
use mirrorbridge_orchestrator::{
    next_deadline, ClosingCause, ClosingCauses, ControlEvent, ControlTarget, DeviceHandle, Effect,
    Event, PipelineHealth, Report, SameDeviceProof, SenderAppearance, State, StreamEvent,
    Subsystem, UiEvent, UserEvent, STOP_LIMIT_US,
};
use support::{connect_failed, dpi, key, other_target, target, Auto, Sim, MS, SESSION};

const PROOF: Option<SameDeviceProof> = Some(SameDeviceProof::for_test());

/// What a new channel of the current connection shows after these events.
fn snapshot(sim: &Sim, kinds: &[BackendEventKind]) -> EventSnapshot {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    for kind in kinds {
        sender.send(*kind, sim.now);
    }
    receiver.read()
}

fn lose_stream(sim: &mut Sim) {
    sim.stream(StreamEvent::TransportClosed);
    assert_eq!(sim.view().presentation.stream, StreamState::Recovering);
}

fn lose_control(sim: &mut Sim) {
    let ended = snapshot(sim, &[BackendEventKind::Disconnected]);
    sim.observe(ended);
    assert_eq!(sim.view().control.state, ControlState::Recovering);
}

fn assert_only(sim: &Sim, cause: ClosingCause) {
    assert_eq!(sim.causes(), ClosingCauses::from_iter([cause]));
    assert_eq!(sim.gate(), InputGate::Closed);
}

// --- Recovery ----------------------------------------------------------------

#[test]
fn rt_06_02_a_recovered_stream_needs_no_second_control_connection() {
    for proof in [PROOF, None] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let control_epoch = sim.control_epoch();
        sim.clear();
        lose_stream(&mut sim);
        assert_eq!(sim.view().state, SessionState::Reconnecting);
        assert_eq!(sim.view().control.state, ControlState::Ready);
        sim.attempt(Subsystem::Stream);
        assert_eq!(sim.view().state, SessionState::Reconnecting);
        sim.connect_sender(proof);
        assert_eq!(sim.view().state, SessionState::StreamHandshaking);
        sim.pipeline(PipelineHealth::Healthy);
        sim.frame();
        sim.prove(2);
        sim.run(300 * MS);
        if proof.is_none() {
            assert_only(&sim, ClosingCause::TargetUnconfirmed);
            sim.confirm();
        }
        assert_eq!(sim.view().state, SessionState::Active);
        assert!(sim.is_open());
        assert_eq!(sim.connects(), 0);
        assert_eq!(sim.control_epoch(), control_epoch);
        assert_eq!(sim.state.automatic_starts(Subsystem::Control), 0);
        assert_eq!(sim.state.automatic_starts(Subsystem::Stream), 1);
    }
}

#[test]
fn rt_06_04_the_session_is_active_only_after_both_sides_recovered() {
    for stream_first in [true, false] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        lose_stream(&mut sim);
        lose_control(&mut sim);
        assert_eq!(sim.view().state, SessionState::Reconnecting);
        if stream_first {
            sim.reconnect_stream(PROOF);
            assert_eq!(sim.view().presentation.stream, StreamState::Live);
            assert_eq!(sim.view().state, SessionState::Degraded);
            assert!(!sim.is_open());
            sim.attempt(Subsystem::Control);
        } else {
            sim.attempt(Subsystem::Control);
            assert_eq!(sim.view().control.state, ControlState::Ready);
            assert_eq!(sim.view().state, SessionState::Reconnecting);
            assert!(!sim.is_open());
            sim.reconnect_stream(PROOF);
        }
        sim.run(300 * MS);
        sim.confirm();
        assert_eq!(sim.view().state, SessionState::Active, "{stream_first}");
        assert!(sim.is_open());
    }
}

#[test]
fn rt_06_05_a_pairing_that_ends_without_a_stream_does_not_open_input() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.auto.connect = false;
    sim.start(Some(target()));
    sim.go_live();
    assert_eq!(sim.view().state, SessionState::ControlPairing);
    lose_stream(&mut sim);
    assert_eq!(sim.view().state, SessionState::Reconnecting);
    assert_eq!(sim.view().control.state, ControlState::Pairing);
    sim.connected();
    assert_eq!(sim.view().control.state, ControlState::Ready);
    sim.run(3_000 * MS);
    assert_eq!(sim.view().state, SessionState::Reconnecting);
    assert!(!sim.is_open());
    sim.reconnect_stream(PROOF);
    assert!(!sim.is_open(), "the user never confirmed the target");
    sim.confirm();
    assert!(sim.is_open());
    assert_eq!(sim.view().state, SessionState::Active);
}

#[test]
fn rt_06_11_a_lost_authorization_cancels_the_scheduled_attempt() {
    // How the backend tells it, and in which state of the session.
    let ways: [fn(&mut Sim); 3] = [
        |sim| {
            let lost = snapshot(sim, &[BackendEventKind::AuthorizationLost]);
            sim.observe(lost);
        },
        // The last events of a connection that has ended.
        |sim| {
            lose_control(sim);
            assert!(sim.reconnects(Subsystem::Control));
            let mut lost = snapshot(
                sim,
                &[
                    BackendEventKind::Disconnected,
                    BackendEventKind::AuthorizationLost,
                ],
            );
            lost.closed = true;
            sim.observe(lost);
        },
        // The reconnect starts, and the phone refuses it.
        |sim| {
            lose_control(sim);
            sim.auto.connect = false;
            sim.attempt(Subsystem::Control);
            sim.control(connect_failed(ErrorKind::AuthExpired));
        },
    ];
    for way in ways {
        for (prepare, expected) in [
            ((|_| {}) as fn(&mut Sim), SessionState::Degraded),
            (
                |sim| sim.pipeline(PipelineHealth::Impaired),
                SessionState::Degraded,
            ),
            (lose_stream, SessionState::Reconnecting),
        ] {
            let mut sim = Sim::active(CoordinateMode::Relative);
            prepare(&mut sim);
            way(&mut sim);
            assert_eq!(sim.view().control.state, ControlState::Unauthorized);
            assert_eq!(sim.state.needed_attempt(Subsystem::Control), None);
            assert_eq!(sim.view().state, expected);
            assert!(sim.has(ClosingCause::AuthorizationRequired));

            // Nothing starts by itself, and the stream goes on.
            let is_stream_lost = expected == SessionState::Reconnecting;
            assert_eq!(sim.reconnects(Subsystem::Stream), is_stream_lost);
            let starts = u64::from(is_stream_lost);
            assert_eq!(sim.state.automatic_starts(Subsystem::Stream), starts);
            sim.clear();
            sim.user(UserEvent::RetryControl);
            sim.wait(100 * MS);
            assert_eq!(sim.connects(), 0);
            sim.auto.connect = true;
            sim.user(UserEvent::Reauthorized);
            assert_eq!(sim.connects(), 1);
            assert_eq!(sim.state.automatic_starts(Subsystem::Stream), starts);
        }
    }
}

// --- D2: the same phone ------------------------------------------------------

#[test]
fn p1b2_d2_01_a_proof_keeps_the_confirmation() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    lose_stream(&mut sim);
    sim.reconnect_stream(PROOF);
    assert!(!sim.has(ClosingCause::TargetUnconfirmed));
    assert!(sim.is_open());
}

#[test]
fn p1b2_d2_02_without_a_proof_the_user_confirms_again() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    lose_stream(&mut sim);
    sim.reconnect_stream(None);
    assert_eq!(sim.view().presentation.stream, StreamState::Live);
    assert_only(&sim, ClosingCause::TargetUnconfirmed);
    sim.run(10_000 * MS);
    assert_only(&sim, ClosingCause::TargetUnconfirmed);
    sim.confirm();
    assert!(sim.is_open());
}

#[test]
fn p1b2_d2_03_a_lookalike_is_no_proof() {
    let known = SenderAppearance {
        address: Some(0x0A00_0001),
        name: Some(77),
    };
    for address in [None, known.address] {
        for name in [None, known.name] {
            // The resolution and the picture are the same in all runs.
            let mut sim = Sim::active(CoordinateMode::Relative);
            for epoch in 0..2 {
                lose_stream(&mut sim);
                sim.attempt(Subsystem::Stream);
                let first = epoch == 0;
                sim.stream(StreamEvent::SenderConnected {
                    support: sim.support,
                    same_device: if first { PROOF } else { None },
                    appearance: if first {
                        known
                    } else {
                        SenderAppearance { address, name }
                    },
                });
                sim.pipeline(PipelineHealth::Healthy);
                sim.frame();
                sim.prove(2);
                sim.run(300 * MS);
                assert_eq!(sim.is_open(), first);
            }
            assert_only(&sim, ClosingCause::TargetUnconfirmed);
        }
    }
}

/// The confirmation is about one target. It ends when the user chooses another one, and not only
/// when the old backend has cleaned up. A look while it still does that counts for neither.
#[test]
fn another_target_needs_a_confirmation_of_its_own() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    sim.user(UserEvent::SelectControl(other_target()));

    assert!(sim.has(ClosingCause::TargetUnconfirmed), "at once");
    sim.confirm();
    assert!(
        sim.has(ClosingCause::TargetUnconfirmed),
        "nobody knows which"
    );
    sim.auto = Auto::ALL;
    sim.answer_release(Ok(()));
    sim.run(300 * MS);
    sim.frame();
    assert_only(&sim, ClosingCause::TargetUnconfirmed);
    sim.confirm();
    assert!(sim.is_open());
}

// --- D4: a doubt outlives its session ----------------------------------------

fn stop_and_start(sim: &mut Sim, control: Option<ControlTarget>) {
    sim.user(UserEvent::Stop);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    sim.session += 1;
    sim.start(control);
}

#[test]
fn p1b2_d4_03_a_doubt_closes_input_for_every_device_and_not_the_picture() {
    let device = |device| ControlTarget { device, ..target() };
    for control in [
        target(),
        device(Some(DeviceHandle::new(99))),
        device(None),
        other_target(),
    ] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.lose_a_command();
        let doubt = *sim.state.doubt().expect("a doubt");
        stop_and_start(&mut sim, Some(control));
        sim.go_live();
        sim.confirm();
        sim.run(60_000 * MS);
        assert_eq!(sim.state.doubt(), Some(&doubt));
        let view = sim.view();
        assert_eq!(view.presentation.stream, StreamState::Live);
        assert_eq!(view.control.stream_eligibility, StreamEligibility::Full);
        assert_eq!(view.state, SessionState::Degraded);
        assert_eq!(view.control.state, ControlState::Recovering);
        assert_eq!(
            view.control.recovery,
            Some(RecoveryReason::UnknownOperation)
        );
        assert_eq!(view.control.gate, InputGate::Closed);
        assert_only(&sim, ClosingCause::ControlUnavailable);
        assert!(sim.accepts(None, key(true)).is_err());
    }
    // Mirror-only is not affected at all.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.lose_a_command();
    stop_and_start(&mut sim, None);
    sim.go_live();
    assert_eq!(sim.view().state, SessionState::Active);
    assert!(sim.state.doubt().is_some());
}

/// The report alone ends nothing: without a release after it, the doubt stays. And after the
/// session, the report of the old connection counts as little as the late answer to the
/// command (P1B2-D4-02, P1B2-D4-05).
#[test]
fn a_reported_end_alone_does_not_remove_the_doubt() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.release = false;
    let sequence = sim.lose_a_command();
    let ended = BackendEventKind::OperationEnded {
        command_sequence: sequence,
    };
    let report = snapshot(&sim, &[ended]);
    let old = (sim.session, sim.control_epoch());
    sim.observe(report.clone());
    assert!(sim.state.doubt().is_some_and(|d| d.end_reported()));
    sim.run(1_000 * MS);
    assert!(!sim.is_open());

    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.lose_a_command();
    stop_and_start(&mut sim, Some(target()));
    sim.go_live();
    let before = sim.state.clone();
    for event in [
        ControlEvent::Observed(Box::new(report)),
        ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::BackendAcknowledged,
            error: None,
            longest_us: None,
        },
    ] {
        sim.send(Event::Control {
            session_id: old.0,
            control_epoch: old.1,
            event,
        });
    }
    assert!(sim.state.same_core(&before));
    assert!(sim.state.doubt().is_some_and(|d| !d.end_reported()));
}

#[test]
fn p1b2_d4_07_a_doubt_prints_no_device_and_no_command() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.session = 0x00C0_FFEE_C0FF_EE00;
    sim.start(Some(ControlTarget {
        backend: BackendKind::Mock,
        device: Some(DeviceHandle::new(918_273_645)),
        allow_experimental: false,
    }));
    sim.go_live();
    sim.confirm();
    sim.lose_a_command();
    let doubt = sim.state.doubt().expect("a doubt");
    assert_eq!(doubt.device().map(DeviceHandle::get), Some(918_273_645));
    for output in [format!("{doubt:?}"), format!("{doubt:#?}")] {
        for secret in [
            "918273645",
            "36bb8a2d",
            "Key",
            "device",
            &sim.session.to_string(),
        ] {
            assert!(!output.contains(secret), "{secret} appears in {output}");
        }
    }
}

// --- P-10: stopping ----------------------------------------------------------

#[test]
fn p1b2_p10_01_a_second_stop_moves_no_deadline_and_repeats_no_effect() {
    for gap in [0, 1, 999 * MS, 1_000 * MS, 1_999 * MS] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = Auto::NONE;
        sim.clear();
        let stopped_at = sim.now;
        sim.user(UserEvent::Stop);
        let first = sim.effects();
        assert_eq!(first.len(), 2, "one release and one stop: {first:?}");
        sim.wait(gap);
        for _ in 0..3 {
            let before = sim.state.clone();
            assert!(sim.user(UserEvent::Stop).is_empty());
            assert!(sim.state.same_core(&before));
        }
        sim.wait(STOP_LIMIT_US - gap - 1);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopping);
        assert_eq!(next_deadline(&sim.state), Some(stopped_at + STOP_LIMIT_US));
        sim.wait(1);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        for matches in [
            (|e| matches!(e, Effect::Release { .. })) as fn(&Effect) -> bool,
            |e| matches!(e, Effect::StopReceiver { .. }),
            |e| matches!(e, Effect::Disconnect { .. }),
        ] {
            assert_eq!(sim.count(matches), 1);
        }
    }
}

#[test]
fn p1b2_p10_02_a_new_session_waits_for_the_end_of_the_old_one() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto = Auto::NONE;
    let old = sim.session;
    let (stream_epoch, control_epoch) = (sim.stream_epoch(), sim.control_epoch());
    sim.user(UserEvent::Stop);
    let request = sim.release();
    let start = |session_id| Event::Start {
        session_id,
        control: Some(target()),
        retry_seed: 0x4D42_0B35,
    };
    for session_id in [old, old + 1] {
        let before = sim.state.clone();
        assert!(sim.send(start(session_id)).is_empty());
        assert!(sim.state.same_core(&before), "refused while stopping");
    }
    sim.wait(STOP_LIMIT_US);
    assert!(sim.send(start(old)).is_empty(), "an ID never comes back");
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);

    sim.session = old + 1;
    let effects = sim.send(start(old + 1));
    assert!(matches!(effects[..], [Effect::StartReceiver { .. }]));
    assert_eq!(sim.view().session_id, old + 1);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Running);
    assert!(sim.stream_epoch() > stream_epoch);

    // The backend of the old session answers only now.
    let before = sim.state.clone();
    for event in [
        ControlEvent::CleanupFinished {
            cleanup_id: request.1,
            attempt: request.2,
            began_us: sim.now,
            result: Ok(()),
        },
        ControlEvent::Disconnected,
    ] {
        let effects = sim.send(Event::Control {
            session_id: old,
            control_epoch,
            event,
        });
        assert!(effects.is_empty());
        assert!(sim.state.same_core(&before));
    }
}

#[test]
fn p1b2_p10_04_the_teardown_ends_early_or_at_exactly_two_seconds() {
    // Everything answers at once.
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.user(UserEvent::Stop);
    assert_eq!(sim.view().state, SessionState::Disconnected);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);

    // One part never answers.
    let all = Auto::ALL;
    let missing = [
        Auto {
            release: false,
            ..all
        },
        Auto {
            disconnect: false,
            ..all
        },
        Auto {
            stop_receiver: false,
            ..all
        },
        Auto::NONE,
    ];
    for (index, auto) in missing.into_iter().enumerate() {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = auto;
        sim.clear();
        let stopped_at = sim.now;
        sim.user(UserEvent::Stop);
        assert!(!sim.is_open());
        sim.wait(1_000 * MS - 1);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopping);
        let disconnects = |sim: &Sim| sim.count(|e| matches!(e, Effect::Disconnect { .. }));
        assert_eq!(disconnects(&sim), usize::from(auto.release), "{index}");
        sim.wait(1);
        assert_eq!(disconnects(&sim), 1, "the release had 1,000 ms");
        if index == 0 {
            // Only the release was missing, and the disconnect answered.
            assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
            continue;
        }
        sim.wait(1_000 * MS - 1);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopping);
        sim.wait(1);
        assert_eq!(sim.now, stopped_at + STOP_LIMIT_US);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        assert_eq!(sim.view().state, SessionState::Disconnected);
    }
}

#[test]
fn p1b2_p10_05_only_an_unconfirmed_release_is_reported() {
    let stopped = |mut sim: Sim, auto: Auto| {
        sim.auto = auto;
        sim.clear();
        sim.user(UserEvent::Stop);
        sim.wait(STOP_LIMIT_US);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        (sim.releases(), sim.reports(Report::ReleaseUnconfirmed))
    };
    assert_eq!(Report::ReleaseUnconfirmed.code(), "CTL-002");
    let active = || Sim::active(CoordinateMode::Relative);
    let unanswered = Auto {
        release: false,
        ..Auto::ALL
    };
    assert_eq!(stopped(active(), Auto::ALL), (1, 0), "confirmed");
    assert_eq!(stopped(active(), unanswered), (1, 1), "unconfirmed");

    // The gate was closed already, and the cleanup had succeeded.
    let mut closed = active();
    closed.stream(StreamEvent::FramesMissing);
    assert!(!closed.is_open());
    assert_eq!(stopped(closed, unanswered), (0, 0), "no cleanup");

    let mut mirror = Sim::new(CoordinateMode::Relative);
    mirror.start(None);
    mirror.go_live();
    assert_eq!(stopped(mirror, unanswered), (0, 0), "mirror-only");

    // A release that failed is not confirmed either.
    let mut failed = active();
    failed.auto.release = false;
    failed.ui(UiEvent::DpiChanged(dpi(144)));
    let (epoch, id, attempt) = failed.release();
    failed.finish_cleanup(epoch, id, attempt, Err(ErrorKind::Timeout));
    assert_eq!(stopped(failed, unanswered), (0, 1), "failed");
}

#[test]
fn a_stop_drops_the_running_command_and_keeps_the_doubt() {
    for answered in [true, false] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let sequence = sim.dispatch(None, key(true));
        sim.auto = Auto::NONE;
        sim.clear();
        let effects = sim.user(UserEvent::Stop);
        assert!(matches!(effects[0], Effect::DropCommand(id) if id.sequence == sequence));
        assert!(matches!(effects[1], Effect::Release { .. }));
        if answered {
            sim.finish(sequence, Delivery::Unknown);
        }
        sim.wait(STOP_LIMIT_US);
        assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
        let doubt = sim.state.doubt().expect("the result is unknown");
        assert_eq!(doubt.command().sequence, sequence);
        assert_eq!(sim.reports(Report::UnknownResult), 1);
    }
}

#[test]
fn a_stop_before_anything_connected_ends_at_once() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(Some(target()));
    assert_eq!(sim.view().state, SessionState::Discovering);
    sim.user(UserEvent::Stop);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(sim.releases(), 0);
    assert_eq!(State::new().snapshot(), None);
    assert_eq!(sim.session, SESSION);
}
