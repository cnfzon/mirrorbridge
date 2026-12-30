//! CR-52. The limits between two automatic starts are about the calls of `connect()` that the
//! backend sees, and not about the moment at which the state asked for them. So nothing here reads
//! the schedule of the state: every time comes from the record of the calls.
//!
//! The real actor, the real executor and the mock, in virtual time. No evidence about a device.

#[path = "support/judge.rs"]
mod judge;
#[path = "support/line.rs"]
mod line;
#[path = "support/plan.rs"]
mod plan;
#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    ControlError, ControlState, CoordinateMode, Delivery, ErrorKind, StreamState,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    ClosingCause, Effect, Event, RetryStatus, StreamEvent, Subsystem, UiEvent, UserEvent,
};
use plan::{stream_delay, BASES, S, SEED};
use rig::{Mark, Method, Point, Rig};
use support::{area, dpi, motion, MS};

/// The limit of one `connect()` and of one `disconnect()`.
const CONNECT: u64 = 5 * S;
const DISCONNECT: u64 = 800 * MS;
const HOUR: u64 = 3_600 * S;
/// Some seeds with different first delays: 515.5, 514 and 402.5 ms.
const SEEDS: [u64; 3] = [SEED, 0, u64::MAX];

// --- The stage ---------------------------------------------------------------------------------

/// How long the backend needs to close half a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closing {
    Takes(u64),
    Never,
}

impl Closing {
    /// When the actor can go on after half a link.
    fn lasts(self) -> u64 {
        match self {
            Self::Takes(us) => us.min(DISCONNECT),
            Self::Never => DISCONNECT,
        }
    }

    /// The mock needs 1 ms more for a link that is really open.
    fn lasts_if_open(self) -> u64 {
        (self.lasts() + MS).min(DISCONNECT)
    }

    fn apply(self, rig: &Rig) {
        let mut stage = rig.stage();
        stage.stuck.disconnect = self == Self::Never;
        stage.disconnect_us = match self {
            Self::Takes(us) => us,
            Self::Never => 0,
        };
    }
}

/// The delay before the automatic start with this number, from the text of the design.
fn delay(seed: u64, number: u64, attempt: usize) -> u64 {
    BASES[attempt - 1] * judge::factor(seed, b"CONTROL1", number)
}

fn start_with(rig: &mut Rig, seed: u64) {
    rig.send(Event::Start {
        session_id: rig.session,
        control: Some(support::target()),
        retry_seed: seed,
    });
    rig.ui(UiEvent::AreaChanged(Some(area(800.0, 1200.0))));
    rig.ui(UiEvent::DpiChanged(dpi(96)));
    rig.settle();
    rig.go_live();
}

/// The first connection of a session hangs. Returns when its limit passed and the backend was
/// asked to close what it may hold.
fn first_hangs(seed: u64, closing: Closing) -> (Rig, u64) {
    first_hangs_in(Rig::new(CoordinateMode::Relative, |_| {}), seed, closing)
}

fn first_hangs_in(mut rig: Rig, seed: u64, closing: Closing) -> (Rig, u64) {
    rig.is_strict = true; // Whoever sleeps with something to do has lost a wakeup.
    rig.stage().stuck.connect = true;
    closing.apply(&rig);
    start_with(&mut rig, seed);
    let gave_up = connects(&rig)[0] + CONNECT;
    rig.run_until(gave_up);
    rig.stage().stuck.connect = false;
    assert_eq!(disconnects(&rig), [gave_up], "at once");
    rig.clear();
    (rig, gave_up)
}

fn plan_errors(rig: &Rig, method: Method, count: usize, kind: ErrorKind) {
    let errors = (0..count).map(|_| (method, Err(ControlError::not_sent(kind))));
    rig.stage().planned.extend(errors);
}

fn connects(rig: &Rig) -> Vec<u64> {
    rig.times(|m| m == Method::Connect, Mark::Called)
}

fn disconnects(rig: &Rig) -> Vec<u64> {
    rig.times(|m| m == Method::Disconnect, Mark::Called)
}

fn receivers(rig: &Rig) -> Vec<u64> {
    let stage = rig.stage();
    let starts = stage.performed.iter();
    let starts = starts.filter(|(_, effect)| matches!(effect, Effect::StartReceiver { .. }));
    starts.map(|(at, _)| *at).collect()
}

