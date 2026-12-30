//! The reconnects with the real actor, the real executor and the mock, in virtual time. Nobody
//! tells the actor to start anything: its own timer has to.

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
    CommandIdentity, ControlError, ControlState, CoordinateMode, Delivery, ErrorKind, StreamState,
};
use mirrorbridge_control::mock::{Answer, CommandScript, Fault};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, Failure, RetryStatus, SenderAppearance, StreamEvent,
    Subsystem, UiEvent, UserEvent,
};
use plan::{control_delay, stream_delay, S};
use rig::{Mark, Method, Rig};
use support::{button, dpi, key, motion, tap, MS, SESSION};

const HOUR: u64 = 3_600 * S;

fn open() -> Rig {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    rig.is_strict = true; // Whoever sleeps with something to do has lost a wakeup.
    rig.clear();
    rig
}

fn hinted(kind: ErrorKind, retry_after_ms: Option<u64>) -> ControlError {
    ControlError {
        retry_after_ms,
        ..ControlError::not_sent(kind)
    }
}

/// The next calls of the method fail with this error.
fn plan(rig: &Rig, method: Method, count: usize, error: &ControlError) {
    let errors = (0..count).map(|_| (method, Err(*error)));
    rig.stage().planned.extend(errors);
}

fn status(rig: &Rig, side: Subsystem) -> RetryStatus {
    rig.state().retry_status(side).expect("a session")
}

fn control(rig: &Rig) -> ControlState {
    rig.state().snapshot().expect("a session").control.state
}

fn stream(rig: &Rig) -> StreamState {
    let view = rig.state().snapshot().expect("a session");
    view.presentation.stream
}

fn performed(rig: &Rig, matches: impl Fn(&Effect) -> bool) -> Vec<u64> {
    let stage = rig.stage();
    let own = stage.performed.iter().filter(|(_, e)| matches(e));
    own.map(|(at, _)| *at).collect()
}

fn receivers(rig: &Rig) -> Vec<u64> {
    performed(rig, |e| matches!(e, Effect::StartReceiver { .. }))
}

fn connects(rig: &Rig) -> Vec<u64> {
    rig.times(|m| m == Method::Connect, Mark::Called)
}

fn disconnects(rig: &Rig) -> Vec<u64> {
    rig.times(|m| m == Method::Disconnect, Mark::Called)
}

/// When the reducer heard an event that fits.
fn heard(rig: &Rig, matches: impl Fn(&Event) -> bool) -> Vec<u64> {
    let stage = rig.stage();
    let own = stage.batches.iter();
    let own = own.filter(|(_, events)| events.iter().any(&matches));
    own.map(|(at, _)| *at).collect()
}

fn heard_failure(rig: &Rig, kind: ErrorKind) -> Vec<(u64, Option<u64>)> {
    let of = |event: &Event| -> Option<Failure> {
        let Event::Control { event, .. } = event else {
            return None;
        };
        match event {
            ControlEvent::ConnectFailed { failure, .. } => Some(*failure),
            ControlEvent::StateRead { result, .. } => result.as_ref().err().copied(),
            ControlEvent::CleanupFinished { result, .. } => result.err(),
            ControlEvent::CommandFinished { error, .. } => *error,
            _ => None,
        }
    };
    let stage = rig.stage();
    let events = stage.batches.iter();
    let events = events.flat_map(|(at, events)| events.iter().map(move |e| (*at, e)));
    let failures = events.filter_map(|(at, event)| Some((at, of(event)?)));
    let own = failures.filter(|(_, failure)| failure.kind == kind);
    own.map(|(at, failure)| (at, failure.retry_after_ms))
        .collect()
}

/// The sender comes back and is gone again without a picture.
fn break_off(rig: &mut Rig) {
    rig.stream(StreamEvent::SenderConnected {
        support: rig.support,
        same_device: None,
        appearance: SenderAppearance::default(),
    });
    rig.settle();
    rig.stream(StreamEvent::TransportClosed);
    rig.settle();
}

fn finish(rig: &Rig) {
    rig.check();
    rig.check_replay();
}

// --- RT-02-02 ----------------------------------------------------------------------------

