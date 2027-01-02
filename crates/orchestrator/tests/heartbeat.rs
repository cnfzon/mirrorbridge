//! The heartbeat in the reducer: when a check is asked for, what its answer means, and what it
//! never does (ADR-0016, ADR-0017, ADR-0018). `docs/phase-1b3-s4-design.md` has the rules.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, Delivery, DeviceMetrics, ErrorKind,
    HealthReport, RecoveryReason,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{ClosingCause, ControlEvent, Effect, Event, Subsystem, UiEvent};
use support::{area, button, key, tap, Sim, MS};

const S: u64 = 1_000 * MS;
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

/// When each check was asked for, with its ID.
fn checks(sim: &Sim) -> Vec<(u64, u64)> {
    let check = |(at, effect): &(u64, Effect)| match effect {
        Effect::ReadState { request_id, .. } => Some((*at, *request_id)),
        _ => None,
    };
    sim.log.iter().filter_map(check).collect()
}

/// Input is open, a heartbeat was just asked for, and the test answers it.
fn checking(mode: CoordinateMode) -> (Sim, u64) {
    let mut sim = Sim::active(mode);
    sim.auto.read_state = false;
    let id = next_check(&mut sim);
    assert!(sim.is_open(), "{:?}", sim.causes());
    (sim, id)
}

/// Input is open. The backend reports events or has none.
fn active(reports_events: bool) -> Sim {
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.reports_events = reports_events;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(support::target()));
    sim.go_live();
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim
}

fn next_check(sim: &mut Sim) -> u64 {
    let before = checks(sim).len();
    for _ in 0..5_000 {
        sim.run(MS);
        if let Some((at, id)) = checks(sim).get(before) {
            assert!(sim.now - at < MS, "the step was small enough");
            return *id;
        }
    }
    panic!("no check in 5 s: {:?}", sim.causes());
}

fn began_us(sim: &Sim, id: u64) -> u64 {
    let found = checks(sim).into_iter().find(|(_, own)| *own == id);
    found.expect("it was asked for").0
}

/// The end of a check.
fn answer(sim: &mut Sim, id: u64, change: impl FnOnce(&mut HealthReport)) {
    let mut reading = sim.state_reading();
    change(&mut reading.health);
    let began_us = began_us(sim, id);
    sim.control(ControlEvent::StateRead {
        request_id: id,
        began_us,
        result: Ok(Box::new(reading)),
    });
}

/// The health part of a check. Its metrics are still to come.
fn half_answer(sim: &mut Sim, id: u64, change: impl FnOnce(&mut HealthReport)) {
    let mut health = sim.state_reading().health;
    change(&mut health);
    let began_us = began_us(sim, id);
    sim.control(ControlEvent::HealthChecked {
        request_id: id,
        began_us,
        health,
        capability_revision: sim.capabilities.capability_revision,
    });
}

fn fail(sim: &mut Sim, id: u64, kind: ErrorKind) {
    let began_us = began_us(sim, id);
    sim.control(ControlEvent::StateRead {
        request_id: id,
        began_us,
        result: Err(kind.into()),
    });
}

fn events_are_lost(sim: &mut Sim) {
    let mut lost = support::empty_snapshot();
    (lost.last_sequence, lost.lost_events) = (5, 3);
    sim.observe(lost);
}

fn failures(sim: &Sim) -> u8 {
    sim.state.failed_checks().expect("a connection")
}

fn needs_attempt(sim: &Sim) -> bool {
    sim.reconnects(Subsystem::Control)
}

fn control(sim: &Sim) -> ControlState {
    sim.view().control.state
}

// --- The schedule ---------------------------------------------------------------------

/// D1: from start to start, never two at once, and nothing is caught up.
#[test]
fn a_check_begins_1000_ms_after_the_last_one_began_and_not_before_it_ended() {
    for length_ms in [0, 1, 50, 500, 999, 1_000, 1_001, 1_499, 1_500] {
        let (mut sim, mut id) = checking(CoordinateMode::Both);
        for _ in 0..5 {
            let began = began_us(&sim, id);
            for _ in 0..length_ms {
                sim.run(MS);
            }
            let asked = checks(&sim).len();
            answer(&mut sim, id, |_| {});
            if length_ms < 1_000 {
                assert_eq!(checks(&sim).len(), asked, "{length_ms}: not yet");
                id = next_check(&mut sim);
            } else {
                assert_eq!(checks(&sim).len(), asked + 1, "{length_ms}: at once");
                id = checks(&sim)[asked].1;
            }
            let expected = began + length_ms.max(1_000) * MS;
            assert_eq!(began_us(&sim, id), expected, "{length_ms}");
            assert!(sim.is_open());
        }
    }
}

#[test]
fn a_check_that_never_ends_is_never_joined_by_another_one() {
    let (mut sim, _) = checking(CoordinateMode::Both);
    let asked = checks(&sim).len();
    sim.run(60 * S);
    assert_eq!(checks(&sim).len(), asked);
}