fn status(rig: &Rig) -> RetryStatus {
    let status = rig.state().retry_status(Subsystem::Control);
    status.expect("a session")
}

fn control(rig: &Rig) -> ControlState {
    rig.state().snapshot().expect("a session").control.state
}

fn stream(rig: &Rig) -> StreamState {
    let view = rig.state().snapshot().expect("a session");
    view.presentation.stream
}

fn finish(rig: &Rig) {
    rig.check();
    rig.check_replay();
}

/// The calls of ten automatic starts that fail after 1 ms each, from the first one on. `number`
/// is that of the first one.
fn ten_failures(seed: u64, number: u64, first: u64) -> Vec<u64> {
    let mut calls = vec![first];
    for index in 1..10_usize {
        let failed = calls[index - 1] + MS;
        let backoff = failed + delay(seed, number + index as u64, index % 5 + 1);
        let cooldown = if index == 5 { failed + 30 * S } else { 0 };
        let window = if index >= 5 {
            calls[index - 5] + 60 * S
        } else {
            0
        };
        calls.push(backoff.max(cooldown).max(window));
    }
    calls
}

/// Around the first delay, around the limit of the call, and far from both.
fn closings(first_delay: u64) -> [Closing; 10] {
    [
        Closing::Takes(MS),
        Closing::Takes(first_delay - 1),
        Closing::Takes(first_delay),
        Closing::Takes(first_delay + 1),
        Closing::Takes(750 * MS),
        Closing::Takes(DISCONNECT - 1),
        Closing::Takes(DISCONNECT),
        Closing::Takes(DISCONNECT + 1),
        Closing::Takes(HOUR),
        Closing::Never,
    ]
}

// --- After a connection that hung --------------------------------------------------------------

/// CR-52A. Any six automatic calls in a row span 60 s, however long the backend needs to close
/// half a link. And none comes later than its limits ask for: the first one waits for its delay
/// or for the end of that call, and not for both.
#[test]
fn cr_52a_six_calls_span_60_s_however_long_the_old_link_closes() {
    for seed in SEEDS {
        let first_delay = delay(seed, 1, 1);
        for closing in closings(first_delay) {
            let (mut rig, gave_up) = first_hangs(seed, closing);
            plan_errors(&rig, Method::Connect, 10, ErrorKind::Transient);
            rig.run(200 * S);
            let calls = connects(&rig);
            let at_least = |six: &[u64]| six[5] - six[0] >= 60 * S;
            assert!(
                calls.len() >= 6 && calls.windows(6).all(at_least),
                "{seed:#x} {closing:?}: {calls:?}"
            );
            let first = gave_up + first_delay.max(closing.lasts());
            assert_eq!(calls, ten_failures(seed, 1, first), "{seed:#x} {closing:?}");
            assert_eq!(control(&rig), ControlState::Failed);
            assert_eq!(
                (status(&rig).automatic_starts, status(&rig).used_attempts),
                (10, 5)
            );
            rig.run(HOUR);
            assert_eq!(connects(&rig).len(), 10);
            assert_eq!(
                disconnects(&rig),
                [],
                "the one of the timeout was the only one"
            );
            finish(&rig);
        }
    }
}

/// CR-52B. The locked phone refuses, and nothing says that it was unlocked. From one call to the
/// next it is 30 s, to the microsecond, up to the eleventh.
#[test]
fn cr_52b_refused_calls_are_30_s_apart_however_long_the_old_link_closes() {
    for seed in SEEDS {
        let first_delay = delay(seed, 1, 1);
        for closing in closings(first_delay) {
            let (mut rig, gave_up) = first_hangs(seed, closing);
            plan_errors(&rig, Method::Connect, 20, ErrorKind::DeviceLocked);
            rig.run(HOUR);
            let first = gave_up + first_delay.max(closing.lasts());
            let expected: Vec<_> = (0..11).map(|count| first + count * 30 * S).collect();
            assert_eq!(connects(&rig), expected, "{seed:#x} {closing:?}");
            assert_eq!(control(&rig), ControlState::Failed);
            assert_eq!((status(&rig).refusals, status(&rig).used_attempts), (11, 0));
            finish(&rig);
        }
    }
}

