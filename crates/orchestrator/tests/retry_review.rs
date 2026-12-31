//! What the independent review of S5 found, at the level of the reducer. Each test failed before
//! its fix, or covers a rule that no other test noticed when it was taken out.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
mod support;

use line::{Act, End, Look, Seen, Try};
use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, Delivery, ErrorKind, RecoveryReason,
    StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    next_deadline, reduce_batch, ClosingCause, ControlEvent, Effect, Event, EvidenceSupport,
    Failure, PipelineHealth, RetryStatus, State, StreamEvent, Subsystem, TestCounter, UiEvent,
    UserEvent,
};
use plan::*;
use support::{button, dpi, key, Auto, Sim, ALL_VERIFIED, E1, E2, MS};

fn status(sim: &Sim, side: Subsystem) -> RetryStatus {
    sim.state.retry_status(side).expect("a session")
}

/// What the event channel of the current connection says. `None` stands for a lost event.
fn heard(sim: &Sim, kind: Option<BackendEventKind>) -> ControlEvent {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    match kind {
        Some(kind) => sender.send(kind, sim.now),
        None => sender.report_lost(1),
    }
    ControlEvent::Observed(Box::new(receiver.read()))
}

fn report(sim: &mut Sim, kind: Option<BackendEventKind>) {
    let event = heard(sim, kind);
    sim.control(event);
}

fn disconnects(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::Disconnect { .. }))
}

const NO_RELEASE: Auto = Auto {
    release: false,
    ..Auto::ALL
};

/// A window with another scaling closes input, so what may be pressed is released.
fn begin_release(sim: &mut Sim) -> (u64, u64, u32) {
    sim.auto = NO_RELEASE;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.release()
}

fn finish_release(sim: &Sim, result: Result<(), Failure>) -> ControlEvent {
    let (_, cleanup_id, attempt) = sim.release();
    ControlEvent::CleanupFinished {
        cleanup_id,
        attempt,
        began_us: sim.now,
        result,
    }
}

// --- The health of the stream (ADR-0025) ------------------------------------------------

/// One attempt is charged, and the stream has just become `Live` again.
fn stream_after_one_attempt(evidence: EvidenceSupport) -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = evidence;
    sim.verify(ALL_VERIFIED);
    sim.start(None);
    sim.go_live();
    sim.stream(StreamEvent::TransportClosed);
    sim.reconnect_stream(None);
    assert_eq!(sim.view().presentation.stream, StreamState::Live);
    assert_eq!(status(&sim, Subsystem::Stream).used_attempts, 1);
    sim
}

/// A `Dead` that ends after a moment looks like a short `Stalled`, but it breaks the span.
#[test]
fn a_dead_transport_breaks_the_healthy_span() {
    for evidence in [E1, E2] {
        for (silent_us, used) in [(970 * MS, 0), (1_001 * MS, 1), (1_900 * MS, 1)] {
            let mut sim = stream_after_one_attempt(evidence);
            sim.run(20 * S);
            sim.prove(1);
            sim.wait(silent_us);
            sim.prove(1);
            sim.run(12 * S);
            assert_eq!(sim.view().presentation.stream, StreamState::Live);
            let found = status(&sim, Subsystem::Stream).used_attempts;
            assert_eq!(found, used, "{evidence:?}, silent for {silent_us} us");
            // The next span is as good as the first one.
            sim.run(20 * S);
            assert_eq!(status(&sim, Subsystem::Stream).used_attempts, 0);
        }
    }
}

#[test]
fn a_stream_that_dies_every_second_never_earns_a_budget() {
    let mut sim = stream_after_one_attempt(E2);
    for _ in 0..120 {
        sim.wait(1_001 * MS);
        let received_us = sim.now;
        sim.stream(StreamEvent::PeriodicMessage { received_us });
    }
    assert_eq!(status(&sim, Subsystem::Stream).used_attempts, 1);
}

