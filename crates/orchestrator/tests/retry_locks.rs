//! The tests that ADR-0024 (a locked phone) and ADR-0026 (hints of a backend) ask for, at the
//! level of the reducer. The judges of `support/judge.rs` check every transition too.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
mod support;

use judge::factor;
use line::{Act, Close, End, Error, Line, Look, Seen, Try};
use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, Delivery, ErrorKind, StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, Event, Subsystem, UserEvent,
};
use plan::*;
use support::{Auto, Sim, MS};

const FAST: Try = Try::Fails {
    error: Error {
        kind: LOCKED,
        hint_ms: None,
    },
    after_us: 0,
};

/// One connection that breaks at once, and then a phone that refuses each attempt.
fn locked(count: usize, after_us: u64) -> Vec<Try> {
    let mut tries = vec![Try::lasts(0)];
    tries.extend(vec![fails_after(LOCKED, after_us); count]);
    tries
}

// --- ADR-0024 ---------------------------------------------------------------------------

#[test]
fn a24_01_the_pause_comes_after_five_minutes() {
    let mut line = quiet_line(locked(100, 0));
    run(&mut line, 3_600 * S);
    let all = connects(&line);
    let first = all[0];
    let expected: Vec<u64> = (0..10).map(|n| first + n * 30 * S).collect();
    assert_eq!(all, expected);
    assert_eq!(control_state(&line), ControlState::Failed);
    assert_eq!(control(&line).used_attempts, 0);
}

#[test]
fn a24_02_the_pace_is_30_s_from_start_to_start() {
    let mut line = quiet_line(locked(2, 0));
    let first = run_until_connect(&mut line, 2);
    line.run_until(first + 30 * S - 1).expect("agreed");
    assert_eq!(connects(&line).len(), 1);
    line.run_until(first + 30 * S).expect("agreed");
    assert_eq!(connects(&line).len(), 2);
}

#[test]
fn a24_03_a24_04_the_five_minutes_count_from_the_first_refusal() {
    // The eleventh start is due 300 s after the first one. The first refusal took this long.
    for (after_us, count) in [(0, 10), (1, 11), (5 * S, 11)] {
        let mut line = quiet_line(locked(100, after_us));
        run(&mut line, 3_600 * S);
        let all = connects(&line);
        assert_eq!(all.len(), count, "{after_us}");
        assert!(all.windows(2).all(|two| two[1] == two[0] + 30 * S));
        assert_eq!(control_state(&line), ControlState::Failed);
    }
}

#[test]
fn a24_05_a_refusal_keeps_the_number_of_the_attempt() {
    let mut tries = vec![Try::lasts(0)];
    tries.extend([fails_after(LOST, 0); 3]);
    tries.extend([FAST, fails_after(LOST, 0), Try::GOOD]);
    let mut line = quiet_line(tries);
    run(&mut line, 100 * S);
    let all = connects(&line);
    assert_eq!(all[4], all[3] + 30 * S);
    // Four of the five are charged, so attempt 5 follows.
    let due = (all[4] + control_delay(6, 5)).max(all[0] + 60 * S);
    assert_eq!(all[5], due);
}

#[test]
fn a24_06_locks_and_failures_in_turn_end_with_the_user() {
    let tries: Vec<Try> = (0..200)
        .map(|n| match n {
            0 => Try::lasts(0),
            n if n % 2 == 1 => FAST,
            _ => fails_after(LOST, 0),
        })
        .collect();
    let mut line = quiet_line(tries);
    run(&mut line, 3_600 * S);
    let all = connects(&line);
    assert!(all.windows(6).all(|six| six[5] >= six[0] + 60 * S));
    assert_eq!(control_state(&line), ControlState::Failed);
    // The five minutes go on, whatever the failures in between are.
    assert!(all.last().expect("some") - all[0] < 300 * S);
}

#[test]
fn a24_07_without_events_a_refused_release_waits_for_the_pace() {
    let mut line = without_events(vec![Try::lasts(0), REFUSED_RELEASE, Try::GOOD]);
    let first = run_until_connect(&mut line, 2);
    run(&mut line, 20 * S);
    assert!(has(&line, ClosingCause::ReleasePending));
    assert_eq!(control(&line).used_attempts, 0);
    assert_eq!(control(&line).refusals, 1);
    run(&mut line, 20 * S);
    assert_eq!(connects(&line), [first, first + 30 * S]);
    assert!(!has(&line, ClosingCause::ReleasePending));
}

