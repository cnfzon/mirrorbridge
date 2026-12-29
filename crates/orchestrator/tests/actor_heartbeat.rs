//! The heartbeat with the real actor and executor, in virtual time (ADR-0016). The judge of
//! these tests reads only the calls that reached the backend.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    Contact, ControlCommand, ControlState, CoordinateMode, Delivery, ErrorKind, Phase,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, Event, Refusal, Subsystem, UiEvent, UserEvent,
};
use rig::{finish, Mark, Method, Rig};
use support::{area, button, capabilities, key, motion, reconnects, tap, CENTER, MS};

const S: u64 = 1_000 * MS;
/// The mock needs this long for the two parts of a check together.
const OWN: u64 = 2 * MS;

/// How one check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Answered,
    Interrupted,
    TimedOut,
}

/// One check, as the backend saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Check {
    began: u64,
    ended: u64,
    end: End,
}

/// The checks since the last `clear`. Every check of these tests reads the metrics, and the
/// barrier reads them without a health check before.
fn checks(rig: &Rig) -> Vec<Check> {
    checks_of(rig, CoordinateMode::Both)
}

/// A backend that only knows distances is not asked for metrics.
fn checks_of(rig: &Rig, mode: CoordinateMode) -> Vec<Check> {
    let last = if mode.accepts_absolute() {
        Method::Metrics
    } else {
        Method::Health
    };
    let mut found = Vec::new();
    let mut began = None;
    for &(at, method, mark) in &rig.stage().calls {
        match (method, mark) {
            (Method::Health, Mark::Called) => began = Some(at),
            (own, Mark::Returned | Mark::Dropped) if own == last || mark == Mark::Dropped => {
                let Some(began) = began.take() else { continue };
                let end = match mark {
                    Mark::Returned => End::Answered,
                    _ if at - began >= 1_500 * MS => End::TimedOut,
                    _ => End::Interrupted,
                };
                found.push(Check {
                    began,
                    ended: at,
                    end,
                });
            }
            (Method::Metrics, Mark::Called) | (Method::Health, Mark::Returned) => {}
            // Whatever comes between the two parts ends the check.
            (_, Mark::Called) => {
                if let Some(began) = began.take() {
                    found.push(Check {
                        began,
                        ended: at,
                        end: End::Interrupted,
                    });
                }
            }
            _ => {}
        }
    }
    found
}

/// How long the checks waited after they were due, by the rule and not by the code: a check
/// is due 1,000 ms after the start of the last one that ended, and not before its end.
fn waits(checks: &[Check], first_due: u64) -> Vec<u64> {
    let mut due = first_due;
    let mut waits = Vec::new();
    for check in checks.iter().filter(|c| c.end != End::Interrupted) {
        waits.push(check.began.saturating_sub(due));
        due = (check.began + S).max(check.ended);
    }
    waits
}

/// Input is open, and a check has just ended.
fn after_a_check(mode: CoordinateMode) -> Rig {
    let mut rig = Rig::active(mode, |_| {});
    rig.run(20 * MS);
    assert!(rig.is_open());
    rig.clear();
    rig
}

/// Input is open, and a check runs since this moment.
fn during_a_check(rig: &mut Rig) {
    rig.clear();
    while rig.calls(Method::Health) == 0 {
        rig.run(MS);
    }
    assert!(rig.is_open());
}

fn failures(rig: &Rig) -> Option<u8> {
    rig.state().failed_checks()
}

fn is_lost(rig: &Rig) -> bool {
    reconnects(&rig.state(), Subsystem::Control)
}

fn long_press(duration_ms: u32) -> ControlCommand {
    ControlCommand::LongPress {
        at: CENTER,
        duration_ms,
    }
}

// --- RT-04-01 -------------------------------------------------------------------------

/// A gesture of 5 s, and a check would be due every second. The checks fail if anybody makes
/// one meanwhile. One or two failures from before stay as they are.
#[test]
fn rt_04_01_a_gesture_of_5_s_holds_every_check_back_and_loses_nothing() {
    for before in 0..3 {
        let mut rig = after_a_check(CoordinateMode::Both);
        rig.stage().health_fails = Some(ErrorKind::Transient);
        while failures(&rig) != Some(before) {
            rig.run(MS);
        }
        rig.run(200 * MS);
        rig.clear();
        let id = rig.begin(Some(1), long_press(5_000));
        let start = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)[0];
        while rig.delivery(id).is_none() {
            assert_eq!(rig.calls(Method::Health), 0, "never while it runs");
            assert!(rig.is_open());
            assert_eq!(failures(&rig), Some(before));
            // Afterwards the first check works.
            if rig.now() - start > 4_900 * MS {
                rig.stage().health_fails = None;
            }
            rig.run(MS);
        }
        let end = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Returned)[0];
        assert!(end - start >= 5_000 * MS);
        assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
        rig.run(900 * MS);
        let health = rig.times(|m| m == Method::Health, Mark::Called);
        assert_eq!(health, [end], "one, and at once");
        assert_eq!(failures(&rig), Some(0), "it was good");
        assert!(rig.is_open() && !is_lost(&rig));
        assert_eq!(rig.calls(Method::Release), 0);
        rig.check();
        rig.check_replay();
    }
}

