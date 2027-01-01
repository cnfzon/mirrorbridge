//! What the second and the third independent review of S5 found, at the level of the reducer. Each
//! test failed before its fix, or covers a rule that no other test noticed when it was taken out.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
mod support;

use line::{Act, Look, Try};
use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, Delivery, ErrorKind, RecoveryReason,
    StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, Failure, PipelineHealth, ReadRefusal, RetryStatus,
    StreamEvent, Subsystem, TargetConfirmation, UiEvent, UserEvent,
};
use plan::*;
use support::{
    connect_failed, dpi, key, other_target, portrait, second_target, target, Auto, Sim,
    ALL_VERIFIED, E2, ERROR_KINDS, LANDSCAPE_FRAME, MS, NO_EVIDENCE, PORTRAIT_FRAME,
};

fn status(sim: &Sim) -> RetryStatus {
    sim.state
        .retry_status(Subsystem::Control)
        .expect("a session")
}

/// What the event channel of the current connection says. `None` stands for a lost event.
fn heard_at(sim: &Sim, kind: Option<BackendEventKind>, at_us: u64) -> ControlEvent {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    match kind {
        Some(kind) => sender.send(kind, at_us),
        None => sender.report_lost(1),
    }
    ControlEvent::Observed(Box::new(receiver.read()))
}

fn report(sim: &mut Sim, kind: Option<BackendEventKind>) {
    let event = heard_at(sim, kind, sim.now);
    sim.control(event);
}

fn disconnects(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::Disconnect { .. }))
}

const NO_RELEASE: Auto = Auto {
    release: false,
    ..Auto::ALL
};
const NO_CHECK: Auto = Auto {
    read_state: false,
    ..Auto::ALL
};

fn finish_release(sim: &Sim, began_us: u64, result: Result<(), Failure>) -> ControlEvent {
    let (_, cleanup_id, attempt) = sim.release();
    ControlEvent::CleanupFinished {
        cleanup_id,
        attempt,
        began_us,
        result,
    }
}

/// Time passes until the state asks for the next check. Nobody answers it.
fn until_check(sim: &mut Sim) -> u64 {
    sim.auto = NO_CHECK;
    let reads = |sim: &Sim| sim.count(|effect| matches!(effect, Effect::ReadState { .. }));
    let before = reads(sim);
    while reads(sim) == before {
        sim.run(MS);
    }
    sim.state_request()
}

fn check_fails(sim: &mut Sim, request_id: u64, failure: Failure) {
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us: sim.now,
        result: Err(failure),
    });
}

fn check_works(sim: &mut Sim, request_id: u64) {
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us: sim.now,
        result: Ok(Box::new(sim.state_reading())),
    });
}

/// Control works again after one charged attempt, and nothing is proven for 30 s yet.
fn after_one_attempt(mode: CoordinateMode) -> Sim {
    let mut sim = Sim::active(mode);
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.run(2 * S);
    let found = status(&sim);
    assert_eq!((found.used_attempts, found.is_trying), (1, false));
    assert_eq!(sim.view().control.state, ControlState::Ready);
    sim
}

// --- A click and the answer of a check in one batch (K1) --------------------------------

/// A heartbeat runs, and its good answer comes in the same batch as the click. The user clicks
/// because the phone was locked, or because its metrics were missing.
fn click_during_a_check(mode: CoordinateMode, is_locked: bool) -> Sim {
    let mut sim = Sim::new(mode);
    sim.reports_events = false;
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    assert!(sim.is_open());
    if is_locked {
        sim.locked = Some(true);
    } else {
        sim.metrics = None;
    }
    sim.run(3 * S);
    assert!(!sim.is_open());
    // From now on, nobody answers a check or a connect by itself.
    let request_id = until_check(&mut sim);
    sim.auto.connect = false;
    sim.locked = Some(false);
    if !is_locked {
        sim.metrics = Some(portrait());
    }
    let read = ControlEvent::StateRead {
        request_id,
        began_us: sim.now - 5 * MS,
        result: Ok(Box::new(sim.state_reading())),
    };
    let (session_id, control_epoch) = (sim.session, sim.control_epoch());
    sim.send_batch(vec![
        Event::User {
            session_id,
            event: UserEvent::RetryControl,
        },
        Event::Control {
            session_id,
            control_epoch,
            event: read,
        },
    ]);
    assert_eq!(sim.control_epoch(), control_epoch + 1, "another connection");
    sim
}

/// The first state of a connection comes from its own health check (ADR-0003, ADR-0004), and
/// never from the one before.
#[test]
fn an_old_check_makes_no_new_connection_ready() {
    for (mode, is_locked) in [
        (CoordinateMode::Relative, true),
        (CoordinateMode::Both, true),
        (CoordinateMode::Absolute, true),
        (CoordinateMode::Absolute, false),
    ] {
        let mut sim = click_during_a_check(mode, is_locked);
        assert_eq!(sim.view().control.state, ControlState::Pairing, "{mode:?}");
        sim.connected(); // No check of this connection has an answer.
        sim.run(500 * MS);
        assert!(!sim.is_open(), "{mode:?} {is_locked}");
        let id = sim.submit(None, key(true));
        sim.run(10 * MS);
        assert!(!sim.was_dispatched(id), "{mode:?} {is_locked}");
        // Its own check opens input as always, once the new geometry is known.
        let request_id = sim.state_request();
        sim.auto = Auto::ALL;
        check_works(&mut sim, request_id);
        sim.confirm();
        sim.run(5 * S);
        assert!(sim.is_open(), "{mode:?} {is_locked}: {:?}", sim.causes());
    }
}

// --- The old link in doubt (KI-34, K3) --------------------------------------------------