/// Two charged attempts, and then a picture. Evidence every 400 ms for 32 s. After 15 s, the
/// pipeline is broken for this long. Returns the used attempts and the longest `Stalled`.
fn stream_with_a_broken_picture(broken_us: u64) -> (u8, u64) {
    let looks = vec![Look::lasts(0), Look::lasts(0), Look::GOOD];
    let mut line = line(Vec::new(), looks);
    while receivers(&line).len() < 2 || stream_state(&line) != StreamState::Live {
        run(&mut line, MS);
    }
    let mut state: State = line.state().clone();
    let used = |state: &State| {
        let status = state.retry_status(Subsystem::Stream);
        status.expect("a session").used_attempts
    };
    assert_eq!(used(&state), 2);
    let begin = line.now;
    let mut news: Vec<(u64, StreamEvent)> = (1..80)
        .map(|n| begin + n * 400 * MS)
        .map(|received_us| (received_us, StreamEvent::PeriodicMessage { received_us }))
        .collect();
    let health = StreamEvent::PipelineChanged;
    news.push((begin + 15 * S, health(PipelineHealth::Impaired)));
    news.push((begin + 15 * S + broken_us, health(PipelineHealth::Healthy)));
    news.sort_by_key(|(at_us, _)| *at_us);
    let (mut stalled, mut longest) = (None, 0);
    let mut look = |state: &State, now: u64| {
        let view = state.snapshot().expect("a session");
        if view.presentation.stream == StreamState::Stalled {
            stalled.get_or_insert(now);
        } else if let Some(since) = stalled.take() {
            longest = longest.max(now - since);
        }
    };
    for (at_us, event) in news {
        while let Some(due) = next_deadline(&state).filter(|due| *due < at_us) {
            state = reduce_batch(&state, vec![Event::Tick], due).next;
            look(&state, due);
        }
        state = reduce_batch(&state, vec![of_stream(&line, event)], at_us).next;
        look(&state, at_us);
    }
    (used(&state), longest)
}

#[test]
fn a_picture_that_stands_still_for_999_and_for_1000_ms() {
    assert_eq!(stream_with_a_broken_picture(999 * MS), (0, 999 * MS));
    assert_eq!(stream_with_a_broken_picture(1_000 * MS), (2, 1_000 * MS));
}

// --- The first picture (ADR-0027) -------------------------------------------------------

#[test]
fn a_damaged_frame_is_no_first_picture() {
    let looks = vec![Look::NoPicture { closes_us: None }, Look::Nobody];
    let mut line = line(Vec::new(), looks);
    run(&mut line, 4 * S);
    let mut frame = line.sim.next_frame();
    frame.random_access = false;
    frame.received_us = line.now;
    let news = [
        StreamEvent::FramesMissing,
        StreamEvent::FramePresented(frame),
    ];
    let news = news.map(|event| of_stream(&line, event));
    let (mut state, _) = batch(&line, news.into(), line.now);
    let shown = |state: &State| state.snapshot().expect("a session").presentation.stream;
    assert_ne!(shown(&state), StreamState::Live);
    let mut now = line.now;
    for _ in 0..4 {
        now += 400 * MS;
        let message = of_stream(&line, StreamEvent::PeriodicMessage { received_us: now });
        state = reduce_batch(&state, vec![message], now).next;
    }
    assert_eq!(shown(&state), StreamState::Discovering);
}

/// ADR-0002, point 4, row 3 goes first: a picture that stays broken for 2,000 ms needs another
/// stream. That is an automatic start, also if the user has just called.
#[test]
fn a_picture_that_stays_broken_is_rebuilt_before_the_limit() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E2;
    sim.start(None);
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    let connected = sim.now;
    sim.stream(StreamEvent::FramesMissing);
    let mut frame = sim.next_frame();
    frame.random_access = false;
    sim.present_frame(frame);
    sim.run(4_990 * MS);
    let found = status(&sim, Subsystem::Stream);
    assert_eq!(sim.receiver_starts(), [connected + 2_000 * MS]);
    assert_eq!((found.automatic_starts, found.used_attempts), (1, 0));
}

/// Without a number, there is no request. That is the end, and no endless `Recovering`.
#[test]
fn a_stream_without_a_number_left_gives_up() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E2;
    sim.start(None);
    sim.go_live();
    sim.state = sim.state.clone().with_remaining(TestCounter::RequestId, 0);
    sim.stream(StreamEvent::TransportClosed);
    assert_eq!(sim.view().presentation.stream, StreamState::Failed);
}

