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
    Clock, ControlError, ControlState, CoordinateMode, Delivery, ErrorKind, StreamState,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    ClosingCause, Effect, Event, RetryStatus, StreamEvent, Subsystem, Turn, UiEvent, UserEvent,
};
use plan::{stream_delay, BASES, S, SEED};
use rig::{Mark, Method, Note, Point, Rig, Shared};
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

// --- The end of the five minutes ---------------------------------------------------------------

/// The five minutes of ADR-0024, from the first refusal on.
const LOCK_PAUSE: u64 = 300 * S;

/// How the last automatic start comes to be due 1 ms before the end of the five minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// The phone refuses at the pace of 30 s, and each answer takes 1 ms (CR-54A).
    Pace,
    /// The first refusal asks to wait for that long (CR-54B).
    Hint,
    /// The transport fails after the first refusal and asks for the rest. The limit does not care
    /// what the last failure was.
    Transport,
}

impl Way {
    const ALL: [Self; 3] = [Self::Pace, Self::Hint, Self::Transport];

    /// The number of that start.
    fn last(self) -> usize {
        match self {
            Self::Pace => 11,
            Self::Hint => 2,
            Self::Transport => 3,
        }
    }

    /// What the attempts before it cost.
    fn used(self) -> u8 {
        u8::from(self == Self::Transport)
    }

    fn plan(self, rig: &Rig) {
        let with_hint = |kind, ms| {
            let mut error = ControlError::not_sent(kind);
            error.retry_after_ms = Some(ms);
            (Method::Connect, Err(error))
        };
        match self {
            Self::Pace => {}
            Self::Hint => {
                let first = with_hint(ErrorKind::DeviceLocked, 299_999);
                rig.stage().planned.push(first);
            }
            Self::Transport => {
                plan_errors(rig, Method::Connect, 1, ErrorKind::DeviceLocked);
                // It is called 30 s after the first one and fails 30 s after the refusal.
                let second = with_hint(ErrorKind::Transient, 269_999);
                rig.stage().planned.push(second);
            }
        }
        plan_errors(rig, Method::Connect, 20, ErrorKind::DeviceLocked);
    }
}

/// Before the automatic start with this number is made, the thread of the actor sleeps once, at
/// `place`. Meanwhile something else can happen.
fn oversleep(
    rig: &mut Rig,
    number: usize,
    place: Point,
    sleep: u64,
    mut meanwhile: impl FnMut(&Shared) + Send + 'static,
) {
    rig.is_strict = false;
    let clock = rig.clock.clone();
    let (mut is_decided, mut is_done) = (false, false);
    rig.stage().hook = Some(Box::new(move |point, shared| {
        if point == Point::Transitioned && !is_decided {
            let state = shared.lock().expect("no panic").state.clone();
            let status = state.retry_status(Subsystem::Control);
            is_decided = status.is_some_and(|it| it.automatic_starts == number as u64);
        }
        if is_decided && point == place && !std::mem::replace(&mut is_done, true) {
            clock.advance_by(sleep);
            meanwhile(shared);
        }
    }));
}

/// The rig right before the last automatic start, and when that is due.
fn before_the_last_start(seed: u64, way: Way) -> (Rig, u64) {
    let (mut rig, _) = first_hangs(seed, Closing::Takes(MS));
    way.plan(&rig);
    rig.run(S);
    let refused = rig.times(|m| m == Method::Connect, Mark::Returned)[0];
    let due = refused + LOCK_PAUSE - MS;
    rig.run_until(due - 1);
    assert_eq!(connects(&rig).len(), way.last() - 1, "{way:?}");
    (rig, due)
}

