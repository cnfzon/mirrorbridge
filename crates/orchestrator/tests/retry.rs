//! The contracts of step S5 at the level of the reducer: RT-02-02, RT-06-03, -06, -07, -13,
//! -14, -15, and the tests that ADR-0014 and ADR-0024 to ADR-0027 ask for.
//!
//! The world of `support/line.rs` answers every effect. In each transition the judges of
//! `support/judge.rs` check the starts, the charges and the plan, so every scenario here is
//! checked twice. The same contracts with the actor and the mock are in `actor_retry.rs`.
#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
mod support;

use judge::factor;
use line::{Act, Close, End, Line, Look, Seen, Try};
use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, ErrorKind, SessionLifecycle, StreamState,
};
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, Effect, Event, PipelineHealth, State, StateReading,
    StreamEvent, Subsystem, UserEvent,
};
use plan::*;
use support::{Sim, ALL_VERIFIED, E1, E2, MS, NO_EVIDENCE};

// --- RT-06-03 and ADR-0027 ------------------------------------------------------------

#[test]
fn rt_06_03_ten_senders_without_a_picture_cost_nothing() {
    let mut looks = vec![Look::NoPicture { closes_us: None }; 10];
    looks.push(Look::Nobody);
    let mut line = line(Vec::new(), looks);
    run(&mut line, 51 * S);
    // The receiver starts at 0, and the sender needs 1 ms each time.
    let expected: Vec<u64> = (1..=10).map(|n| S + n * (5 * S + MS)).collect();
    assert_eq!(receivers(&line), expected);
    assert_eq!(stream(&line).used_attempts, 0);
    assert_eq!(stream(&line).automatic_starts, 0);
    assert_eq!(stream_state(&line), StreamState::Discovering);
    assert!(line.times(Seen::Connect).is_empty());
}

#[test]
fn rt_06_03_a_picture_just_before_the_limit_counts() {
    for (after_us, is_live) in [(4_999_999, true), (5_000_000, false), (5_000_001, false)] {
        let look = Look::Shows {
            after_us,
            lasts_us: 0,
            close: Close::Never,
        };
        let mut line = line(Vec::new(), vec![look, Look::Nobody]);
        run(&mut line, 5 * S + 2 * MS);
        assert_eq!(receivers(&line).is_empty(), is_live, "{after_us}");
        let state = stream_state(&line);
        assert_eq!(state == StreamState::Discovering, !is_live, "{state:?}");
        assert_eq!(stream(&line).used_attempts, 0);
    }
}

/// After an automatic start, the attempt stays charged, and no other one follows by itself.
#[test]
fn a27_an_automatic_start_without_a_sender_goes_back_to_waiting() {
    for failures in 1..=4_u8 {
        let mut looks = vec![Look::lasts(0); usize::from(failures)];
        looks.push(Look::Nobody);
        let mut line = line(Vec::new(), looks);
        run(&mut line, 60 * S);
        let all = receivers(&line);
        assert_eq!(all.len(), usize::from(failures));
        assert_eq!(stream_state(&line), StreamState::Discovering);
        assert_eq!(stream(&line).used_attempts, failures);
        assert_eq!(stream(&line).automatic_starts, u64::from(failures));
        // No receiver was started again: this one still waits, for as long as it takes.
        run(&mut line, 3_600 * S);
        assert_eq!(receivers(&line), all);
        // The user calls. The iPhone comes, and the budget goes on where it was.
        line.act(0, Act::Call);
        run(&mut line, S);
        assert_ne!(stream_state(&line), StreamState::Discovering);
        assert_eq!(stream(&line).used_attempts, failures);
    }
}

#[test]
fn a27_the_fifth_start_without_a_sender_is_the_end() {
    let mut looks = vec![Look::lasts(0); 5];
    looks.push(Look::Nobody);
    let mut line = line(Vec::new(), looks);
    run(&mut line, 60 * S);
    let last = *receivers(&line).last().expect("five starts");
    assert_eq!(receivers(&line).len(), 5);
    assert_eq!(stream_state(&line), StreamState::Failed);
    let view = line.sim.view();
    assert_eq!(view.lifecycle, SessionLifecycle::Running);
    run(&mut line, 3_600 * S);
    assert_eq!(*receivers(&line).last().expect("five starts"), last);
    assert_eq!(control_state(&line), ControlState::Ready);
}

/// The sender comes, and no picture does. The receiver begins again with a new epoch, which is
/// no automatic start, and what the old sender still sends counts for nothing.
#[test]
fn a27_an_automatic_start_without_a_picture_begins_again_once() {
    let looks = vec![
        Look::lasts(0),
        Look::NoPicture { closes_us: None },
        Look::Nobody,
    ];
    let mut line = line(Vec::new(), looks);
    run(&mut line, 4 * S);
    let old = line.state().stream_epoch().expect("a session");
    let old_frame = line.sim.next_frame();
    run(&mut line, 56 * S);
    assert_eq!(receivers(&line).len(), 2);
    assert_eq!(stream(&line).automatic_starts, 1);
    assert_eq!(stream(&line).used_attempts, 1);
    assert_eq!(line.state().stream_epoch(), Some(old + 1));
    let late = Event::Stream {
        session_id: line.sim.session,
        stream_epoch: old,
        event: StreamEvent::FramePresented(old_frame),
    };
    let (next, effects) = batch(&line, vec![late], line.now);
    assert!(effects.is_empty() && next.same_core(line.state()));
}