// --- The health of control (ADR-0025) ---------------------------------------------------

/// Row 12 of the table: a release that failed breaks the span until one succeeds, also in doubt,
/// where the connection stays.
#[test]
fn a_failed_release_in_doubt_stops_the_proofs() {
    for (fails, used) in [(false, 0), (true, 1)] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        report(&mut sim, Some(BackendEventKind::Disconnected));
        sim.run(3 * S);
        assert_eq!(status(&sim, Subsystem::Control).used_attempts, 1);
        sim.confirm();
        sim.run(100 * MS);
        assert!(sim.is_open(), "{:?}", sim.causes());
        sim.auto = NO_RELEASE;
        sim.clear();
        sim.lose_a_command();
        let (epoch, id, attempt) = sim.release();
        let result = if fails {
            Err(ErrorKind::Transient)
        } else {
            Ok(())
        };
        sim.finish_cleanup(epoch, id, attempt, result);
        sim.run(40 * S);
        assert!(sim.state.doubt().is_some());
        let found = status(&sim, Subsystem::Control).used_attempts;
        assert_eq!(found, used, "the release fails: {fails}");
    }
}

// --- A locked phone (ADR-0024) ----------------------------------------------------------

/// Input is open after this many charged attempts of a cycle, and then a release is refused.
fn refused_after(attempts: u8) -> Sim {
    let mut sim = Sim::active(CoordinateMode::Relative);
    for number in 1..=attempts {
        report(&mut sim, Some(BackendEventKind::Disconnected));
        let before = sim.connects();
        while sim.connects() == before {
            sim.run(100 * MS);
        }
        sim.run(500 * MS);
        assert!(sim.connects() > before, "start {number}");
    }
    sim.confirm();
    sim.run(2 * S);
    assert!(sim.is_open(), "{:?}", sim.causes());
    let (epoch, id, attempt) = begin_release(&mut sim);
    sim.finish_cleanup(epoch, id, attempt, Err(LOCKED));
    sim.auto = Auto::ALL;
    sim
}

/// The failure is the refusal, so a long wait uses up every limit that counts from it: the delay
/// and also the cooldown.
#[test]
fn the_cooldown_counts_from_the_refusal_and_not_from_the_unlock() {
    for (attempts, wait) in [(4, 600 * S), (5, 600 * S), (5, 20 * S), (5, 41 * S)] {
        let mut sim = refused_after(attempts);
        let refused = sim.now;
        let is_connect = |(_, effect): &&(u64, Effect)| matches!(effect, Effect::Connect { .. });
        // The first one is no automatic start.
        let first = sim.log.iter().filter(is_connect).nth(1).expect("a start").0;
        let cooldown = refused + if attempts == 5 { 30 * S } else { 0 };
        let expected = cooldown.max(first + 60 * S).max(refused + wait);
        let waits = Some(RecoveryReason::WaitingForUnlock);
        assert_eq!(sim.view().control.recovery, waits);
        sim.wait(wait);
        let before = sim.connects();
        report(&mut sim, Some(BackendEventKind::DeviceUnlocked));
        sim.control(ControlEvent::Disconnected); // The old link is closed.
        while sim.connects() == before {
            sim.wait(MS);
        }
        let found = sim.now;
        assert!(
            (expected..expected + 2 * MS).contains(&found),
            "{attempts} attempts, {wait} us: {found}, expected {expected}"
        );
    }
}

/// After the last attempt no unlock can help. So control does not tell the user to wait for one.
#[test]
fn a_refusal_after_the_last_attempt_is_the_end() {
    let sim = refused_after(10);
    let view = sim.view().control;
    assert_eq!((view.state, view.recovery), (ControlState::Failed, None));
    assert_eq!(status(&sim, Subsystem::Control).next_start_us, None);
    assert_eq!(disconnects(&sim), 1, "the others ended by themselves");
}