/// The same with a bad check afterwards: it is the next failure in the row, and not the first.
#[test]
fn rt_04_01_failures_from_before_the_gesture_still_count_after_it() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_fails = Some(ErrorKind::Timeout);
    while failures(&rig) != Some(2) {
        rig.run(MS);
    }
    let id = rig.begin(Some(1), long_press(5_000));
    rig.run(4_900 * MS);
    assert!(rig.is_open());
    while rig.delivery(id).is_none() {
        rig.run(MS);
    }
    rig.run(20 * MS);
    assert!(!rig.is_open() && is_lost(&rig), "the third one");
    rig.check();
    rig.check_replay();
}

/// Three gestures of 5 s, each one asked for while the one before it runs. The check that waits
/// goes between them, and none of them is a failure.
#[test]
fn rt_04_01_a_chain_of_gestures_lets_one_check_through_after_each() {
    let mut rig = after_a_check(CoordinateMode::Both);
    let mut last = rig.begin(Some(1), long_press(5_000));
    for next in 2..=4 {
        rig.run(4_900 * MS);
        assert_eq!(
            rig.calls(Method::Health),
            next as usize - 2,
            "none while it runs"
        );
        let id = (next < 4).then(|| rig.give(Some(next), long_press(5_000)));
        rig.run(150 * MS);
        assert_eq!(rig.delivery(last), Some(Delivery::BackendAcknowledged));
        assert_eq!(
            rig.calls(Method::Health),
            next as usize - 1,
            "one between them"
        );
        assert_eq!(failures(&rig), Some(0));
        assert!(rig.is_open() && !is_lost(&rig));
        last = id.unwrap_or(last);
    }
    assert_eq!(rig.executions(), 3);
    assert_eq!(rig.calls(Method::Release), 0);
    rig.check();
    rig.check_replay();
}

/// The gesture reaches its limit. It stays `Unknown`, whatever the checks say afterwards.
#[test]
fn rt_04_01_a_gesture_without_an_end_is_unknown_and_good_checks_change_nothing() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().stuck.execute = true;
    let id = rig.begin(Some(1), long_press(5_000));
    let start = rig.now();
    rig.clear();
    while rig.delivery(id).is_none() {
        assert_eq!(rig.calls(Method::Health), 0);
        rig.run(MS);
    }
    assert!(rig.now() - start <= 6_501 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    rig.run(30 * S);
    let calls = rig.stage().calls.clone();
    let first = |method| calls.iter().position(|(_, m, _)| *m == method);
    assert!(first(Method::Release) < first(Method::Health));
    assert!(
        checks(&rig)
            .iter()
            .filter(|c| c.end == End::Answered)
            .count()
            >= 29
    );
    assert!(rig.state().doubt().is_some());
    assert!(!rig.is_open());
    assert_eq!(rig.executions(), 0, "nothing is sent again");
    rig.check();
    rig.check_replay();
}

/// A gesture that begins while a check runs ends the check, and the check begins again.
#[test]
fn rt_04_01_a_gesture_may_begin_during_a_check() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_us = 300 * MS;
    during_a_check(&mut rig);
    rig.run(100 * MS);
    let id = rig.begin(Some(1), long_press(5_000));
    rig.run(6_000 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    let found = checks(&rig);
    let ends: Vec<End> = found.iter().map(|c| c.end).collect();
    assert_eq!(ends[..2], [End::Interrupted, End::Answered]);
    assert!(found[1].began - found[0].began >= 5_000 * MS);
    assert_eq!(failures(&rig), Some(0));
    assert!(rig.is_open());
    rig.check();
    rig.check_replay();
}

/// The process sleeps for ten minutes in the middle of the gesture.
#[test]
fn rt_04_01_a_sleep_during_the_gesture_loses_no_connection() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.begin(Some(1), long_press(5_000));
    rig.run(1_000 * MS);
    rig.clear();
    rig.stall(600 * S);
    rig.run(500 * MS);
    assert_eq!(checks(&rig).len(), 1, "nothing is caught up");
    assert_eq!(failures(&rig), Some(0));
    assert_eq!(rig.times(|m| m == Method::Connect, Mark::Called), []);
    rig.check();
    rig.check_replay();
}

// --- Interruptions --------------------------------------------------------------------

/// The test that step S3 could not have, because no read ran while input was open.
#[test]
fn a_check_that_a_command_interrupted_begins_again() {
    for after_ms in [0, 1, 25, 49, 51, 75, 99] {
        let mut rig = after_a_check(CoordinateMode::Both);
        (rig.stage().health_us, rig.stage().metrics_us) = (50 * MS, 50 * MS);
        during_a_check(&mut rig);
        rig.run(after_ms * MS);
        let asked = rig.stage().batches.len();
        let id = rig.submit(None, tap()).expect("room");
        rig.run(200 * MS);
        assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
        let found = checks(&rig);
        assert_eq!(found.len(), 2, "{after_ms}: {found:?}");
        assert_eq!(found[0].end, End::Interrupted, "{after_ms}");
        let executed = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Returned);
        assert_eq!(
            (found[1].began, found[1].end),
            (executed[0], End::Answered),
            "{after_ms}: at once, from the start"
        );
        // The same request, so nobody asked twice.
        assert!(rig.stage().batches.len() > asked);
        assert_eq!(failures(&rig), Some(0));
        assert!(rig.is_open());
        rig.check();
        rig.check_replay();
    }
}