/// The end of the operation can still be reported on this link, whoever says that only the
/// user can go on: an event, a heartbeat or the release.
#[test]
fn in_doubt_a_final_error_of_the_release_keeps_the_link() {
    for kind in ERROR_KINDS {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = NO_RELEASE;
        sim.clear();
        let sequence = sim.lose_a_command();
        let (epoch, id, attempt) = sim.release();
        sim.finish_cleanup(epoch, id, attempt, Err(kind));
        sim.run(MS);
        assert_eq!(disconnects(&sim), 0, "{kind:?}");
        assert!(sim.has(ClosingCause::ReleasePending), "{kind:?}");
        let state = match kind {
            ErrorKind::AuthExpired => ControlState::Unauthorized,
            ErrorKind::PermissionDenied => ControlState::Failed,
            ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
            | ErrorKind::UnsupportedOperation => ControlState::Unsupported,
            _ => continue,
        };
        assert_eq!(sim.view().control.state, state, "{kind:?}");
        // Now nothing more can come.
        report(
            &mut sim,
            Some(BackendEventKind::OperationEnded {
                command_sequence: sequence,
            }),
        );
        assert!(sim.state.doubt().is_some_and(|doubt| doubt.end_reported()));
        // Except for the release after the end, whatever the first one said (KI-38).
        assert_eq!(disconnects(&sim), 0, "{kind:?}");
        assert_eq!(sim.release(), (epoch, id, attempt + 1), "{kind:?}");
        sim.finish_cleanup(epoch, id, attempt + 1, Err(kind));
        assert_eq!(disconnects(&sim), 1, "{kind:?}");
        assert!(sim.state.doubt().is_some(), "{kind:?}");
        assert!(sim.has(ClosingCause::ReleasePending), "{kind:?}");
    }
}

/// The link stays, but only the user can go on. The good answer of a check that ran before does not
/// change that.
#[test]
fn in_doubt_an_old_check_does_not_undo_a_final_error_of_the_release() {
    for mode in MODES {
        let mut sim = Sim::active(mode);
        let request_id = until_check(&mut sim);
        sim.auto.release = false;
        sim.lose_a_command();
        let (epoch, id, attempt) = sim.release();
        let answer = ErrorKind::PermissionDenied;
        sim.finish_cleanup(epoch, id, attempt, Err(answer));
        assert_eq!(sim.view().control.state, ControlState::Failed, "{mode:?}");
        check_works(&mut sim, request_id);
        assert_eq!(sim.view().control.state, ControlState::Failed, "{mode:?}");
        sim.run(5 * S);
        assert_eq!(sim.view().control.state, ControlState::Failed, "{mode:?}");
    }
}

/// The link stays for one report, and not for new calls: only the user can go on.
#[test]
fn in_doubt_a_kept_link_is_not_asked_for_its_metrics() {
    for (result, reads) in [(Ok(()), 1), (Err(ErrorKind::PermissionDenied), 0)] {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.auto = NO_RELEASE;
        sim.lose_a_command();
        let (epoch, id, attempt) = sim.release();
        sim.finish_cleanup(epoch, id, attempt, result);
        sim.clear();
        sim.set_picture(LANDSCAPE_FRAME);
        sim.frame();
        sim.run(S);
        assert_eq!(disconnects(&sim), 0, "{result:?}");
        let found = sim.count(|effect| matches!(effect, Effect::ReadGeometry { .. }));
        assert_eq!(found.min(1), reads, "{result:?}: {found}");
    }
}

/// A backend without events can never report the end of the operation, so nothing keeps its link.
#[test]
fn a_doubt_does_not_keep_the_link_of_a_backend_without_events() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.reports_events = false;
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.lose_a_command();
    sim.clear();
    let request_id = until_check(&mut sim);
    check_fails(&mut sim, request_id, ErrorKind::AuthExpired.into());
    sim.run(60 * S);
    assert_eq!(sim.view().control.state, ControlState::Unauthorized);
    assert!(sim.state.doubt().is_some());
    assert_eq!(disconnects(&sim), 1, "nobody can report the end");
}

/// The end of an operation can only be reported on its own connection.
#[test]
fn a_doubt_of_an_older_connection_keeps_no_link() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.lose_a_command();
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.run(2 * S);
    assert_eq!((sim.connects(), sim.control_epoch()), (2, 2));
    assert!(sim.state.doubt().is_some());
    sim.clear();
    let request_id = until_check(&mut sim);
    check_fails(&mut sim, request_id, ErrorKind::AuthExpired.into());
    sim.run(60 * S);
    assert_eq!(sim.view().control.state, ControlState::Unauthorized);
    assert_eq!(disconnects(&sim), 1, "nobody can report it on this one");
}

// --- A locked phone (ADR-0024) ----------------------------------------------------------

/// `connect` is refused with a hint of 250 s, and then the first release of the next connection
/// is refused while this happens. The five minutes began with the first refusal and go on.
#[test]
fn a_loss_during_the_refused_release_does_not_begin_new_five_minutes() {
    for (act, expected) in [
        (Act::Unlock, vec![0, 250_000, 250_512, 280_512]),
        (Act::LoseEvents, vec![0, 250_000, 280_000]),
    ] {
        let refused = Try::Fails {
            error: hinted(LOCKED, 250_000),
            after_us: 0,
        };
        let mut tries = vec![Try::lasts(0), refused, REFUSED_RELEASE];
        tries.extend([fails_after(LOCKED, 0); 30]);
        let mut line = quiet_line(tries);
        // The crossing is for a release that fails, and only this one does.
        line.crossing = vec![act];
        let first = run_until_connect(&mut line, 2);
        run(&mut line, 3_600 * S);
        let starts = connects(&line);
        let starts: Vec<_> = starts.iter().map(|at| (at - first) / MS).collect();
        assert_eq!(starts, expected, "{act:?}");
        assert_eq!(control_state(&line), ControlState::Failed);
    }
}