/// Rule 5: 5 minutes after the first refusal control waits for the user, also if the planned
/// start is later. Only the deadlines of the state wake anybody.
#[test]
fn the_pause_has_a_deadline_of_its_own() {
    let hint = Try::Fails {
        error: hinted(LOST, 290_000),
        after_us: 0,
    };
    let mut line = quiet_line(vec![Try::lasts(0), fails_after(LOCKED, 0), hint]);
    let first = run_until_connect(&mut line, 2);
    run_until_connect(&mut line, 3);
    run(&mut line, S);
    assert_eq!(control(&line).next_start_us, Some(first + 320 * S));
    let mut state = line.state().clone();
    let mut now = line.now;
    while state.snapshot().expect("a session").control.state != ControlState::Failed {
        now = next_deadline(&state).expect("something wakes the actor");
        state = reduce_batch(&state, vec![Event::Tick], now).next;
    }
    assert_eq!(now, first + 300 * S);
}

/// The 5 minutes begin again when the wait for a report ends.
#[test]
fn the_five_minutes_begin_again_after_the_wait() {
    for by_unlock in [true, false] {
        let refused = Try::Works {
            release: Err(LOCKED.into()),
            is_locked: true,
            lasts_us: 100 * S,
            end: if by_unlock { End::Never } else { End::Reported },
        };
        let slow = Try::Fails {
            error: hinted(LOST, 300_000),
            after_us: 0,
        };
        let mut line = quiet_line(vec![Try::lasts(0), refused, slow, Try::GOOD]);
        run_until_connect(&mut line, 2);
        if by_unlock {
            line.act(100 * S, Act::Unlock);
        }
        run(&mut line, 1_000 * S);
        let found = connects(&line).len();
        assert_eq!(found, 2, "{by_unlock}: the pause comes before the hint");
        assert_eq!(control_state(&line), ControlState::Failed);
    }
}

/// The end of A24-08: if lost events end the wait for a later release, the 30 s count from its
/// refusal. The same if they were lost while it ran, because then nobody would ever hear of the
/// unlock either (KI-36).
#[test]
fn a_later_refused_release_keeps_the_pace() {
    for (lost_after, is_during) in [(S, false), (0, true), (MS, true)] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.clear();
        begin_release(&mut sim);
        let answer = finish_release(&sim, Err(LOCKED.into()));
        if is_during {
            sim.now += lost_after;
            report(&mut sim, None);
        }
        sim.now += 5 * MS;
        sim.control(answer);
        let refused = sim.now;
        if !is_during {
            let found = status(&sim, Subsystem::Control);
            assert_eq!((found.refusals, found.next_start_us), (0, None));
            sim.now += lost_after;
            report(&mut sim, None);
        }
        let next = status(&sim, Subsystem::Control).next_start_us;
        assert_eq!(next, Some(refused + 30 * S), "lost after {lost_after} us");
        assert!(sim.has(ClosingCause::DeviceLocked), "a loss is no unlock");
        assert!(sim.has(ClosingCause::ReleasePending));
    }
}

/// The unlock is older than the refused call, and the state hears of it afterwards. Then the
/// refusal is the newer news, so the wait ends, but not the 30 s.
#[test]
fn an_unlock_that_is_older_than_the_refusal_keeps_the_pace() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto = Auto {
        release: false,
        read_state: false,
        ..Auto::ALL
    };
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.clear();
    let before = sim.connects();
    while sim.connects() == before {
        sim.run(MS);
    }
    let is_connect = |(_, effect): &&(u64, Effect)| matches!(effect, Effect::Connect { .. });
    let started = sim.log.iter().find(is_connect).expect("a start").0;
    sim.run(MS);
    let answer = finish_release(&sim, Err(LOCKED.into()));
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::DeviceUnlocked, sim.now - 1);
    let unlock = ControlEvent::Observed(Box::new(receiver.read()));
    sim.now += MS;
    sim.control(answer);
    assert_eq!(status(&sim, Subsystem::Control).next_start_us, None);
    sim.control(unlock);
    let next = status(&sim, Subsystem::Control).next_start_us;
    assert_eq!(next, Some(started + 30 * S));
}

