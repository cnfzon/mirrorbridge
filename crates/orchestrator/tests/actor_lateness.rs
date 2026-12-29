//! Where the time goes when something is late, one cause at a time. `actor_timing.rs` makes
//! every timer late by the same amount and looks at the sum.
//!
//! All of it is virtual time and follows from the design. How late Windows really is stays
//! `[VERIFY_ON_DEVICE]`, and no result here is a promise about it.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{CoordinateMode, Delivery, StreamState};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{CommandOutcome, Effect, State, StreamEvent, UiEvent, UserEvent};
use rig::{finish, Mark, Method, Point, Rig};
use support::{area, button, capabilities, tap, MS};

const PROBE_US: u64 = 500 * MS;
const SLOW_US: u64 = 250 * MS;

fn set_late(rig: &Rig, late_us: u64) {
    *rig.late_us.lock().expect("no panic") = late_us;
}

fn probes(rig: &Rig) -> Vec<(u64, u64)> {
    let stage = rig.stage();
    let sent = stage
        .performed
        .iter()
        .filter_map(|(at, effect)| match effect {
            Effect::SendProbe { probe_id, .. } => Some((*at, *probe_id)),
            _ => None,
        });
    sent.collect()
}

/// An open session on a quiet screen, 2 ms after a probe was sent. Its answer has just
/// arrived. Returns the time when it was sent.
fn right_after_an_answer(late_us: u64) -> (Rig, u64) {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().probe_latency = Some(MS);
    set_late(&rig, late_us);
    rig.run(3_000 * MS);
    rig.clear();
    while probes(&rig).is_empty() {
        rig.run(MS);
    }
    let (sent, _) = probes(&rig)[0];
    rig.run_until(sent + 2 * MS);
    assert!(rig.is_open());
    (rig, sent)
}

/// The same, and the heartbeat needs no turn for at least 1,150 ms after the probe was sent.
/// A turn for it would see a time limit of the probe that has passed before its late timer.
fn right_after_an_answer_without_a_heartbeat(late_us: u64) -> (Rig, u64) {
    let (mut rig, _) = right_after_an_answer(late_us);
    // Each check is slow, and the next one begins when it ends. So the two schedules shift.
    rig.stage().health_us = 1_390 * MS;
    for _ in 0..200 {
        rig.clear();
        while probes(&rig).is_empty() {
            rig.run(MS);
        }
        let sent = probes(&rig)[0].0;
        rig.run_until(sent + 2 * MS);
        let checks = rig.stage().check_began_us();
        if checks + 1_390 * MS > sent + 1_150 * MS && rig.is_open() {
            return (rig, sent);
        }
    }
    panic!("the two schedules never met");
}

/// When input closed after `start`.
fn closed(rig: &Rig) -> u64 {
    let (at, is_open) = *rig.stage().gates.first().expect("input closed");
    assert!(!is_open);
    at
}

// --- 1. Two different timers ---------------------------------------------------------

/// A late start of the probe and a late end of the wait for its answer are two causes. Each
/// one counts once, so their sum matters and not twice the larger one.
#[test]
fn the_probe_and_its_time_limit_are_late_independently() {
    const LATE_MS: [u64; 6] = [0, 1, 20, 49, 100, 200];
    for probe_ms in LATE_MS {
        for limit_ms in LATE_MS {
            let (mut rig, sent) = right_after_an_answer_without_a_heartbeat(probe_ms * MS);
            rig.stage().probe_latency = None;
            rig.clear();
            // The next effect on a quiet screen is the probe. The timer after it is the limit.
            let late = std::sync::Arc::clone(&rig.late_us);
            rig.stage().hook = Some(Box::new(move |point, _| {
                if point == Point::Performing {
                    *late.lock().expect("no panic") = limit_ms * MS;
                }
            }));
            rig.run(2_000 * MS);
            let (probe, _) = probes(&rig)[0];
            assert_eq!(probe - sent, PROBE_US + probe_ms * MS);
            assert_eq!(closed(&rig) - probe, SLOW_US + limit_ms * MS);
            rig.check();
            rig.check_replay();
        }
    }
}