/// CR-54. The actor looks at the clock right before the call. A start that comes to that look at
/// the end of the five minutes or later is not made, and the user has to go on. One that comes
/// before is made. It does not matter where the time has passed.
#[test]
fn cr_54_no_call_begins_at_the_end_of_the_five_minutes() {
    let sleeps = [0, 999, 1_000, 1_001, 100 * MS, HOUR, 24 * HOUR];
    let places = [Point::Transitioned, Point::Preparing, Point::Clock];
    for seed in SEEDS {
        for (way, place, sleep) in Way::ALL.into_iter().flat_map(|way| {
            let of = move |place| sleeps.map(|sleep| (way, place, sleep));
            places.into_iter().flat_map(of)
        }) {
            let story = format!("{seed:#x} {way:?} {place:?} {sleep}");
            let (mut rig, due) = before_the_last_start(seed, way);
            let before = rig.state().counters();
            oversleep(&mut rig, way.last(), place, sleep, |_| {});
            rig.run_until(due);
            let is_made = sleep < MS;
            if !is_made {
                assert_eq!(control(&rig), ControlState::Failed, "{story}: at once");
            }
            rig.run(2 * MS);
            let calls = connects(&rig);
            assert_eq!(calls.len(), way.last() - usize::from(!is_made), "{story}");
            if is_made {
                assert_eq!(calls.last(), Some(&(due + sleep)), "{story}");
            }
            if sleep < S {
                // One answer, and it counts. After an hour, one of the stream is ignored.
                assert_eq!(rig.state().counters(), before, "{story}");
            }
            // What was not made was no start, no refusal and no failure.
            let end = status(&rig);
            assert_eq!(end.automatic_starts, calls.len() as u64, "{story}");
            let refusals = calls.len() - usize::from(way.used());
            assert_eq!(usize::from(end.refusals), refusals, "{story}");
            assert_eq!(end.used_attempts, way.used(), "{story}");
            assert_eq!((end.is_trying, end.next_start_us), (false, None), "{story}");
            assert_eq!(control(&rig), ControlState::Failed, "{story}");
            assert!(rig.has(ClosingCause::DeviceLocked), "{story}");
            let stage = rig.stage();
            let now = |turn: &&Turn| turn.now_us == due + sleep;
            let turns = stage.turns.iter().filter(now).count();
            assert!(turns <= 4, "{story}: a hot loop, {turns}");
            drop(stage);

            // Time alone brings no other one, and nothing has to be closed. The user goes on.
            rig.run(2 * LOCK_PAUSE);
            assert_eq!(connects(&rig).len(), calls.len(), "{story}");
            assert_eq!(disconnects(&rig), [], "{story}");
            rig.stage().planned.clear();
            let clicked = rig.now();
            rig.user(UserEvent::RetryControl);
            rig.run(S);
            assert_eq!(connects(&rig).last(), Some(&clicked), "{story}");
            assert_eq!(control(&rig), ControlState::Ready, "{story}");
            finish(&rig);
        }
    }
}

/// Between the decision and the backend, the actor looks at the clock once. So no look can find the
/// end of the five minutes without preventing the call. The next ones come when the call has begun.
#[test]
fn cr_54_no_look_at_the_clock_comes_between_the_last_one_and_the_call() {
    for (way, number) in Way::ALL
        .into_iter()
        .flat_map(|way| [0, 1, 2].map(|number| (way, number)))
    {
        let (mut rig, due) = before_the_last_start(SEED, way);
        let clock = rig.clock.clone();
        let mut looks = None;
        rig.is_strict = false;
        rig.stage().hook = Some(Box::new(move |point, _| match point {
            Point::Transitioned if looks.is_none() && clock.now_us() == due => looks = Some(0),
            Point::Clock => {
                if looks == Some(number) {
                    clock.advance_by(MS);
                }
                looks = looks.map(|count| count + 1);
            }
            _ => {}
        }));
        rig.run_until(due);
        rig.run(MS);
        let calls = connects(&rig);
        let is_made = number > 0;
        assert_eq!(
            calls.len(),
            way.last() - usize::from(!is_made),
            "{way:?} {number}"
        );
        assert_eq!(calls.last() == Some(&due), is_made, "{way:?} {number}");
        finish(&rig);
    }
}