/// When the next start comes after a refused later release. The call begins at 0 and is refused
/// after 10 ms. The unlock is reported before the answer or after it, and its report says when it
/// happened. `lost_us` is when events were lost.
fn start_after(unlock_at: i64, is_heard_later: bool, lost_us: Option<u64>) -> u64 {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.run(S);
    sim.auto = NO_RELEASE;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    let began_us = sim.now;
    let answer = finish_release(&sim, began_us, Err(LOCKED.into()));
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    let mut hear = |sim: &mut Sim, kind: Option<BackendEventKind>, at_us: u64| {
        match kind {
            Some(kind) => sender.send(kind, at_us),
            None => sender.report_lost(1),
        }
        sim.control(ControlEvent::Observed(Box::new(receiver.read())));
    };
    let refused_us = began_us + 10 * MS;
    let unlock_us = began_us.saturating_add_signed(unlock_at);
    let unlocked = Some(BackendEventKind::DeviceUnlocked);
    if let Some(at_us) = lost_us.filter(|at_us| *at_us < 10 * MS) {
        sim.now = began_us + at_us;
        hear(&mut sim, None, 0);
    }
    if !is_heard_later {
        sim.now = sim.now.max(unlock_us);
        hear(&mut sim, unlocked, unlock_us);
    }
    sim.now = refused_us;
    sim.control(answer);
    if let Some(at_us) = lost_us.filter(|at_us| *at_us >= 10 * MS) {
        sim.now = began_us + at_us;
        hear(&mut sim, None, 0);
    }
    if is_heard_later {
        sim.now = (sim.now + 1).max(unlock_us);
        hear(&mut sim, unlocked, unlock_us);
    }
    status(&sim).next_start_us.expect("a plan") - refused_us
}

/// The time in the report counts, and not the time at which it is heard. An unlock from before
/// the refused call is older than the lock that refused it.
#[test]
fn an_unlock_during_the_refused_call_counts_by_its_time() {
    let pace = 30 * S;
    for unlock_at in [0, 1, 5_000, 9_999] {
        for is_heard_later in [false, true] {
            let wait = start_after(unlock_at, is_heard_later, None);
            assert!(wait < 2 * S, "{unlock_at} {is_heard_later}: {wait}");
        }
    }
    for unlock_at in [10_000, 10_001, 90_000] {
        let wait = start_after(unlock_at, true, None);
        assert!(wait < 2 * S, "{unlock_at}: {wait}");
    }
    for unlock_at in [-1, -10_000] {
        assert_eq!(start_after(unlock_at, true, None), pace, "{unlock_at}");
    }
}

/// A loss ended the wait, and the unlock is reported on the old link while it closes. It ends the
/// pace as well as without the loss.
#[test]
fn an_unlock_after_a_loss_still_ends_the_pace() {
    for lost_us in [5_000, 10_000, 12_000] {
        let wait = start_after(15_000, true, Some(lost_us));
        assert!(wait < 2 * S, "{lost_us}: {wait}");
        let wait = start_after(-1, true, Some(lost_us));
        assert!(wait >= 30 * S, "{lost_us}: {wait}");
    }
}

/// Events that nobody read for a second count as lost, also for a refusal (KI-36).
#[test]
fn events_that_nobody_read_count_as_lost_for_the_refusal() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto = NO_RELEASE;
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.clear();
    while sim.connects() == 0 {
        sim.run(MS);
    }
    let answer = finish_release(&sim, sim.now, Err(LOCKED.into()));
    let old = heard_at(&sim, Some(BackendEventKind::GeometryChanged), sim.now);
    sim.now += 1_000 * MS;
    sim.control(old);
    sim.control(answer);
    let found = status(&sim);
    assert_eq!(found.refusals, 1);
    let recovery = sim.view().control.recovery;
    assert_ne!(recovery, Some(RecoveryReason::WaitingForUnlock));
    assert!(found.next_start_us.is_some());
}

/// The five minutes end while an attempt runs. Its connection opens, and then the first release is
/// refused. It would wait for a report on that link, but the pause comes first (A24-26).
#[test]
fn a_refusal_after_the_five_minutes_is_the_pause_and_no_wait() {
    for (start_s, state) in [
        (294, ControlState::Recovering),
        (295, ControlState::Failed),
        (299, ControlState::Failed),
    ] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = Auto {
            connect: false,
            release: false,
            ..Auto::ALL
        };
        report(&mut sim, Some(BackendEventKind::Disconnected));
        sim.run(S);
        let first_us = sim.now;
        let refused = hinted(LOCKED, start_s * 1_000);
        sim.control(connect_failed(refused));
        sim.wait(start_s * S);
        assert_eq!(sim.count(|e| matches!(e, Effect::Connect { .. })), 3);
        sim.wait(4 * S);
        sim.connected();
        let answer = finish_release(&sim, sim.now, Err(LOCKED.into()));
        sim.wait(S);
        assert_eq!(sim.now, first_us + (start_s + 5) * S);
        sim.control(answer);
        assert_eq!(sim.view().control.state, state, "start at {start_s} s");
        assert_eq!(status(&sim).next_start_us, None, "{start_s}");
        let closed = usize::from(state == ControlState::Failed);
        assert_eq!(disconnects(&sim), closed, "{start_s}");
    }
}

/// RT-03-09. The release of a held key fails right before its limit of 1,000 ms. Until then the
/// link stays, and the delay counts from the failure.
#[test]
fn rt_03_09_a_release_that_fails_after_999_ms() {
    let mut line = plan::line(vec![Try::GOOD, Try::GOOD], vec![Look::GOOD]);
    run(&mut line, 3 * S);
    line.release_us = 999 * MS;
    line.later = vec![Err(ErrorKind::Transient.into())];
    line.act(0, Act::Release);
    let began = line.now;
    run(&mut line, 998 * MS);
    assert!(has(&line, ClosingCause::ReleasePending));
    assert_eq!(line.times(line::Seen::Disconnect), []);
    let next = run_until_connect(&mut line, 2);
    assert_eq!(next, began + 999 * MS + control_delay(1, 1));
    assert_eq!(line.times(line::Seen::Disconnect), [began + 999 * MS]);
    assert!(has(&line, ClosingCause::ReleasePending));
    run(&mut line, 3 * S);
    assert!(!has(&line, ClosingCause::ReleasePending));
    assert_eq!(connects(&line).len(), 1);
    assert_eq!(receivers(&line), []);
}

