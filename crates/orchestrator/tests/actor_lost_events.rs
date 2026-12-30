//! RT-04-26 with the real actor: the backend lost events, and nobody knows which ones
//! (ADR-0004, point 7; ADR-0017). Input closes at once, the running command has no grace time,
//! one release follows, and only a health check from after the gap opens input again.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{ControlCommand, CoordinateMode, Delivery, ErrorKind};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{ClosingCause, CommandOutcome, Refusal, Subsystem};
use rig::{finish, Mark, Method, Rig};
use support::{motion, reconnects, tap, CENTER, MS};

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
    rig
}

/// The gap is seen now. Input is closed before any time passes.
fn gap(rig: &mut Rig) -> u64 {
    rig.fault(Fault::EventsLost(1));
    rig.settle();
    assert!(!rig.is_open(), "at once");
    rig.now()
}

/// The methods that were called since `clear`, in their order. Reads of the barrier are left
/// out: they are calls of `Metrics` without a health check directly before.
fn calls(rig: &Rig) -> Vec<Method> {
    let mut found: Vec<Method> = Vec::new();
    for (_, method, mark) in &rig.stage().calls {
        let is_barrier = *method == Method::Metrics && found.last() != Some(&Method::Health);
        if *mark == Mark::Called && !is_barrier {
            found.push(*method);
        }
    }
    found
}

fn began(rig: &Rig, method: Method) -> Vec<u64> {
    rig.times(|m| m == method, Mark::Called)
}

fn needs_attempt(rig: &Rig) -> bool {
    reconnects(&rig.state(), Subsystem::Control)
}

/// One millisecond with a new picture, because the barrier needs one from after the gap.
fn picture(rig: &mut Rig) {
    rig.frame();
    rig.run(MS);
}

/// Input opens again after a check, a barrier and, if the actor asks for it, a confirmation.
fn opens_again(rig: &mut Rig) -> bool {
    for _ in 0..200 {
        picture(rig);
    }
    if rig.has(ClosingCause::TargetUnconfirmed) {
        rig.confirm();
        rig.run(MS);
    }
    rig.is_open()
}

fn long_press() -> ControlCommand {
    ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 5_000,
    }
}

#[test]
fn rt_04_26_idle_input_closes_and_the_state_is_read_again() {
    for mode in MODES {
        let mut rig = ready(mode);
        let at = gap(&mut rig);
        assert!(opens_again(&mut rig), "{:?}", rig.state().closing_causes());
        let health = began(&rig, Method::Health);
        assert_eq!(health.len(), 1, "{mode:?}: one proof");
        assert!(health[0] >= at);
        let gates = rig.stage().gates.clone();
        let opened = gates.iter().find(|(_, open)| *open).expect("it opened").0;
        let returned = rig.times(|m| m == Method::Health, Mark::Returned)[0];
        assert!(opened >= returned, "{mode:?}: not before the proof");
        assert_eq!(rig.calls(Method::Release), 1, "{mode:?}");
        assert_eq!(rig.calls(Method::Disconnect), 0, "{mode:?}");
        rig.check();
        rig.check_replay();
    }
}

/// The gesture ends in the moment of the gap. It is in doubt and is never sent again.
#[test]
fn rt_04_26_busy_the_command_is_given_up_and_released_before_the_read() {
    for (gesture, command) in [(Some(1), long_press()), (None, tap()), (None, motion())] {
        let mut rig = ready(CoordinateMode::Both);
        rig.stage().is_manual = true;
        let is_reported = matches!(command, ControlCommand::LongPress { .. });
        let id = rig.begin(gesture, command);
        rig.run(20 * MS);
        rig.clear();
        let at = gap(&mut rig);
        let dropped = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Dropped);
        assert_eq!(dropped, [at], "no grace time");
        assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
        rig.stage().is_manual = false;
        rig.run(500 * MS);
        assert_eq!(
            calls(&rig)[..3],
            [Method::Release, Method::Health, Method::Metrics]
        );
        assert_eq!(rig.calls(Method::Release), 1, "one is enough");
        rig.run(5_000 * MS);
        // The long press ends later, and the phone reports it (path A). The others had ended
        // before the call was given up, so nobody ever says it.
        let releases = 1 + usize::from(is_reported);
        assert_eq!(
            rig.calls(Method::Release),
            releases,
            "one more after the end"
        );
        assert_eq!(rig.state().doubt().is_none(), is_reported);
        assert_eq!(opens_again(&mut rig), is_reported);
        assert_eq!(rig.executions(), 0, "nothing is sent again");
        rig.check();
        rig.check_replay();
    }
}