/// The phone goes silent. Nothing but the timer of the actor brings the reconnect, 2,000 ms
/// after the newest evidence, also if the timer is late.
#[test]
fn rt_02_02_a_silent_phone_is_connected_again_without_any_event() {
    for late in [0, 1, MS, 600 * S] {
        let mut rig = open();
        rig.is_strict = late == 0;
        rig.stage().probe_latency = None;
        rig.run(100 * MS); // The last probe that is still answered is on its way.
        let is_answer = |event: &Event| {
            matches!(
                event,
                Event::Stream {
                    event: StreamEvent::ProbeAnswered { .. },
                    ..
                }
            )
        };
        // An answer proves the moment of its question, 20 ms before.
        let evidence = heard(&rig, is_answer).last().expect("it was live") - 20 * MS;
        let epoch = rig.state().stream_epoch();
        rig.run_until(evidence + 850 * MS);
        assert!(!rig.is_open(), "slow evidence closes input");
        rig.run_until(evidence + 1_999_999);
        assert_eq!(stream(&rig), StreamState::Stalled);
        assert_eq!(receivers(&rig), [], "{late}: too early");
        assert_eq!(status(&rig, Subsystem::Stream).automatic_starts, 0);
        if late == 0 {
            rig.run(1);
        } else {
            rig.stall(1 + late);
        }
        assert_eq!(receivers(&rig), [evidence + 2 * S + late]);
        assert_eq!(stream(&rig), StreamState::Recovering);
        assert!(rig.state().stream_epoch() > epoch);
        assert_eq!(status(&rig, Subsystem::Stream).automatic_starts, 1);
        assert_eq!(connects(&rig), [], "control has nothing to do with it");
        if late < S {
            assert_eq!(control(&rig), ControlState::Ready);
        }
        // Nobody answers. The attempt has its charge, and no sixth or second start follows.
        rig.run(HOUR);
        assert_eq!(receivers(&rig).len(), 1, "ADR-0027: it waits for the phone");
        assert_eq!(stream(&rig), StreamState::Discovering);
        assert_eq!(status(&rig, Subsystem::Stream).used_attempts, 1);
        finish(&rig);
    }
}

// --- RT-03-09 ----------------------------------------------------------------------------

/// The release of a held button fails, and the next connection releases it before anything
/// else. If that fails too, the one after it does.
#[test]
fn rt_03_09_a_failed_release_is_made_up_for_by_the_next_connection() {
    for failures in 1..=4_usize {
        let mut rig = open();
        rig.begin(Some(1), button(true));
        rig.run(20 * MS);
        assert_eq!(rig.phone().pressed(), 1);
        rig.clear();
        let error = hinted(ErrorKind::Transient, None);
        plan(&rig, Method::Release, failures, &error);
        let sent = rig.stage().starts.len();
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        for failure in 1..=failures {
            while heard_failure(&rig, ErrorKind::Transient).len() < failure {
                rig.run(MS);
                assert!(rig.has(ClosingCause::ReleasePending));
                assert!(!rig.is_open());
            }
            let failed = heard_failure(&rig, ErrorKind::Transient)[failure - 1].0;
            let number = u64::try_from(failure).expect("small");
            let starts = failed + control_delay(number, failure);
            assert_eq!(control(&rig), ControlState::Recovering);
            rig.run_until(starts - 1);
            assert_eq!(connects(&rig).len(), failure - 1);
            assert_eq!(rig.phone().pressed(), 1, "a connection is no release");
            rig.run(1);
            assert_eq!(connects(&rig)[failure - 1], starts, "{failure}");
        }
        rig.run(S);
        assert_eq!(rig.phone().pressed(), 0);
        assert_eq!(control(&rig), ControlState::Ready);
        assert!(!rig.has(ClosingCause::ReleasePending));
        // The release of the new link came before its first question.
        let connected = *connects(&rig).last().expect("one");
        let first = |method| {
            let times = rig.times(|m| m == method, Mark::Called);
            times.into_iter().find(|at| *at > connected).expect("one")
        };
        assert!(first(Method::Release) < first(Method::Health));
        assert_eq!(rig.stage().starts.len(), sent, "nothing was sent again");
        assert_eq!(receivers(&rig), []);
        assert_eq!(stream(&rig), StreamState::Live);
        rig.run(10 * S);
        assert_eq!(connects(&rig).len(), failures);
        finish(&rig);
    }
}

/// The user stops right before the start, in its moment, and right after it.
#[test]
fn rt_03_09_a_stop_at_the_start() {
    for offset in [-1_i64, 0, 1] {
        let mut rig = open();
        plan(
            &rig,
            Method::Release,
            1,
            &hinted(ErrorKind::Transient, None),
        );
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        rig.run(10 * MS);
        let starts = status(&rig, Subsystem::Control).next_start_us;
        let starts = starts.expect("a schedule");
        if offset > 0 {
            rig.run_until(starts);
        } else {
            rig.run_until(starts - 2);
            let left = starts.saturating_add_signed(offset) - rig.now();
            rig.clock.advance_by(left);
        }
        rig.user(UserEvent::Stop);
        rig.run(HOUR);
        assert_eq!(connects(&rig).len(), usize::from(offset > 0), "{offset}");
        assert!(!rig.is_live());
        finish(&rig);
    }
}