#[test]
fn a24_08_with_events_the_open_connection_waits_for_the_unlock() {
    let start = |end: End, lasts_us| {
        let refused = Try::Works {
            release: Err(LOCKED.into()),
            is_locked: true,
            lasts_us,
            end,
        };
        let mut line = quiet_line(vec![Try::lasts(0), refused, Try::GOOD]);
        let first = run_until_connect(&mut line, 2);
        (line, first)
    };
    // The unlock comes after eight hours.
    let (mut line, first) = start(End::Never, 0);
    run(&mut line, 8 * 3_600 * S);
    assert_eq!(connects(&line).len(), 1);
    assert_eq!(control_state(&line), ControlState::Recovering);
    line.act(0, Act::Unlock);
    let closed = line.now + line.disconnect_us;
    run(&mut line, S);
    // The delay counts from the refusal, so it is over, and only the old link has to close.
    assert_eq!(connects(&line), [first, closed]);
    // The unlock is lost with other events (KI-36). Early, the pace decides.
    let (mut line, first) = start(End::Never, 0);
    line.act(S, Act::LoseEvents);
    run(&mut line, 60 * S);
    assert_eq!(connects(&line), [first, first + 30 * S]);
    // The link breaks after 1 s.
    let (mut line, first) = start(End::Reported, S);
    run(&mut line, 60 * S);
    assert_eq!(connects(&line), [first, first + 30 * S]);
}

#[test]
fn a24_09_a_connection_that_shows_the_lock_needs_no_attempt() {
    for with_events in [false, true] {
        let tries = vec![Try::Works {
            release: Ok(()),
            is_locked: true,
            lasts_us: 0,
            end: End::Never,
        }];
        let mut line = if with_events {
            quiet_line(tries)
        } else {
            without_events(tries)
        };
        run(&mut line, 600 * S);
        assert!(connects(&line).is_empty());
        assert!(has(&line, ClosingCause::DeviceLocked));
    }
}

#[test]
fn a24_10_a_second_answer_of_an_attempt_costs_nothing() {
    for (kind, used) in [(LOCKED, 0), (LOST, 1)] {
        let mut line = quiet_line(vec![Try::lasts(0), fails_after(kind, MS)]);
        run_until_connect(&mut line, 2);
        run(&mut line, 2 * MS);
        let status = control(&line);
        assert_eq!(status.used_attempts, used);
        let again = || of_control(&line, ControlEvent::ConnectFailed(LOCKED.into()));
        let other = || of_control(&line, ControlEvent::ConnectFailed(LOST.into()));
        for events in [vec![again()], vec![other()], vec![again(), other()]] {
            let (next, effects) = batch(&line, events, line.now);
            assert_eq!(starts(&effects), 0);
            assert_eq!(next.retry_status(Subsystem::Control), Some(status));
        }
    }
}

#[test]
fn a24_12_an_unlock_during_the_refused_call_ends_the_pace() {
    let mut line = quiet_line(vec![Try::lasts(0), REFUSED_RELEASE, Try::GOOD]);
    let first = run_until_connect(&mut line, 2);
    // The release runs from 1 ms to 2 ms after the start.
    line.run_until(first + MS + 200).expect("agreed");
    line.act(0, Act::Unlock);
    run(&mut line, 20 * S);
    let refused = first + 2 * MS;
    assert_eq!(connects(&line), [first, refused + control_delay(2, 1)]);
}

#[test]
fn a24_13_reported_unlocks_do_not_wake_the_pause() {
    // Each refusal is followed by a reported unlock, and each new attempt is refused again.
    let mut tries = vec![Try::lasts(0)];
    tries.extend([REFUSED_RELEASE; 100]);
    let mut line = quiet_line(tries);
    for _ in 0..1_000 {
        line.act(500 * MS, Act::Unlock);
        run(&mut line, S);
    }
    assert_eq!(connects(&line).len(), 11);
    assert_eq!(control(&line).refusals, 11);
    assert_eq!(control_state(&line), ControlState::Failed);
}