/// A deadline that has passed counts before an event of the same moment. So a picture, a second
/// sender or a stop that arrives exactly at the limit finds a receiver that waits again.
#[test]
fn a27_at_the_limit_the_deadline_comes_first() {
    let looks = vec![Look::lasts(0), Look::NoPicture { closes_us: None }];
    let mut line = line(Vec::new(), looks);
    run(&mut line, 2 * S);
    let started = receivers(&line)[0];
    let limit = started + MS + 5 * S;
    line.run_until(limit - 1).expect("agreed");
    let mut frame = line.sim.next_frame();
    frame.received_us = limit - 1;
    let picture = || of_stream(&line, StreamEvent::FramePresented(frame));
    let epoch = line.state().stream_epoch();
    // One moment before, it is a picture.
    let (next, effects) = batch(&line, vec![picture()], limit - 1);
    assert_eq!((next.stream_epoch(), starts(&effects)), (epoch, 0));
    let live = next.retry_status(Subsystem::Stream).expect("a session");
    assert!(!live.is_trying);
    let fatal = || of_stream(&line, StreamEvent::Fatal);
    let stop = || user(&line, UserEvent::Stop);
    for (name, event, receivers) in [
        ("a picture", picture(), 1),
        ("a fatal error", fatal(), 0),
        ("a stop", stop(), 0),
    ] {
        let (next, effects) = batch(&line, vec![event], limit);
        assert_eq!(starts(&effects), receivers, "{name}: {effects:?}");
        let status = next.retry_status(Subsystem::Stream).expect("a session");
        assert_eq!(status.used_attempts, 1, "{name}");
        assert_eq!(status.next_start_us, None, "{name}");
    }
    // A fatal error in the last moment ends the stream for good.
    let (next, effects) = batch(&line, vec![fatal()], limit - 1);
    assert_eq!(starts(&effects), 0);
    let view = next.snapshot().expect("a session");
    assert_eq!(view.presentation.stream, StreamState::Failed);
}

/// CR-49. The sender comes in the attempts 1 to 5 and shows nothing. Only the fifth is the end.
#[test]
fn a27_every_attempt_whose_sender_shows_nothing() {
    for attempt in 1..=5_u8 {
        let mut looks = vec![Look::lasts(0); usize::from(attempt)];
        looks.extend([Look::NoPicture { closes_us: None }, Look::Nobody]);
        let mut line = line(Vec::new(), looks);
        run(&mut line, 90 * S);
        let is_last = attempt == 5;
        assert_eq!(stream(&line).used_attempts, attempt);
        assert_eq!(stream(&line).automatic_starts, u64::from(attempt));
        assert_eq!(stream(&line).next_start_us, None);
        // The receiver that waits for the user again is no automatic start.
        let again = usize::from(!is_last);
        assert_eq!(receivers(&line).len(), usize::from(attempt) + again);
        let state = if is_last {
            StreamState::Failed
        } else {
            StreamState::Discovering
        };
        assert_eq!(stream_state(&line), state, "{attempt}");
        let count = receivers(&line).len();
        run(&mut line, 3_600 * S);
        assert_eq!(receivers(&line).len(), count);
    }
}

/// CR-49. A second report of the same sender moves no limit, and it is no new attempt.
#[test]
fn a27_a_second_sender_does_not_move_the_limit() {
    let mut line = line(Vec::new(), vec![Look::NoPicture { closes_us: None }]);
    run(&mut line, 3 * S);
    let again = StreamEvent::SenderConnected {
        support: line.sim.support,
        same_device: None,
        appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
    };
    let limit = S + MS + 5 * S;
    let (state, effects) = batch(&line, vec![of_stream(&line, again)], line.now);
    assert_eq!(starts(&effects), 0);
    line.sim.state = state;
    line.run_until(limit - 1).expect("the judges agree");
    assert!(receivers(&line).is_empty());
    run(&mut line, 1);
    assert_eq!(receivers(&line), [limit]);
    assert_eq!(stream(&line).used_attempts, 0);
}

/// The iPhone goes silent before the first picture was due: a loss, with its own charge.
#[test]
fn a27_a_loss_before_the_limit_is_a_loss() {
    let mut line = line(Vec::new(), vec![Look::NoPicture { closes_us: Some(S) }]);
    run(&mut line, 30 * S);
    assert_eq!(receivers(&line), [S + MS + S], "a reported end, at once");
    assert_eq!(stream(&line).used_attempts, 1);
}

// --- RT-06-06 and ADR-0014 ------------------------------------------------------------

#[test]
fn rt_06_06_five_failures_end_the_stream_and_not_control() {
    let mut line = line(Vec::new(), vec![Look::lasts(0); 20]);
    run(&mut line, 3_600 * S);
    // Each connection lasts 1 ms until the sender, 1 ms until the picture, and ends at the next
    // evidence 400 ms after the sender.
    let lasts = MS + 400 * MS;
    let mut expected = vec![S + lasts];
    for attempt in 2..=5 {
        let ended = expected.last().expect("one") + lasts;
        expected.push(ended + stream_delay(attempt, usize::try_from(attempt).expect("small")));
    }
    assert_eq!(receivers(&line), expected);
    assert_eq!(stream_state(&line), StreamState::Failed);
    assert_eq!(control_state(&line), ControlState::Ready);
    assert!(!line.sim.is_open());
    assert_eq!(line.times(Seen::Connect).len(), 1);
}

