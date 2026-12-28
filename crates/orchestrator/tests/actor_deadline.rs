//! CR-35: an answer of a check that the actor hears after the limit of the check, because
//! nobody polled it in between (ADR-0021).
//!
//! The backend goes on without the actor, so a report can be ready that was made after the
//! 1,500 ms. The report says itself when the phone was observed. What it says against the
//! connection counts whenever it comes. What it says in favour counts only if it was made in
//! time.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{ControlError, CoordinateMode, Delivery, ErrorKind, HealthReport};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{ClosingCause, ControlEvent, Subsystem, UiEvent};
use rig::{Mark, Method, Rig};
use support::{dpi, motion, tap, Sim, MS};

const S: u64 = 1_000 * MS;
const LIMIT: u64 = 1_500 * MS;
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

fn ready(mode: CoordinateMode) -> Rig {
    let mut rig = Rig::active(mode, |_| {});
    rig.run(20 * MS);
    assert!(rig.is_open());
    rig.clear();
    rig.stage().asks_first = true;
    rig
}

fn failures(rig: &Rig) -> Option<u8> {
    rig.state().failed_checks()
}

fn is_lost(rig: &Rig) -> bool {
    rig.state().needed_attempt(Subsystem::Control).is_some()
}

/// So many checks have failed, and the next one runs since the returned time.
fn during_a_check(rig: &mut Rig, prior: u8) -> u64 {
    rig.stage().health_fails = Some(ErrorKind::Transient);
    while failures(rig) != Some(prior) {
        rig.run(MS);
    }
    rig.stage().health_fails = None;
    // It is done just before the limit, and nobody is awake then.
    rig.stage().health_us = LIMIT - 2 * MS;
    rig.clear();
    while rig.calls(Method::Health) == 0 {
        rig.run(MS / 4);
    }
    rig.times(|m| m == Method::Health, Mark::Called)[0]
}

/// Shortly before the limit, the actor falls asleep. The report is made at `made` and heard at
/// `heard`. The picture goes on, but nobody hears of that either.
fn oversleep(rig: &mut Rig, made: u64, heard: u64) {
    let began = *rig
        .times(|m| m == Method::Health, Mark::Called)
        .last()
        .expect("a check");
    while rig.now() < began + LIMIT - 10 * MS {
        rig.frame();
        rig.run(5 * MS);
    }
    rig.stage().made_us.push_back(made);
    rig.clock.advance_to(heard);
    rig.frame();
    // The next check begins at once and says nothing for now.
    rig.stage().stuck.health = true;
    rig.poll_once();
}

/// When the report was made after the start of its check, and when the actor heard it.
fn moments() -> Vec<(i64, u64)> {
    let limit = LIMIT.cast_signed();
    let ms = MS.cast_signed();
    let mut all = Vec::new();
    for made in [
        -1,
        0,
        5 * ms,
        limit - 1,
        limit,
        limit + 1,
        limit + 10 * ms,
        limit + 100 * ms,
        limit + 1_000 * ms,
    ] {
        for heard in [50 * MS, 2_000 * MS, 600 * S] {
            all.push((made, LIMIT + heard));
        }
    }
    // From the future.
    all.push((2 * limit, LIMIT + 50 * MS));
    all
}