#[test]
fn a24_15_another_target_ends_the_old_schedule() {
    let mut line = quiet_line(locked(3, 0));
    let first = run_until_connect(&mut line, 2);
    run(&mut line, 10 * S);
    line.act(0, Act::Select(1));
    run(&mut line, 0);
    // The selection is no automatic start, and the refusal of the old target does not count.
    assert_eq!(connects(&line), [first, line.now]);
    assert_eq!(
        (control(&line).refusals, control(&line).automatic_starts),
        (1, 1)
    );
    // An authorization that is gone ends everything until the user acts.
    let mut tries = locked(1, 0);
    tries.push(Try::fails(ErrorKind::AuthExpired));
    let mut line = quiet_line(tries);
    run(&mut line, 3_600 * S);
    assert_eq!(connects(&line).len(), 2);
    assert_eq!(control_state(&line), ControlState::Unauthorized);
}

#[test]
fn a24_16_the_user_goes_on_at_any_time() {
    // During the wait.
    let mut line = quiet_line(locked(100, 0));
    let first = run_until_connect(&mut line, 2);
    run(&mut line, 100 * S);
    line.act(0, Act::Retry);
    run(&mut line, 0);
    let retried = line.now;
    assert_eq!(connects(&line).last(), Some(&retried));
    run(&mut line, 3_600 * S);
    // New five minutes from the refusal of that attempt.
    let last = *connects(&line).last().expect("some");
    assert_eq!(last, retried + 270 * S);
    assert!(last > first + 300 * S);
    // In the pause.
    assert_eq!(control_state(&line), ControlState::Failed);
    line.act(0, Act::Retry);
    run(&mut line, 0);
    assert_eq!(connects(&line).last(), Some(&line.now));
    // During a running attempt, it is refused.
    let mut line = quiet_line(locked(100, 5 * S));
    run_until_connect(&mut line, 2);
    run(&mut line, S);
    line.act(0, Act::Retry);
    run(&mut line, 0);
    assert_eq!(connects(&line).len(), 1);
}

#[test]
fn a24_17_the_window_and_the_pace_both_hold() {
    // Four quick failures, and the fifth attempt is refused.
    let mut tries = vec![Try::lasts(0)];
    tries.extend([fails_after(LOST, 0); 4]);
    tries.extend([FAST, Try::GOOD]);
    let mut line = quiet_line(tries);
    run(&mut line, 100 * S);
    let all = connects(&line);
    assert_eq!(all[5], (all[0] + 60 * S).max(all[4] + 30 * S));
}

#[test]
fn a24_18_ten_minutes_of_sleep_end_in_the_pause() {
    let mut line = quiet_line(locked(100, 0));
    run_until_connect(&mut line, 2);
    run(&mut line, S);
    let (next, effects) = batch(&line, vec![Event::Tick], line.now + 600 * S);
    assert_eq!(starts(&effects), 0);
    let view = next.snapshot().expect("a session");
    assert_eq!(view.control.state, ControlState::Failed);
    // The same sleep without a refusal: one start and not more.
    let mut line = quiet_line(vec![Try::lasts(0), fails_after(LOST, 0)]);
    run_until_connect(&mut line, 2);
    run(&mut line, MS);
    let (next, effects) = batch(&line, vec![Event::Tick], line.now + 600 * S);
    assert_eq!(starts(&effects), 1);
    let again = reduce_batch(&next, vec![Event::Tick], line.now + 600 * S);
    assert_eq!(starts(&again.effects), 0);
}

#[test]
fn a24_19_a_doubt_and_a_release_survive_every_start() {
    // The link breaks while the release after the uncertain command runs.
    let mut tries = vec![Try::lasts(3 * S + 1_500)];
    tries.extend([FAST; 100]);
    let mut line = line(tries, vec![Look::GOOD]);
    line.act(3 * S, Act::Tap(Delivery::Unknown));
    run(&mut line, 4 * S);
    let doubt = line.state().doubt().copied();
    assert!(doubt.is_some());
    for _ in 0..40 {
        run(&mut line, 10 * S);
        assert_eq!(line.state().doubt().copied(), doubt);
        assert!(has(&line, ClosingCause::ReleasePending));
        assert!(!line.sim.is_open());
    }
    assert_eq!(control_state(&line), ControlState::Failed);
    assert_eq!(connects(&line).len(), 10);
    assert_eq!(stream_state(&line), StreamState::Live);
}