// --- 2 and 3. Wakeups without a reason ------------------------------------------------

/// Everything that anybody outside can see.
fn seen(rig: &Rig) -> impl PartialEq + std::fmt::Debug {
    let stage = rig.stage();
    (
        stage.performed.clone(),
        stage.calls.clone(),
        stage.gates.clone(),
        stage.results.clone(),
    )
}

/// A timer may wake too early, and a waker may wake for nothing. Nothing happens earlier
/// than without it, and the timer is set again.
#[test]
fn an_early_wakeup_changes_nothing() {
    let play = |extra: &[u64]| {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.clear();
        let start = rig.now();
        let mut extra = extra.iter().map(|at| start + at);
        let mut next = extra.next();
        let mut run_until = |rig: &mut Rig, end: u64| {
            while let Some(at) = next.filter(|at| *at <= end) {
                rig.run_until(at);
                rig.poll_once();
                next = extra.next();
            }
            rig.run_until(end);
        };
        run_until(&mut rig, start + 700 * MS);
        rig.stage().stuck.execute = true;
        rig.submit(None, tap()).expect("room");
        run_until(&mut rig, start + 1_800 * MS);
        rig.stage().probe_latency = None;
        run_until(&mut rig, start + 6_000 * MS);
        rig.check();
        rig.check_replay();
        rig
    };
    let expected = play(&[]);
    assert!(!expected.is_open());
    // Every millisecond, and right before and at every moment at which something happened.
    let grid: Vec<u64> = (0..6_000).map(|ms| ms * MS).collect();
    assert!(seen(&play(&grid)) == seen(&expected));
    let start = expected.now() - 6_000 * MS;
    let performed = expected.stage().performed.clone();
    let mut around: Vec<u64> = performed
        .iter()
        .flat_map(|(at, _)| [at - start - 1, at - start])
        .collect();
    around.sort_unstable();
    around.dedup();
    assert!(around.len() > 10);
    assert!(seen(&play(&around)) == seen(&expected));
}

/// Ten thousand polls at the same moment do nothing, cost no turn, and leave the timer as it
/// was.
#[test]
fn many_wakeups_at_one_moment_do_nothing() {
    let (mut rig, sent) = right_after_an_answer(0);
    rig.run_until(sent + PROBE_US - 1);
    rig.clear();
    for _ in 0..10_000 {
        rig.poll_once();
    }
    assert_eq!(rig.stage().turns.len(), 0);
    assert_eq!(rig.take_wakes(), 0, "it does not wake itself");
    rig.run_until(sent + PROBE_US);
    assert_eq!(probes(&rig).len(), 1, "the timer still fires on time");
    rig.check();
}

// --- 4. A slow executor ---------------------------------------------------------------

/// Every poll comes this much after its wakeup, whatever the reason was.
fn run_slowly(rig: &mut Rig, end: u64, delay: u64) {
    loop {
        if rig.take_wakes() > 0 {
            rig.clock.advance_by(delay);
            rig.poll_once();
        } else if let Some(at) = rig.clock.next_timer_us().filter(|at| *at <= end) {
            rig.clock.advance_to(at);
        } else {
            return;
        }
    }
}

/// Between the last answer and the closed input lie several polls, and all of them are late.
/// Still only two of them count, because every limit runs from the event itself and not from
/// the turn that heard of it.
#[test]
fn many_late_turns_cost_no_more_than_two_late_timers() {
    for delay_ms in [0, 1, 10, 49, 100, 200] {
        let (mut rig, sent) = right_after_an_answer_without_a_heartbeat(0);
        rig.stage().probe_latency = None;
        rig.clear();
        let polls = rig.polls;
        let end = sent + 5_000 * MS;
        run_slowly(&mut rig, end, delay_ms * MS);
        assert_eq!(closed(&rig) - sent, 750 * MS + 2 * delay_ms * MS);
        assert!(rig.polls - polls > 2, "more than the two that count");
        rig.check();
        rig.check_replay();
    }
}