/// A check that ends with the error `DeviceLocked` is a result, so it costs the attempt.
#[test]
fn a_check_that_ends_with_the_lock_charges_the_attempt() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto = Auto {
        read_state: false,
        ..Auto::ALL
    };
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.clear();
    sim.run(700 * MS);
    assert!(status(&sim, Subsystem::Control).is_trying);
    let answer = ControlEvent::StateRead {
        request_id: sim.state_request(),
        began_us: sim.now,
        result: Err(LOCKED.into()),
    };
    sim.control(answer);
    let found = status(&sim, Subsystem::Control);
    assert_eq!((found.is_trying, found.used_attempts), (false, 1));
}

// --- Hints (ADR-0026) -------------------------------------------------------------------

/// The answer of the release that ran when the link ended still moves the plan.
#[test]
fn the_hint_of_a_lost_release_moves_the_plan() {
    let mut sim = Sim::active(CoordinateMode::Both);
    begin_release(&mut sim);
    let answer = finish_release(&sim, Err(hinted(LOST, 20_000).into()));
    report(&mut sim, Some(BackendEventKind::Disconnected));
    let before = status(&sim, Subsystem::Control).next_start_us;
    let heard = sim.now;
    assert!(before.expect("a plan") < heard + 20 * S);
    sim.control(answer);
    let next = status(&sim, Subsystem::Control).next_start_us;
    assert_eq!(next, Some(heard + 20 * S));
}

/// An authorization that is gone needs the user, also if the link ends in the same turn. Then the
/// release is over before its answer is looked at (ADR-0006, "Never retried").
#[test]
fn a_final_error_of_the_release_counts_although_the_link_ended() {
    for kind in [
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::HardwareUnsupported,
        ErrorKind::ProtocolMismatch,
        ErrorKind::UnsupportedOperation,
    ] {
        let mut found = Vec::new();
        for ends in [false, true] {
            let mut sim = Sim::active(CoordinateMode::Relative);
            begin_release(&mut sim);
            let answer = finish_release(&sim, Err(kind.into()));
            sim.auto = Auto::ALL;
            sim.clear();
            let mut events = vec![answer];
            if ends {
                events.push(heard(&sim, Some(BackendEventKind::Disconnected)));
            }
            sim.now += MS;
            let (session_id, control_epoch) = (sim.session, sim.control_epoch());
            let of_control = |event| Event::Control {
                session_id,
                control_epoch,
                event,
            };
            sim.send_batch(events.into_iter().map(of_control).collect());
            sim.run(60 * S);
            assert_eq!(sim.connects(), 0, "{kind:?}, the link ends: {ends}");
            found.push(sim.view().control.state);
        }
        assert_eq!(found[0], found[1], "{kind:?}");
    }
}

// --- One attempt and the old link -------------------------------------------------------

/// A start is due and waits only for the running command. Its answer says that the link is gone,
/// which is known already.
#[test]
fn a_due_start_follows_the_command_that_says_the_link_is_gone() {
    for kind in [None, Some(LOST), Some(ErrorKind::StaleSession)] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let sequence = sim.dispatch(None, key(true));
        sim.stream(StreamEvent::Fatal); // Its probes would wake the actor.
        report(&mut sim, Some(BackendEventKind::Disconnected));
        let due = status(&sim, Subsystem::Control).next_start_us;
        sim.clear();
        sim.wait(due.expect("a plan") + MS - sim.now);
        assert_eq!(sim.connects(), 0, "the command has not ended");
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::NotSent,
            error: kind.map(Failure::from),
            longest_us: None,
        });
        assert_eq!(sim.connects(), 1, "{kind:?}");
    }
}

/// In doubt, a failed release leaves the connection, and the attempt has no result before its
/// first check. Until then the user cannot replace it (ADR-0006).
#[test]
fn a_retry_waits_for_the_result_of_the_attempt() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.lose_a_command();
    sim.run(MS);
    sim.auto = Auto {
        release: false,
        read_state: false,
        ..Auto::ALL
    };
    report(&mut sim, Some(BackendEventKind::Disconnected));
    sim.clear();
    sim.run(700 * MS);
    let answer = finish_release(&sim, Err(ErrorKind::Transient.into()));
    sim.control(answer);
    assert!(status(&sim, Subsystem::Control).is_trying);
    let before = (sim.connects(), sim.state.counters().ignored);
    sim.user(UserEvent::RetryControl);
    let after = (sim.connects(), sim.state.counters().ignored);
    assert_eq!(after, (before.0, before.1 + 1), "an attempt runs");
    // The first check is its result, and then the user can go on.
    sim.auto = Auto::ALL;
    sim.run(2 * S);
    let found = status(&sim, Subsystem::Control);
    assert_eq!((found.is_trying, found.used_attempts), (false, 1));
    sim.user(UserEvent::RetryControl);
    assert_eq!(sim.connects(), before.0 + 1);
}