// --- RT-06-06 and RT-06-07 -----------------------------------------------------------------

/// The picture breaks off five times, and an hour later nobody has tried a sixth time.
#[test]
fn rt_06_06_the_stream_gives_up_and_control_goes_on() {
    let mut rig = open();
    let mut closed = rig.now();
    rig.stream(StreamEvent::TransportClosed);
    for attempt in 1..=5 {
        let number = attempt as u64;
        let delay = if attempt == 1 {
            0 // ADR-0014
        } else {
            stream_delay(number, attempt)
        };
        rig.run_until(closed + delay);
        assert_eq!(receivers(&rig).last(), Some(&(closed + delay)), "{attempt}");
        assert_eq!(receivers(&rig).len(), attempt);
        rig.run(10 * MS);
        break_off(&mut rig);
        closed = rig.now();
    }
    assert_eq!(stream(&rig), StreamState::Failed);
    rig.clear();
    rig.run(HOUR);
    assert_eq!(receivers(&rig), []);
    assert_eq!(connects(&rig), []);
    assert_eq!(control(&rig), ControlState::Ready);
    assert!(rig.calls(Method::Health) > 3_000, "the heartbeat goes on");
    finish(&rig);
}

/// Ten failures of the mock, with the cooldown and the window between them.
#[test]
fn rt_06_07_control_tries_two_cycles_and_the_stream_stays() {
    for kind in [ErrorKind::TransportLost, ErrorKind::Timeout] {
        let mut rig = open();
        plan(&rig, Method::Connect, 10, &hinted(kind, None));
        rig.stage().stuck.connect = kind == ErrorKind::Timeout;
        rig.fault(Fault::Disconnect);
        rig.settle();
        let mut failed = rig.now();
        let mut starts: Vec<u64> = Vec::new();
        for number in 1..=10_usize {
            let attempt = (number - 1) % 5 + 1;
            let delay = control_delay(number as u64, attempt);
            let cooldown = if number == 6 { 30 * S } else { 0 };
            let window = if number > 5 {
                starts[number - 6] + 60 * S
            } else {
                0
            };
            let expected = (failed + delay.max(cooldown)).max(window);
            rig.run_until(expected - 1);
            assert_eq!(connects(&rig), starts, "{kind:?} {number}");
            rig.run(1);
            starts.push(expected);
            assert_eq!(connects(&rig), starts, "{kind:?} {number}");
            assert_eq!(stream(&rig), StreamState::Live);
            // A call that hangs is given up after 5,000 ms.
            let answer = |event: &Event| {
                let is_own = |e: &ControlEvent| matches!(e, ControlEvent::ConnectFailed { .. });
                matches!(event, Event::Control { event, .. } if is_own(event))
            };
            while heard(&rig, answer).len() < number {
                rig.run(MS);
            }
            failed = heard(&rig, answer)[number - 1];
        }
        assert_eq!(control(&rig), ControlState::Failed);
        rig.run(HOUR);
        assert_eq!(connects(&rig), starts);
        assert_eq!(receivers(&rig), []);
        assert_eq!(stream(&rig), StreamState::Live);
        assert!(rig.most_turns <= 8);
        finish(&rig);
    }
}

/// P08-03. The release of a held button fails on every connection. Ten starts, and then only the
/// user can go on. The connection after that releases the button.
#[test]
fn p1b2_p08_03_no_release_ever_works() {
    let mut rig = open();
    rig.begin(Some(1), button(true));
    rig.run(20 * MS);
    let sent = rig.stage().starts.len();
    let error = hinted(ErrorKind::Transient, None);
    plan(&rig, Method::Release, 11, &error);
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(HOUR);
    let starts = connects(&rig);
    assert_eq!(starts.len(), 10);
    assert!(starts.windows(6).all(|six| six[5] >= six[0] + 60 * S));
    assert_eq!(status(&rig, Subsystem::Control).automatic_starts, 10);
    assert_eq!(control(&rig), ControlState::Failed);
    assert!(rig.has(ClosingCause::ReleasePending));
    assert_eq!(rig.phone().pressed(), 1, "a connection is no release");
    assert_eq!(rig.stage().starts.len(), sent, "nothing was sent again");
    assert_eq!(receivers(&rig), []);
    assert_eq!(stream(&rig), StreamState::Live);
    rig.user(UserEvent::RetryControl);
    rig.run(S);
    assert_eq!(connects(&rig).len(), 11);
    assert_eq!(rig.phone().pressed(), 0);
    assert_eq!(control(&rig), ControlState::Ready);
    assert!(!rig.has(ClosingCause::ReleasePending));
    finish(&rig);
}