/// CR-18, case 3. The lock is known when the health part ends, so the tap that comes while the
/// metrics are read is refused. A tap before that goes, because nobody knew.
#[test]
fn case_3_no_tap_goes_after_the_health_part_has_seen_a_lock() {
    for (before, reports_events) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut rig = Rig::active(CoordinateMode::Both, |s| s.reports_events = reports_events);
        rig.run(20 * MS);
        (rig.stage().health_us, rig.stage().metrics_us) = (50 * MS, 300 * MS);
        during_a_check(&mut rig);
        let locked: rig::Change = |_, report| report.device_locked = Some(true);
        rig.stage().reports.push_back(locked);
        if !before {
            rig.run(60 * MS);
        }
        let id = rig.submit(None, tap()).expect("room");
        rig.run(100 * MS);
        if before {
            assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
        } else {
            assert!(
                matches!(rig.refusal(id), Some(Refusal::GateClosed(_))),
                "{:?}",
                rig.outcome(id)
            );
            assert_eq!(rig.executions(), 0);
        }
        assert!(rig.has(ClosingCause::DeviceLocked));
        rig.check();
        rig.check_replay();
    }
}

#[test]
fn a_stop_during_a_check_waits_for_nothing() {
    for (is_health, is_metrics) in [(true, false), (false, true)] {
        let mut rig = after_a_check(CoordinateMode::Both);
        rig.stage().stuck.health = is_health;
        rig.stage().stuck.metrics = is_metrics;
        during_a_check(&mut rig);
        rig.run(700 * MS);
        let start = rig.now();
        rig.user(UserEvent::Stop);
        rig.settle();
        assert_eq!(rig.times(|m| m == Method::Release, Mark::Called), [start]);
        rig.run(5 * S);
        let end = rig.stage().ends.last().expect("it ended").0;
        assert!(end - start <= 10 * MS, "{}", end - start);
        assert_eq!(rig.calls(Method::Health), 1, "nothing follows");
        rig.check();
        rig.check_replay();
    }
}

/// A stop and the limit of the check in one moment.
#[test]
fn a_stop_and_the_end_of_the_limit_at_once_end_the_session_once() {
    for offset in [-1_i64, 0, 1] {
        let mut rig = after_a_check(CoordinateMode::Both);
        rig.stage().stuck.health = true;
        for _ in 0..3 {
            during_a_check(&mut rig);
        }
        let began = rig.times(|m| m == Method::Health, Mark::Called)[0];
        rig.run_until((began + 1_500 * MS).saturating_add_signed(offset) - 1);
        rig.clock.advance_by(1);
        rig.user(UserEvent::Stop);
        rig.settle();
        rig.run(5 * S);
        assert!(!rig.is_live());
        assert_eq!(rig.calls(Method::Release), 1, "{offset}");
        assert_eq!(rig.calls(Method::Connect), 0);
        rig.check();
        rig.check_replay();
    }
}

/// The third failure and the event `Disconnected` in one turn need one attempt.
#[test]
fn the_third_failure_and_a_disconnect_at_once_need_one_attempt() {
    for offset in [-1_i64, 0, 1] {
        for order in [false, true] {
            let mut rig = after_a_check(CoordinateMode::Both);
            rig.stage().stuck.health = true;
            for _ in 0..3 {
                during_a_check(&mut rig);
            }
            assert_eq!(failures(&rig), Some(2));
            let limit = rig.times(|m| m == Method::Health, Mark::Called)[0] + 1_500 * MS;
            rig.run_until(limit.saturating_add_signed(offset) - 1);
            if order {
                rig.fault(Fault::Disconnect);
            }
            rig.clock.advance_by(1);
            if !order {
                rig.fault(Fault::Disconnect);
            }
            rig.settle();
            rig.stage().stuck.health = false;
            rig.run(390 * MS);
            let attempt = rig.state().needed_attempt(Subsystem::Control);
            assert!(attempt.is_some(), "{offset} {order}");
            assert_eq!(rig.calls(Method::Connect), 0);
            rig.run(10 * S);
            assert_eq!(rig.calls(Method::Connect), 1, "{offset} {order}");
            assert_eq!(rig.state().automatic_starts(Subsystem::Control), 1);
            assert!(!reconnects(&rig.state(), Subsystem::Control));
            rig.check();
            rig.check_replay();
        }
    }
}

// --- How long a loss stays unnoticed --------------------------------------------------

/// The numbers of the design, section 2.1.
#[test]
fn a_dead_link_without_events_is_noticed_in_time() {
    for (is_stuck, first, last) in [(false, 2_000, 2_010), (true, 4_500, 4_510)] {
        let mut rig = Rig::active(CoordinateMode::Both, |s| s.reports_events = false);
        during_a_check(&mut rig);
        rig.run(20 * MS);
        let start = rig.times(|m| m == Method::Health, Mark::Called)[0];
        if is_stuck {
            rig.stage().stuck.health = true;
        } else {
            rig.stage().health_fails = Some(ErrorKind::Timeout);
        }
        // The first bad check begins 1,000 ms after the last good one.
        while rig.is_open() {
            rig.run(MS);
        }
        let after = (rig.now() - start) / MS;
        assert!((first + 1_000..=last + 1_000).contains(&after), "{after}");
        rig.run(1_100 * MS);
        assert!(is_lost(&rig));
        rig.check();
        rig.check_replay();
    }
}