// --- 5. Two proofs at once ------------------------------------------------------------

/// A new picture and the answer to a probe arrive together. Neither hides the other one, and
/// their order does not matter.
#[test]
fn a_frame_and_an_answer_at_the_same_moment_both_count() {
    let play = |frame_first: bool, is_split: bool| {
        let (mut rig, _) = right_after_an_answer(0);
        rig.stage().probe_latency = None;
        rig.run(1_000 * MS);
        assert!(!rig.is_open(), "the link was slow");
        for _ in 0..4 {
            rig.clear();
            while probes(&rig).is_empty() {
                rig.run(MS);
            }
            let probe_id = probes(&rig)[0].1;
            rig.run(5 * MS);
            for step in 0..2 {
                if (step == 0) == frame_first {
                    rig.frame();
                } else {
                    rig.stream(StreamEvent::ProbeAnswered { probe_id });
                }
                if is_split {
                    rig.settle();
                }
            }
            rig.settle();
        }
        rig.check();
        rig.check_replay();
        rig
    };
    let expected = play(true, false);
    assert!(expected.is_open(), "both were needed to open it again");
    for (frame_first, is_split) in [(false, false), (true, true), (false, true)] {
        let other = play(frame_first, is_split);
        assert!(other.is_open());
        assert_eq!(closing_times(&other), closing_times(&expected));
        assert_eq!(other.state().snapshot(), expected.state().snapshot());
    }
}

fn closing_times(rig: &Rig) -> Vec<(u64, bool)> {
    rig.stage().gates.clone()
}

// --- 6. A picture that does not change ------------------------------------------------

/// No frame arrives for half an hour, and no timer is on time. That is no fault. A tap still
/// needs a fresh answer and gets it.
#[test]
fn an_old_picture_is_no_fault_and_a_tap_still_needs_recent_evidence() {
    for late_ms in [0, 49] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().keeps_batches = false;
        set_late(&rig, late_ms * MS);
        for minute in 1..=30 {
            rig.clear();
            rig.run(60_000 * MS + minute * 17 * MS);
            assert_eq!(rig.stage().gates, [], "input never closed");
            let id = rig.submit(None, tap()).expect("room");
            rig.run(400 * MS);
            assert!(rig.identity(id).is_some(), "{:?}", rig.outcome(id));
            assert_eq!(rig.executions(), 1);
            let start = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)[0];
            let sent = probes(&rig).into_iter().map(|(at, _)| at);
            let last = sent.filter(|at| *at + 20 * MS <= start).max();
            let age = start - last.expect("a probe that was answered");
            assert!(age < 250 * MS, "{age}");
        }
        rig.check();
    }
}

// --- 7. The gap that no check can close -----------------------------------------------

/// The last look at the clock is the last thing before the backend is called. If the system
/// stops the thread exactly between the two, the command starts with older evidence, and
/// nobody in this process can know. This test records that remainder (CR-15). It is no
/// behaviour that anybody wants. The deadline in the envelope is the only trace of it, so a
/// real backend can compare it with the same clock right before it writes to the phone.
#[test]
fn a_stall_after_the_last_look_is_not_noticed() {
    for (point_is_after, executions) in [(false, 0), (true, 1)] {
        let (mut rig, _) = right_after_an_answer(0);
        rig.stage().probe_latency = None;
        rig.clear();
        let clock = rig.clock.clone();
        let mut is_dispatched = false;
        let mut is_done = false;
        rig.stage().hook = Some(Box::new(move |point, _| {
            is_dispatched |= point == Point::Transitioned;
            let is_here = match point {
                Point::Clock => !point_is_after && is_dispatched,
                Point::Called(Method::Execute(_)) => point_is_after,
                _ => false,
            };
            if is_here && !std::mem::replace(&mut is_done, true) {
                clock.advance_by(10_000 * MS);
            }
        }));
        let id = rig.submit(None, tap()).expect("room");
        rig.settle();
        assert_eq!(rig.executions(), executions, "{point_is_after}");
        rig.run(10 * MS);
        if point_is_after {
            assert_eq!(rig.phone().counters().expired_dispatches, 1);
        } else {
            assert_eq!(rig.delivery(id), Some(Delivery::NotSent));
            rig.check();
        }
        rig.check_replay();
    }
}