// --- RT-06-13 to RT-06-15 ------------------------------------------------------------------

/// Both sides break off again and again for ten minutes.
#[test]
fn rt_06_13_no_window_of_60_s_has_a_sixth_start() {
    let mut rig = open();
    let start = rig.now();
    let mut epochs = (rig.state().stream_epoch(), rig.state().control_epoch());
    rig.fault(Fault::Disconnect);
    rig.stream(StreamEvent::TransportClosed);
    while rig.now() < start + 600 * S {
        rig.run(100 * MS);
        let now = (rig.state().stream_epoch(), rig.state().control_epoch());
        if now.1 != epochs.1 && control(&rig) == ControlState::Ready {
            epochs.1 = now.1;
            rig.fault(Fault::Disconnect);
        }
        if now.0 != epochs.0 && stream(&rig) != StreamState::Failed {
            epochs.0 = now.0;
            break_off(&mut rig);
        }
    }
    for (starts, all) in [(receivers(&rig), 5), (connects(&rig), 10)] {
        assert_eq!(starts.len(), all);
        assert!(starts.windows(6).all(|six| six[5] >= six[0] + 60 * S));
    }
    assert_eq!(control(&rig), ControlState::Failed);
    assert_eq!(stream(&rig), StreamState::Failed);
    assert!(rig.most_turns <= 8);
    finish(&rig);
}

/// An hour of heartbeats pays the budget back, and a silent link after it begins with the first
/// delay. A connection of 25 s does not.
#[test]
fn rt_06_14_a_healthy_hour_renews_the_budget() {
    for (healthy, next) in [(HOUR, 1), (25 * S, 3)] {
        let mut rig = open();
        plan(
            &rig,
            Method::Connect,
            1,
            &hinted(ErrorKind::Transient, None),
        );
        rig.fault(Fault::Disconnect);
        rig.run(3 * S);
        assert_eq!(connects(&rig).len(), 2);
        assert_eq!(control(&rig), ControlState::Ready);
        assert_eq!(status(&rig, Subsystem::Control).used_attempts, 2);
        rig.run(healthy);
        rig.fault(Fault::Disconnect);
        rig.settle();
        let failed = rig.now();
        rig.run(10 * S);
        assert_eq!(connects(&rig)[2], failed + control_delay(3, next));
        assert_eq!(status(&rig, Subsystem::Control).automatic_starts, 3);
        finish(&rig);
    }
}

/// The same story gives the same starts, and what the actor wrote down gives the same state
/// without it.
#[test]
fn rt_06_15_the_same_story_twice() {
    let story = || {
        let mut rig = open();
        let error = hinted(ErrorKind::TransportLost, Some(700));
        plan(&rig, Method::Connect, 7, &error);
        rig.fault(Fault::Disconnect);
        rig.run(5 * S);
        rig.stream(StreamEvent::TransportClosed);
        rig.run(595 * S);
        finish(&rig);
        let stage = rig.stage();
        (stage.performed.clone(), stage.calls.clone())
    };
    let (first, second) = (story(), story());
    assert!(first.1.len() > 100);
    assert!(first == second);
}

// --- CR-44: the hint on every way to the reducer ---------------------------------------------

/// The backend asks for a wait with each of its calls. The next connection never comes earlier,
/// and without a hint it comes earlier.
#[test]
fn cr_44_the_hint_of_every_call_reaches_the_schedule() {
    let methods = [Method::Connect, Method::Release, Method::Health];
    for method in methods {
        for hint in [None, Some(0), Some(499), Some(20_000), Some(300_000)] {
            let mut rig = open();
            plan(&rig, method, 1, &hinted(ErrorKind::TransportLost, hint));
            match method {
                Method::Connect => rig.fault(Fault::Disconnect),
                Method::Release => rig.ui(UiEvent::DpiChanged(dpi(144))),
                _ => {}
            }
            let is_heard = |rig: &Rig| heard_failure(rig, ErrorKind::TransportLost).len();
            while is_heard(&rig) == 0 {
                rig.run(MS);
            }
            let (failed, came) = heard_failure(&rig, ErrorKind::TransportLost)[0];
            assert_eq!(came, hint, "{method:?}: the hint is lost on its way");
            let number = if method == Method::Connect { 2 } else { 1 };
            let delay = control_delay(number, usize::try_from(number).expect("small"));
            // After a failed check, the link gets one more release, and its end is the failure. The
            // hint counts from the moment in which it was heard.
            while disconnects(&rig).is_empty() && method != Method::Connect {
                rig.run(MS);
            }
            let ended = disconnects(&rig).first().copied().unwrap_or(failed);
            let expected = (ended + delay).max(failed + hint.unwrap_or(0) * MS);
            rig.run_until(expected - 1);
            assert_eq!(connects(&rig).last().filter(|at| **at >= failed), None);
            rig.run(S);
            assert_eq!(
                connects(&rig).last(),
                Some(&expected),
                "{method:?} {hint:?}"
            );
            assert_eq!(control(&rig), ControlState::Ready);
            assert_eq!(stream(&rig), StreamState::Live);
            finish(&rig);
        }
    }
}