/// KI-34 for a link that still works: only the user can go on, and that needs another one. The
/// last release goes first.
#[test]
fn a_working_link_is_closed_when_only_the_user_can_go_on() {
    for (kind, state) in [
        (ErrorKind::AuthExpired, ControlState::Unauthorized),
        (ErrorKind::PermissionDenied, ControlState::Failed),
        (ErrorKind::HardwareUnsupported, ControlState::Unsupported),
        (ErrorKind::ProtocolMismatch, ControlState::Unsupported),
    ] {
        let mut sim = Sim::active(CoordinateMode::Relative);
        sim.auto = NO_RELEASE;
        let sequence = sim.dispatch(Some(1), button(true));
        sim.clear();
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::NotSent,
            error: Some(kind.into()),
            longest_us: None,
        });
        assert_eq!(sim.view().control.state, state);
        assert_eq!((sim.releases(), disconnects(&sim)), (1, 0), "{kind:?}");
        let answer = finish_release(&sim, Ok(()));
        sim.control(answer);
        assert_eq!(disconnects(&sim), 1, "{kind:?}: the release has ended");
        assert!(!sim.has(ClosingCause::ReleasePending));
        sim.control(ControlEvent::Disconnected);
        sim.run(3_600 * S);
        assert_eq!((sim.connects(), disconnects(&sim)), (0, 1), "{kind:?}");
        assert_eq!(sim.view().control.state, state);
        // The user goes on with a new connection.
        sim.auto = Auto::ALL;
        sim.user(match state {
            ControlState::Unauthorized => UserEvent::Reauthorized,
            _ => UserEvent::RetryControl,
        });
        sim.run(S);
        assert_eq!(sim.view().control.state, ControlState::Ready);
    }
}

/// The end of a doubt can still be reported on a link that works, so that one stays (B5).
#[test]
fn a_working_link_in_doubt_stays_until_the_end_is_reported() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    let command_sequence = sim.lose_a_command();
    sim.run(100 * MS);
    sim.clear();
    report(&mut sim, Some(BackendEventKind::AuthorizationLost));
    sim.run(60 * S);
    assert_eq!(sim.view().control.state, ControlState::Unauthorized);
    assert_eq!(disconnects(&sim), 0);
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::AuthorizationLost, sim.now);
    sender.send(
        BackendEventKind::OperationEnded { command_sequence },
        sim.now,
    );
    sim.control(ControlEvent::Observed(Box::new(receiver.read())));
    assert_eq!(disconnects(&sim), 1, "nothing more can come");
    assert!(sim.state.doubt().is_some(), "only S6 ends the doubt");
    assert!(!sim.is_open());
}

/// No connection begins before the old link has closed, also after a wait that used up every
/// limit.
#[test]
fn no_automatic_start_before_the_old_link_has_closed() {
    let broken = Try::Works {
        release: Err(ErrorKind::Transient.into()),
        is_locked: false,
        lasts_us: 0,
        end: End::Never,
    };
    let mut line = quiet_line(vec![broken, Try::GOOD]);
    line.disconnect_us = 799 * MS;
    run(&mut line, 10 * S);
    let closed = line.times(Seen::Disconnect)[0] + 799 * MS;
    assert_eq!(connects(&line), [closed]);

    let mut line = quiet_line(vec![Try::lasts(0), REFUSED_RELEASE, Try::GOOD]);
    line.disconnect_us = 799 * MS;
    run_until_connect(&mut line, 2);
    run(&mut line, 100 * S);
    line.act(0, Act::Unlock);
    let unlocked = line.now;
    run(&mut line, 10 * S);
    assert_eq!(line.times(Seen::Disconnect).last(), Some(&unlocked));
    assert_eq!(connects(&line).last(), Some(&(unlocked + 799 * MS)));
}