// --- Hints (ADR-0026) -------------------------------------------------------------------

/// A check that does not end the link delays nothing.
#[test]
fn the_hint_of_a_first_failed_check_delays_nothing() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let request_id = until_check(&mut sim);
    let failure = hinted(ErrorKind::Transient, 250_000).into();
    check_fails(&mut sim, request_id, failure);
    sim.auto = Auto::ALL;
    sim.run(20 * S);
    assert_eq!(sim.view().control.state, ControlState::Ready);
    report(&mut sim, Some(BackendEventKind::Disconnected));
    let next = status(&sim).next_start_us;
    assert!(next.is_some_and(|at| at <= sim.now + 600 * MS), "{next:?}");
}

#[test]
fn the_hint_of_a_stale_session_counts_like_that_of_a_lost_transport() {
    for kind in [LOST, ErrorKind::StaleSession] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let sequence = sim.dispatch(None, key(true));
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::NotSent,
            error: Some(hinted(kind, 20_000).into()),
            longest_us: None,
        });
        let next = status(&sim).next_start_us;
        assert_eq!(next, Some(sim.now + 20 * S), "{kind:?}");
    }
}

/// A read of the barrier had not returned when the link ended.
#[test]
fn the_hint_of_a_lost_read_of_the_barrier_moves_the_plan() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    sim.auto = Auto {
        read_geometry: false,
        ..Auto::ALL
    };
    sim.clear();
    sim.set_picture(LANDSCAPE_FRAME);
    sim.frame();
    sim.run(200 * MS);
    let request_id = sim.geometry_request();
    report(&mut sim, Some(BackendEventKind::Disconnected));
    // The phone turns back, so nobody waits for that read any more.
    sim.set_picture(PORTRAIT_FRAME);
    let mut reading = sim.geometry_reading();
    reading.metrics = None;
    reading.refusal = Some(ReadRefusal {
        failure: hinted(LOST, 20_000).into(),
        began_us: sim.now,
    });
    sim.control(ControlEvent::GeometryRead {
        request_id,
        reading,
    });
    assert_eq!(status(&sim).next_start_us, Some(sim.now + 20 * S));
}

/// Control waits for a reported unlock, and a read of the barrier is still open. Its hint comes
/// after the unlock. The limit of 300 s counts from the refusal, which was the first failure of
/// this wait, and not from the unlock (ADR-0026, point 6).
#[test]
fn the_limit_of_a_late_hint_counts_from_the_refusal() {
    // The hint is heard 20 ms after the refusal.
    for (hint_ms, is_over) in [(299_980, false), (299_981, true)] {
        let mut sim = Sim::active(CoordinateMode::Absolute);
        sim.auto = Auto {
            read_geometry: false,
            release: false,
            ..Auto::ALL
        };
        sim.clear();
        sim.set_picture(LANDSCAPE_FRAME);
        sim.frame();
        sim.run(200 * MS);
        let request_id = sim.geometry_request();
        sim.set_picture(PORTRAIT_FRAME);
        let mut reading = sim.geometry_reading();
        reading.metrics = None;
        let refused = finish_release(&sim, sim.now, Err(LOCKED.into()));
        sim.control(refused);
        let refused_us = sim.now;
        assert_eq!(
            sim.view().control.recovery,
            Some(RecoveryReason::WaitingForUnlock)
        );
        sim.now += 10 * MS;
        report(&mut sim, Some(BackendEventKind::DeviceUnlocked));
        assert!(status(&sim).next_start_us.is_some());
        sim.now += 10 * MS;
        reading.refusal = Some(ReadRefusal {
            failure: hinted(LOST, hint_ms).into(),
            began_us: refused_us,
        });
        sim.control(ControlEvent::GeometryRead {
            request_id,
            reading,
        });
        let next = (!is_over).then_some(refused_us + 300_000 * MS);
        assert_eq!(status(&sim).next_start_us, next, "{hint_ms}");
        let is_failed = sim.view().control.state == ControlState::Failed;
        assert_eq!(is_failed, is_over, "{hint_ms}");
    }
}

/// The link of an automatic attempt fails while its first release runs, and then the locked phone
/// refuses that release. The attempt failed with its link, so it is charged, and no pace of 30 s
/// follows (ADR-0024).
#[test]
fn a_refusal_on_a_link_that_failed_before_is_charged() {
    let mut sim = Sim::active(CoordinateMode::Absolute);
    sim.auto = Auto {
        read_geometry: false,
        release: false,
        ..Auto::ALL
    };
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.run(2 * S);
    let found = status(&sim);
    assert_eq!((found.used_attempts, found.is_trying), (0, true));
    let refused = finish_release(&sim, sim.now, Err(LOCKED.into()));
    let request_id = sim.geometry_request();
    let mut reading = sim.geometry_reading();
    reading.metrics = None;
    reading.refusal = Some(ReadRefusal {
        failure: LOST.into(),
        began_us: sim.now,
    });
    sim.control(ControlEvent::GeometryRead {
        request_id,
        reading,
    });
    sim.control(refused);
    let found = status(&sim);
    assert_eq!((found.used_attempts, found.is_trying), (1, false));
    let next = found.next_start_us.expect("a plan") - sim.now;
    assert!((800 * MS..=1_200 * MS).contains(&next), "{next}");
}