#[test]
fn after_ten_minutes_of_sleep_one_check_follows() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let asked = checks(&sim).len();
    sim.now += 600 * S;
    sim.send(Event::Tick);
    assert_eq!(checks(&sim).len(), asked + 1);
    assert_eq!(failures(&sim), 0, "a check that nobody made did not fail");
    assert!(!needs_attempt(&sim));
}

#[test]
fn a_check_is_due_to_the_microsecond() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.read_state = false;
    let id = next_check(&mut sim);
    let began = began_us(&sim, id);
    answer(&mut sim, id, |_| {});
    let asked = checks(&sim).len();
    for (at, count) in [(S - 1, 0), (S, 1), (S + 1, 1)] {
        let mut sim = sim.clone();
        sim.now = began + at;
        sim.send(Event::Tick);
        assert_eq!(checks(&sim).len(), asked + count, "after {at}");
    }
}

/// The clock ends once. Nothing overflows, and no deadline lies in the past for ever.
#[test]
fn at_the_end_of_the_clock_nothing_repeats() {
    for left in [0, 1, S - 1, S, S + 1, 2 * S, 3 * S] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.now = u64::MAX - left;
        sim.send(Event::Tick);
        for _ in 0..100 {
            let Some(at) = mirrorbridge_orchestrator::next_deadline(&sim.state) else {
                break;
            };
            assert!(at > sim.now, "{left}: {at} at {}", sim.now);
            sim.now = at;
            sim.send(Event::Tick);
        }
        assert!(sim.now >= u64::MAX - left);
        assert!(checks(&sim).len() < 12, "{left}: {:?}", checks(&sim));
    }
}

/// RT-04-01, the part of the reducer: a command holds the check back, and that is no failure.
#[test]
fn a_running_command_holds_the_check_back_and_changes_no_count() {
    for before in 0..3_u8 {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.auto.read_state = false;
        for _ in 0..before {
            let id = next_check(&mut sim);
            fail(&mut sim, id, ErrorKind::Transient);
        }
        assert!(sim.is_open(), "{before}");
        sim.run(100 * MS);
        let sequence = sim.dispatch(None, tap());
        let asked = checks(&sim).len();
        sim.run(1_400 * MS); // The limit of the tap is later.
        assert_eq!(checks(&sim).len(), asked, "{before}");
        assert_eq!(failures(&sim), before);
        sim.finish(sequence, Delivery::BackendAcknowledged);
        assert_eq!(checks(&sim).len(), asked + 1, "at once, and one");
        // D7: the command says nothing about the lock, the abilities or the metrics.
        assert_eq!(failures(&sim), before);
        assert!(sim.is_open());
    }
}

/// The third step of a barrier is a read of its own. A backend whose checks take a second or
/// more would never have time for it, if the next check always came first.
#[test]
fn slow_checks_leave_room_for_the_barrier() {
    let mut sim = Sim::active(CoordinateMode::Both);
    (sim.auto.read_state, sim.auto.read_geometry) = (false, false);
    let id = next_check(&mut sim);
    sim.ui(UiEvent::AreaChanged(Some(area(700.0, 1_100.0))));
    sim.run(1_200 * MS);
    let asked = checks(&sim).len();
    let reads = |sim: &Sim| sim.count(|e| matches!(e, Effect::ReadGeometry { .. }));
    let geometry = reads(&sim);
    assert!(geometry > 0);
    answer(&mut sim, id, |_| {});
    sim.run(500 * MS);
    assert_eq!(checks(&sim).len(), asked, "the barrier reads first");
    sim.run(600 * MS);
    assert_eq!(checks(&sim).len(), asked + 1, "but only once");
}

// --- Failures -------------------------------------------------------------------------

const UNCERTAIN: [ErrorKind; 4] = [
    ErrorKind::Transient,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
    ErrorKind::Internal,
];

/// D3: input stays open during the first two. The third one ends the connection, after one
/// release, and asks for one attempt.
#[test]
fn three_failures_in_a_row_end_the_connection_and_two_do_not() {
    for mode in MODES {
        for kind in UNCERTAIN {
            let mut sim = Sim::active(mode);
            sim.auto.read_state = false;
            for count in 1..=2 {
                let id = next_check(&mut sim);
                fail(&mut sim, id, kind);
                assert_eq!(failures(&sim), count);
                assert!(sim.is_open(), "{mode:?} {kind:?} {count}");
                assert!(!needs_attempt(&sim));
            }
            let id = next_check(&mut sim);
            sim.auto.release = false;
            let asked = checks(&sim).len();
            let released = sim.releases();
            fail(&mut sim, id, kind);
            assert!(!sim.is_open(), "in the same transition");
            assert_eq!(control(&sim), ControlState::Recovering);
            assert_eq!(sim.releases(), released + 1, "whoever holds something");
            assert!(!needs_attempt(&sim), "after the release");
            let (epoch, id, attempt) = sim.release();
            sim.auto.connect = false;
            sim.finish_cleanup(epoch, id, attempt, Ok(()));
            assert!(needs_attempt(&sim), "{mode:?} {kind:?}");
            sim.run(10 * S);
            assert_eq!(sim.releases(), released + 1);
            // The first connection, and one more that nobody answers for 5 s.
            assert_eq!(sim.connects(), 2, "{mode:?} {kind:?}");
            assert_eq!(sim.state.automatic_starts(Subsystem::Control), 1);
            assert_eq!(checks(&sim).len(), asked, "nothing without a connection");
        }
    }
}