/// The third failure is one that no attempt can repair.
#[test]
fn rt_06_06_a_fatal_error_ends_the_row_early() {
    let looks = vec![Look::lasts(0), Look::lasts(0), NO_STREAM, Look::GOOD];
    let mut line = line(Vec::new(), looks);
    run(&mut line, 600 * S);
    assert_eq!(receivers(&line).len(), 2);
    assert_eq!(
        stream(&line).used_attempts,
        2,
        "it ended nothing but its own attempt"
    );
    assert_eq!(stream_state(&line), StreamState::Failed);
    assert_eq!(control_state(&line), ControlState::Ready);
}

/// The end is reported once more after the fifth failure, for the last receiver and for an
/// older one.
#[test]
fn rt_06_06_a_second_close_after_the_last_one_changes_nothing() {
    let mut line = line(Vec::new(), vec![Look::lasts(0); 20]);
    run(&mut line, 60 * S);
    assert_eq!(stream_state(&line), StreamState::Failed);
    let last = line.state().stream_epoch().expect("a session");
    for stream_epoch in [last, last - 1] {
        let close = Event::Stream {
            session_id: line.sim.session,
            stream_epoch,
            event: StreamEvent::TransportClosed,
        };
        for events in [vec![close.clone()], vec![close.clone(), close]] {
            let (state, effects) = batch(&line, events, line.now);
            assert!(effects.is_empty(), "{effects:?}");
            assert!(state.same_core(line.state()));
        }
    }
}

#[test]
fn a14_01_a_close_after_health_starts_at_once_and_uses_one_attempt() {
    let mut line = line(Vec::new(), vec![Look::lasts(31 * S), Look::GOOD]);
    run(&mut line, 40 * S);
    assert_eq!(receivers(&line), [S + 2 * MS + 31 * S]);
    assert_eq!(stream(&line).used_attempts, 1);
}

#[test]
fn a14_02_rt_06_14_the_stream_is_healthy_after_30_s_of_evidence() {
    // The evidence comes every 400 ms after the sender. The picture is the first `Live`.
    for (evidence_us, attempt) in [(29_999_999, 3), (30 * S, 1)] {
        // The picture comes so late that the last evidence is this long after it.
        let sender_to_last = 30_400 * MS;
        let look = Look::Shows {
            after_us: sender_to_last - evidence_us,
            lasts_us: evidence_us + MS,
            close: Close::Reported,
        };
        let mut line = line(
            Vec::new(),
            vec![Look::lasts(0), Look::lasts(0), look, Look::GOOD],
        );
        run(&mut line, 60 * S);
        let all = receivers(&line);
        let ended = all[1] + 2 * MS + sender_to_last;
        let wait = if attempt == 1 { 0 } else { stream_delay(3, 3) };
        assert_eq!(all.len(), 3);
        let found = (all[2] - ended, stream(&line).used_attempts);
        assert_eq!(found, (wait, attempt), "{evidence_us}");
    }
}

/// The same limit for every kind of evidence: answers to probes, messages, or frames alone.
#[test]
fn rt_06_14_the_stream_is_healthy_whatever_the_evidence_is() {
    for evidence in [E1, E2, NO_EVIDENCE] {
        for (last_us, used) in [(29_999_999, 1), (30 * S, 0)] {
            let mut sim = Sim::new(CoordinateMode::Relative);
            sim.support = evidence;
            sim.verify(ALL_VERIFIED);
            sim.start(None);
            sim.go_live();
            sim.stream(StreamEvent::TransportClosed);
            assert!(sim.reconnects(Subsystem::Stream), "at once");
            sim.connect_sender(None);
            sim.pipeline(PipelineHealth::Healthy);
            sim.frame();
            if evidence != NO_EVIDENCE {
                show_evidence(&mut sim);
            }
            assert_eq!(sim.view().presentation.stream, StreamState::Live);
            let live = sim.now;
            while sim.now + 200 * MS < live + last_us {
                sim.run(100 * MS);
            }
            assert_eq!(status_of(&sim).used_attempts, 1, "{evidence:?}");
            // The last evidence comes exactly then.
            sim.wait(live + last_us - sim.now);
            show_evidence(&mut sim);
            assert_eq!(sim.view().presentation.stream, StreamState::Live);
            let found = status_of(&sim).used_attempts;
            assert_eq!(found, used, "{evidence:?} {last_us}");
        }
    }
}

/// Evidence of this moment.
fn show_evidence(sim: &mut Sim) {
    if sim.support == E1 {
        sim.probe(0);
    } else if sim.support == E2 {
        sim.prove(1);
    } else {
        sim.frame();
    }
}

fn status_of(sim: &Sim) -> mirrorbridge_orchestrator::RetryStatus {
    let status = sim.state.retry_status(Subsystem::Stream);
    status.expect("a session")
}

#[test]
fn a14_03_a_silent_end_starts_no_earlier_than_the_loss() {
    let look = Look::Shows {
        after_us: MS,
        lasts_us: 400 * MS,
        close: Close::Silent,
    };
    let mut line = line(Vec::new(), vec![look, Look::GOOD]);
    run(&mut line, 10 * S);
    // The newest evidence came at the first message.
    let newest = S + MS + 400 * MS;
    // `Dead` 1,000 ms later is the failure. The delay is over when the loss is noticed.
    assert_eq!(receivers(&line), [newest + 2 * S]);
}