/// The check has ended with its first answer, so a second one is nothing new, whatever it says.
#[test]
fn a_second_answer_of_a_check_brings_no_hint() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let request_id = until_check(&mut sim);
    check_fails(
        &mut sim,
        request_id,
        hinted(ErrorKind::Timeout, 20_000).into(),
    );
    report(&mut sim, Some(BackendEventKind::Disconnected));
    let next = status(&sim).next_start_us;
    assert!(next.is_some_and(|at_us| at_us < sim.now + S), "{next:?}");
    check_fails(
        &mut sim,
        request_id,
        hinted(ErrorKind::Timeout, 20_000).into(),
    );
    assert_eq!(status(&sim).next_start_us, next);
}

// --- The healthy span of control (ADR-0025) ---------------------------------------------

const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Both,
    CoordinateMode::Absolute,
];

/// In every mode, heartbeats renew the budget, and not before about 30 s. The exact limit has tests
/// of its own.
#[test]
fn control_earns_its_budget_in_every_mode() {
    for mode in MODES {
        let mut sim = after_one_attempt(mode);
        let began_us = sim.now;
        while status(&sim).used_attempts > 0 {
            sim.run(MS);
            assert!(sim.now < began_us + 40 * S, "{mode:?}");
        }
        // It took the two seconds before this function too, and one heartbeat at most.
        let lasted = sim.now - began_us;
        assert!((27 * S..=32 * S).contains(&lasted), "{mode:?}: {lasted}");
    }
}

/// Missing metrics close input in the mode `Absolute`, but the connection is healthy.
#[test]
fn missing_metrics_do_not_break_the_span() {
    for mode in MODES {
        let mut sim = after_one_attempt(mode);
        sim.run(10 * S);
        let metrics = sim.metrics.take();
        sim.run(5 * S);
        let state = if mode == CoordinateMode::Absolute {
            ControlState::Recovering
        } else {
            ControlState::Ready
        };
        assert_eq!(sim.view().control.state, state, "{mode:?}");
        sim.metrics = metrics;
        sim.run(17 * S);
        assert_eq!(status(&sim).used_attempts, 0, "{mode:?}");
    }
}

/// A check that was replaced and fails is a failed heartbeat too.
#[test]
fn a_late_failed_check_breaks_the_span() {
    for (fails, used) in [(false, 0), (true, 1)] {
        let mut sim = after_one_attempt(CoordinateMode::Relative);
        sim.run(20 * S);
        let old = until_check(&mut sim);
        // Lost events: a proof replaces the check that still runs.
        report(&mut sim, None);
        let new = sim.state_request();
        assert_ne!(new, old);
        if fails {
            check_fails(&mut sim, old, ErrorKind::Timeout.into());
        }
        sim.auto = Auto::ALL;
        check_works(&mut sim, new);
        sim.run(12 * S);
        let found = status(&sim).used_attempts;
        assert_eq!(found, used, "the old check fails: {fails}");
    }
}

/// The proof that completes the 30 s arrives while the last release runs, and it says that the
/// phone is locked, so the budget waits for the unlock. Then the release fails in doubt. That
/// breaks the span, so the unlock renews nothing (ADR-0025, row 12).
#[test]
fn a_release_that_fails_during_a_lock_breaks_the_complete_span() {
    for (fails, used) in [(false, 0), (true, 1)] {
        let mut sim = after_one_attempt(CoordinateMode::Relative);
        sim.confirm();
        sim.run(100 * MS);
        assert!(sim.is_open(), "{:?}", sim.causes());
        // One check before the budget comes back.
        let mut before = sim.clone();
        while status(&sim).used_attempts > 0 {
            before = sim.clone();
            sim.run(MS);
        }
        let mut sim = before;
        sim.auto = Auto::NONE;
        sim.wait(MS);
        let request_id = sim.state_request();
        assert_eq!(status(&sim).used_attempts, 1);
        sim.lose_a_command();
        let (epoch, id, attempt) = sim.release();
        sim.locked = Some(true);
        check_works(&mut sim, request_id);
        assert_eq!(status(&sim).used_attempts, 1, "locked");
        let failure = Err(ErrorKind::Transient);
        let result = if fails { failure } else { Ok(()) };
        sim.finish_cleanup(epoch, id, attempt, result);
        sim.auto = Auto::ALL;
        sim.locked = Some(false);
        report(&mut sim, Some(BackendEventKind::DeviceUnlocked));
        sim.run(3 * S);
        assert!(!sim.has(ClosingCause::DeviceLocked));
        assert_eq!(status(&sim).used_attempts, used, "it fails: {fails}");
    }
}

/// A reconnect breaks the span of the stream also if the picture recovers before it starts. Without
/// evidence support, nothing else happens between the last frame and the plan.
#[test]
fn a_planned_reconnect_breaks_the_span_of_the_stream() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = NO_EVIDENCE;
    sim.start(None);
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    // A later attempt has a longer delay than 2,000 ms, so its plan can be seen.
    for _ in 0..3 {
        sim.stream(StreamEvent::TransportClosed);
        sim.reconnect_stream(None);
    }
    let stream = |sim: &Sim| {
        let status = sim.state.retry_status(Subsystem::Stream);
        status.expect("a session")
    };
    sim.run(20 * S);
    sim.stream(StreamEvent::FramesMissing);
    sim.wait(2 * S);
    assert!(stream(&sim).next_start_us.is_some());
    sim.frame();
    assert!(stream(&sim).next_start_us.is_none());
    let used = stream(&sim).used_attempts;
    assert!(used > 0);
    sim.run(29 * S);
    assert_eq!(stream(&sim).used_attempts, used);
    sim.run(2 * S);
    assert_eq!(stream(&sim).used_attempts, 0);
}