#[test]
fn a24_21_the_five_minutes_hold_whatever_the_last_failure_was() {
    // One refusal, and then failures that take 25 s each.
    let mut tries = vec![Try::lasts(0), FAST];
    tries.extend([fails_after(LOST, 45 * S); 50]);
    let mut line = quiet_line(tries);
    run(&mut line, 3_600 * S);
    let all = connects(&line);
    assert!(all.len() > 5 && all.len() < 10);
    assert!(all.iter().all(|at| *at < all[0] + 300 * S));
    assert_eq!(control_state(&line), ControlState::Failed);
}

#[test]
fn a24_22_a_healthy_but_locked_connection_ends_the_row() {
    let healthy = Try::Works {
        release: Ok(()),
        is_locked: true,
        lasts_us: 3_600 * S,
        end: End::Reported,
    };
    let mut tries = vec![Try::lasts(0), FAST, healthy];
    tries.extend([FAST; 100]);
    let mut line = quiet_line(tries);
    run(&mut line, 2 * 3_600 * S);
    let all = connects(&line);
    let lost = all[1] + 2 * MS + 3_600 * S;
    // The budget is not full again: attempt 2 follows. Then a new row of refusals begins.
    assert_eq!(all[2], lost + control_delay(3, 2));
    assert_eq!(all.len(), 2 + 10);
    assert_eq!(*all.last().expect("some"), all[2] + 270 * S);
}

/// A phone that is locked, connects and drops every 31 s would be called all night.
#[test]
fn a24_23_a_locked_phone_that_drops_gets_no_new_budget() {
    let drops = Try::Works {
        release: Ok(()),
        is_locked: true,
        lasts_us: 31 * S,
        end: End::Reported,
    };
    let mut line = quiet_line(vec![drops; 2_000]);
    run(&mut line, 8 * 3_600 * S);
    assert_eq!(connects(&line).len(), 10);
    assert_eq!(control_state(&line), ControlState::Failed);
    // The same without a lock goes on, because every connection fills the budget.
    let mut line = quiet_line(vec![Try::lasts(31 * S); 2_000]);
    run(&mut line, 8 * 3_600 * S);
    assert!(connects(&line).len() > 800);
}

#[test]
fn a24_24_a_hint_and_the_pace_of_a_lock() {
    for (hint, wait) in [(1, Some(30 * S)), (60_000, Some(60 * S)), (300_000, None)] {
        let refused = Try::Fails {
            error: hinted(LOCKED, hint),
            after_us: 0,
        };
        let mut line = quiet_line(vec![Try::lasts(0), refused, Try::GOOD]);
        let first = run_until_connect(&mut line, 2);
        run(&mut line, 3_600 * S);
        assert_eq!(connects(&line).get(1).copied(), wait.map(|us| first + us));
        assert_eq!(control_state(&line) == ControlState::Failed, wait.is_none());
    }
    // On an open connection, the unlock comes after 1 s, and the hint still holds.
    let refused = Try::Works {
        release: Err(hinted(LOCKED, 60_000)),
        is_locked: true,
        lasts_us: 0,
        end: End::Never,
    };
    let mut line = quiet_line(vec![Try::lasts(0), refused, Try::GOOD]);
    let first = run_until_connect(&mut line, 2);
    line.act(S, Act::Unlock);
    run(&mut line, 100 * S);
    assert_eq!(connects(&line), [first, first + 2 * MS + 60 * S]);
}

#[test]
fn a24_26_the_eleventh_refusal_needs_no_five_minutes() {
    let mut tries = vec![Try::lasts(0)];
    tries.extend([REFUSED_RELEASE; 100]);
    for after in [Act::Unlock, Act::LoseEvents] {
        let mut line = quiet_line(tries.clone());
        while control(&line).refusals < 10 {
            line.act(500 * MS, Act::Unlock);
            run(&mut line, S);
        }
        line.act(500 * MS, Act::Unlock);
        run(&mut line, 60 * S);
        assert_eq!(control(&line).refusals, 11);
        assert_eq!(control_state(&line), ControlState::Failed);
        let count = connects(&line).len();
        line.act(0, after);
        run(&mut line, 3_600 * S);
        assert_eq!(connects(&line).len(), count);
    }
}