/// The same after an attempt of the user, which costs nothing and hangs.
#[test]
fn cr_52_the_users_attempt_hangs() {
    for kind in [ErrorKind::Transient, ErrorKind::DeviceLocked] {
        for closing in closings(delay(SEED, 2, 1)) {
            let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
            rig.is_strict = true;
            plan_errors(&rig, Method::Connect, 1, ErrorKind::Transient);
            rig.fault(Fault::Disconnect);
            rig.run(700 * MS);
            assert_eq!(status(&rig).automatic_starts, 1);
            rig.stage().stuck.connect = true;
            closing.apply(&rig);
            rig.clear();
            rig.user(UserEvent::RetryControl);
            rig.settle();
            let gave_up = connects(&rig)[0] + CONNECT;
            rig.run_until(gave_up);
            rig.stage().stuck.connect = false;
            rig.clear();
            plan_errors(&rig, Method::Connect, 20, kind);
            rig.run(200 * S);
            let first = gave_up + delay(SEED, 2, 1).max(closing.lasts());
            let expected = if kind == ErrorKind::Transient {
                ten_failures(SEED, 2, first)
            } else {
                (0..7).map(|count| first + count * 30 * S).collect()
            };
            assert_eq!(
                connects(&rig)[..expected.len()],
                expected,
                "{kind:?} {closing:?}"
            );
            finish(&rig);
        }
    }
}

// --- What a refused call is --------------------------------------------------------------------

/// The user acts while the old link still works, so it has to close first. The 30 s count from
/// the call that the phone refused, and not from the click.
#[test]
fn cr_52_the_pace_counts_from_the_call_and_not_from_the_click() {
    for closing in [Closing::Takes(MS), Closing::Takes(750 * MS), Closing::Never] {
        for is_retry in [true, false] {
            let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
            rig.is_strict = true;
            if is_retry {
                // Control waits on the open link until somebody reports an unlock.
                rig.fault(Fault::DeviceLocked);
                plan_errors(&rig, Method::Release, 1, ErrorKind::DeviceLocked);
                rig.ui(UiEvent::DpiChanged(dpi(144)));
                rig.run(S);
            }
            closing.apply(&rig);
            plan_errors(&rig, Method::Connect, 3, ErrorKind::DeviceLocked);
            rig.clear();
            let clicked = rig.now();
            rig.user(if is_retry {
                UserEvent::RetryControl
            } else {
                UserEvent::SelectControl(support::other_target())
            });
            rig.run(65 * S);
            // A link that works gets its last release first.
            let closes = clicked + if is_retry { 0 } else { MS };
            let first = closes + closing.lasts_if_open();
            let expected = [first, first + 30 * S, first + 60 * S];
            assert_eq!(connects(&rig), expected, "{closing:?} {is_retry}");
            assert_eq!(disconnects(&rig), [closes]);
            finish(&rig);
        }
    }
}

/// The phone was unlocked in the moment of the click. The backend is called 750 ms later and says
/// that the phone is locked, so that is the newer news, and the 30 s apply.
#[test]
fn cr_52_an_unlock_before_the_call_is_older_than_its_refusal() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    rig.is_strict = true;
    rig.fault(Fault::DeviceLocked);
    plan_errors(&rig, Method::Release, 1, ErrorKind::DeviceLocked);
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(S);
    let closing = Closing::Takes(750 * MS);
    closing.apply(&rig);
    plan_errors(&rig, Method::Connect, 1, ErrorKind::DeviceLocked);
    rig.clear();
    let clicked = rig.now();
    rig.fault(Fault::DeviceUnlocked);
    rig.user(UserEvent::RetryControl);
    rig.run(40 * S);
    let first = clicked + closing.lasts_if_open();
    assert_eq!(connects(&rig), [first, first + 30 * S]);
    assert_eq!(control(&rig), ControlState::Ready);
    finish(&rig);
}