#[test]
fn a_sleep_of_ten_minutes_is_followed_by_one_check() {
    for during in [false, true] {
        let mut rig = after_a_check(CoordinateMode::Both);
        if during {
            rig.stage().health_us = 100 * MS;
            during_a_check(&mut rig);
        }
        rig.clear();
        rig.stall(600 * S);
        rig.run(400 * MS);
        // The answer that came during the sleep counts, because it is there when somebody
        // looks (completion first).
        let called = rig.calls(Method::Health);
        assert!(called <= 1 + usize::from(during), "{during}: {called}");
        assert_eq!(failures(&rig), Some(0));
        assert!(!is_lost(&rig));
        rig.check();
        rig.check_replay();
    }
}

/// Every timer is late. The schedule moves by the lateness and never bunches up.
#[test]
fn late_timers_shift_the_schedule_and_nothing_else() {
    for late_ms in [0, 1, 5, 10, 20, 49, 50, 100] {
        let mut rig = after_a_check(CoordinateMode::Both);
        *rig.late_us.lock().expect("no panic") = late_ms * MS;
        rig.run(2 * S);
        rig.clear();
        rig.run(60 * S);
        let found = checks(&rig);
        assert!(found.iter().all(|c| c.end == End::Answered), "{late_ms}");
        for pair in found.windows(2) {
            let apart = pair[1].began - pair[0].began;
            assert!(apart >= S, "{late_ms}: never early");
            assert!(apart <= S + 2 * late_ms * MS, "{late_ms}: {apart}");
        }
        assert_eq!(failures(&rig), Some(0));
        rig.check();
        rig.check_replay();
    }
}

/// The limit of 1,500 ms and one microsecond around it.
#[test]
fn an_answer_counts_up_to_its_limit() {
    for (total, is_good) in [
        (1_500 * MS - 1, true),
        (1_500 * MS, true), // Both are ready, and the completion goes first.
        (1_500 * MS + 1, false),
    ] {
        // Health alone, so that the metrics do not need a time of their own.
        let mut rig = after_a_check(CoordinateMode::Relative);
        rig.stage().health_us = total - MS;
        during_a_check(&mut rig);
        rig.run(1_600 * MS);
        assert_eq!(failures(&rig), Some(u8::from(!is_good)), "{total}");
        assert!(rig.is_open());
        rig.check();
        rig.check_replay();
    }
}

// --- Closed input ---------------------------------------------------------------------

/// Checks go on while input is closed, and a good one opens nothing.
#[test]
fn a_good_check_opens_nothing_that_something_else_closed() {
    type Close = fn(&mut Rig);
    let closes: [(Close, ClosingCause); 3] = [
        (
            |rig| rig.ui(UiEvent::AreaChanged(None)),
            ClosingCause::GeometryPending,
        ),
        (
            |rig| rig.stage().probe_latency = None,
            ClosingCause::StreamStale,
        ),
        (
            |rig| {
                rig.stage().stuck.execute = true;
                rig.begin(None, key(true));
            },
            ClosingCause::ControlUnavailable,
        ),
    ];
    for (close, cause) in closes {
        let mut rig = after_a_check(CoordinateMode::Both);
        close(&mut rig);
        rig.run(3 * S);
        assert!(rig.has(cause), "{:?}", rig.state().closing_causes());
        rig.clear();
        rig.run(10 * S);
        assert!(checks(&rig).len() >= 9, "{cause:?}");
        assert_eq!(rig.stage().gates, [], "{cause:?}");
        assert!(rig.has(cause) && !is_lost(&rig));
        rig.check();
        rig.check_replay();
    }
}

/// A release that never answers has the backend for 1,000 ms. The check comes after it.
#[test]
fn a_check_that_is_due_during_a_release_comes_after_it() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.begin(None, key(true));
    rig.run(500 * MS);
    rig.stage().stuck.release = true;
    rig.clear();
    rig.ui(UiEvent::AreaChanged(Some(area(700.0, 1_100.0))));
    rig.run(900 * MS);
    assert_eq!(
        (rig.calls(Method::Release), rig.calls(Method::Health)),
        (1, 0)
    );
    rig.run(200 * MS);
    // A release that fails ends the connection (P-08), and the schedule with it.
    assert!(is_lost(&rig) && rig.has(ClosingCause::ReleasePending));
    rig.run(5 * S);
    assert_eq!(rig.calls(Method::Health), 0);
    rig.check();
    rig.check_replay();
}

// --- Starvation (D2) ------------------------------------------------------------------

/// What one long run showed. Everything is virtual time.
#[derive(Debug, Default)]
struct Run {
    answered: usize,
    timed_out: usize,
    interrupted: usize,
    longest_wait: u64,
    /// The longest time without a check that ended.
    longest_gap: u64,
    submitted: usize,
    done: usize,
    expired: usize,
    refused: usize,
    unknown: usize,
    releases: usize,
    is_lost: bool,
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let share = |part: usize| part as f64 * 100.0 / self.submitted.max(1) as f64;
        write!(
            f,
            "{} | {} | {} | {:.1} | {:.1} | {:.2} | {:.2} | {:.2} | {} | {} | {}",
            self.answered,
            self.timed_out,
            self.interrupted,
            self.longest_wait as f64 / 1e3,
            self.longest_gap as f64 / 1e3,
            share(self.done),
            share(self.expired),
            share(self.refused),
            self.unknown,
            self.releases,
            self.is_lost,
        )
    }
}