#[test]
fn a14_04_two_ends_are_one_failure() {
    let mut line = line(Vec::new(), vec![Look::lasts(0), Look::lasts(0), Look::GOOD]);
    run(&mut line, 450 * MS);
    let close = || of_stream(&line, StreamEvent::TransportClosed);
    // The first attempt runs and its sender is there. Two closes in one batch are one failure.
    let (next, effects) = batch(&line, vec![close(), close()], line.now);
    assert_eq!(starts(&effects), 0);
    let status = next.retry_status(Subsystem::Stream).expect("a session");
    assert_eq!((status.used_attempts, status.automatic_starts), (1, 1));
    let planned = status.next_start_us.expect("the second one");
    // Another one while the attempt waits changes nothing.
    let again = reduce_batch(&next, vec![close()], line.now + 1);
    let status = again.next.retry_status(Subsystem::Stream);
    assert_eq!(
        status.and_then(|status| status.next_start_us),
        Some(planned)
    );
    // The close arrives after the evidence was too old: the loss counts, and once.
    let late = line.now + 10 * S;
    let (next, effects) = batch(&line, vec![close()], late);
    assert_eq!(starts(&effects), 1);
    let status = next.retry_status(Subsystem::Stream).expect("a session");
    assert_eq!((status.used_attempts, status.automatic_starts), (1, 2));
}

/// Every order of a start that is due and of a stop, and of a close and a stop.
#[test]
fn a14_05_a24_14_a_stop_goes_before_a_start_that_is_due() {
    let mut line = line(
        vec![Try::lasts(S), Try::fails(LOST)],
        vec![Look::lasts(0); 4],
    );
    run(&mut line, 3 * S);
    for side in [Subsystem::Control, Subsystem::Stream] {
        let status = line.state().retry_status(side).expect("a session");
        let Some(due) = status.next_start_us else {
            continue;
        };
        for at_us in [due, due + 600 * S] {
            let close = || of_stream(&line, StreamEvent::TransportClosed);
            let stop = || user(&line, UserEvent::Stop);
            for events in [
                vec![stop()],
                vec![Event::Tick, stop()],
                vec![stop(), Event::Tick],
                vec![close(), stop()],
                vec![stop(), close()],
            ] {
                let (next, effects) = batch(&line, events, at_us);
                assert_eq!(starts(&effects), 0, "{effects:?}");
                let later = reduce_batch(&next, vec![Event::Tick], at_us + 3_600 * S);
                assert_eq!(starts(&later.effects), 0);
            }
            let (_, effects) = batch(&line, vec![Event::Tick], at_us);
            assert!(starts(&effects) > 0, "without a stop it starts");
        }
    }
}

#[test]
fn a14_06_a_close_with_a_full_window_waits() {
    // Four quick ends, then one that works for 31 s and fills the budget, and quick ends again.
    let mut looks = vec![Look::lasts(0); 4];
    looks.push(Look::lasts(31 * S));
    looks.extend([Look::lasts(0); 3]);
    let mut line = line(Vec::new(), looks);
    run(&mut line, 80 * S);
    let first = receivers(&line)[0];
    assert!(receivers(&line).contains(&(first + 60 * S)));
    let all = receivers(&line);
    // The fifth start comes at once, because the budget is full again. The sixth would too, but
    // for the window.
    assert!(all[5] == all[0] + 60 * S, "{all:?}");
    assert!(all[4] + 10 * S < all[5]);
}

#[test]
fn a14_08_a14_09_control_has_its_delay_and_a_fatal_stream_none() {
    let mut line = line(vec![Try::lasts(S), Try::GOOD], vec![Look::GOOD]);
    run(&mut line, 10 * S);
    let lost = line.times(Seen::Connect)[0] + 2 * MS + S;
    assert_eq!(connects(&line), [lost + control_delay(1, 1)]);
    let mut line = quiet_line(Vec::new());
    run(&mut line, 3_600 * S);
    assert!(receivers(&line).is_empty());
    assert_eq!(stream_state(&line), StreamState::Failed);
}

// --- RT-06-07, RT-06-13, RT-06-15 -------------------------------------------------------

/// The times of ten failures, calculated by hand: `hold` is how long an attempt takes.
fn ten_starts(lost: u64, hold: u64) -> Vec<u64> {
    let mut all: Vec<u64> = Vec::new();
    let mut failed = lost;
    for number in 1..=10_usize {
        let attempt = (number - 1) % 5 + 1;
        let mut at = failed + control_delay(number as u64, attempt);
        if number == 6 {
            at = at.max(failed + 30 * S);
        }
        if number > 5 {
            at = at.max(all[number - 6] + 60 * S);
        }
        all.push(at);
        failed = at + hold;
    }
    all
}

#[test]
fn rt_06_07_ten_failures_end_control_and_not_the_stream() {
    for hold in [0, MS, 5 * S] {
        for kind in [
            LOST,
            ErrorKind::Timeout,
            ErrorKind::Transient,
            ErrorKind::Internal,
        ] {
            let mut tries = vec![Try::lasts(S)];
            tries.extend([fails_after(kind, hold); 20]);
            let mut line = line(tries, vec![Look::GOOD]);
            let lost = S + 2 * MS + 2 * MS + S;
            let expected = ten_starts(lost, hold);
            line.run_until(expected[5] - 1).expect("agreed");
            assert_eq!(control_state(&line), ControlState::Recovering);
            assert_eq!((control(&line).cycle, control(&line).used_attempts), (2, 0));
            run(&mut line, 3_600 * S);
            assert_eq!(connects(&line), expected, "{kind:?} {hold}");
            assert_eq!(control_state(&line), ControlState::Failed);
            assert_eq!(stream_state(&line), StreamState::Live);
            assert_eq!(stream(&line).automatic_starts, 0);
        }
    }
}