/// CR-48. What the user, a final error and time do to the values of ADR-0024, one by one: the
/// charged attempts, the cycle, the refusals, and the window, whose first entry is 31 s old.
#[test]
fn cr_48_what_each_event_leaves() {
    // Two charged failures and two refusals: four entries in the window.
    let story = |next: Try| {
        let mut tries = vec![Try::lasts(0)];
        tries.extend([fails_after(LOST, 0); 2]);
        tries.extend([FAST; 2]);
        tries.push(next);
        tries.extend([fails_after(LOST, 0); 40]);
        let mut line = quiet_line(tries);
        run_until_connect(&mut line, 5);
        run(&mut line, 10 * MS);
        let status = control(&line);
        assert_eq!((status.used_attempts, status.cycle), (2, 1));
        assert_eq!((status.refusals, status.automatic_starts), (2, 4));
        line
    };
    let in_a_minute = |line: &Line, from: u64| {
        let starts = connects(line).into_iter();
        starts
            .filter(|at| (from..from + 60 * S).contains(at))
            .count()
    };
    // Time alone gives nothing back: one start after the pace of 30 s, and then the window.
    let mut line = story(fails_after(LOST, 0));
    let next = control(&line).next_start_us.expect("a schedule");
    let before = control(&line);
    line.run_until(next - 1).expect("the judges agree");
    assert_eq!(control(&line), before);
    run(&mut line, 10 * MS);
    assert_eq!(control(&line).used_attempts, 3);
    assert_eq!(
        control(&line).refusals,
        2,
        "a failure is no proof of an unlock"
    );

    // The user: a fresh budget, no refusals, an empty window. The number of starts goes on.
    for act in [Act::Retry, Act::Select(1)] {
        let mut line = story(fails_after(LOST, 0));
        let from = line.now;
        line.act(0, act);
        run(&mut line, 10 * MS);
        let status = control(&line);
        assert_eq!((status.used_attempts, status.cycle), (0, 1), "{act:?}");
        assert_eq!((status.refusals, status.automatic_starts), (0, 4));
        run(&mut line, 60 * S);
        assert_eq!(in_a_minute(&line, from), 6, "one of the user, and five");
    }
    // The authorization is lost: nothing is planned. The user brings a fresh budget with it.
    let mut line = story(fails_after(ErrorKind::AuthExpired, 0));
    line.run_until(next + 10 * MS).expect("the judges agree");
    assert_eq!(control_state(&line), ControlState::Unauthorized);
    assert_eq!(control(&line).next_start_us, None);
    line.act(0, Act::Authorize);
    run(&mut line, 10 * MS);
    let status = control(&line);
    assert_eq!((status.used_attempts, status.refusals), (0, 0));
    // The user stops: nothing is planned, and nobody asks for the rest any more.
    let mut line = story(fails_after(LOST, 0));
    line.act(0, Act::Stop);
    run(&mut line, 3_600 * S);
    assert_eq!(connects(&line).len(), 4);
}

/// CR-48. The largest number of automatic starts without the user and without a healthy
/// connection. Ten attempts are charged, and each one has ten refusals before it. A proof that
/// the phone is unlocked ends each row of refusals and leaves the budget alone.
#[test]
fn cr_48_the_bound_of_110_starts_is_reached_and_not_passed() {
    let mut tries = vec![Try::lasts(0)];
    for _ in 0..20 {
        tries.extend([REFUSED_RELEASE; 10]);
        // The first check says that the phone is not locked. Then the link breaks.
        tries.push(Try::Works {
            release: Ok(()),
            is_locked: false,
            lasts_us: 10 * MS,
            end: End::Reported,
        });
    }
    let mut line = quiet_line(tries);
    for _ in 0..4_000 {
        line.act(500 * MS, Act::Unlock);
        run(&mut line, S);
    }
    let all = connects(&line);
    assert_eq!(all.len(), 110);
    assert_eq!(line.control.worst_run, 110);
    assert!(all.windows(6).all(|six| six[5] >= six[0] + 60 * S));
    assert_eq!(control_state(&line), ControlState::Failed);
}