// --- 8. The completion and the limit --------------------------------------------------

/// The command ends within one microsecond of its limit. Whoever is ready when the actor
/// looks counts, and the completion comes first. So only a look at the limit without a
/// completion makes the result unknown.
#[test]
fn a_completion_counts_until_somebody_looks_at_the_limit_without_it() {
    let play = |offset: i64, late_us: u64, is_seen_at_limit: bool| {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().is_manual = true;
        let id = rig.begin(None, tap());
        let start = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)[0];
        let own = rig.identity(id).expect("dispatched");
        assert_eq!(own.sequence, 1);
        set_late(&rig, late_us);
        let limit = start + u64::from(tap().timeout_ms()) * MS;
        rig.run_until(limit - 2);
        if is_seen_at_limit {
            rig.run_until(limit);
            rig.poll_once();
        }
        let end = limit.checked_add_signed(offset).expect("in range");
        rig.clock.advance_to(end.max(rig.now()));
        finish(&rig.shared);
        rig.settle();
        rig.run(3_000 * MS);
        rig.check();
        rig.check_replay();
        rig.delivery(id)
    };
    for late_us in [0, 1, 100 * MS] {
        for offset in [-1, 0, 1] {
            let delivery = play(offset, late_us, false);
            assert_eq!(delivery, Some(Delivery::BackendAcknowledged), "{offset}");
        }
        for offset in [0, 1] {
            let delivery = play(offset, late_us, true);
            assert_eq!(delivery, Some(Delivery::Unknown), "{offset} after a look");
        }
    }
}

// --- 9. The computer sleeps -----------------------------------------------------------

/// The clock counts the sleep, as `QueryPerformanceCounter` does by its documentation, and
/// everything else stands still. After it, nothing old is sent and no result is invented.
///
/// A clock that stands still during the sleep would make old evidence look new. The clock of
/// the product must not be one of those `[VERIFY_ON_DEVICE]`.
#[test]
fn after_a_sleep_nothing_old_goes_on() {
    for sleep_ms in [260, 1_000, 10_000, 3_600_000, 30 * 24 * 3_600_000_u64] {
        for is_held in [false, true] {
            let mut rig = Rig::active(CoordinateMode::Both, |_| {});
            rig.stage().is_manual = true;
            if is_held {
                let press = rig.begin(Some(7), button(true));
                finish(&rig.shared);
                rig.run(20 * MS);
                assert_eq!(rig.delivery(press), Some(Delivery::BackendAcknowledged));
            }
            let command = if is_held { button(false) } else { tap() };
            let running = rig.begin(is_held.then_some(7), command);
            let waiting = rig.submit(None, tap()).expect("room");
            rig.settle();
            rig.clear();
            rig.stage().probe_latency = None; // The network is gone after a sleep.
            let polls = rig.polls;
            rig.stall(sleep_ms * MS);
            let woken = rig.now();
            rig.run(5_000 * MS);
            assert!(rig.polls - polls < 100, "it does not catch up step by step");

            assert_eq!(
                rig.executions(),
                0,
                "{sleep_ms}: nothing new without evidence"
            );
            if sleep_ms >= 1_500 {
                assert_eq!(rig.delivery(running), Some(Delivery::Unknown));
            }
            let outcome = rig.outcome(waiting);
            assert!(
                matches!(outcome, Some(CommandOutcome::NotSent(_))),
                "{outcome:?}"
            );
            assert!(!rig.is_open());
            assert_eq!(closed(&rig), woken.max(closed(&rig)), "not before it woke");
            assert!(rig.calls(Method::Release) <= 1, "one cleanup");
            if is_held {
                assert_eq!(rig.calls(Method::Release), 1);
            }
            let view = rig.state().snapshot().expect("a session");
            assert_ne!(view.presentation.stream, StreamState::Live);
            rig.check();
            rig.check_replay();
        }
    }
}