const HEAD: &str = "answered | timed out | interrupted | longest wait ms | longest gap ms | \
    done % | expired % | refused % | unknown | releases | lost";

/// The user does something again and again. A whole check takes `check_us`.
fn busy(
    mode: CoordinateMode,
    check_us: Option<u64>,
    every_us: u64,
    length_us: u64,
    mut act: impl FnMut(&mut Rig, u64) -> Vec<u64>,
) -> Run {
    let mut rig = after_a_check(mode);
    rig.stage().keeps_batches = false;
    rig.stage().is_light = true;
    match check_us {
        Some(time) => rig.stage().health_us = time.saturating_sub(OWN),
        None => rig.stage().stuck.health = true,
    }
    during_a_check(&mut rig);
    rig.run(1_600 * MS); // The answer to the first one, or its limit.
    let last = *checks_of(&rig, mode).last().expect("one ended");
    rig.clear();
    let first_due = (last.began + S).max(last.ended);
    let mut ids = Vec::new();
    let end = rig.now() + length_us;
    let mut round = 0;
    while rig.now() < end && !is_lost(&rig) {
        ids.extend(act(&mut rig, round));
        round += 1;
        rig.run(every_us);
    }
    let stopped = rig.now();
    let found = checks_of(&rig, mode);
    let count = |end| found.iter().filter(|c| c.end == end).count();
    let mut run = Run {
        answered: count(End::Answered),
        timed_out: count(End::TimedOut),
        interrupted: count(End::Interrupted),
        longest_wait: waits(&found, first_due).into_iter().max().unwrap_or(0),
        submitted: ids.len(),
        is_lost: is_lost(&rig),
        releases: rig.calls(Method::Release),
        ..Run::default()
    };
    let ends = found.iter().filter(|c| c.end != End::Interrupted);
    let ends: Vec<u64> = [last.ended]
        .into_iter()
        .chain(ends.map(|c| c.ended))
        .chain([stopped])
        .collect();
    run.longest_gap = ends.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
    let stage = rig.stage();
    let wanted: std::collections::HashSet<u64> = ids.iter().copied().collect();
    for (_, result) in stage.results.iter() {
        if !wanted.contains(&result.input.input_id) {
            continue;
        }
        match result.outcome {
            CommandOutcome::Dispatched(_) | CommandOutcome::MergedInto(_) => run.done += 1,
            CommandOutcome::NotSent(Refusal::Rejected(ErrorKind::Timeout)) => run.expired += 1,
            CommandOutcome::NotSent(_) => run.refused += 1,
        }
    }
    let deliveries = stage.journal.iter();
    run.unknown = deliveries
        .filter(|(_, note)| matches!(note, rig::Note::Heard(_, Delivery::Unknown, _)))
        .count();
    drop(stage);
    rig.check();
    run
}

const COSTS_MS: [u64; 8] = [2, 20, 50, 200, 500, 1_000, 1_499, 1_500];

fn moves(rig: &mut Rig, _: u64) -> Vec<u64> {
    rig.submit(None, motion()).into_iter().collect()
}

/// The bound of ADR-0016 for input that holds nothing: 1,000 ms after a check is due, no new
/// command begins, so only the one that runs is still in the way.
fn assert_bound(run: &Run, longest_command: u64, context: &str) {
    assert!(
        run.longest_wait <= S + longest_command,
        "{context}: {run:?}"
    );
    assert_eq!(run.unknown, 0, "{context}");
}

fn movements_for_ten_minutes(check_ms: u64) {
    let context = format!("120 Hz, check of {check_ms} ms");
    let run = busy(
        CoordinateMode::Both,
        Some(check_ms * MS),
        8_333,
        600 * S,
        moves,
    );
    println!("{context} | {run}");
    assert_bound(&run, 5 * MS, &context);
    // The limit is reached with the first microsecond after it.
    assert_eq!(run.is_lost, check_ms > 1_500, "{context}");
    assert!(run.answered >= 200, "{context}: {run:?}");
    assert_eq!(run.timed_out, 0, "{context}");
    assert_eq!(run.releases, 0, "{context}: no pause closes input");
}