/// P08-03. Every new connection works, and its first release fails. Each start is one failure,
/// and no connection counts as a release.
#[test]
fn p1b2_p08_03_a_first_release_that_always_fails() {
    for kind in [ErrorKind::Timeout, ErrorKind::Transient] {
        let mut tries = vec![Try::lasts(S)];
        tries.extend(
            [Try::Works {
                release: Err(kind.into()),
                is_locked: false,
                lasts_us: 0,
                end: End::Never,
            }; 20],
        );
        let mut line = line(tries, vec![Look::GOOD]);
        let expected = ten_starts(S + 2 * MS + 2 * MS + S, 2 * MS);
        for (index, at) in expected.iter().enumerate() {
            line.run_until(at - 1).expect("agreed");
            assert_eq!(control(&line).automatic_starts, index as u64, "{kind:?}");
            assert_eq!(control_state(&line), ControlState::Recovering);
            assert!(has(&line, ClosingCause::ReleasePending) || index == 0);
        }
        run(&mut line, 3_600 * S);
        assert_eq!(connects(&line), expected, "{kind:?}");
        assert_eq!(control_state(&line), ControlState::Failed);
        assert!(has(&line, ClosingCause::ReleasePending));
        assert_eq!(stream_state(&line), StreamState::Live);
        assert_eq!(stream(&line).automatic_starts, 0);
    }
}

#[test]
fn rt_06_07_the_user_or_a_final_error_ends_the_schedule() {
    // `RetryControl` in the cooldown starts at once, with a fresh budget and an empty window.
    let mut tries = vec![Try::lasts(S)];
    tries.extend([Try::fails(LOST); 5]);
    tries.extend([Try::lasts(0), Try::fails(LOST)]);
    let mut line = quiet_line(tries);
    run(&mut line, 30 * S);
    assert_eq!(control(&line).cycle, 2);
    line.act(0, Act::Retry);
    run(&mut line, 0);
    let retried = line.now;
    assert_eq!(connects(&line).last(), Some(&retried));
    run(&mut line, 10 * S);
    let lost = retried + 2 * MS;
    assert_eq!(connects(&line)[6], lost + control_delay(6, 1));
    // The third failure needs the user.
    for kind in [
        ErrorKind::AuthExpired,
        ErrorKind::PermissionDenied,
        ErrorKind::HardwareUnsupported,
        ErrorKind::ProtocolMismatch,
    ] {
        let tries = vec![
            Try::lasts(S),
            Try::fails(LOST),
            Try::fails(LOST),
            Try::fails(kind),
        ];
        let mut line = quiet_line(tries);
        run(&mut line, 3_600 * S);
        assert_eq!(connects(&line).len(), 3, "{kind:?}");
    }
}

/// Whatever connects fails 100 ms later, for ten minutes. The judge counts from the effects.
#[test]
fn rt_06_13_never_more_than_five_starts_in_60_s() {
    for (control_fails, stream_fails) in [(true, false), (false, true), (true, true)] {
        for with_user in [false, true] {
            let tries = if control_fails {
                vec![Try::lasts(100 * MS); 2_000]
            } else {
                Vec::new()
            };
            let looks = if stream_fails {
                vec![Look::lasts(100 * MS); 2_000]
            } else {
                Vec::new()
            };
            let mut line = line(tries, looks);
            let mut retries = vec![0];
            for _ in 0..600 {
                if with_user && control_state(&line) == ControlState::Failed {
                    line.act(0, Act::Retry);
                    retries.push(line.now);
                }
                run(&mut line, S);
            }
            for (all, breaks) in [(connects(&line), &retries), (receivers(&line), &vec![0])] {
                let automatic = |at: &&u64| !retries.contains(at);
                let all: Vec<u64> = all.iter().filter(automatic).copied().collect();
                for end in &all {
                    let from = breaks.iter().filter(|at| *at <= end).max();
                    let from = from.expect("the start of the session");
                    let counts = |at: &&u64| **at + 60 * S > *end && *at <= end && *at >= from;
                    assert!(all.iter().filter(counts).count() <= 5, "{all:?}");
                }
            }
            if !control_fails {
                assert_eq!(control_state(&line), ControlState::Ready);
            }
            if !stream_fails {
                assert_eq!(stream_state(&line), StreamState::Live);
            }
            if control_fails && with_user {
                assert!(retries.len() > 3);
            }
        }
    }
}

/// The stream fails for ten minutes, and the user starts a new session whenever it has given up.
/// Nothing of the old session counts in the new one, and in each one the limits hold.
#[test]
fn rt_06_13_a_new_session_for_a_stream_that_gave_up() {
    let mut line = line(Vec::new(), vec![Look::lasts(100 * MS); 2_000]);
    let end = line.now + 600 * S;
    let mut sessions = vec![0];
    while line.now < end {
        run(&mut line, S);
        if stream_state(&line) != StreamState::Failed {
            continue;
        }
        let status = stream(&line);
        assert_eq!((status.automatic_starts, status.used_attempts), (5, 5));
        line.act(0, Act::Stop);
        run(&mut line, 3 * S);
        sessions.push(line.times(Seen::Receiver).len());
        line.start_again();
        let status = stream(&line);
        assert_eq!((status.automatic_starts, status.used_attempts), (0, 0));
    }
    assert!(sessions.len() > 10, "{sessions:?}");
    // The first receiver of a session is no automatic start.
    let all = line.times(Seen::Receiver);
    for bounds in sessions.windows(2) {
        let automatic = &all[bounds[0] + 1..bounds[1]];
        assert_eq!(automatic.len(), 5);
        // The two sides of each start: its delay is that of the same start in every session.
        let first = &all[1..6];
        let since = |starts: &[u64], n: usize| starts[n] - starts[0];
        for n in 1..5 {
            assert_eq!(since(automatic, n), since(first, n));
        }
    }
}