#[test]
fn a_good_check_starts_the_count_again() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.read_state = false;
    for round in 0..10 {
        for count in 1..=2 {
            let id = next_check(&mut sim);
            fail(&mut sim, id, ErrorKind::Timeout);
            assert_eq!(failures(&sim), count, "{round}");
        }
        let id = next_check(&mut sim);
        if round % 2 == 0 {
            // The health check was good. What the metrics do is another matter (ADR-0017).
            half_answer(&mut sim, id, |_| {});
            assert_eq!(failures(&sim), 0);
        }
        answer(&mut sim, id, |_| {});
        assert_eq!(failures(&sim), 0);
    }
    assert!(sim.is_open() && !needs_attempt(&sim));
}

/// An explicit answer waits for no third time (D3).
#[test]
fn what_a_check_says_for_certain_counts_at_once() {
    type Expected = (ClosingCause, ControlState, bool);
    const GONE: Expected = (
        ClosingCause::ControlUnavailable,
        ControlState::Recovering,
        true,
    );
    const AUTH: Expected = (
        ClosingCause::AuthorizationRequired,
        ControlState::Unauthorized,
        false,
    );
    let user = |state| (ClosingCause::ControlUnavailable, state, false);
    let locked = (ClosingCause::DeviceLocked, ControlState::Ready, false);
    let errors = [
        (ErrorKind::DeviceLocked, locked),
        (ErrorKind::TransportLost, GONE),
        (ErrorKind::AuthExpired, AUTH),
        (ErrorKind::PermissionDenied, user(ControlState::Failed)),
        (
            ErrorKind::HardwareUnsupported,
            user(ControlState::Unsupported),
        ),
        (ErrorKind::ProtocolMismatch, user(ControlState::Unsupported)),
    ];
    let judge = |sim: &mut Sim, (cause, state, attempt): Expected, context: &str| {
        assert!(!sim.is_open() && sim.has(cause), "{context}");
        assert_eq!(control(sim), state, "{context}");
        sim.run(100 * MS);
        assert_eq!(needs_attempt(sim), attempt, "{context}");
        assert!(sim.releases() <= 1, "{context}");
    };
    for mode in MODES {
        for (kind, expected) in errors {
            let (mut sim, id) = checking(mode);
            sim.clear();
            let began_us = sim.now;
            sim.control(ControlEvent::StateRead {
                request_id: id,
                began_us,
                result: Err(kind.into()),
            });
            judge(&mut sim, expected, &format!("{mode:?} {kind:?}"));
        }
        type Change = fn(&mut HealthReport);
        let reports: [(Change, Expected); 3] = [
            (|health| health.device_locked = Some(true), locked),
            (|health| health.connected = false, GONE),
            (|health| health.authenticated = false, AUTH),
        ];
        for (index, (change, expected)) in reports.into_iter().enumerate() {
            for is_half in [false, true] {
                let (mut sim, id) = checking(mode);
                if is_half {
                    half_answer(&mut sim, id, change);
                } else {
                    answer(&mut sim, id, change);
                }
                sim.log
                    .retain(|(_, e)| !matches!(e, Effect::Release { .. }));
                judge(&mut sim, expected, &format!("{mode:?} {index} {is_half}"));
            }
        }
    }
}

/// A check that proves something has one try (ADR-0004, point 7).
#[test]
fn a_proof_fails_once_and_not_three_times() {
    for kind in UNCERTAIN {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.auto.read_state = false;
        sim.clear();
        events_are_lost(&mut sim);
        assert!(!sim.is_open());
        let id = checks(&sim)[0].1;
        fail(&mut sim, id, kind);
        assert!(needs_attempt(&sim), "{kind:?}");
        assert_eq!(control(&sim), ControlState::Recovering);
    }
}