/// The message that completes the 30 s and the close come in one batch. If the message was first,
/// the budget is new and the next attempt has no delay. If the close was first, nothing is left to
/// prove. The judge had overlooked the first case, and another seed found it.
#[test]
fn a_proof_and_a_close_in_one_batch_count_in_their_order() {
    for (is_proof_first, starts_us) in [(true, 0), (false, 800 * MS)] {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.support = E2;
        sim.verify(ALL_VERIFIED);
        sim.start(None);
        sim.go_live();
        sim.stream(StreamEvent::TransportClosed);
        assert!(sim.reconnects(Subsystem::Stream), "at once");
        sim.connect_sender(None);
        sim.pipeline(PipelineHealth::Healthy);
        sim.frame();
        sim.prove(1);
        assert_eq!(sim.view().presentation.stream, StreamState::Live);
        let live = sim.now;
        while sim.now + 200 * MS < live + 30 * S {
            sim.run(100 * MS);
        }
        sim.now = live + 30 * S;
        let event = |event| Event::Stream {
            session_id: sim.session,
            stream_epoch: sim.stream_epoch(),
            event,
        };
        let mut news = vec![
            event(StreamEvent::PeriodicMessage {
                received_us: sim.now,
            }),
            event(StreamEvent::TransportClosed),
        ];
        if !is_proof_first {
            news.reverse();
        }
        let lost = sim.now;
        sim.send_batch(news);
        let status = sim.state.retry_status(Subsystem::Stream);
        let next = status.and_then(|status| status.next_start_us);
        if starts_us == 0 {
            assert!(sim.reconnects(Subsystem::Stream), "at once");
            assert_eq!(next, None);
        } else {
            assert!(next >= Some(lost + starts_us), "{next:?} after {lost}");
        }
    }
}

/// Every error of a proof breaks the span, except that the phone is locked.
#[test]
fn a_proof_that_ends_with_new_abilities_breaks_the_span() {
    for (fails, used) in [(false, 0), (true, 1)] {
        let mut sim = after_one_attempt(CoordinateMode::Relative);
        sim.run(20 * S);
        sim.auto = NO_CHECK;
        report(&mut sim, None);
        let request_id = sim.state_request();
        if fails {
            check_fails(&mut sim, request_id, ErrorKind::CapabilityChanged.into());
        } else {
            check_works(&mut sim, request_id);
        }
        sim.auto = Auto::ALL;
        sim.run(12 * S);
        assert_eq!(sim.view().control.state, ControlState::Ready);
        let found = status(&sim).used_attempts;
        assert_eq!(found, used, "the proof fails: {fails}");
    }
}

// --- The first picture (ADR-0027) -------------------------------------------------------

/// Four senders end 1 s after they connected. The fifth start waits for 6.4 s or more, so the
/// limit of the fourth sender would pass in between. It is dropped with that sender.
#[test]
fn a_planned_reconnect_has_no_limit_for_the_first_picture() {
    let mut looks = vec![Look::NoPicture { closes_us: Some(S) }; 5];
    looks.push(Look::Nobody);
    let mut line = plan::line(Vec::new(), looks);
    let mut longest = 0;
    for _ in 0..4_000 {
        run(&mut line, 10 * MS);
        let found = plan::stream(&line);
        if found.next_start_us.is_some() {
            assert_eq!(plan::stream_state(&line), StreamState::Recovering);
            longest = longest.max(found.used_attempts);
        }
    }
    assert_eq!(longest, 4);
}

/// In doubt, the user chooses another target while the release runs, and the release ends with an
/// error that only the user can resolve. It is about the old backend, so the choice stands.
#[test]
fn in_doubt_the_choice_of_the_user_survives_a_final_release() {
    for next in [other_target(), second_target()] {
        for kind in [
            ErrorKind::AuthExpired,
            ErrorKind::PermissionDenied,
            ErrorKind::HardwareUnsupported,
        ] {
            let mut sim = Sim::active(CoordinateMode::Relative);
            sim.auto = NO_RELEASE;
            sim.clear();
            sim.lose_a_command();
            let (epoch, id, attempt) = sim.release();
            sim.user(UserEvent::SelectControl(next));
            assert_eq!(sim.connects(), 0, "the release still runs");
            sim.auto = Auto::ALL;
            sim.finish_cleanup(epoch, id, attempt, Err(kind));
            sim.run(5 * S);
            assert_eq!(sim.connects(), 1, "{kind:?}");
            let state = sim.view().control.state;
            assert_eq!(state, ControlState::Recovering, "{kind:?}");
            assert!(!status(&sim).is_trying, "{kind:?}: its check has answered");
        }
    }
}

/// The release was lost with its link, and its final error arrives in the same moment as the new
/// choice of the user. It is about the old connection, so the choice stands.
#[test]
fn the_choice_of_the_user_survives_the_final_error_of_a_lost_release() {
    let choices = [
        UserEvent::RetryControl,
        UserEvent::SelectControl(second_target()),
    ];
    for choice in choices {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = NO_RELEASE;
        sim.clear();
        sim.ui(UiEvent::DpiChanged(dpi(144)));
        let answer = finish_release(&sim, sim.now, Err(ErrorKind::PermissionDenied.into()));
        report(&mut sim, Some(BackendEventKind::Disconnected));
        let (session_id, control_epoch) = (sim.session, sim.control_epoch());
        sim.auto = Auto::ALL;
        sim.send_batch(vec![
            Event::User {
                session_id,
                event: choice,
            },
            Event::Control {
                session_id,
                control_epoch,
                event: answer,
            },
        ]);
        assert_eq!(sim.connects(), 1, "{choice:?}");
        assert!(!sim.view().control.state.eq(&ControlState::Failed));
    }
}