#[test]
fn rt_06_13_a_start_that_is_60_s_old_does_not_count() {
    let mut tries = vec![Try::lasts(S)];
    tries.extend([fails_after(LOST, 0); 6]);
    let mut line = quiet_line(tries);
    let first = run_until_connect(&mut line, 2);
    let first = first.min(connects(&line)[0]);
    line.run_until(first + 60 * S - 1).expect("agreed");
    assert_eq!(connects(&line).len(), 5);
    line.run_until(first + 60 * S).expect("agreed");
    assert_eq!(connects(&line).len(), 6);
}

#[test]
fn rt_06_15_the_same_seed_gives_the_same_run() {
    let play = |seed: u64| {
        let mut tries = vec![Try::lasts(S)];
        tries.extend([Try::lasts(100 * MS); 4]);
        let mut line = Line::new(seed, tries, vec![Look::lasts(S); 5]);
        line.trace = Some(0xCBF2_9CE4_8422_2325);
        line.start();
        run(&mut line, 600 * S);
        let state = line.state().clone();
        (line.trace, connects(&line), receivers(&line), state)
    };
    let (first, second, other) = (play(1), play(1), play(2));
    assert_eq!(first, second);
    assert_ne!(first.0, other.0);
    assert_ne!(first.1, other.1);
    assert_ne!(first.2, other.2);
    // The two sides use different factors: the delays of the second attempts do not match.
    let factors = |side| [2, 3, 4, 5].map(|number| factor(1, side, number));
    assert_ne!(factors(b"CONTROL1"), factors(b"STREAM_1"));
}

// --- RT-06-14 and ADR-0025 for control ----------------------------------------------------

/// One connection of control whose reports come at chosen times.
#[derive(Clone)]
struct Checks {
    sim: support::Sim,
    state: State,
    first_us: u64,
    /// The check that runs, and since when.
    asked: Option<(u64, u64)>,
}

impl Checks {
    /// Two attempts are charged, and the third connection has its first proof.
    fn new() -> Self {
        let mut line = quiet_line(vec![Try::lasts(0), Try::fails(LOST), Try::GOOD]);
        run_until_connect(&mut line, 3);
        let connected = line.now;
        run(&mut line, 3 * MS);
        let first_us = *line.times(Seen::Connect).last().expect("three") + 2 * MS + MS / 2;
        assert!(first_us < line.now && connected < line.now);
        let state = line.state().clone();
        let status = state.retry_status(Subsystem::Control).expect("a session");
        assert_eq!((status.used_attempts, status.is_trying), (2, false));
        Self {
            sim: line.sim,
            state,
            first_us,
            asked: None,
        }
    }

    fn send(&mut self, event: ControlEvent, at_us: u64) -> Vec<Effect> {
        let event = Event::Control {
            session_id: self.sim.session,
            control_epoch: self.state.control_epoch().expect("a session"),
            event,
        };
        let next = reduce_batch(&self.state, vec![event], at_us);
        self.state = next.next;
        self.note(&next.effects, at_us);
        next.effects
    }

    fn note(&mut self, effects: &[Effect], at_us: u64) {
        for effect in effects {
            if let Effect::ReadState { request_id, .. } = effect {
                self.asked = Some((*request_id, at_us));
            }
        }
    }

    /// The check that is due begins a little before this time and is answered then.
    fn answer(&mut self, at_us: u64, change: impl FnOnce(&mut StateReading)) {
        self.answer_with(at_us, |reading| {
            change(reading);
            None
        });
    }

    fn answer_with(
        &mut self,
        at_us: u64,
        change: impl FnOnce(&mut StateReading) -> Option<ErrorKind>,
    ) {
        // Some answers ask for another check at once. It is good.
        if let Some((request_id, began_us)) = self.asked.take() {
            let mut reading = self.reading(began_us + MS);
            self.reply(request_id, began_us, &mut reading, None, began_us + MS);
        }
        let next = reduce_batch(&self.state, vec![Event::Tick], at_us - 200 * MS);
        self.state = next.next;
        self.note(&next.effects, at_us - 200 * MS);
        let (request_id, began_us) = self.asked.take().expect("a check is due");
        let mut reading = self.reading(at_us);
        let error = change(&mut reading);
        self.reply(request_id, began_us, &mut reading, error, at_us);
    }

    fn reading(&mut self, at_us: u64) -> StateReading {
        self.sim.state = self.state.clone();
        self.sim.locked = Some(false);
        let mut reading = self.sim.state_reading();
        reading.health.observed_us = at_us;
        reading
    }