/// What nobody can prevent: the thread sleeps between its last look at the clock and the backend.
/// The call is made, once and late. Its answer still ends the row, and nothing follows (KI-40).
#[test]
fn cr_54_the_last_look_cannot_see_what_comes_after_it() {
    for way in Way::ALL {
        for sleep in [999, 1_000, 100 * MS, HOUR] {
            let (mut rig, due) = before_the_last_start(SEED, way);
            oversleep(&mut rig, way.last(), Point::Calling, sleep, |_| {});
            rig.run(2 * HOUR);
            let calls = connects(&rig);
            assert_eq!(calls.len(), way.last(), "{way:?} {sleep}");
            assert_eq!(calls.last(), Some(&(due + sleep)), "{way:?} {sleep}");
            assert_eq!(status(&rig).automatic_starts, calls.len() as u64);
            assert_eq!(control(&rig), ControlState::Failed, "{way:?} {sleep}");
            finish(&rig);
        }
    }
}

/// A call that has begun may end after the five minutes. If it works, control is ready. If not,
/// the user has to go on, and only a failure costs an attempt.
#[test]
fn cr_54_a_call_that_began_in_time_may_end() {
    for way in Way::ALL {
        for (kind, sleep) in [
            None,
            Some(ErrorKind::Transient),
            Some(ErrorKind::DeviceLocked),
        ]
        .into_iter()
        .flat_map(|kind| [0, 999].map(|sleep| (kind, sleep)))
        {
            let story = format!("{way:?} {kind:?} {sleep}");
            let (mut rig, due) = before_the_last_start(SEED, way);
            rig.stage().planned.clear();
            if let Some(kind) = kind {
                plan_errors(&rig, Method::Connect, 5, kind);
                rig.stage().planned_us = 4 * S;
            }
            oversleep(&mut rig, way.last(), Point::Transitioned, sleep, |_| {});
            rig.run(HOUR);
            let calls = connects(&rig);
            assert_eq!(calls.len(), way.last(), "{story}");
            assert_eq!(calls.last(), Some(&(due + sleep)), "{story}");
            let ended = rig.times(|m| m == Method::Connect, Mark::Returned);
            let end = due + MS;
            assert!(ended.last() >= Some(&end), "{story}: {ended:?}");
            let expected = match kind {
                None => ControlState::Ready,
                Some(_) => ControlState::Failed,
            };
            assert_eq!(control(&rig), expected, "{story}");
            let failed = kind == Some(ErrorKind::Transient);
            let used = way.used() + u8::from(failed);
            assert_eq!(
                status(&rig).used_attempts,
                if kind.is_none() { 0 } else { used }
            );
            finish(&rig);
        }
    }
}

/// The limit is about automatic starts. A start that the user asked for is made however late the
/// thread is, and it begins new five minutes.
#[test]
fn cr_54_the_user_is_never_too_late() {
    for is_retry in [true, false] {
        for sleep in [100 * MS, HOUR] {
            let (mut rig, _) = before_the_last_start(SEED, Way::Hint);
            rig.is_strict = false;
            let clock = rig.clock.clone();
            let mut is_done = false;
            rig.stage().hook = Some(Box::new(move |point, _| {
                if point == Point::Transitioned && !std::mem::replace(&mut is_done, true) {
                    clock.advance_by(sleep);
                }
            }));
            rig.clear();
            rig.user(if is_retry {
                UserEvent::RetryControl
            } else {
                UserEvent::SelectControl(support::other_target())
            });
            let first = rig.now() + sleep;
            rig.run(sleep + HOUR);
            let expected: Vec<_> = (0..11).map(|count| first + count * 30 * S).collect();
            assert_eq!(connects(&rig), expected, "{is_retry} {sleep}");
            assert_eq!(status(&rig).refusals, 11);
            finish(&rig);
        }
    }
}