/// The backend connects and the phone refuses the first release. The attempt began with its call,
/// so the next one is 30 s after that. A lost event proves no unlock either. A reported unlock
/// ends the wait at once.
#[test]
fn cr_52_the_first_release_is_refused() {
    for reports_events in [false, true] {
        let rig = Rig::new(CoordinateMode::Relative, |script| {
            script.reports_events = reports_events;
        });
        let (mut rig, gave_up) = first_hangs_in(rig, SEED, Closing::Takes(750 * MS));
        plan_errors(&rig, Method::Release, 1, ErrorKind::DeviceLocked);
        rig.run(3 * S);
        let first = gave_up + 750 * MS;
        assert_eq!(connects(&rig), [first]);
        if reports_events {
            rig.fault(Fault::EventsLost(1));
        }
        rig.run(40 * S);
        assert_eq!(connects(&rig), [first, first + 30 * S], "{reports_events}");
        assert_eq!(control(&rig), ControlState::Ready);
        finish(&rig);
    }

    let (mut rig, gave_up) = first_hangs(SEED, Closing::Takes(750 * MS));
    plan_errors(&rig, Method::Release, 1, ErrorKind::DeviceLocked);
    rig.run(3 * S);
    rig.fault(Fault::DeviceUnlocked);
    let unlocked = rig.now();
    rig.run(40 * S);
    // The old link closes first, and nothing else is left to wait for.
    let second = unlocked + delay(SEED, 2, 1).max(751 * MS);
    assert_eq!(connects(&rig), [gave_up + 750 * MS, second]);
    finish(&rig);
}

/// A check of the old link says "not locked" while the user retries. It began before the call that
/// the phone refused, so it is void as evidence of an unlock (ADR-0024), and the 30 s apply.
#[test]
fn cr_52_a_void_check_does_not_shorten_the_pace() {
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.reports_events = false;
    });
    rig.is_strict = true;
    rig.fault(Fault::DeviceLocked);
    rig.run(3 * S);
    assert!(rig.has(ClosingCause::DeviceLocked));
    rig.fault(Fault::DeviceUnlocked);
    rig.stage().health_us = 20 * MS;
    rig.stage().asks_first = true;
    rig.clear();
    while rig.calls(Method::Health) == 0 {
        rig.run(MS);
    }
    let closing = Closing::Takes(750 * MS);
    closing.apply(&rig);
    plan_errors(&rig, Method::Connect, 1, ErrorKind::DeviceLocked);
    rig.run(5 * MS);
    rig.user(UserEvent::RetryControl);
    rig.stall(20 * MS); // The click and the answer of the check come in one turn.
    let clicked = rig.now();
    assert_eq!(
        rig.times(|m| m == Method::Health, Mark::Returned),
        [clicked]
    );
    rig.run(40 * S);
    let first = clicked + closing.lasts_if_open();
    assert_eq!(connects(&rig), [first, first + 30 * S]);
    finish(&rig);
}

// --- A thread that is late ---------------------------------------------------------------------

/// The thread of the actor sleeps between the decision and the call, or between its last look at
/// the clock and the call. Nobody can prevent that, and the limits still hold.
#[test]
fn cr_52_the_thread_sleeps_before_the_call() {
    for (kind, before_the_look) in [
        (ErrorKind::Transient, true),
        (ErrorKind::Transient, false),
        (ErrorKind::DeviceLocked, true),
        (ErrorKind::DeviceLocked, false),
    ] {
        let (mut rig, gave_up) = first_hangs(SEED, Closing::Takes(MS));
        rig.is_strict = false;
        plan_errors(&rig, Method::Connect, 6, kind);
        let clock = rig.clock.clone();
        let mut is_done = false;
        rig.stage().hook = Some(Box::new(move |point, shared| {
            let is_here = if before_the_look {
                let state = shared.lock().expect("no panic").state.clone();
                let status = state.retry_status(Subsystem::Control);
                point == Point::Transitioned && status.is_some_and(|it| it.automatic_starts == 1)
            } else {
                point == Point::Calling
            };
            if is_here && !std::mem::replace(&mut is_done, true) {
                clock.advance_by(300 * MS);
            }
        }));
        rig.run(61 * S + 600 * MS);
        let calls = connects(&rig);
        let first = gave_up + delay(SEED, 1, 1) + 300 * MS;
        assert_eq!(calls[0], first, "{kind:?} {before_the_look}");
        let (index, distance) = match kind {
            ErrorKind::Transient => (5, 60 * S),
            _ => (1, 30 * S),
        };
        assert_eq!(calls[index], first + distance, "{kind:?} {before_the_look}");
        finish(&rig);
    }
}