/// The metrics of a check and of the barrier have a path of their own (ADR-0019).
#[test]
fn cr_44_the_hint_of_the_metrics_reaches_the_schedule() {
    for by_barrier in [false, true] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.run(20 * MS);
        rig.clear();
        let error = hinted(ErrorKind::TransportLost, Some(20_000));
        if by_barrier {
            rig.ui(UiEvent::DpiChanged(dpi(144)));
            // The next reading of the metrics belongs to the barrier.
            while rig.calls(Method::Release) == 0 {
                rig.run(1);
            }
        }
        plan(&rig, Method::Metrics, 1, &error);
        while control(&rig) == ControlState::Ready {
            rig.run(MS);
        }
        let failed = rig.now();
        let was_checked = rig.calls(Method::Health) > 0;
        assert_eq!(was_checked, !by_barrier);
        rig.run(60 * S);
        let next = connects(&rig)[0];
        assert!((failed + 19_998 * MS..=failed + 20_000 * MS).contains(&next));
        assert_eq!(connects(&rig).len(), 1);
        finish(&rig);
    }
}

/// A command whose error ends the connection: its delivery stays what it was, its hint delays
/// the next connection, and nobody sends it again.
#[test]
fn cr_44_the_hint_of_a_command_and_its_delivery() {
    for delivery in [Delivery::NotSent, Delivery::Unknown] {
        let mut rig = open();
        let error = ControlError {
            retry_after_ms: Some(20_000),
            ..ControlError::new(ErrorKind::TransportLost, delivery)
        };
        rig.stage().errors.push_back(error);
        let id = rig.begin(None, motion());
        rig.run(20 * MS);
        assert_eq!(rig.delivery(id), Some(delivery));
        let (failed, came) = heard_failure(&rig, ErrorKind::TransportLost)[0];
        assert_eq!(came, Some(20_000));
        assert_eq!(control(&rig), ControlState::Recovering);
        rig.run(60 * S);
        assert_eq!(connects(&rig), [failed + 20 * S], "{delivery:?}");
        assert_eq!(rig.executions(), 1);
        let is_unknown = delivery == Delivery::Unknown;
        assert_eq!(rig.state().doubt().is_some(), is_unknown);
        assert_eq!(rig.is_open(), !is_unknown);
        finish(&rig);
    }
}

/// An error of a command that leaves the connection alone brings no hint into the schedule.
#[test]
fn cr_44_the_hint_of_a_harmless_error_has_no_effect() {
    let mut rig = open();
    rig.stage().errors.push_back(ControlError {
        retry_after_ms: Some(60_000),
        ..ControlError::not_sent(ErrorKind::InvalidArgument)
    });
    let id = rig.begin(None, motion());
    rig.run(20 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::NotSent));
    assert_eq!(control(&rig), ControlState::Ready);
    rig.fault(Fault::Disconnect);
    rig.settle();
    let failed = rig.now();
    rig.run(S);
    assert_eq!(connects(&rig), [failed + control_delay(1, 1)]);
    finish(&rig);
}

/// The last release of a dying link ends the connection, so its hint counts. The delivery of the
/// command before does not matter, although a doubt usually leaves the connection alone.
#[test]
fn cr_44_the_hint_of_the_last_release_of_a_dying_link() {
    for delivery in [Delivery::NotSent, Delivery::Unknown] {
        for hint in [60_000, 300_001] {
            let mut rig = open();
            let lost = ErrorKind::TransportLost;
            let error = ControlError::new(lost, delivery);
            rig.stage().errors.push_back(error);
            plan(&rig, Method::Release, 1, &hinted(lost, Some(hint)));
            rig.begin(None, motion());
            rig.run(400 * S);
            let released = heard(&rig, |event| {
                matches!(
                    event,
                    Event::Control {
                        event: ControlEvent::CleanupFinished { result: Err(_), .. },
                        ..
                    }
                )
            });
            if hint > 300_000 {
                assert_eq!(connects(&rig), [], "{delivery:?}");
                assert_eq!(control(&rig), ControlState::Failed, "{delivery:?}");
            } else {
                assert_eq!(connects(&rig), [released[0] + 60 * S], "{delivery:?}");
            }
            finish(&rig);
        }
    }
}