/// While the thread sleeps before the last start, the user acts. His events wait in the inbox, so
/// the actor learns of them in its next turn: after the call if there is one, and together with
/// the end of the five minutes if there is none.
#[test]
fn cr_54_the_user_acts_while_the_thread_sleeps() {
    for way in Way::ALL {
        for (action, sleep) in [
            UserEvent::Stop,
            UserEvent::SelectControl(support::other_target()),
            UserEvent::RetryControl,
        ]
        .into_iter()
        .flat_map(|action| [500, MS, HOUR].map(|sleep| (action, sleep)))
        {
            let story = format!("{way:?} {action:?} {sleep}");
            let (mut rig, due) = before_the_last_start(SEED, way);
            let session_id = rig.session;
            let outbox = rig.outbox.clone();
            oversleep(
                &mut rig,
                way.last(),
                Point::Transitioned,
                sleep,
                move |_| {
                    let event = Event::User {
                        session_id,
                        event: action,
                    };
                    outbox.send(event).expect("the inbox takes it");
                },
            );
            rig.clear();
            rig.stage().stuck.connect = true; // So the answer cannot come before the event.
            rig.run_until(due);
            rig.run_until(due + sleep + MS);
            let is_made = sleep < MS;
            let first = is_made.then_some(due + sleep);
            assert_eq!(
                connects(&rig).first().copied(),
                first.or(match action {
                    UserEvent::SelectControl(_) => Some(due + sleep),
                    _ => None,
                }),
                "{story}"
            );
            // Only a call that was made has something to close, and it is closed at once.
            let is_retry = action == UserEvent::RetryControl;
            let closed = first.filter(|_| !is_retry);
            assert_eq!(disconnects(&rig), Vec::from_iter(closed), "{story}");
            rig.stage().stuck.connect = false;
            rig.stage().planned.clear();
            rig.run(10 * S);
            match action {
                UserEvent::Stop => {
                    assert!(!rig.is_live(), "{story}");
                    assert_eq!(connects(&rig).len(), usize::from(is_made), "{story}");
                }
                UserEvent::RetryControl => {
                    // The window showed an attempt that ran, so the click means nothing.
                    assert_eq!(control(&rig), ControlState::Failed, "{story}");
                    assert_eq!(connects(&rig).len(), usize::from(is_made), "{story}");
                    rig.user(action);
                    rig.run(S);
                    assert_eq!(control(&rig), ControlState::Ready, "{story}");
                }
                _ => {}
            }
            assert_eq!(rig.executions(), 0, "{story}");
            finish(&rig);
        }
    }
}