// --- 10. The end of the clock ---------------------------------------------------------

/// Five seconds before the largest time, a session starts and works. Then the clock stands
/// still at its end. Nothing overflows, the actor does not spin, and it can stop.
#[test]
fn the_actor_works_until_the_clock_ends() {
    for is_stuck in [false, true] {
        let start = u64::MAX - 5_000 * MS;
        let mut rig = Rig::resume(State::new(), start, CoordinateMode::Both, |_| {});
        rig.open();
        let id = rig.begin(None, tap());
        rig.run(10 * MS);
        assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
        rig.stage().stuck.execute = is_stuck;
        rig.run(1_000 * MS);
        let last = rig.submit(None, tap()).expect("room");
        rig.run_until(u64::MAX - 1);
        rig.clock.advance_to(u64::MAX);
        let polls = rig.polls;
        rig.settle();
        for _ in 0..100 {
            rig.poll_once();
        }
        assert!(rig.polls - polls < 200);
        let expected = if is_stuck {
            Delivery::Unknown
        } else {
            Delivery::BackendAcknowledged
        };
        assert_eq!(rig.delivery(last), Some(expected));
        rig.user(UserEvent::Stop);
        rig.settle();
        assert!(!rig.is_live());
        rig.check();
        rig.check_replay();
    }
}

// --- The limits of a read (ruling G1) -------------------------------------------------

/// The first read after the change.
fn read_state(health_ms: u64, metrics_ms: u64) -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.clear();
    {
        let mut stage = rig.stage();
        stage.health_us = health_ms * MS;
        stage.metrics_us = metrics_ms * MS;
    }
    let mut newer = capabilities(CoordinateMode::Both);
    newer.capability_revision = 2;
    rig.fault(Fault::CapabilitiesChanged(Box::new(newer)));
    rig.run(1_600 * MS);
    rig
}

/// The health check and the metrics are one read with one limit of 1,500 ms. They do not get
/// 1,500 ms each. The mock needs 1 ms more for each call.
#[test]
fn a_state_read_has_1500_ms_for_both_parts_together() {
    // Each part alone would be within the limit.
    let rig = read_state(1_000, 1_000);
    let start = rig.times(|m| m == Method::Health, Mark::Called)[0];
    let metrics = rig.times(|m| m == Method::Metrics, Mark::Called)[0];
    let end = rig.times(|m| m == Method::Metrics, Mark::Dropped)[0];
    assert_eq!((metrics - start, end - start), (1_001 * MS, 1_500 * MS));
    assert!(!rig.is_open());
    rig.check();
    rig.check_replay();

    let rig = read_state(700, 797);
    let returned = rig.times(|m| m == Method::Metrics, Mark::Returned)[0];
    let start = rig.times(|m| m == Method::Health, Mark::Called)[0];
    assert_eq!(returned - start, 1_499 * MS);
    assert!(rig
        .times(|m| m == Method::Metrics, Mark::Dropped)
        .is_empty());
    rig.check();
}

/// The read of a barrier has a limit of its own, for the metrics alone.
#[test]
fn a_geometry_read_has_1500_ms_of_its_own() {
    for (metrics_ms, mark, after_ms) in [
        (1_498, Mark::Returned, 1_499),
        (1_499, Mark::Returned, 1_500), // Both at the same moment.
        (1_600, Mark::Dropped, 1_500),
    ] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.run(100 * MS); // The heartbeat that was due is over.
        rig.clear();
        rig.stage().metrics_us = metrics_ms * MS;
        rig.ui(UiEvent::AreaChanged(Some(area(700.0, 1_100.0))));
        rig.run(1_700 * MS);
        let start = rig.times(|m| m == Method::Metrics, Mark::Called)[0];
        let end = rig.times(|m| m == Method::Metrics, mark)[0];
        let health = rig.times(|m| m == Method::Health, Mark::Called);
        assert!(health.iter().all(|at| *at >= end), "only the metrics");
        assert_eq!(end - start, after_ms * MS);
        rig.check();
        rig.check_replay();
    }
}