/// The three modes, no, one and two failures before, and every moment.
#[test]
fn only_a_report_that_was_made_in_time_counts_as_a_good_one() {
    let mut wrong = Vec::new();
    println!("mode | prior | made after us | heard after ms | good | failures | lost");
    for mode in MODES {
        for prior in 0..3 {
            for (made, heard) in moments() {
                let mut rig = ready(mode);
                let began = during_a_check(&mut rig, prior);
                oversleep(&mut rig, began.saturating_add_signed(made), began + heard);
                rig.run(20 * MS);
                let is_good = (0..=LIMIT.cast_signed()).contains(&made);
                let expected = match (is_good, prior) {
                    (true, _) => Some(0),
                    (false, prior) => Some(prior + 1).filter(|count| *count < 3),
                };
                let found = failures(&rig).filter(|_| !is_lost(&rig));
                let line = format!(
                    "{mode:?} | {prior} | {made} | {} | {is_good} | {found:?} | {}",
                    heard / MS,
                    is_lost(&rig)
                );
                println!("{line}");
                // After a long sleep the picture is too old, so input closes, and the release
                // interrupts a check that still has to read the metrics. That is no failure and
                // no success.
                let is_interrupted = mode.accepts_absolute()
                    && rig.has(ClosingCause::StreamStale)
                    && found == Some(prior)
                    && !is_good;
                assert!(!is_interrupted || heard >= 2 * S, "{line}");
                if found != expected && !is_interrupted {
                    wrong.push(line);
                }
                rig.check();
                rig.check_replay();
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Events were lost, so input is closed until a check proves something. A report from after the
/// limit is no proof.
#[test]
fn a_late_report_never_opens_input() {
    for mode in MODES {
        for late in [0, 1, 10 * MS, 100 * MS, S] {
            let mut rig = ready(mode);
            rig.stage().health_us = LIMIT - 2 * MS;
            rig.fault(Fault::EventsLost(1));
            while rig.calls(Method::Health) == 0 {
                rig.run(MS / 4);
            }
            assert!(!rig.is_open());
            let began = rig.times(|m| m == Method::Health, Mark::Called)[0];
            let heard = began + LIMIT + late + 50 * MS;
            oversleep(&mut rig, began + LIMIT + late, heard);
            rig.stage().stuck.health = false;
            rig.stage().health_us = 0;
            for _ in 0..160 {
                rig.frame();
                rig.run(10 * MS);
            }
            let is_good = late == 0;
            let causes = rig.state().closing_causes();
            assert_eq!(
                rig.is_open(),
                is_good,
                "{mode:?}, {late} us late: {causes:?}"
            );
            assert_eq!(is_lost(&rig), !is_good, "{mode:?}, {late} us late");
            let id = rig.give(None, motion());
            rig.run(60 * MS);
            assert_eq!(
                rig.refusal(id).is_none(),
                is_good && mode != CoordinateMode::Absolute,
                "{mode:?} {late}"
            );
            rig.check();
            rig.check_replay();
        }
    }
}

/// Bad news count however late they are, also together with the third failure.
#[test]
fn late_bad_news_are_never_lost() {
    type Say = fn(u64, &mut HealthReport);
    let says: [(Say, ClosingCause); 3] = [
        (
            |_, report| report.device_locked = Some(true),
            ClosingCause::DeviceLocked,
        ),
        (
            |_, report| report.authenticated = false,
            ClosingCause::AuthorizationRequired,
        ),
        (
            |_, report| report.connected = false,
            ClosingCause::ControlUnavailable,
        ),
    ];
    for mode in MODES {
        for prior in 0..3 {
            for (say, cause) in says {
                for late in [0, 1, 10 * MS, S] {
                    let context = format!("{mode:?} {prior} {cause:?} {late}");
                    let mut rig = ready(mode);
                    let began = during_a_check(&mut rig, prior);
                    rig.stage().reports.push_back(say);
                    let made = began + LIMIT + late;
                    oversleep(&mut rig, made, made + 40 * MS);
                    assert!(rig.has(cause), "{context}");
                    rig.run(500 * MS);
                    assert!(rig.has(cause) && !rig.is_open(), "{context}");
                    rig.check();
                    rig.check_replay();
                }
            }
        }
    }
}

/// The error arrives together with the end of the limit, and it says more than a timeout.
#[test]
fn a_late_error_keeps_its_kind() {
    for (kind, cause) in [
        (ErrorKind::AuthExpired, ClosingCause::AuthorizationRequired),
        (ErrorKind::DeviceLocked, ClosingCause::DeviceLocked),
        (ErrorKind::TransportLost, ClosingCause::ControlUnavailable),
        (
            ErrorKind::HardwareUnsupported,
            ClosingCause::ControlUnavailable,
        ),
    ] {
        for prior in 0..3 {
            for in_metrics in [false, true] {
                for late in [0, 1, 50 * MS, S] {
                    let context = format!("{kind:?} {prior} {in_metrics} {late}");
                    let mut rig = ready(CoordinateMode::Both);
                    if in_metrics {
                        rig.stage().metrics_us = LIMIT - 5 * MS;
                    }
                    let began = during_a_check(&mut rig, prior);
                    if in_metrics {
                        continue_to_metrics(&mut rig, prior, kind, late, &context, cause);
                        continue;
                    }
                    rig.run(2 * MS);
                    rig.stage().health_fails = Some(kind);
                    rig.clock.advance_to(began + LIMIT + late);
                    rig.poll_once();
                    assert!(rig.has(cause), "{context}");
                    rig.check();
                    rig.check_replay();
                }
            }
        }
    }
}

/// The health part was good in time, and the metrics end after the common limit.
fn continue_to_metrics(
    rig: &mut Rig,
    prior: u8,
    kind: ErrorKind,
    late: u64,
    context: &str,
    cause: ClosingCause,
) {
    // The running check hangs in its health part. The next one is quick there.
    let _ = prior;
    rig.stage().health_us = 0;
    rig.stage().made_us.clear();
    rig.run(LIMIT);
    if is_lost(rig) {
        return; // That was the third failure.
    }
    rig.clear();
    while rig.calls(Method::Metrics) == 0 {
        rig.run(MS / 4);
    }
    let began = *rig
        .times(|m| m == Method::Health, Mark::Called)
        .last()
        .expect("the first part");
    assert_eq!(
        failures(rig),
        Some(0),
        "{context}: the health part was good"
    );
    rig.run(2 * MS);
    rig.stage().metrics_fail = Some(Err(kind));
    rig.clock.advance_to(began + LIMIT + late + MS);
    rig.poll_once();
    assert!(rig.has(cause), "{context}");
    rig.check();
    rig.check_replay();
}

/// The health part was in time, and the metrics hang beyond the common limit while nobody polls.
/// The count stays at zero, and the position is not trusted any more.
#[test]
fn metrics_that_miss_the_common_limit_are_only_missing_metrics() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        for sleep in [1, 10 * MS, S, 600 * S] {
            let mut rig = ready(mode);
            rig.stage().stuck.metrics = true;
            while rig.calls(Method::Metrics) == 0 {
                rig.run(MS / 4);
            }
            let began = rig.times(|m| m == Method::Health, Mark::Called)[0];
            rig.clock.advance_to(began + LIMIT + sleep);
            rig.poll_once();
            assert_eq!(failures(&rig), Some(0), "{mode:?} {sleep}");
            assert!(!is_lost(&rig));
            assert!(rig.has(ClosingCause::GeometryPending), "{mode:?} {sleep}");
            rig.check();
            rig.check_replay();
        }
    }
}

/// The metrics carry no time of their own. If the barrier hears them after the limit, nobody
/// knows when they were read, and they open nothing. The next check reads them again.
#[test]
fn a_late_read_of_the_barrier_never_opens_a_position() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        for second in [false, true] {
            for late in [0, 1, 10 * MS, 400 * MS] {
                let context = format!("{mode:?}, second: {second}, late: {late}");
                let mut rig = ready(mode);
                rig.ui(UiEvent::DpiChanged(dpi(144)));
                let first = usize::from(second);
                while rig.calls(Method::Metrics) <= first {
                    rig.run(MS / 4);
                }
                rig.stage().metrics_us = LIMIT - 2 * MS;
                assert_eq!(rig.calls(Method::Health), 0, "{context}");
                let began = *rig
                    .times(|m| m == Method::Metrics, Mark::Called)
                    .last()
                    .expect("a read");
                // The picture goes on, so it does not begin the barrier again by itself.
                while rig.now() < began + LIMIT - 10 * MS {
                    rig.frame();
                    rig.run(5 * MS);
                }
                rig.clock.advance_to(began + LIMIT + late);
                rig.frame();
                rig.stage().metrics_us = 0;
                // The next check says nothing for a while, so only this read can open input.
                rig.stage().stuck.health = true;
                rig.stage().stuck.metrics = true;
                rig.poll_once();
                let mut has = false;
                for _ in 0..30 {
                    rig.frame();
                    rig.run(10 * MS);
                    let state = rig.state();
                    has |= state.geometry().is_some_and(|g| g.metrics().is_some());
                }
                // The first read alone is not enough, so another one must follow in any case.
                assert_eq!(has, late == 0 && second, "{context}");
                rig.stage().stuck.health = false;
                rig.stage().stuck.metrics = false;
                for _ in 0..200 {
                    rig.frame();
                    rig.run(10 * MS);
                }
                assert!(
                    rig.is_open(),
                    "{context}: {:?}",
                    rig.state().closing_causes()
                );
                let id = rig.begin(None, tap());
                rig.run(50 * MS);
                assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// The metrics of a check come after its limit, with a good health part from before. They have no
/// time of their own, so they prove nothing, and a proof opens no position with them.
#[test]
fn late_metrics_of_a_check_never_open_a_position() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        for late in [0, 1, 200 * MS] {
            for has_changed in [false, true] {
                let context = format!("{mode:?}, late: {late}, changed: {has_changed}");
                let mut rig = ready(mode);
                rig.fault(Fault::DeviceLocked);
                rig.run(MS);
                rig.fault(Fault::DeviceUnlocked);
                rig.stage().metrics_us = LIMIT - 5 * MS;
                while rig.calls(Method::Metrics) == 0 {
                    rig.run(MS / 4);
                }
                assert!(!rig.is_open(), "{context}");
                let began = *rig
                    .times(|m| m == Method::Health, Mark::Called)
                    .last()
                    .expect("the first part");
                while rig.now() < began + LIMIT - 10 * MS {
                    rig.frame();
                    rig.run(5 * MS);
                }
                if has_changed {
                    rig.stage().metrics_are = Some(support::landscape());
                }
                rig.clock.advance_to(began + LIMIT + late);
                rig.frame();
                rig.stage().stuck.health = true;
                rig.stage().stuck.metrics = true;
                rig.poll_once();
                let has_position = rig.is_open()
                    && rig
                        .state()
                        .geometry()
                        .is_some_and(|g| g.metrics().is_some());
                assert_eq!(has_position, late == 0 && !has_changed, "{context}");
                let id = rig.give(None, tap());
                rig.run(30 * MS);
                assert_eq!(rig.identity(id).is_some(), has_position, "{context}");
                rig.check();
                rig.check_replay();
            }
        }
    }
}

/// A late read of the barrier shows that the phone has changed. That speaks against the picture
/// on the screen, so it counts, and a relative command waits for a new picture too.
#[test]
fn a_late_read_that_shows_a_change_keeps_input_closed() {
    for late in [0, 1, 400 * MS] {
        let mut rig = ready(CoordinateMode::Both);
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        while rig.calls(Method::Metrics) <= 1 {
            rig.run(MS / 4);
        }
        rig.stage().metrics_us = LIMIT - 2 * MS;
        let began = *rig
            .times(|m| m == Method::Metrics, Mark::Called)
            .last()
            .expect("a read");
        while rig.now() < began + LIMIT - 10 * MS {
            rig.frame();
            rig.run(5 * MS);
        }
        rig.stage().metrics_are = Some(support::landscape());
        rig.clock.advance_to(began + LIMIT + late);
        rig.frame();
        rig.stage().metrics_us = 0;
        rig.stage().stuck.health = true;
        rig.poll_once();
        assert!(!rig.is_open(), "{late}");
        let id = rig.give(None, motion());
        assert!(rig.refusal(id).is_some(), "{late}");
        rig.check();
        rig.check_replay();
    }
}

/// A report from after the limit knows newer abilities. It is no good news, but nothing may be
/// sent with the old ones any more.
#[test]
fn a_late_report_of_new_abilities_counts() {
    for mode in MODES {
        for late in [0, 1, S] {
            let mut sim = Sim::active(mode);
            sim.auto.read_state = false;
            sim.wait(S);
            let (request_id, began_us) = (sim.state_request(), sim.state_request_us());
            sim.run(began_us + LIMIT + late - sim.now);
            assert!(sim.is_open(), "{mode:?} {late}: {:?}", sim.causes());
            let mut reading = sim.state_reading();
            reading.capabilities.capability_revision += 1;
            let revision = reading.capabilities.capability_revision;
            sim.control(ControlEvent::StateRead {
                request_id,
                began_us,
                result: Ok(Box::new(reading)),
            });
            assert!(!sim.is_open(), "{mode:?} {late}");
            assert_eq!(sim.state.failed_checks(), Some(u8::from(late > 0)));
            // The next check adopts them.
            assert!(sim.state_request() > request_id, "{mode:?} {late}");
            sim.capabilities.capability_revision = revision;
            sim.auto.read_state = true;
            let began_us = sim.now;
            sim.control(ControlEvent::StateRead {
                request_id: sim.state_request(),
                began_us,
                result: Ok(Box::new(sim.state_reading())),
            });
            sim.run(S);
            assert!(sim.is_open(), "{mode:?} {late}: {:?}", sim.causes());
            assert_eq!(sim.state.capability_revision(), Some(revision));
        }
    }
}

/// The rule is about questions. A command that has finished keeps its result, however late the
/// actor hears it (ADR-0004, point 3).
#[test]
fn a_command_keeps_its_result_however_late_it_is_heard() {
    for sleep in [S, 10 * S, 600 * S] {
        for fails in [false, true] {
            let mut rig = ready(CoordinateMode::Both);
            let id = rig.give(None, tap());
            if fails {
                rig.stage().fails_with =
                    Some(ControlError::new(ErrorKind::Transient, Delivery::Submitted));
            }
            rig.stall(sleep);
            let expected = if fails {
                Delivery::Submitted
            } else {
                Delivery::BackendAcknowledged
            };
            assert_eq!(rig.delivery(id), Some(expected), "{sleep} {fails}");
            assert!(rig.state().doubt().is_none());
            rig.run(S);
            rig.check();
        }
    }
}