#[test]
fn ten_minutes_of_movements_with_checks_of_2_ms() {
    movements_for_ten_minutes(2);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_20_ms() {
    movements_for_ten_minutes(20);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_50_ms() {
    movements_for_ten_minutes(50);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_200_ms() {
    movements_for_ten_minutes(200);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_500_ms() {
    movements_for_ten_minutes(500);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_1000_ms() {
    movements_for_ten_minutes(1_000);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_1499_ms() {
    movements_for_ten_minutes(1_499);
}

#[test]
fn ten_minutes_of_movements_with_checks_of_1500_ms() {
    movements_for_ten_minutes(1_500);
}

/// 1,000 movements each second, and taps, clicks and keys without a gap.
#[test]
fn no_kind_of_input_holds_a_check_back_for_ever() {
    println!("input | check ms | {HEAD}");
    type Act = fn(&mut Rig, u64) -> Vec<u64>;
    let clicks: Act = |rig, round| {
        let gesture = Some(round / 2 + 1);
        let command = button(round % 2 == 0);
        rig.submit(gesture, command).into_iter().collect()
    };
    let keys: Act = |rig, round| {
        let command = key(round % 2 == 0);
        rig.submit(None, command).into_iter().collect()
    };
    let taps: Act = |rig, _| rig.submit(None, tap()).into_iter().collect();
    let kinds: [(&str, Act, u64); 4] = [
        ("1,000 Hz movement", moves, MS),
        ("taps", taps, 9 * MS),
        ("clicks", clicks, 9 * MS),
        ("keys", keys, 9 * MS),
    ];
    for (name, act, every) in kinds {
        for check_ms in COSTS_MS {
            let context = format!("{name} | {check_ms}");
            let run = busy(
                CoordinateMode::Both,
                Some(check_ms * MS),
                every,
                20 * S,
                act,
            );
            println!("{context} | {run}");
            // What is pressed may be let go first, and that can interrupt the check once.
            assert_bound(&run, check_ms * MS + 30 * MS, &context);
            assert!(run.answered >= 5, "{context}: {run:?}");
            assert!(!run.is_lost, "{context}");
        }
    }
}

/// A backend that never answers a check is lost after three of them, also for a busy user.
#[test]
fn a_backend_that_hangs_is_found_although_the_user_never_stops() {
    let start = 3 * (S + 1_500 * MS) + 100 * MS;
    for every in [MS, 8_333, 100 * MS] {
        let run = busy(CoordinateMode::Both, None, every, 60 * S, moves);
        println!("hangs, a movement every {every} us | {run}");
        assert!(run.is_lost);
        assert_bound(&run, 5 * MS, "hangs");
        assert!(run.longest_gap <= start);
        assert_eq!(run.timed_out, 2, "one before the clock of the test started");
    }
}

/// Condition 3 of the ruling. The movements of a drag live for 50 ms, and a lost one ends the
/// drag. So a check never holds them back, however long it has waited, and it goes first as
/// soon as the button is up.
#[test]
fn a_check_never_cancels_a_drag() {
    println!("drag s | check ms | {HEAD}");
    for length_s in [1, 3, 10, 30] {
        for check_ms in COSTS_MS {
            let steps = length_s * 120;
            let act = |rig: &mut Rig, round: u64| {
                let (drag, step) = (round / (steps + 2) + 1, round % (steps + 2));
                let command = match step {
                    0 => button(true),
                    last if last == steps + 1 => button(false),
                    _ => motion(),
                };
                rig.submit(Some(drag), command).into_iter().collect()
            };
            let length = (3 * length_s + 6) * S;
            let mode = CoordinateMode::Relative;
            let run = busy(mode, Some(check_ms * MS), 8_333, length, act);
            println!("{length_s} | {check_ms} | {run}");
            assert_eq!(run.releases, 0, "{length_s} {check_ms}: {run:?}");
            assert_eq!(run.unknown, 0);
            let limit = (length_s + 1) * S + (check_ms + 200) * MS;
            assert!(run.longest_wait <= limit, "{length_s} {check_ms}: {run:?}");
        }
    }
}

/// No deadline is extended. What is too old after the check is not sent, and nobody sends it
/// again (conditions 2 and 7).
#[test]
fn whatever_waits_for_the_check_expires_at_its_own_time() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_us = 600 * MS;
    // Movements hold the check back until it has waited long enough.
    while checks(&rig)
        .last()
        .is_none_or(|c| c.end == End::Interrupted)
        && !rig.stage().is_calling()
        || rig.now() == 0
    {
        rig.submit(None, motion()).expect("room");
        rig.run(8_333);
        if rig.stage().calls.last().is_some_and(|(at, m, mark)| {
            (*m, *mark) == (Method::Health, Mark::Called) && rig.now() - at > 60 * MS
        }) {
            break;
        }
    }
    while rig.now()
        - rig
            .times(|m| m == Method::Health, Mark::Called)
            .last()
            .copied()
            .unwrap_or(0)
        <= 60 * MS
    {
        rig.submit(None, motion()).expect("room");
        rig.run(8_333);
    }
    assert!(rig.stage().is_calling(), "the check goes first now");
    let sent = rig.executions();
    let start = rig.now();
    let (movement, click) = (
        rig.submit(None, motion()).expect("room"),
        rig.submit(None, tap()).expect("room"),
    );
    rig.settle();
    rig.run_until(start + 50 * MS - 1);
    assert_eq!(rig.outcome(movement), None, "not before its time");
    rig.run(1);
    let expired = Some(Refusal::Rejected(ErrorKind::Timeout));
    assert_eq!(rig.refusal(movement), expired);
    rig.run_until(start + 200 * MS);
    assert_eq!(rig.refusal(click), expired);
    rig.run(1_000 * MS);
    assert_eq!(rig.executions(), sent, "nothing comes later");
    assert!(rig.is_open());
    let next = rig.begin(None, tap());
    rig.run(20 * MS);
    assert_eq!(rig.delivery(next), Some(Delivery::BackendAcknowledged));
    rig.check();
    rig.check_replay();
}

/// Condition 4. The end of a key goes at once, also through a check that goes first.
#[test]
fn the_end_of_a_key_never_waits_for_a_check() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_us = 700 * MS;
    rig.begin(None, key(true));
    let mut last = rig.now();
    // Other input holds the check back.
    loop {
        let _ = rig.submit(None, motion());
        rig.run(8_333);
        let called = rig.times(|m| m == Method::Health, Mark::Called);
        if called.last() != Some(&last) {
            last = called.last().copied().unwrap_or(last);
        }
        if rig.now() > last + 100 * MS && rig.stage().is_calling() {
            break;
        }
        assert!(rig.now() < 60 * S);
    }
    let up = rig.submit(None, key(false)).expect("room");
    rig.run(5 * MS);
    assert_eq!(rig.delivery(up), Some(Delivery::BackendAcknowledged));
    assert_eq!(rig.phone().pressed(), 0);
    rig.run(1_000 * MS);
    let ended = checks(&rig);
    assert_eq!(ended.last().map(|c| c.end), Some(End::Answered));
    rig.check();
    rig.check_replay();
}

/// The inbox and the queue are full when the check has to go first.
#[test]
fn full_queues_do_not_hold_a_check_back() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_us = 100 * MS;
    let mut refused = 0;
    let first_due = rig.now() + S;
    for _ in 0..2_000 {
        for _ in 0..8 {
            refused += usize::from(rig.submit(None, tap()).is_err());
        }
        rig.run(3 * MS);
    }
    let full = CommandOutcome::NotSent(Refusal::QueueFull);
    let results = rig.stage().results.clone();
    refused += results.iter().filter(|(_, r)| r.outcome == full).count();
    assert!(refused > 1_000, "the queue was full");
    let found = checks(&rig);
    let wait = waits(&found, first_due).into_iter().max().expect("checks");
    assert!(wait <= S + 10 * MS, "{wait}");
    assert!(found.iter().filter(|c| c.end == End::Answered).count() >= 2);
    let control = rig.state().snapshot().expect("a session").control;
    assert_eq!(control.state, ControlState::Ready);
    rig.check();
    rig.check_replay();
}

/// The running command ends at the very moment at which a check has waited for 1,000 ms, and one
/// microsecond before and after it.
#[test]
fn the_patience_ends_at_its_microsecond() {
    for (offset, goes) in [(-1_i64, true), (0, false), (1, false)] {
        let mut rig = after_a_check(CoordinateMode::Both);
        rig.stage().is_manual = true;
        rig.stage().health_us = 100 * MS;
        let began = {
            during_a_check(&mut rig);
            let found = rig.times(|m| m == Method::Health, Mark::Called);
            rig.run(900 * MS);
            found[0]
        };
        let due = began + S;
        rig.begin(None, tap());
        let at = (due + S).saturating_add_signed(offset);
        rig.run_until(at - 1);
        let next = rig.submit(None, motion()).expect("room");
        rig.settle();
        rig.clock.advance_by(1);
        finish(&rig.shared);
        rig.settle();
        let sent = matches!(rig.outcome(next), Some(CommandOutcome::Dispatched(_)));
        assert_eq!(sent, goes, "{offset}: {:?}", rig.outcome(next));
        finish(&rig.shared);
        rig.run(300 * MS);
        rig.check();
        rig.check_replay();
    }
}

// --- Found by the independent review -------------------------------------------------------

/// CR-23: news about the phone replace a check again and again, and the backend hangs.
#[test]
fn news_do_not_hide_a_backend_that_hangs() {
    for faults in [
        vec![Fault::DeviceUnlocked],
        vec![Fault::DeviceLocked, Fault::DeviceUnlocked],
        vec![Fault::EventsLost(1)],
    ] {
        for every_ms in [500, 1_000, 1_400] {
            let mut rig = after_a_check(CoordinateMode::Both);
            rig.stage().stuck.health = true;
            for _ in 0..12 * S / (every_ms * MS) {
                for fault in &faults {
                    rig.fault(fault.clone());
                }
                rig.run(every_ms * MS);
            }
            assert!(is_lost(&rig), "{faults:?} every {every_ms} ms");
        }
    }
}

/// CR-23: the same with a backend that is only slow. Commands go on.
#[test]
fn an_unlock_without_a_lock_does_not_hold_commands_back() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_us = 700 * MS;
    for round in 0..3_000 {
        if round % 50 == 0 {
            rig.fault(Fault::DeviceUnlocked);
        }
        let _ = rig.submit(None, motion());
        rig.run(10 * MS);
        if round == 1_000 {
            rig.clear();
        }
    }
    assert!(rig.is_open());
    assert!(rig.executions() > 1_000, "{}", rig.executions());
}

/// CR-25: a finger and a button in turn, and one of them is always down. Without a rule for the
/// next press, no check would ever end.
fn overlapping_gestures(is_shared: bool) {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().health_us = 100 * MS;
    let touch = |gesture_id, phase| ControlCommand::Touch {
        gesture_id,
        contact: Contact {
            id: 0,
            point: CENTER,
            phase,
            offset_ms: 0,
        },
    };
    for round in 0..200_u64 {
        let (finger, mouse) = (1_000 + 2 * round, 1_001 + 2 * round);
        let steps = [
            Some((finger, touch(finger, Phase::Down))),
            (round > 0).then(|| (mouse - 2, button(false))),
            Some((mouse, button(true))),
            Some((finger, touch(finger, Phase::Up))),
        ];
        // CR-28: a finger and a button may have the same ID, and are still two gestures.
        for (gesture_id, command) in steps.into_iter().flatten() {
            let gesture_id = if is_shared { 7 } else { gesture_id };
            let command = match command {
                ControlCommand::Touch { contact, .. } => touch(gesture_id, contact.phase),
                other => other,
            };
            // One whose press was refused has no end either.
            let _ = rig.submit(Some(gesture_id), command);
            rig.run(30 * MS);
        }
    }
    let checks = checks(&rig);
    let answered = checks.iter().filter(|check| check.end == End::Answered);
    assert!(answered.count() >= 8, "{is_shared}: {}", checks.len());
    assert_eq!(rig.calls(Method::Release), 0, "nothing was cancelled");
    rig.check();
}

#[test]
fn short_gestures_that_overlap_do_not_hold_a_check_back() {
    overlapping_gestures(false);
}

#[test]
fn short_gestures_with_the_same_id_do_not_hold_a_check_back() {
    overlapping_gestures(true);
}

/// CR-29: a backend repeats that the phone is unlocked, and each check takes longer than that.
/// The check that opens input again must still come to its end, after new abilities and after a
/// real lock.
#[test]
fn an_unlock_that_is_repeated_does_not_hold_a_proof_back() {
    for is_locked in [false, true] {
        let mut rig = after_a_check(CoordinateMode::Both);
        rig.stage().health_us = 700 * MS;
        if is_locked {
            rig.fault(Fault::DeviceLocked);
        } else {
            let mut newer = capabilities(CoordinateMode::Both);
            newer.capability_revision += 1;
            rig.fault(Fault::CapabilitiesChanged(Box::new(newer)));
        }
        rig.run(10 * MS);
        assert!(!rig.is_open(), "{is_locked}");
        for _ in 0..10 {
            rig.fault(Fault::DeviceUnlocked);
            for _ in 0..50 {
                rig.frame();
                rig.run(10 * MS);
            }
        }
        assert!(rig.is_open(), "{is_locked}");
    }
}

/// The patience ends while a read of the barrier hangs. The check follows at the moment when that
/// read is given up, before another one of the barrier.
#[test]
fn an_overdue_check_follows_a_read_of_the_barrier_that_hangs() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let health = |rig: &Rig| rig.times(|method| method == Method::Health, Mark::Called);
    let calls = health(&rig).len();
    while health(&rig).len() == calls {
        rig.run(MS);
    }
    let last = *health(&rig).last().expect("a heartbeat");
    rig.run_until(last + 900 * MS);
    rig.stage().stuck.metrics = true;
    rig.fault(Fault::GeometryChanged(None));
    for _ in 0..9 {
        rig.frame();
        rig.run(10 * MS);
    }
    let reads = rig.times(|method| method == Method::Metrics, Mark::Called);
    let read = *reads.last().expect("the barrier reads");
    assert!((900 * MS..1_000 * MS).contains(&(read - last)), "{read}");
    rig.run_until(read + 1_499 * MS);
    assert_eq!(health(&rig).last(), Some(&last), "one call at a time");
    rig.run_until(read + 1_500 * MS);
    assert_eq!(health(&rig).last(), Some(&(read + 1_500 * MS)));
}

/// CR-26: a release interrupts every check, and input opens and closes again all the time.
#[test]
fn input_that_is_lost_again_and_again_does_not_hold_a_check_back() {
    let mut rig = after_a_check(CoordinateMode::Relative);
    rig.stage().health_us = 300 * MS;
    rig.clear();
    for _ in 0..200 {
        rig.send(Event::InputLost {
            session_id: rig.session,
        });
        rig.run(100 * MS);
    }
    let checks = checks_of(&rig, CoordinateMode::Relative);
    let answered: Vec<u64> = checks
        .iter()
        .filter(|check| check.end == End::Answered)
        .map(|check| check.ended)
        .collect();
    assert!(answered.len() >= 8, "{answered:?}");
    let gaps = answered.windows(2).map(|pair| pair[1] - pair[0]);
    assert!(gaps.max().expect("several") <= 2_500 * MS, "{answered:?}");
}

/// CR-27: a backend that reports the same end during every release gets one more release, not
/// one after another.
#[test]
fn an_end_that_is_reported_again_and_again_does_not_repeat_the_release() {
    let mut rig = after_a_check(CoordinateMode::Both);
    rig.stage().stuck.execute = true;
    let id = rig.begin(None, key(true));
    let command_sequence = rig.identity(id).expect("it began").sequence;
    rig.stage().hook = Some(Box::new(move |point, shared| {
        if point == rig::Point::Called(Method::Release) {
            let phone = shared.lock().expect("one thread").phones.last().cloned();
            let end = Fault::OperationEnded { command_sequence };
            phone.expect("connected").inject(end);
        }
    }));
    rig.clear();
    rig.run(10 * S);
    assert!(
        rig.calls(Method::Release) <= 2,
        "{}",
        rig.calls(Method::Release)
    );
    assert!(rig.calls(Method::Health) >= 5);
}