    fn reply(
        &mut self,
        request_id: u64,
        began_us: u64,
        reading: &mut StateReading,
        error: Option<ErrorKind>,
        at_us: u64,
    ) {
        let known = &mut self.sim.capabilities;
        if reading.capabilities.capability_revision > known.capability_revision {
            *known = reading.capabilities.clone();
        }
        let result = error.map_or(Ok(Box::new(reading.clone())), |kind| Err(kind.into()));
        let event = ControlEvent::StateRead {
            request_id,
            began_us,
            result,
        };
        self.send(event, at_us);
    }

    /// The backend reports the end of the link.
    fn lose(&mut self, at_us: u64) -> Vec<Effect> {
        let epoch = self.state.control_epoch().expect("a session");
        let (sender, mut receiver) = mirrorbridge_control::backend_events(self.sim.session, epoch);
        sender.send(BackendEventKind::Disconnected, at_us);
        self.send(ControlEvent::Observed(Box::new(receiver.read())), at_us)
    }

    /// Good reports at these times after the first proof, in milliseconds.
    fn proofs(&mut self, after_ms: &[u64]) -> &mut Self {
        for ms in after_ms {
            self.answer(self.first_us + ms * MS, |_| {});
        }
        self
    }

    fn used(&self) -> u8 {
        let status = self.state.retry_status(Subsystem::Control);
        status.expect("a session").used_attempts
    }
}

const EVERY_5_S: [u64; 5] = [5_000, 10_000, 15_000, 20_000, 25_000];

#[test]
fn rt_06_14_control_is_healthy_after_30_s_between_two_proofs() {
    for (last_us, used) in [(29_999_999, 2), (30 * S, 0), (30_000_001, 2)] {
        let mut checks = Checks::new();
        checks.proofs(&EVERY_5_S);
        let last = checks.first_us + last_us;
        // The third time is also one microsecond after the longest gap, so the span begins again.
        checks.answer(last, |_| {});
        assert_eq!(checks.used(), used, "{last_us}");
        // The next loss has the delay of attempt 3, or of attempt 1.
        let effects = checks.lose(last + MS);
        assert_eq!(starts(&effects), 0);
        let status = checks.state.retry_status(Subsystem::Control);
        let next = status.expect("a session").next_start_us.expect("a plan");
        let attempt = usize::from(used) + 1;
        assert_eq!(next, last + MS + control_delay(3, attempt), "{last_us}");
    }
}

/// CR-51. 29 s of proofs. The next report is made 30 s after the first one, and heard ten
/// minutes later, together with the end of the link.
///
/// It is a proof of the past and fills the budget. It is none of the present: the link is over
/// at once. Whether such a report may open input is the open question of ADR-0023.
#[test]
fn a25_a_report_that_is_heard_late_proves_only_the_past() {
    let mut checks = Checks::new();
    checks.proofs(&[5_000, 10_000, 15_000, 20_000, 25_000, 28_500]);
    assert_eq!(checks.used(), 2);
    let (began, made) = (checks.first_us + 29_600 * MS, checks.first_us + 30 * S);
    let asked = reduce_batch(&checks.state, vec![Event::Tick], began);
    let request_id = asked.effects.iter().find_map(|effect| match effect {
        Effect::ReadState { request_id, .. } => Some(*request_id),
        _ => None,
    });
    checks.state = asked.next;
    checks.sim.state = checks.state.clone();
    let heard = made + 600 * S;
    let answer = |checks: &Checks, made: u64| {
        let mut reading = checks.sim.state_reading();
        reading.health.observed_us = made;
        ControlEvent::StateRead {
            request_id: request_id.expect("a check is due"),
            began_us: began,
            result: Ok(Box::new(reading)),
        }
    };
    // Without a report there is no credit, however much time has passed.
    let mut silent = checks.clone();
    silent.lose(heard);
    assert_eq!(silent.used(), 2);
    // Made one microsecond earlier, it is not enough.
    let mut early = checks.clone();
    let event = answer(&early, made - 1);
    early.send(event, heard);
    early.lose(heard);
    assert_eq!(early.used(), 2);
    let event = answer(&checks, made);
    checks.send(event, heard);
    assert_eq!(checks.used(), 0);
    checks.lose(heard);
    assert_eq!(checks.used(), 0);
    let status = checks.state.retry_status(Subsystem::Control);
    let next = status.expect("a session").next_start_us;
    assert_eq!(next, Some(heard + control_delay(3, 1)));
}

/// CR-51. The same late report in one transition with the end of the link, or with a lock. The
/// event has its rank before the answer, whatever the order in the batch.
#[test]
fn a25_a_late_report_together_with_bad_news() {
    use mirrorbridge_contracts::BackendEventKind;
    for (news, reported_first) in [
        (BackendEventKind::Disconnected, false),
        (BackendEventKind::Disconnected, true),
        (BackendEventKind::DeviceLocked, false),
        (BackendEventKind::DeviceLocked, true),
    ] {
        let mut checks = Checks::new();
        checks.proofs(&[5_000, 10_000, 15_000, 20_000, 25_000, 28_500]);
        let (began, made) = (checks.first_us + 29_600 * MS, checks.first_us + 30 * S);
        let asked = reduce_batch(&checks.state, vec![Event::Tick], began);
        let request_id = asked.effects.iter().find_map(|effect| match effect {
            Effect::ReadState { request_id, .. } => Some(*request_id),
            _ => None,
        });
        let state = asked.next;
        checks.sim.state = state.clone();
        let mut reading = checks.sim.state_reading();
        reading.health.observed_us = made;
        let epoch = state.control_epoch().expect("a session");
        let session_id = checks.sim.session;
        let (sender, mut channel) = mirrorbridge_control::backend_events(session_id, epoch);
        let heard = made + 600 * S;
        sender.send(news, made + S);
        let mut events = vec![
            ControlEvent::StateRead {
                request_id: request_id.expect("a check is due"),
                began_us: began,
                result: Ok(Box::new(reading)),
            },
            ControlEvent::Observed(Box::new(channel.read())),
        ];
        if reported_first {
            events.reverse();
        }
        let events = events.into_iter().map(|event| Event::Control {
            session_id,
            control_epoch: epoch,
            event,
        });
        let next = reduce_batch(&state, events, heard).next;
        let status = next.retry_status(Subsystem::Control).expect("a session");
        assert_eq!(status.used_attempts, 2, "{news:?}: nothing is given back");
        let is_open = next.snapshot().expect("a session").control.gate;
        assert_ne!(is_open, mirrorbridge_contracts::InputGate::Open);
    }
}