/// Three failures in a row end the connection, and the last one brings the hint, whatever its
/// kind is. The first `CapabilityChanged` is one of a heartbeat, which only asks for a proof.
#[test]
fn cr_44_the_hint_of_the_third_failed_check() {
    for (kind, count) in [(ErrorKind::Timeout, 3), (ErrorKind::CapabilityChanged, 4)] {
        for hint in [60_000, 300_001] {
            let mut rig = open();
            plan(&rig, Method::Health, count, &hinted(kind, Some(hint)));
            rig.run(400 * S);
            let failed = heard_failure(&rig, kind);
            assert_eq!(failed.len(), count, "{kind:?}");
            if hint > 300_000 {
                assert_eq!(connects(&rig), [], "{kind:?}");
                assert_eq!(control(&rig), ControlState::Failed, "{kind:?}");
            } else {
                let expected = failed[count - 1].0 + 60 * S;
                assert_eq!(connects(&rig), [expected], "{kind:?}");
            }
            finish(&rig);
        }
    }
}

/// The release says that the authorization is gone, and the actor hears of the end of the link in
/// the same turn. Nothing tries again by itself.
#[test]
fn cr_44_a_final_release_error_counts_although_the_link_ended() {
    for ends in [false, true] {
        let mut rig = open();
        plan(
            &rig,
            Method::Release,
            1,
            &hinted(ErrorKind::AuthExpired, None),
        );
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        rig.settle();
        let called = rig.times(|m| m == Method::Release, Mark::Called)[0];
        rig.run_until(called + MS - 1);
        if ends {
            rig.fault(Fault::Disconnect);
        }
        rig.stall(1);
        let heard_end = heard(&rig, |event| {
            matches!(
                event,
                Event::Control {
                    event: ControlEvent::Observed(_),
                    ..
                }
            )
        });
        let (answered, _) = heard_failure(&rig, ErrorKind::AuthExpired)[0];
        assert_eq!(heard_end.contains(&answered), ends, "one turn");
        rig.run(HOUR);
        assert_eq!(connects(&rig), [], "{ends}");
        assert_eq!(control(&rig), ControlState::Unauthorized, "{ends}");
        finish(&rig);
    }
}

// --- One start, also when it is late or blocked ------------------------------------------------

/// The process sleeps for a day with both starts due. Each side starts once, in one turn, and
/// nothing is made up for.
#[test]
fn both_sides_start_once_after_a_long_sleep() {
    for sleep in [S, HOUR, 24 * HOUR] {
        let mut rig = open();
        plan(
            &rig,
            Method::Connect,
            1,
            &hinted(ErrorKind::Transient, None),
        );
        rig.stream(StreamEvent::TransportClosed);
        rig.fault(Fault::Disconnect);
        rig.run(700 * MS); // The first attempt of control has failed.
        break_off(&mut rig);
        assert!(status(&rig, Subsystem::Stream).next_start_us.is_some());
        assert!(status(&rig, Subsystem::Control).next_start_us.is_some());
        rig.clear();
        let before = rig.now();
        rig.stall(3 * S + sleep);
        assert_eq!(receivers(&rig), [before + 3 * S + sleep]);
        assert_eq!(connects(&rig), [before + 3 * S + sleep]);
        assert!(rig.most_turns <= 8);
        finish(&rig);
    }
}

/// KI-34. The old link hangs in `disconnect()`. The start is due after 400 to 600 ms and has
/// to wait for the end of that call, at most 800 ms. Its answer wakes the actor.
#[test]
fn ki_34_a_start_waits_for_the_old_link_and_is_woken() {
    for (stuck, duration, closed) in [
        (false, 0, MS),
        (false, 700 * MS, 701 * MS),
        (true, 0, 800 * MS),
    ] {
        let mut rig = open();
        plan(
            &rig,
            Method::Release,
            1,
            &hinted(ErrorKind::Transient, None),
        );
        rig.stage().stuck.disconnect = stuck;
        rig.stage().disconnect_us = duration;
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        rig.run(10 * MS);
        let (failed, _) = heard_failure(&rig, ErrorKind::Transient)[0];
        assert_eq!(
            disconnects(&rig),
            [failed],
            "at once, and not with the start"
        );
        rig.run(2 * S);
        let expected = failed + control_delay(1, 1).max(closed);
        assert_eq!(connects(&rig), [expected], "{stuck} {duration}");
        assert_eq!(disconnects(&rig).len(), 1, "one for each connection");
        assert_eq!(stream(&rig), StreamState::Live);
        finish(&rig);
    }
}