/// The last start is not made while a command has an unknown result and a release is still owed.
/// Both stay, the stream goes on, and nothing is sent again, not even when the user goes on.
#[test]
fn cr_54_a_start_that_is_not_made_settles_no_obligation() {
    for sleep in [999, MS, 100 * MS, HOUR] {
        let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
        let lost = ControlError::new(ErrorKind::TransportLost, Delivery::Unknown);
        rig.stage().errors.push_back(lost);
        plan_errors(&rig, Method::Release, 1, ErrorKind::TransportLost);
        let mut locked = ControlError::not_sent(ErrorKind::DeviceLocked);
        locked.retry_after_ms = Some(299_999);
        rig.stage().planned.push((Method::Connect, Err(locked)));
        rig.begin(None, motion());
        rig.clear();
        rig.run(S);
        let doubt = *rig.state().doubt().expect("a doubt");
        let refused = rig.times(|m| m == Method::Connect, Mark::Returned)[0];
        let due = refused + LOCK_PAUSE - MS;
        rig.run_until(due - 1);
        assert_eq!(connects(&rig).len(), 1, "{sleep}");
        let epoch = rig.state().stream_epoch();
        rig.clear();
        oversleep(&mut rig, 2, Point::Preparing, sleep, |_| {});
        rig.run_until(due + 1);
        let is_made = sleep < MS;
        if !is_made {
            assert_eq!(control(&rig), ControlState::Failed, "{sleep}");
            for _ in 0..2 {
                assert_eq!(rig.state().doubt(), Some(&doubt), "{sleep}");
                assert!(rig.has(ClosingCause::ReleasePending), "{sleep}");
                assert!(!rig.is_open(), "{sleep}");
                assert_eq!(connects(&rig), [], "{sleep}");
                assert_eq!(rig.calls(Method::Release), 0, "no link, no release");
                assert_eq!(disconnects(&rig), [], "{sleep}");
                rig.run(HOUR);
            }
            rig.user(UserEvent::RetryControl);
        }
        rig.run(5 * S);
        assert_eq!(connects(&rig).len(), 1, "{sleep}");
        let first = |method| rig.times(|m| m == method, Mark::Called)[0];
        assert!(first(Method::Release) < first(Method::Health), "{sleep}");
        assert!(!rig.has(ClosingCause::ReleasePending), "{sleep}");
        assert_eq!(rig.state().doubt(), Some(&doubt), "S6");
        assert!(!rig.is_open(), "{sleep}");
        assert_eq!(rig.executions(), 0, "nothing is sent again");
        // The stream heard nothing of all that. Only when nobody listens to the phone for an hour,
        // it begins again for a reason of its own.
        if sleep < S {
            assert_eq!(rig.state().stream_epoch(), epoch, "{sleep}");
            assert_eq!(stream(&rig), StreamState::Live, "{sleep}");
            assert_eq!(receivers(&rig), [], "{sleep}");
        }
        finish(&rig);
    }
}

// --- What else can come between the decision and the call (KI-40) ------------------------------

/// A rig right before an automatic start, and when that is due. `is_last`: the one at the end of
/// the five minutes.
fn before_a_start(is_last: bool) -> (Rig, usize, u64) {
    if is_last {
        let (rig, due) = before_the_last_start(SEED, Way::Pace);
        return (rig, Way::Pace.last(), due);
    }
    let (mut rig, gave_up) = first_hangs(SEED, Closing::Takes(MS));
    let due = gave_up + delay(SEED, 1, 1);
    rig.run_until(due - 1);
    assert_eq!(connects(&rig), []);
    (rig, 1, due)
}

/// The first of three cases: the actor hears of the stop together with the time of the start, in
/// one batch. Then nobody calls the backend.
#[test]
fn ki_40_a_stop_in_the_batch_of_the_decision() {
    for is_last in [false, true] {
        let (mut rig, _, due) = before_a_start(is_last);
        rig.clear();
        rig.user(UserEvent::Stop);
        rig.stall(1);
        assert_eq!(rig.now(), due);
        assert!(!rig.is_live(), "{is_last}: nothing to wait for");
        rig.run(HOUR);
        assert_eq!((connects(&rig), disconnects(&rig)), (vec![], vec![]));
        finish(&rig);
    }
}

/// The other two cases: the stop comes after the decision. Before the last look at the clock it
/// waits in the inbox, where the actor could find it, and after that nobody could. Today both end
/// in the same way. The backend is called once, the actor hears of the stop with the next turn, and
/// the link is closed at once. No input goes out, and the session ends.
#[test]
fn ki_40_a_stop_after_the_decision() {
    for (is_last, place, hangs) in [false, true].into_iter().flat_map(|is_last| {
        let places = [
            Point::Transitioned,
            Point::Preparing,
            Point::Clock,
            Point::Calling,
            Point::Called(Method::Connect),
        ];
        let of = move |place| [false, true].map(|hangs| (is_last, place, hangs));
        places.into_iter().flat_map(of)
    }) {
        let story = format!("{is_last} {place:?} {hangs}");
        let (mut rig, number, due) = before_a_start(is_last);
        rig.stage().planned.clear();
        rig.stage().stuck.connect = hangs;
        rig.clear();
        let session_id = rig.session;
        let outbox = rig.outbox.clone();
        oversleep(&mut rig, number, place, 0, move |_| {
            let event = Event::User {
                session_id,
                event: UserEvent::Stop,
            };
            outbox.send(event).expect("the inbox takes it");
        });
        rig.run(HOUR);
        assert_eq!(connects(&rig), [due], "{story}");
        assert_eq!(disconnects(&rig), [due], "{story}");
        assert!(!rig.is_live(), "{story}");
        let ended = rig.stage().ends.last().expect("an end").0;
        assert!(ended <= due + 2 * MS, "{story}: {ended}");
        assert_eq!(rig.executions(), 0, "{story}");
        assert_eq!(receivers(&rig), [], "{story}");
        finish(&rig);
    }
}