/// The error "locked" proves nothing, so the next check still has to. It comes with the
/// heartbeat, because a phone can stay locked for hours.
#[test]
fn a_proof_that_only_says_locked_is_still_owed() {
    for reports_events in [false, true] {
        let mut sim = active(reports_events);
        sim.auto.read_state = false;
        sim.clear();
        events_are_lost(&mut sim);
        let mut id = checks(&sim)[0].1;
        for _ in 0..3 {
            let (asked, began) = (checks(&sim).len(), began_us(&sim, id));
            fail(&mut sim, id, ErrorKind::DeviceLocked);
            assert!(sim.has(ClosingCause::DeviceLocked));
            assert_eq!(checks(&sim).len(), asked, "not at once");
            id = next_check(&mut sim);
            assert!(began_us(&sim, id) >= began + S);
            assert!(!needs_attempt(&sim));
        }
        fail(&mut sim, id, ErrorKind::Transient);
        assert!(
            needs_attempt(&sim),
            "{reports_events}: one failure is enough"
        );
    }
}

// --- Time and identity ----------------------------------------------------------------

/// Case 12 of CR-18. A report from another time proves nothing good. What it says against the
/// connection counts all the same.
#[test]
fn only_a_report_from_the_time_of_the_check_is_good_news() {
    type When = fn(u64, u64) -> u64;
    let times: [(When, bool); 6] = [
        (|began, _| began, true),
        (|_, now| now, true),
        (|began, _| began - 1, false),
        (|_, now| now + 1, false),
        (|_, _| 0, false),
        (|_, _| u64::MAX, false),
    ];
    for (index, (when, is_fresh)) in times.into_iter().enumerate() {
        let (mut sim, id) = checking(CoordinateMode::Both);
        fail(&mut sim, id, ErrorKind::Transient);
        let id = next_check(&mut sim);
        let began = began_us(&sim, id);
        sim.run(20 * MS);
        let observed_us = when(began, sim.now);
        let at = |health: &mut HealthReport| health.observed_us = observed_us;
        let mut half = sim.clone();
        half_answer(&mut half, id, at);
        assert_eq!(failures(&half), if is_fresh { 0 } else { 1 }, "{index}");
        let mut bad = sim.clone();
        answer(&mut bad, id, |health| {
            at(health);
            health.device_locked = Some(true);
        });
        assert!(bad.has(ClosingCause::DeviceLocked), "{index}: bad news");
        answer(&mut sim, id, at);
        assert_eq!(failures(&sim), if is_fresh { 0 } else { 2 }, "{index}");
        assert!(sim.is_open(), "{index}");
    }
}

/// The same for a lock: a report from before it does not end it.
#[test]
fn an_older_report_ends_no_lock() {
    for (is_older, reports_events) in [(false, false), (true, false), (true, true), (false, true)] {
        let mut sim = active(reports_events);
        sim.auto.read_state = false;
        let id = next_check(&mut sim);
        fail(&mut sim, id, ErrorKind::DeviceLocked);
        assert!(sim.has(ClosingCause::DeviceLocked));
        let id = next_check(&mut sim);
        let observed_us = sim.now - u64::from(is_older);
        answer(&mut sim, id, |health| health.observed_us = observed_us);
        // D6: a backend that reports events has to report the unlock.
        let ends = !is_older && !reports_events;
        assert_eq!(
            !sim.has(ClosingCause::DeviceLocked),
            ends,
            "{is_older} {reports_events}"
        );
    }
}

/// Case 11 of CR-18, and every other answer that does not belong to a check of now.
#[test]
fn an_answer_of_another_connection_or_check_changes_nothing() {
    let (mut sim, id) = checking(CoordinateMode::Both);
    let epoch = sim.control_epoch();
    answer(&mut sim, id, |_| {});
    let began_us = sim.now;
    let health = HealthReport {
        connected: false,
        authenticated: false,
        ..sim.state_reading().health
    };
    for (control_epoch, request_id) in [
        (epoch - 1, id),
        (epoch - 1, id + 1),
        (epoch + 1, id),
        (epoch, id),     // Answered already.
        (epoch, id + 1), // Never asked for.
        (epoch, 0),
        (epoch, u64::MAX),
    ] {
        for is_half in [false, true] {
            let event = if is_half {
                ControlEvent::HealthChecked {
                    request_id,
                    began_us,
                    health,
                    capability_revision: sim.capabilities.capability_revision,
                }
            } else {
                let mut reading = sim.state_reading();
                reading.health = health;
                ControlEvent::StateRead {
                    request_id,
                    began_us,
                    result: Ok(Box::new(reading)),
                }
            };
            let (before, stale) = (sim.state.clone(), sim.state.counters().stale);
            sim.send_control(control_epoch, event);
            assert!(sim.state.same_core(&before), "{control_epoch} {request_id}");
            assert_eq!(sim.state.counters().stale, stale + 1);
        }
    }
}