/// KI-34. While the old link closes, the user retries, stops, or takes another phone. No second
/// call of `disconnect()` follows, and no call overlaps another.
#[test]
fn ki_34_the_user_acts_while_the_link_closes() {
    for (at, action) in [0, 1, 300 * MS, 799_999]
        .into_iter()
        .flat_map(|at| [(at, 0), (at, 1), (at, 2)])
    {
        let mut rig = open();
        plan(
            &rig,
            Method::Release,
            1,
            &hinted(ErrorKind::Transient, None),
        );
        rig.stage().stuck.disconnect = true;
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        while disconnects(&rig).is_empty() {
            rig.run(MS);
        }
        let closing = disconnects(&rig)[0];
        rig.run_until(closing.max(rig.now()) + at.min(790 * MS));
        rig.user(match action {
            0 => UserEvent::RetryControl,
            1 => UserEvent::Stop,
            _ => UserEvent::SelectControl(support::other_target()),
        });
        rig.run_until(closing + 800 * MS - 1);
        assert_eq!(
            connects(&rig),
            [],
            "{at} {action}: the old link is still closing"
        );
        assert_eq!(disconnects(&rig).len(), 1);
        rig.run(1);
        rig.stage().stuck.disconnect = false;
        let expected: &[u64] = if action == 1 {
            &[]
        } else {
            &[closing + 800 * MS]
        };
        assert_eq!(connects(&rig), expected, "{at} {action}");
        rig.run(5 * S);
        assert_eq!(connects(&rig), expected);
        assert_eq!(disconnects(&rig).len(), 1);
        assert_eq!(rig.is_live(), action != 1);
        finish(&rig);
    }
}

/// KI-34. A long wait does not keep the phone connected, and a link that may still report an
/// unlock stays.
#[test]
fn ki_34_the_link_of_a_locked_phone_stays_for_its_report() {
    let mut rig = open();
    plan(
        &rig,
        Method::Release,
        1,
        &hinted(ErrorKind::DeviceLocked, None),
    );
    rig.fault(Fault::DeviceLocked);
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(HOUR);
    assert_eq!(connects(&rig), [], "the wait for a report has no limit");
    assert_eq!(disconnects(&rig), []);
    assert!(rig.has(ClosingCause::DeviceLocked));
    rig.clear();
    let unlocked = rig.now();
    rig.fault(Fault::DeviceUnlocked);
    rig.run(S);
    assert_eq!(connects(&rig).len(), 1);
    assert!(connects(&rig)[0] < unlocked + S);
    assert_eq!(control(&rig), ControlState::Ready);
    finish(&rig);
}

/// KI-34. A link that still works is closed too if only the user can go on, because that needs
/// another one. In doubt it stays, because the end of the operation can still be reported on it.
#[test]
fn ki_34_a_working_link_closes_after_a_final_error() {
    let refused = ControlError::not_sent(ErrorKind::PermissionDenied);
    for (case, state) in [
        (0, ControlState::Unauthorized),
        (1, ControlState::Failed),
        (2, ControlState::Unsupported),
    ] {
        for in_doubt in [false, true] {
            let mut rig = open();
            if in_doubt {
                let error = ControlError::new(ErrorKind::Transient, Delivery::Unknown);
                rig.stage().errors.push_back(error);
                rig.begin(None, motion());
                rig.run(100 * MS);
                assert!(rig.state().doubt().is_some());
            }
            match case {
                0 => rig.fault(Fault::AuthenticationExpired),
                // No command goes out in doubt.
                1 if in_doubt => plan(&rig, Method::Health, 1, &refused),
                1 => {
                    rig.stage().errors.push_back(refused);
                    rig.begin(None, motion());
                }
                _ => rig.stage().health_fails = Some(ErrorKind::HardwareUnsupported),
            }
            rig.run(HOUR);
            assert_eq!(control(&rig), state, "{case}");
            assert_eq!(connects(&rig), [], "{case}");
            let closed = usize::from(!in_doubt);
            assert_eq!(disconnects(&rig).len(), closed, "{case}, {in_doubt}");
            assert_eq!(rig.state().doubt().is_some(), in_doubt);
            finish(&rig);
        }
    }
}