/// The answer of a check says that the authorization is gone, and the user retries in the same
/// moment. Bad news come first, in any order of arrival, and without authorization nothing is
/// tried again. Another error only ends the link that the user leaves anyway.
#[test]
fn bad_news_count_before_a_retry_of_the_same_batch() {
    for (kind, connects, state) in [
        (ErrorKind::AuthExpired, 0, ControlState::Unauthorized),
        (LOST, 1, ControlState::Pairing),
    ] {
        for is_first in [false, true] {
            let mut sim = Sim::new(CoordinateMode::Relative);
            sim.reports_events = false;
            sim.start(Some(target()));
            sim.go_live();
            sim.locked = Some(true);
            sim.run(3 * S);
            let request_id = until_check(&mut sim);
            sim.auto = Auto::NONE;
            sim.clear();
            let (session_id, control_epoch) = (sim.session, sim.control_epoch());
            let retry = Event::User {
                session_id,
                event: UserEvent::RetryControl,
            };
            let news = Event::Control {
                session_id,
                control_epoch,
                event: ControlEvent::StateRead {
                    request_id,
                    began_us: sim.now,
                    result: Err(kind.into()),
                },
            };
            let mut events = vec![retry, news];
            if is_first {
                events.reverse();
            }
            sim.send_batch(events);
            assert_eq!(sim.view().control.state, state, "{kind:?} {is_first}");
            assert_eq!(sim.connects(), 0, "the old link closes first");
            sim.control(ControlEvent::Disconnected);
            assert_eq!(sim.view().control.state, state, "{kind:?} {is_first}");
            assert_eq!(sim.connects(), connects, "{kind:?} {is_first}");
        }
    }
}

/// The user confirms the target and retries in the same moment. The confirmation names the old
/// connection, so it says nothing about the next one.
#[test]
fn a_confirmation_of_the_old_connection_ends_with_a_retry() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(Some(target()));
    sim.go_live();
    sim.locked = Some(true);
    sim.run(3 * S);
    let session_id = sim.session;
    let retry = Event::User {
        session_id,
        event: UserEvent::RetryControl,
    };
    let old = TargetConfirmation::for_test(session_id, sim.stream_epoch(), sim.control_epoch());
    let ignored = sim.state.counters().ignored;
    sim.clear();
    sim.send_batch(vec![Event::TargetConfirmed(old), retry]);
    assert_eq!(sim.connects(), 1);
    assert_eq!(sim.state.counters().ignored, ignored + 1);
    assert!(sim.has(ClosingCause::TargetUnconfirmed));
    sim.run(MS);
    sim.confirm();
    assert!(!sim.has(ClosingCause::TargetUnconfirmed));
}

/// The user chooses another target while a command runs, and then the old link ends. The state
/// stays the one of the choice, because this is no reconnect.
#[test]
fn the_end_of_the_old_link_does_not_hide_the_choice() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.connect = false;
    let sequence = sim.dispatch(None, key(true));
    sim.clear();
    sim.user(UserEvent::SelectControl(second_target()));
    report(&mut sim, Some(BackendEventKind::Disconnected));
    assert_eq!(sim.connects(), 0, "the command has not ended");
    assert_eq!(sim.view().control.state, ControlState::Pairing);
    sim.finish(sequence, Delivery::NotSent);
    assert_eq!(sim.connects(), 1);
    assert_eq!(sim.view().control.state, ControlState::Pairing);
}

/// The user chooses another target in the turn in which the old one refuses the connection for good.
/// The error is about the old target, so the choice stands. The judge had overlooked that, and
/// another seed found it.
#[test]
fn the_choice_of_the_user_survives_the_final_error_of_the_old_target() {
    for kind in [
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::HardwareUnsupported,
    ] {
        for comes_first in [false, true] {
            let mut sim = Sim::new(CoordinateMode::Relative);
            sim.auto.connect = false;
            sim.start(Some(target()));
            sim.go_live();
            let mut batch = vec![
                Event::Control {
                    session_id: sim.session,
                    control_epoch: 1,
                    event: connect_failed(kind),
                },
                Event::User {
                    session_id: sim.session,
                    event: UserEvent::SelectControl(second_target()),
                },
            ];
            if comes_first {
                batch.reverse();
            }
            sim.auto = Auto::ALL;
            sim.clear();
            sim.send_batch(batch);
            assert_eq!(sim.connects(), 1, "{kind:?}");
            sim.run(S);
            assert_eq!(sim.view().control.state, ControlState::Ready, "{kind:?}");
        }
    }
}

/// The session stops, so the final error of a release that was lost before is not news any more.
#[test]
fn a_stopping_session_ignores_the_final_error_of_a_lost_release() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto = Auto::NONE;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    let answer = finish_release(&sim, sim.now, Err(ErrorKind::PermissionDenied.into()));
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.user(UserEvent::Stop);
    let (state, stale) = (sim.view().control.state, sim.state.counters().stale);
    sim.control(answer);
    assert_eq!(sim.view().control.state, state);
    assert_eq!(sim.state.counters().stale, stale + 1);
}

/// The first release of an automatic attempt begins at 0 and is refused after 10 ms. `during` and
/// `later` are the news before and after the refusal: the time of an unlock relative to the start
/// of the release, or `None` for a lost event. Returns the time from the refusal to the next start.
fn after_the_first_release(during: &[Option<i64>], later: &[Option<i64>]) -> u64 {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.run(S);
    sim.auto = NO_RELEASE;
    sim.clear();
    report(&mut sim, Some(BackendEventKind::Disconnected));
    while sim.releases() == 0 {
        sim.run(MS);
    }
    let began_us = sim.now;
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    let mut hear = |sim: &mut Sim, news: &[Option<i64>]| {
        for unlock in news {
            sim.now += MS;
            match unlock {
                None => sender.report_lost(1),
                Some(at) => {
                    let at_us = began_us.saturating_add_signed(*at);
                    sender.send(BackendEventKind::DeviceUnlocked, at_us);
                }
            }
            sim.control(ControlEvent::Observed(Box::new(receiver.read())));
        }
    };
    hear(&mut sim, during);
    sim.now = began_us + 10 * MS;
    let refused_us = sim.now;
    let refused = finish_release(&sim, began_us, Err(LOCKED.into()));
    sim.control(refused);
    assert_eq!(status(&sim).refusals, 1);
    hear(&mut sim, later);
    status(&sim).next_start_us.expect("a plan") - refused_us
}