/// Several checks can be useless one after another while the backend still works on the first.
/// Its bad news counts, once, and its good news does not.
#[test]
fn a_useless_check_still_brings_bad_news() {
    for is_half in [false, true] {
        for rounds in 1..4 {
            let (mut sim, id) = checking(CoordinateMode::Both);
            let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
            for _ in 0..rounds {
                sender.report_lost(1);
                sim.observe(receiver.read());
            }
            assert_eq!(checks(&sim).last().map(|c| c.1 > id), Some(true));
            let mut good = sim.clone();
            answer(&mut good, id, |_| {});
            assert_eq!(control(&good), ControlState::Recovering, "no proof");
            let gone = |health: &mut HealthReport| health.connected = false;
            if is_half {
                half_answer(&mut sim, id, gone);
            } else {
                answer(&mut sim, id, gone);
            }
            assert!(needs_attempt(&sim), "{rounds}");
        }
    }
}

// --- Lock, abilities, doubt -----------------------------------------------------------

/// D6. `None` never ends a lock, `true` never does, and `false` does only if the check began
/// after the lock and the backend reports no unlock by itself.
#[test]
fn only_evidence_ends_a_lock() {
    for reports_events in [false, true] {
        for says in [None, Some(false), Some(true)] {
            let mut sim = active(reports_events);
            sim.locked = Some(true);
            sim.run(1_200 * MS);
            assert!(sim.has(ClosingCause::DeviceLocked));
            sim.locked = says;
            sim.run(30 * S);
            let ends = says == Some(false) && !reports_events;
            assert_eq!(sim.is_open(), ends, "{reports_events} {says:?}");
            assert_eq!(failures(&sim), 0, "a locked phone is no broken link");
            assert!(!needs_attempt(&sim));
        }
    }
}

/// ADR-0018, point 5. The backend reports events, and it did not report the unlock. A heartbeat
/// that says "unlocked" is not enough. A check that has to prove something is, whatever asked
/// for it: it is newer than the lock and explicit.
#[test]
fn a_proof_ends_a_reported_lock_and_a_heartbeat_does_not() {
    let mut sim = active(true);
    let (sender, mut events) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::DeviceLocked, sim.now);
    sim.observe(events.read());
    sim.run(5 * S);
    assert!(sim.has(ClosingCause::DeviceLocked), "five heartbeats");
    for says in [None, Some(false)] {
        sim.locked = says;
        sim.capabilities.capability_revision += 1;
        let news = BackendEventKind::CapabilitiesChanged {
            capability_revision: sim.capabilities.capability_revision,
        };
        sender.send(news, sim.now);
        sim.observe(events.read());
        sim.run(500 * MS);
        assert_eq!(sim.is_open(), says.is_some(), "{:?}", sim.causes());
    }
}

/// D8. A newer revision closes input like the event, an older one is a failed check.
#[test]
fn a_new_revision_closes_input_and_an_old_one_never_replaces_it() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let old = sim.capabilities.clone();
    sim.perform(Some(1), button(true));
    sim.auto.read_state = false;
    let id = next_check(&mut sim);
    sim.capabilities.capability_revision = 7;
    let released = sim.releases();
    answer(&mut sim, id, |_| {});
    assert!(sim.has(ClosingCause::ControlUnavailable));
    assert_eq!(sim.state.capability_revision(), Some(1), "not adopted yet");
    assert_eq!(sim.releases(), released + 1);
    let asked = checks(&sim).len();
    let id = checks(&sim)[asked - 1].1;
    answer(&mut sim, id, |_| {});
    sim.run(100 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.state.capability_revision(), Some(7));
    assert_eq!(checks(&sim).len(), asked, "one proof");

    sim.capabilities = old;
    let id = next_check(&mut sim);
    answer(&mut sim, id, |_| {});
    assert_eq!(failures(&sim), 1);
    assert_eq!(sim.state.capability_revision(), Some(7));
    assert!(sim.is_open());
}

/// ADR-0004, point 5: a healthy heartbeat never ends a doubt.
#[test]
fn good_checks_end_no_doubt() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.lose_a_command();
    sim.clear();
    sim.run(60 * S);
    assert!(checks(&sim).len() >= 59, "they go on");
    assert!(sim.state.doubt().is_some());
    assert!(!sim.is_open());
    assert_eq!(
        sim.view().control.recovery,
        Some(RecoveryReason::UnknownOperation)
    );
    // And three failures end the connection, not the doubt.
    sim.auto.read_state = false;
    for _ in 0..3 {
        let id = next_check(&mut sim);
        fail(&mut sim, id, ErrorKind::Timeout);
    }
    sim.run(100 * MS);
    assert!(needs_attempt(&sim) && sim.state.doubt().is_some());
}

/// A release that runs has the backend. The check follows, also if the release never works.
#[test]
fn a_check_that_is_due_during_a_release_waits_for_it() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.perform(None, key(true));
    sim.auto.release = false;
    sim.run(600 * MS);
    sim.ui(UiEvent::AreaChanged(Some(area(700.0, 1_100.0))));
    assert!(sim.has(ClosingCause::ReleasePending));
    let (epoch, id, attempt) = sim.release();
    sim.clear();
    sim.run(800 * MS);
    assert_eq!(checks(&sim), []);
    sim.finish_cleanup(epoch, id, attempt, Ok(()));
    assert_eq!(checks(&sim).len(), 1);
}