/// The same for the stream: its window is about the receivers that the application was told to
/// start. The thread sleeps between the decision and that, once or before every start, or within
/// the call of the application.
#[test]
fn cr_52_the_thread_sleeps_before_a_receiver_starts() {
    for (is_always, sleep, place) in [
        (false, 1, Point::Transitioned),
        (false, 300 * MS, Point::Transitioned),
        (true, 300 * MS, Point::Transitioned),
        (true, 300 * MS, Point::Performing),
        // Longer than the wait for the first picture.
        (false, 6 * S, Point::Transitioned),
    ] {
        let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
        rig.is_strict = false;
        let clock = rig.clock.clone();
        let mut seen = 0;
        rig.stage().hook = Some(Box::new(move |point, shared| {
            if point != place {
                return;
            }
            let state = shared.lock().expect("no panic").state.clone();
            let status = state.retry_status(Subsystem::Stream);
            let starts = status.map_or(0, |status| status.automatic_starts);
            if starts > seen {
                if is_always || seen == 0 {
                    clock.advance_by(sleep);
                }
                seen = starts;
            }
        }));
        rig.clear();
        for number in 1..=5 {
            rig.stream(StreamEvent::TransportClosed);
            rig.settle();
            while receivers(&rig).len() < number {
                rig.run(MS);
            }
            rig.go_live();
        }
        rig.run(32 * S); // Healthy for 30 s, so only the window holds the next one back.
        rig.stream(StreamEvent::TransportClosed);
        rig.run(40 * S);
        let starts = receivers(&rig);
        let last = if is_always { sleep } else { 0 };
        let story = format!("{is_always} {sleep} {place:?}");
        assert_eq!(starts[5], starts[0] + 60 * S + last, "{story}");
        assert_eq!(starts.len(), 6);
        finish(&rig);
    }
}

/// Nobody polls the actor for a while, during and after the end of the old link. One start follows
/// when it wakes, and its time counts. The stream has its own one.
#[test]
fn cr_52_the_process_sleeps_while_the_old_link_closes() {
    for sleep in [S, HOUR, 24 * HOUR] {
        let (mut rig, gave_up) = first_hangs(SEED, Closing::Takes(750 * MS));
        rig.is_strict = false;
        plan_errors(&rig, Method::Connect, 10, ErrorKind::Transient);
        rig.stream(StreamEvent::TransportClosed);
        rig.run(100 * MS);
        assert_eq!(receivers(&rig), [gave_up], "the stream waits for nobody");
        rig.stall(sleep);
        // It wakes because the call has ended, and the start is due in the same turn.
        let first = gave_up + 100 * MS + sleep;
        assert_eq!(connects(&rig), [first], "{sleep}");
        rig.run(200 * S);
        assert_eq!(connects(&rig), ten_failures(SEED, 1, first), "{sleep}");
        finish(&rig);
    }
}

// --- While half a link closes ------------------------------------------------------------------

/// Whatever the user does: no second `disconnect()`, no call before the first one has ended, and
/// at most one connection. The last moments are in the turn in which it ends, with the start due.
#[test]
fn cr_52_the_user_acts_while_half_a_link_closes() {
    let lasts = 750 * MS;
    for (at, action) in [0, 1, 400 * MS, lasts - 1, lasts, lasts + 1]
        .into_iter()
        .flat_map(|at| (0..3).map(move |action| (at, action)))
    {
        let (mut rig, gave_up) = first_hangs(SEED, Closing::Takes(lasts));
        plan_errors(&rig, Method::Connect, 1, ErrorKind::DeviceLocked);
        if at > 0 {
            rig.run_until(gave_up + at - 1);
            rig.clock.advance_by(1); // Not polled yet.
        }
        rig.user(match action {
            0 => UserEvent::Stop,
            1 => UserEvent::SelectControl(support::other_target()),
            _ => UserEvent::RetryControl,
        });
        rig.run(20 * S);
        let ended = gave_up + lasts;
        let mut expected = match action {
            0 => vec![],
            _ => vec![ended.max(gave_up + at.min(lasts))],
        };
        if at > lasts {
            // The automatic start came first. A stop or another target gives it up while it
            // runs, and a retry has to wait for its answer.
            expected = match action {
                1 => vec![ended, ended + 1 + lasts],
                _ => vec![ended],
            };
        }
        assert_eq!(connects(&rig), expected, "{at} {action}");
        let closed = usize::from(at > lasts && action != 2);
        assert_eq!(disconnects(&rig).len(), closed, "{at} {action}");
        assert_eq!(rig.is_live(), action != 0);
        finish(&rig);
    }
}