/// The process is busy for 20 ms while a heartbeat runs, and the user clicks in that time. So the
/// click and the good answer of the old connection come in one turn. The first check of the next
/// connection hangs, and input stays closed until it has answered.
#[test]
fn an_old_check_opens_no_input_on_the_next_connection() {
    for stall_us in [0, 20 * MS] {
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
        let checks = |rig: &Rig, mark| rig.times(|m| m == Method::Health, mark);
        while checks(&rig, Mark::Called).is_empty() {
            rig.run(MS);
        }
        let began_us = checks(&rig, Mark::Called)[0];
        rig.run_until(began_us + 5 * MS);
        rig.user(UserEvent::RetryControl);
        if stall_us > 0 {
            rig.stall(stall_us);
        } else {
            rig.settle();
        }
        rig.stage().stuck.health = true;
        rig.run(400 * MS);
        let connected = rig.times(|m| m == Method::Connect, Mark::Returned);
        assert_eq!(connected.len(), 1, "stalled for {stall_us} us");
        let answered = checks(&rig, Mark::Returned);
        assert!(answered.iter().all(|at| *at <= connected[0]));
        assert!(!rig.is_open(), "stalled for {stall_us} us");
        assert_ne!(control(&rig), ControlState::Ready);
        rig.stage().stuck.health = false;
        rig.run(3 * S);
        assert!(rig.is_open(), "stalled for {stall_us} us");
        finish(&rig);
    }
}

/// The authorization ends while a command without an answer runs, and its answer comes 5 s later.
/// The link stays for it, whether the event says so or the release finds it out as well.
#[test]
fn ki_34_the_end_of_an_operation_is_heard_after_a_final_error() {
    for release_fails in [false, true] {
        let identity = CommandIdentity {
            session_id: SESSION,
            control_epoch: 1,
            sequence: 1,
        };
        let mut rig = Rig::active(CoordinateMode::Relative, |script| {
            let late = CommandScript {
                answer: Answer::DelayedUs(5 * S),
                ..CommandScript::default()
            };
            script.commands.insert(identity, late);
        });
        rig.is_strict = true;
        rig.clear();
        let id = rig.give(None, key(true));
        rig.run(100 * MS);
        if release_fails {
            plan(
                &rig,
                Method::Release,
                1,
                &hinted(ErrorKind::AuthExpired, None),
            );
        }
        rig.fault(Fault::AuthenticationExpired);
        rig.run(4 * S);
        assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
        assert!(
            disconnects(&rig).is_empty(),
            "release fails: {release_fails}"
        );
        rig.run(4 * S);
        let doubt = *rig.state().doubt().expect("a doubt");
        assert!(doubt.end_reported(), "release fails: {release_fails}");
        assert_eq!(disconnects(&rig).len(), 1);
        assert_eq!(control(&rig), ControlState::Unauthorized);
        finish(&rig);
    }
}

// --- CR-48 -------------------------------------------------------------------------------------

/// The largest number of starts without the user: ten charged ones, each after ten that the
/// locked phone refused. The actor reaches 110 and stops for good.
#[test]
fn cr_48_a_hostile_phone_gets_110_starts_and_no_more() {
    let mut rig = open();
    rig.is_strict = false;
    let refused = hinted(ErrorKind::DeviceLocked, None);
    for _ in 0..20 {
        plan(&rig, Method::Release, 10, &refused);
        rig.stage().planned.push((Method::Release, Ok(())));
    }
    rig.fault(Fault::Disconnect);
    for _ in 0..8_000 {
        rig.run(500 * MS);
        if control(&rig) == ControlState::Ready {
            rig.fault(Fault::Disconnect);
        } else if rig.has(ClosingCause::DeviceLocked) {
            // It says that it is unlocked, and refuses the next release again.
            rig.fault(Fault::DeviceUnlocked);
        }
    }
    let starts = connects(&rig);
    assert_eq!(starts.len(), 110);
    assert!(starts.windows(6).all(|six| six[5] >= six[0] + 60 * S));
    assert_eq!(control(&rig), ControlState::Failed);
    assert_eq!(stream(&rig), StreamState::Live);
    assert_eq!(receivers(&rig), []);
    assert_eq!(rig.executions(), 0);
    rig.run(HOUR);
    assert_eq!(connects(&rig).len(), 110);
    finish(&rig);
}

/// The stream lives while control goes through everything, and commands of the window are
/// refused and never kept.
#[test]
fn no_command_waits_for_a_reconnect() {
    let mut rig = open();
    plan(
        &rig,
        Method::Connect,
        2,
        &hinted(ErrorKind::Transient, None),
    );
    rig.fault(Fault::Disconnect);
    rig.settle();
    let mut refused = Vec::new();
    while control(&rig) != ControlState::Ready {
        rig.run(50 * MS);
        refused.push(rig.give(None, tap()));
        assert!(rig.refusal(*refused.last().expect("one")).is_some());
    }
    assert!(refused.len() > 20);
    rig.run(S);
    rig.confirm();
    rig.run(10 * MS);
    assert!(rig.is_open());
    assert_eq!(rig.executions(), 0);
    rig.begin(None, motion());
    assert_eq!(rig.executions(), 1);
    assert_eq!(stream(&rig), StreamState::Live);
    finish(&rig);
}