/// Whatever closes and opens input again and again, the check comes (ADR-0016). Each change
/// comes shortly before the check could begin.
#[test]
fn closing_input_again_and_again_does_not_hold_the_check_back() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let mut longest = 0;
    let mut last = checks(&sim)[0].0;
    for round in 0..200_u32 {
        let width = 700.0 + f64::from(round % 2);
        sim.ui(UiEvent::AreaChanged(Some(area(width, 1_100.0))));
        sim.run(170 * MS);
        if let Some((at, _)) = checks(&sim).last() {
            longest = longest.max(at - last);
            last = *at;
        }
    }
    assert!(checks(&sim).len() >= 30);
    assert!(longest <= 2_100 * MS, "{longest}");
}

// --- Metrics --------------------------------------------------------------------------

/// D5: health is one question, metrics another one.
#[test]
fn metrics_that_fail_are_no_failed_check() {
    for mode in MODES {
        let mut sim = Sim::active(mode);
        sim.metrics = None;
        sim.run(20 * S);
        assert_eq!(failures(&sim), 0, "{mode:?}");
        assert!(!needs_attempt(&sim), "{mode:?}");
        let is_open = mode != CoordinateMode::Absolute;
        assert_eq!(sim.is_open(), is_open, "{mode:?}: {:?}", sim.causes());
        // A backend that only knows positions cannot be used without them (ADR-0005, point 8).
        let expected = if is_open {
            ControlState::Ready
        } else {
            ControlState::Recovering
        };
        assert_eq!(control(&sim), expected, "{mode:?}");
        sim.metrics = Sim::active(mode).metrics;
        sim.run(2 * S);
        assert_eq!(control(&sim), ControlState::Ready, "{mode:?}");
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
    }
}

/// D4: an invalid value is no value.
#[test]
fn metrics_without_sense_end_the_snapshot_like_missing_ones() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let good = sim.metrics.expect("metrics");
    for bad in [
        DeviceMetrics {
            width_pt: 0.0,
            ..good
        },
        DeviceMetrics {
            height_pt: f64::NAN,
            ..good
        },
        DeviceMetrics {
            width_pt: f64::INFINITY,
            ..good
        },
    ] {
        sim.metrics = Some(bad);
        sim.run(2 * S);
        assert!(sim.accepts(None, tap()).is_err());
        assert!(sim.is_open(), "relative input goes on");
        sim.metrics = Some(good);
        sim.run(2 * S);
        assert_eq!(sim.accepts(None, tap()), Ok(()));
    }
}

#[test]
fn a_disconnect_ends_every_schedule() {
    let (mut sim, _) = checking(CoordinateMode::Both);
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::Disconnected, sim.now);
    sim.auto.connect = false;
    sim.observe(receiver.read());
    sim.clear();
    sim.run(10 * S);
    assert_eq!(checks(&sim), []);
    assert!(needs_attempt(&sim));
}