/// The user chooses again and again while the old link closes. The backend was never called for the
/// connections between, so nobody asks it to close them, and only the last one is made.
#[test]
fn cr_52_a_call_that_never_was_is_not_closed() {
    for closing in [Closing::Takes(750 * MS), Closing::Never] {
        for ends_with_a_stop in [false, true] {
            let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
            rig.is_strict = true;
            closing.apply(&rig);
            rig.clear();
            let clicked = rig.now();
            for number in 0..5 {
                rig.user(UserEvent::SelectControl(if number % 2 == 0 {
                    support::other_target()
                } else {
                    support::target()
                }));
                rig.run(100 * MS);
            }
            if ends_with_a_stop {
                rig.user(UserEvent::Stop);
            }
            rig.run(5 * S);
            let closes = clicked + MS; // After the last release.
            assert_eq!(disconnects(&rig), [closes], "{closing:?}");
            let free = closes + closing.lasts_if_open();
            if ends_with_a_stop {
                assert_eq!(connects(&rig), []);
                assert_eq!(rig.stage().ends.last().expect("an end").0, free);
            } else {
                assert_eq!(connects(&rig), [free], "{closing:?}");
                assert_eq!(control(&rig), ControlState::Ready);
            }
            finish(&rig);
        }
    }
}

/// A stop while half a link closes ends the session only when the backend is free. The next session
/// starts at once, and its first call counts for the pace.
#[test]
fn cr_52_the_next_session_starts_right_after_the_stop() {
    for closing in [Closing::Takes(MS), Closing::Takes(750 * MS), Closing::Never] {
        let (mut rig, gave_up) = first_hangs(SEED, closing);
        plan_errors(&rig, Method::Connect, 2, ErrorKind::DeviceLocked);
        rig.user(UserEvent::Stop);
        while rig.is_live() {
            rig.run(100);
        }
        let free = gave_up + closing.lasts();
        let ended = rig.stage().ends.last().expect("an end").0;
        assert_eq!(ended, free, "{closing:?}");
        assert_eq!(connects(&rig), []);
        rig.session += 1;
        start_with(&mut rig, SEED);
        let calls = connects(&rig);
        assert_eq!(calls.len(), 1);
        rig.run(70 * S);
        assert_eq!(connects(&rig)[..2], [calls[0], calls[0] + 30 * S]);
        assert_eq!(disconnects(&rig), []);
        finish(&rig);
    }
}

/// The authorization ends in the turn in which the old link has closed and the start is due.
#[test]
fn cr_52_a_lost_authorization_in_the_last_moment() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    plan_errors(&rig, Method::Release, 1, ErrorKind::Transient);
    Closing::Takes(750 * MS).apply(&rig);
    rig.clear();
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    while disconnects(&rig).is_empty() {
        rig.run(MS);
    }
    let closing = disconnects(&rig)[0];
    rig.run_until(closing + 750 * MS - 1);
    rig.fault(Fault::AuthenticationExpired);
    rig.stall(1);
    assert_eq!(control(&rig), ControlState::Unauthorized);
    rig.run(HOUR);
    assert_eq!(connects(&rig), []);
    assert_eq!(disconnects(&rig).len(), 1);
    finish(&rig);
}