/// A command whose end is already there when the gap is seen has a real result.
#[test]
fn rt_04_26_busy_a_command_that_has_ended_keeps_its_result() {
    let mut rig = ready(CoordinateMode::Both);
    rig.stage().is_manual = true;
    let id = rig.begin(Some(1), long_press());
    rig.run(5_100 * MS);
    rig.stage().is_manual = false;
    finish(&rig.shared);
    gap(&mut rig);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert!(opens_again(&mut rig), "{:?}", rig.state().closing_causes());
    assert_eq!(rig.state().doubt(), None);
    rig.check();
    rig.check_replay();
}

/// A check began before the gap. Whatever it still says is no proof, also if its answer and
/// the gap arrive in one turn.
#[test]
fn rt_04_26_an_answer_from_before_the_gap_is_no_proof() {
    for (after_ms, together) in [
        (0, false),
        (25, false),
        (49, false),
        (50, true),
        (75, false),
        (99, false),
        (100, true),
    ] {
        let context = format!("{after_ms} ms, together: {together}");
        let mut rig = ready(CoordinateMode::Both);
        // The mock needs 1 ms more for each part.
        (rig.stage().health_us, rig.stage().metrics_us) = (49 * MS, 49 * MS);
        while rig.calls(Method::Health) == 0 {
            rig.run(MS);
        }
        let start = began(&rig, Method::Health)[0];
        rig.run_until(start + after_ms * MS - u64::from(together));
        if together {
            rig.clock.advance_by(1);
        }
        let at = gap(&mut rig);
        assert_eq!(at, start + after_ms * MS);
        while !rig.is_open() {
            picture(&mut rig);
            assert!(rig.now() - at < 1_000 * MS, "{context}");
        }
        let health = began(&rig, Method::Health);
        assert_eq!(health.len(), 2, "{context}: the first one does not count");
        assert!(health[1] >= at, "{context}");
        assert!(rig.now() >= health[1] + 50 * MS, "{context}");
        rig.check();
        rig.check_replay();
    }
}

/// The gap appears while the release after a lock runs.
#[test]
fn rt_04_26_a_gap_during_a_cleanup_needs_no_second_release() {
    let mut rig = ready(CoordinateMode::Both);
    let id = rig.begin(Some(1), long_press());
    rig.run(20 * MS);
    rig.clear();
    rig.stage().stuck.release = true;
    rig.fault(Fault::DeviceLocked);
    while rig.calls(Method::Release) == 0 {
        rig.run(MS);
    }
    rig.run(100 * MS);
    gap(&mut rig);
    rig.run(500 * MS);
    assert_eq!(rig.calls(Method::Release), 1, "it goes on");
    assert_eq!(rig.calls(Method::Health), 0, "the release comes first");
    assert!(rig.has(ClosingCause::DeviceLocked));
    rig.run(2_000 * MS);
    assert!(!rig.is_open());
    assert!(rig.delivery(id).is_some());
    assert_eq!(rig.executions(), 0);
    rig.check();
    rig.check_replay();
}

#[test]
fn rt_04_26_a_second_gap_never_ends_what_the_first_one_asks_for() {
    for after_ms in [0, 10, 49, 60, 99, 101, 150] {
        let mut rig = ready(CoordinateMode::Both);
        (rig.stage().health_us, rig.stage().metrics_us) = (50 * MS, 50 * MS);
        gap(&mut rig);
        rig.run(after_ms * MS);
        let second = gap(&mut rig);
        while !rig.is_open() {
            picture(&mut rig);
            assert!(rig.now() - second < 1_000 * MS, "{after_ms}");
        }
        let last = *began(&rig, Method::Health).last().expect("a proof");
        assert!(last >= second, "{after_ms}: the proof is newer than both");
        assert!(rig.now() >= last + 50 * MS, "{after_ms}");
        assert!(rig.calls(Method::Release) <= 2);
        rig.check();
        rig.check_replay();
    }
}