/// P1B2-P08-02 with a real loss of the heartbeat: the third check in a row fails while a release
/// is pending, the release fails, and the channel closes, with a report of the end or without one
/// (ADR-0030). In every order, alone or in one turn, they ask for one reconnect.
#[test]
fn p1b2_p08_02_a_lost_heartbeat_a_failed_release_and_a_disconnect_ask_for_one_reconnect() {
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for mode in MODES {
        for order in orders {
            for (in_one_batch, is_reported) in
                [(false, true), (true, true), (false, false), (true, false)]
            {
                let context = format!("{mode:?} {order:?} {in_one_batch} {is_reported}");
                let (mut sim, first) = checking(mode);
                fail(&mut sim, first, ErrorKind::Timeout);
                let second = next_check(&mut sim);
                fail(&mut sim, second, ErrorKind::Transient);
                assert_eq!(failures(&sim), 2, "{context}");
                let third = next_check(&mut sim);
                sim.auto.release = false;
                sim.clear();
                sim.ui(UiEvent::DpiChanged(support::dpi(144)));
                assert_eq!(sim.releases(), 1, "{context}");
                assert!(!needs_attempt(&sim), "{context}: not lost yet");
                let (epoch, cleanup_id, attempt) = sim.release();
                let (sequence, stream) = (sim.sequence, sim.view().presentation.stream);
                sim.clear();
                let (sender, mut channel) = backend_events(sim.session, sim.control_epoch());
                if is_reported {
                    sender.send(BackendEventKind::Disconnected, sim.now);
                }
                drop(sender);
                let signals = order.map(|signal| Event::Control {
                    session_id: sim.session,
                    control_epoch: epoch,
                    event: match signal {
                        0 => ControlEvent::CleanupFinished {
                            cleanup_id,
                            attempt,
                            began_us: sim.now,
                            result: Err(ErrorKind::Timeout.into()),
                        },
                        1 => ControlEvent::StateRead {
                            request_id: third,
                            began_us: sim.now,
                            result: Err(ErrorKind::Timeout.into()),
                        },
                        // Its only sender is gone.
                        _ => ControlEvent::Observed(Box::new(channel.read())),
                    },
                });
                let mut needed = Vec::new();
                if in_one_batch {
                    sim.send_batch(signals.into());
                    needed.extend(sim.state.needed_attempt(Subsystem::Control));
                } else {
                    for signal in signals {
                        sim.send(signal);
                        needed.extend(sim.state.needed_attempt(Subsystem::Control));
                    }
                }
                // The first signal alone need not end the connection, but no later one asks again.
                needed.dedup();
                assert_eq!(needed.len(), 1, "{context}: {needed:?}");
                assert_eq!(control(&sim), ControlState::Recovering, "{context}");
                let owner = sim.state.release_owner();
                assert_eq!(owner.map(|o| o.control_epoch), Some(epoch), "{context}");
                assert!(!sim.is_open(), "{context}");
                assert_eq!(sim.sequence, sequence, "{context}");
                assert_eq!(
                    sim.view().presentation.stream,
                    stream,
                    "{context}: the stream goes on"
                );
                let closes = |e: &Effect| matches!(e, Effect::Disconnect { .. });
                // The failed release ends the connection, and the old link is closed for it. A
                // link that is reported as gone already needs no request. Any other is closed
                // once.
                let place = |signal| order.iter().position(|s| *s == signal);
                let is_open_yet = !is_reported || (!in_one_batch && place(0) < place(2));
                assert_eq!(sim.count(closes), usize::from(is_open_yet), "{context}");
                assert_eq!(
                    sim.log.len(),
                    usize::from(is_open_yet),
                    "{context}: {:?}",
                    sim.log
                );
                // Then one connection starts after its delay, and nothing else does.
                sim.auto.connect = false;
                let failed = sim.now;
                sim.run(5 * S);
                assert!(checks(&sim).is_empty() && sim.releases() == 0, "{context}");
                let connects = sim
                    .log
                    .iter()
                    .filter(|(_, e)| matches!(e, Effect::Connect { .. }));
                let connects: Vec<_> = connects.map(|(at, _)| at - failed).collect();
                assert_eq!(connects.len(), 1, "{context}");
                assert!((400 * MS..=600 * MS).contains(&connects[0]), "{context}");
                assert_eq!(sim.state.automatic_starts(Subsystem::Control), 1);
            }
        }
    }
}

// --- Found by the independent review -------------------------------------------------------

fn unlocked(sim: &mut Sim) {
    let (sender, mut events) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::DeviceUnlocked, sim.now);
    sim.observe(events.read());
}

/// Revision 7 is in use, and from now on the backend reports revision 1.
fn with_an_older_revision(mode: CoordinateMode) -> Sim {
    let (mut sim, id) = checking(mode);
    sim.capabilities.capability_revision = 7;
    answer(&mut sim, id, |_| {});
    let id = checks(&sim).last().expect("a proof").1;
    answer(&mut sim, id, |_| {});
    sim.run(100 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.capabilities.capability_revision = 1;
    sim
}

/// CR-19: the health part came first and was good, so it set the count to zero each time.
#[test]
fn three_checks_with_an_older_revision_end_the_connection() {
    for mode in MODES {
        for has_parts in [false, true] {
            let mut sim = with_an_older_revision(mode);
            for count in 1..=3 {
                let id = next_check(&mut sim);
                if has_parts {
                    half_answer(&mut sim, id, |_| {});
                }
                answer(&mut sim, id, |_| {});
                // The count ends with the connection.
                assert_eq!(failures(&sim), count % 3, "{mode:?} {has_parts}");
            }
            sim.run(100 * MS);
            assert!(needs_attempt(&sim), "{mode:?} {has_parts}");
        }
    }
}

/// CR-20: a check that fails for its revision still says that the metrics are gone.
#[test]
fn metrics_that_are_gone_count_also_with_an_older_revision() {
    let mut sim = with_an_older_revision(CoordinateMode::Absolute);
    sim.metrics = None;
    let id = next_check(&mut sim);
    answer(&mut sim, id, |_| {});
    assert!(sim.has(ClosingCause::GeometryPending));
    assert!(!sim.is_open());
}

/// CR-21: newer abilities close input before the metrics have an answer.
#[test]
fn a_newer_revision_counts_with_the_health_part() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        let (mut sim, id) = checking(mode);
        sim.capabilities.capability_revision = 7;
        half_answer(&mut sim, id, |_| {});
        assert!(sim.has(ClosingCause::ControlUnavailable), "{mode:?}");
        sim.auto.read_state = true;
        sim.run(100 * MS);
        let proof = checks(&sim).last().expect("a proof").1;
        assert!(proof > id, "{mode:?}");
        sim.auto.read_state = false;
        answer(&mut sim, proof, |_| {});
        sim.run(500 * MS);
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
        assert_eq!(sim.state.capability_revision(), Some(7), "{mode:?}");
    }
}