/// While a start is decided there is no link, so no channel can report that the authorization is
/// lost. Only the answer of `connect` can. Then the user has to act, and a start that is not made
/// asks nobody.
#[test]
fn ki_40_a_lost_authorization_after_the_decision() {
    for (is_last, sleep) in [
        (false, 0),
        (false, HOUR),
        (true, 0),
        (true, 999),
        (true, MS),
    ] {
        let story = format!("{is_last} {sleep}");
        let (mut rig, number, due) = before_a_start(is_last);
        rig.stage().planned.clear();
        plan_errors(&rig, Method::Connect, 2, ErrorKind::AuthExpired);
        rig.clear();
        oversleep(&mut rig, number, Point::Transitioned, sleep, |shared| {
            let phone = shared.lock().expect("no panic").phones.last().cloned();
            phone
                .expect("a backend")
                .inject(Fault::AuthenticationExpired);
        });
        rig.run(2 * HOUR);
        let is_made = !is_last || sleep < MS;
        let (calls, state) = if is_made {
            (vec![due + sleep], ControlState::Unauthorized)
        } else {
            (vec![], ControlState::Failed)
        };
        assert_eq!(connects(&rig), calls, "{story}");
        assert_eq!(control(&rig), state, "{story}");
        assert_eq!(disconnects(&rig), [], "{story}");
        assert_eq!(rig.executions(), 0, "{story}");
        if !is_made {
            rig.user(UserEvent::RetryControl);
            rig.run(S);
            assert_eq!(control(&rig), ControlState::Unauthorized, "{story}");
            assert_eq!(connects(&rig).len(), 1, "{story}");
        }
        finish(&rig);
    }
}

/// Nobody can know when a call has returned before the next look at the clock. So the five minutes
/// begin when the state hears of the first refusal. If the thread sleeps before that, they begin
/// later, and end later.
#[test]
fn ki_40_the_five_minutes_begin_when_the_refusal_is_heard() {
    for sleep in [0, MS, 10 * S] {
        let (mut rig, _) = first_hangs(SEED, Closing::Takes(MS));
        rig.is_strict = false;
        Way::Hint.plan(&rig);
        let clock = rig.clock.clone();
        let mut is_done = false;
        rig.stage().hook = Some(Box::new(move |point, shared| {
            let has_refused = || {
                let stage = shared.lock().expect("no panic");
                let returned = Note::Call(Method::Connect, Mark::Returned);
                stage.journal.iter().any(|(_, note)| *note == returned)
            };
            if point == Point::Clock && !is_done && has_refused() {
                is_done = true;
                clock.advance_by(sleep);
            }
        }));
        rig.run(HOUR);
        let refused = rig.times(|m| m == Method::Connect, Mark::Returned)[0];
        let calls = connects(&rig);
        // The hint is a lower limit from the same moment on, 1 ms shorter.
        assert_eq!(calls[1..], [refused + sleep + LOCK_PAUSE - MS], "{sleep}");
        assert_eq!(control(&rig), ControlState::Failed, "{sleep}");
        finish(&rig);
    }
}