/// The first connection is lost, and the next one waits for the answer of its first release.
fn releasing(in_doubt: bool) -> (Sim, impl Fn(Result<(), ErrorKind>) -> ControlEvent) {
    let mut sim = Sim::active(CoordinateMode::Both);
    if in_doubt {
        sim.lose_a_command();
        sim.run(MS);
    }
    sim.auto = Auto {
        release: false,
        read_state: false,
        ..Auto::ALL
    };
    let gone = gone(&sim);
    sim.control(gone);
    sim.clear();
    sim.run(700 * MS);
    let (_, cleanup_id, attempt) = sim.release();
    let began_us = sim.now;
    let answer = move |result: Result<(), ErrorKind>| ControlEvent::CleanupFinished {
        cleanup_id,
        attempt,
        began_us,
        result: result.map_err(Into::into),
    };
    (sim, answer)
}

fn gone(sim: &Sim) -> ControlEvent {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::Disconnected, sim.now);
    ControlEvent::Observed(Box::new(receiver.read()))
}

#[test]
fn a24_11_a_refusal_and_the_end_of_the_link_in_one_batch() {
    for refusal_first in [false, true] {
        for in_one_batch in [false, true] {
            let (mut sim, answer) = releasing(false);
            let mut events = [answer(Err(LOCKED)), gone(&sim)];
            if !refusal_first {
                events.reverse();
            }
            let (session_id, control_epoch) = (sim.session, sim.control_epoch());
            let events = events.map(|event| Event::Control {
                session_id,
                control_epoch,
                event,
            });
            if in_one_batch {
                sim.send_batch(events.into());
            } else {
                for event in events {
                    sim.send(event);
                }
            }
            let status = sim.state.retry_status(Subsystem::Control);
            let status = status.expect("a session");
            // The event has its rank before the answer, so only a refusal that came in an
            // earlier transition counts as one.
            let is_refusal = refusal_first && !in_one_batch;
            assert_eq!(status.refusals, u8::from(is_refusal));
            assert_eq!(status.used_attempts, u8::from(!is_refusal));
            assert_eq!(status.automatic_starts, 1);
            assert!(status.next_start_us.is_some(), "one attempt is planned");
        }
    }
}

/// The stream has the same budget and the same starts, whether the phone is locked or not.
#[test]
fn a24_20_a_lock_changes_nothing_for_the_stream() {
    let brief = Look::Shows {
        after_us: MS,
        lasts_us: 100 * MS,
        close: Close::Reported,
    };
    let starts = |tries: Vec<Try>| {
        let mut line = line(tries, vec![brief, brief, Look::GOOD]);
        run(&mut line, 200 * S);
        (receivers(&line), stream(&line), stream_state(&line))
    };
    let without = starts(vec![Try::GOOD]);
    assert_eq!(without.0.len(), 2);
    assert_eq!(starts(locked(100, 0)), without);
    let mut refused = vec![Try::lasts(0)];
    refused.extend([REFUSED_RELEASE; 20]);
    assert_eq!(starts(refused), without);
}

/// In doubt, a refused release leaves the connection. The attempt is charged with the first check
/// that answers, and the user may retry after that.
#[test]
fn a24_25_an_attempt_in_doubt_ends_with_its_first_check() {
    for refused in [false, true] {
        for (said, metrics) in [
            (Some(false), true),
            (Some(true), true),
            (Some(false), false),
            (None, true),
        ] {
            let (mut sim, answer) = releasing(true);
            let result = if refused { Err(LOCKED) } else { Ok(()) };
            sim.control(answer(result));
            let status = |sim: &Sim| {
                let status = sim.state.retry_status(Subsystem::Control);
                status.expect("a session")
            };
            assert!(status(&sim).is_trying);
            assert_eq!(status(&sim).used_attempts, 0);
            sim.run(1_100 * MS); // After a refusal, the check waits for the heartbeat.
            let request_id = sim.state_request();
            sim.locked = said;
            let mut reading = sim.state_reading();
            if !metrics {
                reading.metrics = None;
            }
            sim.control(ControlEvent::StateRead {
                request_id,
                began_us: sim.now,
                result: Ok(Box::new(reading)),
            });
            let after = status(&sim);
            assert!(!after.is_trying, "{refused} {said:?} {metrics}");
            assert_eq!((after.used_attempts, after.refusals), (1, 0));
            assert!(sim.state.doubt().is_some());
            let connects = sim.connects();
            sim.user(UserEvent::RetryControl);
            sim.run(S);
            assert_eq!(sim.connects(), connects + 1, "the user may go on");
            assert!(sim.state.doubt().is_some());
        }
    }
}