/// The time in the report counts for the first release of an attempt too, and not only for a later
/// one: from the start of the refused call on, the unlock ends the 30 s.
#[test]
fn an_unlock_during_the_refused_first_release_counts_by_its_time() {
    for at in [0, 1, 5_000, 9_999] {
        let wait = after_the_first_release(&[], &[Some(at)]);
        assert!(wait < 2 * S, "{at}: {wait}");
    }
    let wait = after_the_first_release(&[], &[Some(-1)]);
    assert!(wait > 25 * S, "an older one: {wait}");
}

/// An unlock and a loss while the refused call runs. The unlock was reported, so the 30 s do not
/// apply, whatever else is missing.
#[test]
fn a_loss_does_not_hide_an_unlock_of_the_same_call() {
    for news in [[None, Some(500)], [Some(500), None]] {
        let wait = after_the_first_release(&news, &[]);
        assert!(wait < 2 * S, "{news:?}: {wait}");
    }
    assert!(after_the_first_release(&[None], &[]) > 25 * S);
}

/// A backend with a wrong clock dates the unlock a minute ahead. It counts like one of this moment.
#[test]
fn an_unlock_from_the_future_ends_the_pace() {
    let wait = after_the_first_release(&[], &[Some(60_000_000)]);
    assert!(wait < 2 * S, "{wait}");
}

/// The authorization of the old backend ends after the user has chosen another target, and before
/// the old link is free. The next backend has an authorization of its own.
#[test]
fn the_choice_of_the_user_survives_the_lost_authorization_of_the_old_backend() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto = NO_RELEASE;
    sim.clear();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    let (epoch, id, attempt) = sim.release();
    let lost = heard_at(&sim, Some(BackendEventKind::AuthorizationLost), sim.now);
    sim.user(UserEvent::SelectControl(other_target()));
    assert_eq!(sim.connects(), 0, "the release still runs");
    sim.control(lost);
    sim.auto = Auto::ALL;
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    sim.run(5 * S);
    assert_eq!(sim.connects(), 1);
    assert_eq!(sim.view().control.state, ControlState::Ready);
}

/// The same in the random world, with its judge. No random run of 4,000 cases met this sequence,
/// and the full size did.
#[test]
fn the_judge_knows_that_the_user_has_chosen() {
    let mut line = line(vec![Try::GOOD, Try::GOOD], vec![Look::GOOD]);
    run(&mut line, 3 * S);
    line.release_us = 900 * MS;
    line.act(0, Act::Release);
    line.act(100 * MS, Act::Select(1));
    line.act(200 * MS, Act::AuthorizationLost);
    assert_eq!(line.run(5 * S), Ok(()));
    assert_eq!(line.sim.view().control.state, ControlState::Ready);
}

/// In one moment, a heartbeat is due and something makes a release necessary, so both calls begin.
/// The check finds the phone not locked, and then the locked phone refuses the release. Returns
/// how long the next start waits after that.
fn after_a_check_during_the_release(event: fn(&Sim) -> Event) -> u64 {
    let reads = |sim: &Sim| sim.count(|effect| matches!(effect, Effect::ReadState { .. }));
    let quiet = || {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = Auto {
            read_state: false,
            ..NO_RELEASE
        };
        sim
    };
    let mut sim = quiet();
    let before = reads(&sim);
    let steps = (1..5_000).find(|_| {
        sim.run(MS);
        reads(&sim) > before
    });
    let steps = steps.expect("a heartbeat");
    let mut sim = quiet();
    (1..steps).for_each(|_| sim.run(MS));
    assert_eq!(reads(&sim), before, "it is not due yet");
    sim.now += MS;
    let news = event(&sim);
    sim.send(news);
    assert_eq!(reads(&sim), before + 1);
    let began_us = sim.now;
    let request_id = sim.state_request();
    check_works(&mut sim, request_id);
    let refused = finish_release(&sim, began_us, Err(LOCKED.into()));
    sim.control(refused);
    status(&sim).next_start_us.expect("a plan") - began_us
}

/// The check counts like a reported unlock, so the 30 s do not apply. But if events are lost after
/// it became due, it may have seen the time before them, so it proves nothing and the 30 s apply.
/// The random world met that only with other seeds, and its judge believed the check.
#[test]
fn a_check_that_a_loss_made_void_is_no_unlock() {
    let wait = after_a_check_during_the_release(|sim| Event::Ui {
        session_id: sim.session,
        event: UiEvent::DpiChanged(dpi(144)),
    });
    assert!(wait < 2 * S, "{wait}");
    let wait = after_a_check_during_the_release(|sim| Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event: heard_at(sim, None, sim.now),
    });
    assert_eq!(wait, 30 * S);
}

/// The same with the judge: the heartbeat is due in the batch that brings the loss. The time of
/// the answer comes from a random run.
#[test]
fn the_judge_does_not_believe_a_void_check() {
    let mut met = 0;
    for offset in 0..12 {
        let mut line = line(vec![Try::GOOD], vec![Look::GOOD]);
        line.late_us = 200 * MS;
        line.release_us = 900 * MS;
        line.later = vec![Err(LOCKED.into())];
        line.act(3 * S, Act::Release);
        line.act(5 * S + offset * 100 * MS, Act::LoseEvents);
        assert_eq!(line.run(40 * S), Ok(()), "{offset}");
        met += u32::from(line.met.contains("a check: void from the start"));
    }
    assert!(met > 0);
}