/// Both sides fail in one moment, and closing takes as long as it can. The stream does not wait.
#[test]
fn cr_52_the_stream_does_not_wait_for_the_old_link() {
    let (mut rig, gave_up) = first_hangs(SEED, Closing::Never);
    rig.stream(StreamEvent::TransportClosed);
    rig.run(10 * MS);
    rig.stream(StreamEvent::TransportClosed);
    rig.settle();
    assert_eq!(receivers(&rig), [gave_up]);
    let closed = rig.now();
    rig.stream(StreamEvent::SenderConnected {
        support: rig.support,
        same_device: None,
        appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
    });
    rig.settle();
    rig.stream(StreamEvent::TransportClosed);
    rig.run(DISCONNECT - 10 * MS);
    let first = connects(&rig);
    assert_eq!(first, [gave_up + DISCONNECT]);
    rig.run(2 * S);
    assert_eq!(receivers(&rig), [gave_up, closed + stream_delay(2, 2)]);
    assert_eq!(stream(&rig), StreamState::Recovering);
    assert_eq!(status(&rig).automatic_starts, 1);
    finish(&rig);
}

/// A command with an unknown result, a release that is still owed, and a reconnect that hangs.
/// Both obligations outlast it, the release goes before the first check, and nothing is sent again.
#[test]
fn cr_52_a_timeout_settles_no_obligation() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    let lost = ControlError::new(ErrorKind::TransportLost, Delivery::Unknown);
    rig.stage().errors.push_back(lost);
    plan_errors(&rig, Method::Release, 1, ErrorKind::TransportLost);
    rig.begin(None, motion());
    rig.run(50 * MS);
    assert!(rig.state().doubt().is_some());
    assert!(rig.has(ClosingCause::ReleasePending));
    let doubt = *rig.state().doubt().expect("a doubt");
    rig.stage().stuck.connect = true;
    Closing::Takes(750 * MS).apply(&rig);
    rig.clear();
    while disconnects(&rig).is_empty() {
        rig.run(MS);
    }
    rig.stage().stuck.connect = false;
    let gave_up = disconnects(&rig)[0];
    rig.run_until(gave_up + 749 * MS);
    assert!(rig.has(ClosingCause::ReleasePending) && !rig.is_open());
    assert_eq!(rig.calls(Method::Release), 0, "no link, no release");
    rig.run(5 * S);
    assert_eq!(connects(&rig).len(), 2);
    let first = |method| rig.times(|m| m == method, Mark::Called)[0];
    assert!(first(Method::Release) < first(Method::Health));
    assert!(!rig.has(ClosingCause::ReleasePending));
    assert_eq!(rig.state().doubt(), Some(&doubt), "S6");
    assert!(!rig.is_open());
    assert_eq!(rig.executions(), 0, "nothing is sent again");
    finish(&rig);
}

// --- The end of a session ----------------------------------------------------------------------

/// `disconnect()` first closes the event channel and then takes its time. The session has not
/// ended before the backend is free, or before the limit of the call.
#[test]
fn cr_52_a_stop_waits_for_the_backend_and_not_for_its_report() {
    for closing in [
        Closing::Takes(1),
        Closing::Takes(400 * MS),
        Closing::Takes(750 * MS),
        Closing::Never,
    ] {
        for after in [0, 1, 200 * MS] {
            let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
            closing.apply(&rig);
            rig.clear();
            rig.user(UserEvent::Stop);
            while disconnects(&rig).is_empty() {
                rig.run(1);
            }
            rig.run(after);
            rig.fault(Fault::SilentDisconnect);
            rig.run(2 * S);
            let called = disconnects(&rig)[0];
            let returned = rig.times(|m| m == Method::Disconnect, Mark::Returned);
            let free = returned.first().map_or(called + DISCONNECT, |at| *at);
            assert!(free >= called + closing.lasts());
            let ends: Vec<u64> = rig.stage().ends.iter().map(|end| end.0).collect();
            assert_eq!(ends, [free], "{closing:?} {after}");
            assert_eq!(disconnects(&rig).len(), 1);
            finish(&rig);
        }
    }
}

/// The phone ends the link before anybody asks for that. Then nobody has to wait.
#[test]
fn cr_52_a_stop_does_not_wait_for_a_link_that_is_gone() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    Closing::Never.apply(&rig);
    rig.clear();
    rig.fault(Fault::Disconnect);
    rig.settle();
    let now = rig.now();
    rig.user(UserEvent::Stop);
    rig.run(2 * S);
    let ends: Vec<u64> = rig.stage().ends.iter().map(|end| end.0).collect();
    assert_eq!(ends, [now]);
    assert!(disconnects(&rig).is_empty());
    finish(&rig);
}