// --- ADR-0026 ---------------------------------------------------------------------------

/// Every value of the table, for each place where an error ends an attempt or a connection.
#[test]
fn a26_every_hint_is_a_lower_limit() {
    let values = [
        None,
        Some(0),
        Some(1),
        Some(499),
        Some(500),
        Some(501),
        Some(30_000),
        Some(59_999),
        Some(60_000),
        Some(60_001),
        Some(299_999),
        Some(300_000),
        Some(300_001),
        Some(u64::MAX),
    ];
    for hint_ms in values {
        for place in 0..4 {
            let error = Error {
                kind: LOST,
                hint_ms,
            };
            let works = |release, end| Try::Works {
                release,
                is_locked: false,
                lasts_us: S,
                end,
            };
            let slow = Error {
                kind: ErrorKind::Timeout,
                hint_ms,
            };
            let first = match place {
                0 => Try::Fails {
                    error,
                    after_us: MS,
                },
                1 => works(Err(error), End::Never),
                2 => works(Ok(()), End::Check(error)),
                _ => works(Ok(()), End::Check(slow)), // Three times in a row.
            };
            let mut line = quiet_line(vec![first, Try::GOOD]);
            run(&mut line, 400 * S);
            // The error is heard with the answer, and the link is given up in the same moment.
            let heard = match place {
                0 => S + 3 * MS,
                1 => S + 4 * MS,
                _ => line.times(Seen::Disconnect)[0],
            };
            let next = connects(&line).first().copied();
            let waits = hint_ms.unwrap_or(0);
            if waits > 300_000 {
                assert_eq!(next, None, "{place} {hint_ms:?}");
                assert_eq!(control_state(&line), ControlState::Failed);
                continue;
            }
            let delay = heard + control_delay(1, 1);
            let next = next.expect("another attempt");
            let hinted = heard + waits * MS;
            assert_eq!(next, delay.max(hinted), "{place} {hint_ms:?}");
        }
    }
}

#[test]
fn a26_a_final_error_stays_final() {
    for kind in [
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::HardwareUnsupported,
        ErrorKind::ProtocolMismatch,
    ] {
        for hint in [0, 1, 500, 300_000, u64::MAX] {
            let error = hinted(kind, hint);
            let mut line = quiet_line(vec![Try::Fails {
                error,
                after_us: MS,
            }]);
            run(&mut line, 1_000 * S);
            assert!(connects(&line).is_empty(), "{kind:?} {hint}");
        }
    }
}

/// A hint, a full window and the cooldown: the latest one wins.
#[test]
fn a26_the_latest_limit_wins() {
    for hint in [1_000, 45_000, 90_000] {
        let mut tries = vec![Try::lasts(0)];
        tries.extend([fails_after(LOST, 0); 4]);
        let error = hinted(LOST, hint);
        tries.extend([Try::Fails { error, after_us: 0 }, Try::GOOD]);
        let mut line = quiet_line(tries);
        run(&mut line, 200 * S);
        let all = connects(&line);
        let failed = all[4];
        let limits = [failed + hint * MS, failed + 30 * S, all[0] + 60 * S];
        assert_eq!(Some(&all[5]), limits.iter().max(), "{hint}");
    }
}

#[test]
fn a26_the_user_drops_the_hint() {
    for act in [Act::Retry, Act::Select(1)] {
        for hint in [200_000, u64::MAX] {
            let error = hinted(LOST, hint);
            let tries = vec![
                Try::Fails {
                    error,
                    after_us: MS,
                },
                fails_after(LOST, 0),
                Try::GOOD,
            ];
            let mut line = quiet_line(tries);
            run(&mut line, 10 * S);
            assert!(connects(&line).is_empty());
            line.act(0, act);
            run(&mut line, 10 * S);
            let asked = line.now - 10 * S;
            assert_eq!(
                connects(&line),
                [asked, asked + control_delay(1, 1)],
                "{act:?}"
            );
        }
    }
    let error = hinted(LOST, 1_000);
    let mut line = quiet_line(vec![Try::Fails {
        error,
        after_us: MS,
    }]);
    line.act(500 * MS, Act::Stop);
    run(&mut line, 1_000 * S);
    assert!(connects(&line).is_empty());
}