/// CR-22: these errors are final for the connection, whoever still waits for the check.
#[test]
fn a_final_error_of_a_replaced_check_counts() {
    let kinds = [
        ErrorKind::PermissionDenied,
        ErrorKind::HardwareUnsupported,
        ErrorKind::ProtocolMismatch,
        ErrorKind::StaleSession,
        ErrorKind::TransportLost,
        ErrorKind::AuthExpired,
        ErrorKind::DeviceLocked,
    ];
    for kind in kinds {
        let (mut sim, id) = checking(CoordinateMode::Both);
        let events = [
            BackendEventKind::DeviceLocked,
            BackendEventKind::DeviceUnlocked,
        ];
        let (sender, mut channel) = backend_events(sim.session, sim.control_epoch());
        for event in events {
            sender.send(event, sim.now);
        }
        sim.observe(channel.read());
        fail(&mut sim, id, kind);
        if kind != ErrorKind::DeviceLocked {
            assert!(sim.has(ClosingCause::ControlUnavailable), "{kind:?}");
        }
        sim.run(100 * MS);
        let input = sim.submit(None, tap());
        assert!(!sim.was_dispatched(input), "{kind:?}");
    }
}

/// CR-23: the phone was never locked, so an unlock says nothing new, and no check has to begin
/// again for it.
#[test]
fn an_unlock_without_a_lock_replaces_no_check() {
    let (mut sim, first) = checking(CoordinateMode::Both);
    for _ in 0..100 {
        sim.run(10 * MS);
        unlocked(&mut sim);
    }
    assert_eq!(checks(&sim).last().expect("one").1, first);
    answer(&mut sim, first, |_| {});
    sim.run(20 * MS);
    let input = sim.submit(None, tap());
    assert!(sim.was_dispatched(input));
}

/// Such a check can still have seen a lock from before the unlock. The next one finds out.
#[test]
fn an_unlock_during_a_check_that_says_locked_asks_for_another_one() {
    for has_parts in [false, true] {
        let (mut sim, id) = checking(CoordinateMode::Both);
        sim.run(5 * MS);
        unlocked(&mut sim);
        let lock = |health: &mut HealthReport| health.device_locked = Some(true);
        sim.auto.read_state = true;
        if has_parts {
            half_answer(&mut sim, id, lock);
        } else {
            answer(&mut sim, id, lock);
        }
        assert!(checks(&sim).last().expect("a proof").1 > id, "{has_parts}");
        sim.run(500 * MS);
        assert!(sim.is_open(), "{has_parts}: {:?}", sim.causes());
    }
}

/// CR-30: such a backend never reports the unlock, so nobody may wait for that. After a refused
/// release the connection has to be replaced, and then the checks go on asking.
#[test]
fn a_lock_without_events_never_waits_for_a_report() {
    for reports_events in [false, true] {
        let mut sim = active(reports_events);
        sim.auto.read_state = false;
        let id = next_check(&mut sim);
        sim.auto.release = false;
        answer(&mut sim, id, |health| health.device_locked = Some(true));
        sim.run(5 * MS);
        let (_, cleanup_id, attempt) = sim.release();
        let began_us = sim.now;
        sim.control(ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us,
            result: Err(ErrorKind::DeviceLocked.into()),
        });
        assert!(sim.has(ClosingCause::DeviceLocked), "{reports_events}");
        assert_eq!(needs_attempt(&sim), !reports_events, "{reports_events}");
    }
}

/// CR-31: the first run of a check was useless, and the second one has no part of its own for
/// the health, because the abilities need no metrics any more. Only the second one counts.
#[test]
fn a_check_that_begins_again_is_judged_by_its_last_answer() {
    let (mut sim, id) = with_a_proof_of_revision(7);
    half_answer(&mut sim, id, |_| {});
    sim.run(5 * MS);
    sim.capabilities.capability_revision = 7;
    sim.capabilities.coordinate_mode = CoordinateMode::Relative;
    answer(&mut sim, id, |_| {});
    assert!(!needs_attempt(&sim));
    assert_eq!(control(&sim), ControlState::Ready);
}

fn with_a_proof_of_revision(capability_revision: u64) -> (Sim, u64) {
    let mut sim = active(true);
    sim.auto.read_state = false;
    let (sender, mut channel) = backend_events(sim.session, sim.control_epoch());
    sender.send(
        BackendEventKind::CapabilitiesChanged {
            capability_revision,
        },
        sim.now,
    );
    sim.observe(channel.read());
    sim.run(50 * MS);
    let id = checks(&sim).last().expect("a proof").1;
    (sim, id)
}