/// Ten gaps in a row ask for one proof after the last one, and not for ten.
#[test]
fn rt_04_26_many_gaps_do_not_pile_up() {
    let mut rig = ready(CoordinateMode::Both);
    for _ in 0..10 {
        rig.fault(Fault::EventsLost(3));
    }
    rig.settle();
    assert!(opens_again(&mut rig));
    assert_eq!(rig.calls(Method::Health), 1);
    rig.check();
    rig.check_replay();
}

/// D5: one failure of the health check is enough, because nobody knows what is missing.
#[test]
fn rt_04_26_one_failed_health_check_ends_control() {
    for mode in MODES {
        for kind in [Some(ErrorKind::Transient), Some(ErrorKind::Internal), None] {
            let context = format!("{mode:?} {kind:?}");
            let mut rig = ready(mode);
            rig.stage().health_fails = kind;
            rig.stage().stuck.health = kind.is_none();
            let at = gap(&mut rig);
            rig.run(1_490 * MS);
            // The first reconnect starts 400 to 600 ms after the failure.
            let connects = rig.times(|m| m == Method::Connect, Mark::Called);
            assert_eq!(!connects.is_empty(), kind.is_some(), "{context}");
            assert_eq!(needs_attempt(&rig) || rig.is_open(), kind.is_some());
            rig.run(400 * MS);
            let connects = rig.times(|m| m == Method::Connect, Mark::Called);
            let until = connects.first().copied().unwrap_or(rig.now());
            let checks = began(&rig, Method::Health);
            let before = checks.iter().filter(|at| **at < until).count();
            assert_eq!(before, 1, "{context}: no second try");
            assert!(checks[0] >= at);
            let gates = rig.stage().gates.clone();
            assert!(
                gates.iter().all(|(at, opens)| !opens || *at > until),
                "{context}"
            );
            rig.check();
            rig.check_replay();
        }
    }
}

#[test]
fn rt_04_26_a_check_that_says_locked_keeps_the_connection_and_the_lock() {
    let mut rig = ready(CoordinateMode::Both);
    let locked: rig::Change = |_, report| report.device_locked = Some(true);
    rig.stage().reports.push_back(locked);
    gap(&mut rig);
    rig.run(100 * MS);
    assert!(rig.has(ClosingCause::DeviceLocked) && !needs_attempt(&rig));
    rig.check();
    rig.check_replay();
}

/// D5: metrics alone are no reason to reconnect, whatever failed before.
#[test]
fn rt_04_26_metrics_that_fail_after_a_gap_only_limit_input() {
    for mode in MODES {
        for fails in [Ok(()), Err(ErrorKind::Transient), Err(ErrorKind::Internal)] {
            let context = format!("{mode:?} {fails:?}");
            let mut rig = ready(mode);
            rig.stage().metrics_fail = Some(fails);
            gap(&mut rig);
            let opens = opens_again(&mut rig);
            assert_eq!(opens, mode != CoordinateMode::Absolute, "{context}");
            assert!(!needs_attempt(&rig), "{context}");
            assert_eq!(rig.calls(Method::Disconnect), 0, "{context}");
            assert_eq!(rig.state().failed_checks(), Some(0), "{context}");
            if opens {
                let id = rig.give(None, tap());
                rig.run(300 * MS);
                let outcome = rig.outcome(id).expect("an end");
                assert!(
                    matches!(outcome, CommandOutcome::NotSent(Refusal::Rejected(_))),
                    "{context}: {outcome:?}"
                );
                let id = rig.begin(None, motion());
                rig.run(20 * MS);
                let done = Some(Delivery::BackendAcknowledged);
                assert_eq!(rig.delivery(id), done, "{context}");
            }
            rig.check();
            rig.check_replay();
        }
    }
}