type Change = fn(&mut StateReading) -> Option<ErrorKind>;

/// The truth table of ADR-0025. One report 15 s after the first proof is special, and the
/// others are good.
#[test]
fn a25_what_breaks_the_span_and_what_does_not() {
    let rows: [(&str, Change, bool); 8] = [
        ("good", |_| None, true),
        (
            "no metrics",
            |reading| {
                reading.metrics = None;
                None
            },
            true,
        ),
        (
            "nobody knows about the lock",
            |reading| {
                reading.health.device_locked = None;
                None
            },
            true,
        ),
        (
            "newer abilities",
            |reading| {
                reading.capabilities.capability_revision += 1;
                None
            },
            true,
        ),
        ("one failed check", |_| Some(ErrorKind::Transient), false),
        (
            "a check without an answer",
            |_| Some(ErrorKind::Timeout),
            false,
        ),
        (
            "made after its limit",
            |reading| {
                reading.health.observed_us += 1_500 * MS;
                None
            },
            false,
        ),
        (
            "older abilities",
            |reading| {
                reading.capabilities.capability_revision = 0;
                None
            },
            false,
        ),
    ];
    for (name, change, counts) in rows {
        let mut checks = Checks::new();
        checks.proofs(&[5_000, 10_000]);
        checks.answer_with(checks.first_us + 12 * S, change);
        checks.proofs(&[15_000, 20_000, 25_000, 30_000]);
        assert_eq!(checks.used() == 0, counts, "{name}");
        // After a break, the span begins with the next proof.
        checks.proofs(&[35_000, 40_000, 44_999]);
        assert_eq!(checks.used() == 0, counts, "{name}");
        checks.proofs(&[46_000]);
        assert_eq!(checks.used(), 0, "{name}");
    }
}

/// A gap of 5,000 ms is allowed, and one of 5,001 ms begins the span again.
#[test]
fn a25_the_longest_gap() {
    for (gap_ms, used) in [(5_000, 0), (5_001, 2)] {
        let mut checks = Checks::new();
        let second = 10_000 + gap_ms;
        checks.proofs(&[5_000, 10_000, second, 20_000, 25_000, 30_000]);
        assert_eq!(checks.used(), used, "{gap_ms}");
    }
    // Ten minutes of sleep, and then good reports again.
    let mut checks = Checks::new();
    checks.proofs(&[5_000, 10_000, 15_000, 20_000, 25_000, 625_000]);
    assert_eq!(checks.used(), 2);
}

/// While the phone is known to be locked, the span grows and nothing is reset.
#[test]
fn a25_a_lock_delays_the_reset_until_the_first_proof_without_it() {
    let mut checks = Checks::new();
    checks.proofs(&[5_000]);
    for ms in (10_000..=600_000).step_by(5_000) {
        checks.answer(checks.first_us + ms * MS, |reading| {
            reading.health.device_locked = Some(true);
        });
        assert_eq!(checks.used(), 2, "{ms}");
    }
    let locked = |state: &State| {
        let causes = state.closing_causes().expect("a session");
        causes.contains(ClosingCause::DeviceLocked)
    };
    assert!(locked(&checks.state));
    // The unlock is reported, and a check that began after it agrees.
    let epoch = checks.state.control_epoch().expect("a session");
    let (sender, mut receiver) = mirrorbridge_control::backend_events(checks.sim.session, epoch);
    let now = checks.first_us + 600_100 * MS;
    sender.send(BackendEventKind::DeviceUnlocked, now);
    checks.send(ControlEvent::Observed(Box::new(receiver.read())), now);
    assert_eq!(checks.used(), 2, "the event alone proves nothing");
}

/// An hour of health and then three failed checks: the first attempt.
#[test]
fn a25_health_is_not_taken_back() {
    let mut tries = vec![Try::lasts(0), Try::fails(LOST), Try::fails(LOST)];
    tries.push(Try::Works {
        release: Ok(()),
        is_locked: false,
        lasts_us: 3_600 * S,
        end: End::Checks(ErrorKind::Timeout),
    });
    tries.push(Try::fails(LOST));
    let mut line = quiet_line(tries);
    run(&mut line, 3_700 * S);
    assert_eq!(connects(&line).len(), 5);
    let times = connects(&line);
    let failed = line
        .times(Seen::Disconnect)
        .into_iter()
        .rfind(|at| *at < times[3]);
    assert_eq!(times[3], failed.expect("the end") + control_delay(4, 1));
    // The reset leaves the window alone: all five starts are in the count of the session.
    assert_eq!(control(&line).automatic_starts, 5);
}