/// The answer of a call that was open when the link ended can still move the plan, and only
/// later. Five minutes after the failure, the waiting ends with the user.
#[test]
fn a26_later_hints_of_the_same_wait_move_it_only_later() {
    let mut line = quiet_line(vec![Try::GOOD]);
    // A check is asked for 1 s after the first one, and the link ends before its answer.
    while line
        .sim
        .state
        .retry_status(Subsystem::Control)
        .is_none_or(|s| s.is_trying)
    {
        run(&mut line, MS);
    }
    run(&mut line, 100 * MS);
    let mut state = line.state().clone();
    let mut now;
    let request_id = loop {
        now = mirrorbridge_orchestrator::next_deadline(&state).expect("a check is due");
        let next = reduce_batch(&state, vec![Event::Tick], now);
        state = next.next;
        let asked = next.effects.iter().find_map(|effect| match effect {
            mirrorbridge_orchestrator::Effect::ReadState { request_id, .. } => Some(*request_id),
            _ => None,
        });
        if let Some(asked) = asked {
            break asked;
        }
    };
    let epoch = state.control_epoch().expect("a session");
    let (sender, mut receiver) = mirrorbridge_control::backend_events(line.sim.session, epoch);
    sender.send(mirrorbridge_contracts::BackendEventKind::Disconnected, now);
    let ended = of_control(&line, ControlEvent::Observed(Box::new(receiver.read())));
    let lost = now + 10 * MS;
    let ended = reduce_batch(&state, vec![ended], lost).next;
    let plan = |state: &mirrorbridge_orchestrator::State| {
        state
            .retry_status(Subsystem::Control)
            .expect("a session")
            .next_start_us
    };
    let first = lost + 500 * factor(SEED, b"CONTROL1", 1);
    assert_eq!(plan(&ended), Some(first));
    let answer = |request_id: u64, hint: u64| {
        of_control(
            &line,
            ControlEvent::StateRead {
                request_id,
                began_us: now,
                result: Err(hinted(LOST, hint).into()),
            },
        )
    };
    let heard = lost + 100 * MS;
    for (hint, expected) in [
        (0, Some(first)),
        (1, Some(first)),
        (20_000, Some(heard + 20 * S)),
        (299_900, Some(lost + 300 * S)),
        // Beyond five minutes after the failure, or above the limit of its own.
        (299_901, None),
        (300_001, None),
        (u64::MAX, None),
    ] {
        let next = reduce_batch(&ended, vec![answer(request_id, hint)], heard).next;
        assert_eq!(plan(&next), expected, "{hint}");
        // The same answer again, with less, changes nothing.
        let again = reduce_batch(&next, vec![answer(request_id, 0)], heard + MS).next;
        assert_eq!(plan(&again), expected, "{hint}");
    }
    // The answer of another request brings nothing.
    let next = reduce_batch(&ended, vec![answer(request_id + 1, 200_000)], heard).next;
    assert_eq!(plan(&next), Some(first));
}

/// A clock near its end. The sums saturate, nobody panics, and nothing starts twice.
#[test]
fn a26_a_clock_near_its_end() {
    let mut line = quiet_line(vec![Try::lasts(0), fails_after(LOST, 0), Try::GOOD]);
    run_until_connect(&mut line, 2);
    run(&mut line, MS);
    for before_end in [10 * S, 1, 0] {
        let now = u64::MAX - before_end;
        let (next, effects) = batch(&line, vec![Event::Tick], now);
        assert_eq!(starts(&effects), 1);
        for hint in [0, 1, 300_000, u64::MAX] {
            let failed = Event::Control {
                session_id: line.sim.session,
                control_epoch: next.control_epoch().expect("a session"),
                event: ControlEvent::ConnectFailed(hinted(LOST, hint).into()),
            };
            let next = reduce_batch(&next, vec![failed], now);
            assert!(starts(&next.effects) <= 1);
            let again = reduce_batch(&next.next, vec![Event::Tick], u64::MAX);
            assert!(starts(&again.effects) <= 1);
        }
    }
}
