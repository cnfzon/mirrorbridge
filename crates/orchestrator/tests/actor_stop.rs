//! `UserStop` through the actor (RT-03-10, RT-04-08): whatever runs or hangs, the session is
//! over after at most 2,000 ms of virtual time. That is no promise about the scheduler of an
//! operating system, and a backend that blocks the thread stops the actor.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{ControlCommand, CoordinateMode, Delivery};
use mirrorbridge_control::mock::{Outcome, TraceStep};
use mirrorbridge_orchestrator::{Effect, Refusal, Report, UserEvent, MAX_QUEUED};
use rig::{Mark, Method, Rig, Stuck};
use support::{button, scroll, tap, CENTER, MS, SESSION};

const STUCK: Stuck = Stuck {
    connect: true,
    health: true,
    metrics: true,
    execute: true,
    release: true,
    disconnect: true,
};

fn is_execute(method: Method) -> bool {
    matches!(method, Method::Execute(_))
}

fn long_press(duration_ms: u32) -> ControlCommand {
    ControlCommand::LongPress {
        at: CENTER,
        duration_ms,
    }
}

/// Stops now and returns how long the session went on, in milliseconds.
fn stop(rig: &mut Rig) -> u64 {
    rig.clear();
    let start = rig.now();
    let ends = rig.stage().ends.len();
    rig.user(UserEvent::Stop);
    rig.run(10_000 * MS);
    let end = rig.stage().ends.get(ends).copied();
    let (end, session) = end.expect("the session ended");
    assert_eq!(session, rig.session);
    assert!(
        end - start <= 2_000 * MS,
        "{}\n{}",
        end - start,
        rig.story()
    );
    assert_eq!(rig.stage().ends.len(), ends + 1, "once");
    assert_eq!(rig.executions(), 0, "nothing is sent after the stop");
    let stops = |(_, effect): &&(u64, Effect)| matches!(effect, Effect::StopReceiver { .. });
    assert_eq!(rig.stage().performed.iter().filter(stops).count(), 1);
    // The report that the lost command ended repeats the same request (ADR-0004, point 5).
    let cleanups = rig.cleanups(start);
    let is_one = |list: &[(u64, u32)]| list.iter().all(|(id, _)| *id == list[0].0);
    assert!(is_one(&cleanups), "{cleanups:?}");
    let attempts: Vec<_> = cleanups.iter().map(|(_, attempt)| *attempt).collect();
    assert!(matches!(attempts[..], [] | [1] | [1, 2]), "{attempts:?}");
    assert!(rig.calls(Method::Release) <= 2);
    assert!(rig.calls(Method::Disconnect) <= 1);
    assert_eq!(rig.calls(Method::Connect), 0);
    rig.check();
    rig.check_replay();
    (end - start) / MS
}

/// A session with input, whose backend answers nothing any more.
fn stuck(which: Stuck) -> Rig {
    let rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().stuck = which;
    rig
}

#[test]
fn case_01_during_a_gesture_of_five_seconds() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let id = rig.begin(Some(7), long_press(5_000));
    rig.run(100 * MS);
    let start = rig.now();
    let duration = stop(&mut rig);
    assert!(duration < 10, "a healthy backend: {duration} ms");
    assert_eq!(rig.times(is_execute, Mark::Dropped), [start], "no grace");
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
    assert_eq!(rig.reports(Report::UnknownResult), 1);
    assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 0);
}

#[test]
fn case_02_while_execute_never_returns() {
    let mut rig = stuck(Stuck {
        execute: true,
        ..Stuck::default()
    });
    let id = rig.begin(None, tap());
    assert!(stop(&mut rig) < 10);
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
}

/// The running request is used, and no second one begins. Its 1,000 ms count from the stop.
/// The phone reports the end of the lost command meanwhile, so the same request is tried
/// once more (ADR-0004, point 5).
#[test]
fn case_03_during_a_cleanup() {
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        script.cleanups = [Outcome::Succeed, Outcome::SucceedAfterUs(700 * MS)].into();
    });
    let id = rig.begin(Some(7), long_press(5_000));
    rig.fault(mirrorbridge_control::mock::Fault::DeviceLocked);
    rig.run(300 * MS);
    assert_eq!(rig.times(|m| m == Method::Release, Mark::Called).len(), 2);
    let start = rig.now();
    let duration = stop(&mut rig);
    assert!((400..410).contains(&duration), "{duration}");
    let cleanups = rig.cleanups(start);
    assert_eq!(cleanups, [(2, 1), (2, 2)], "one request, tried again");
    assert_eq!(rig.delivery(id), Some(Delivery::Unknown));
}

#[test]
fn case_04_during_a_disconnect() {
    let mut rig = stuck(Stuck {
        disconnect: true,
        ..Stuck::default()
    });
    rig.fault(mirrorbridge_control::mock::Fault::Disconnect);
    rig.run(100 * MS);
    let duration = stop(&mut rig);
    assert!(duration <= 1_800, "{duration}");
}

#[test]
fn case_05_during_a_read_of_the_state() {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    rig.stage().stuck = Stuck {
        health: true,
        ..Stuck::default()
    };
    rig.start();
    rig.go_live();
    rig.run(100 * MS);
    assert_eq!(rig.times(|m| m == Method::Health, Mark::Called).len(), 1);
    assert!(stop(&mut rig) < 10, "a read makes room at once");
    assert_eq!(rig.times(|m| m == Method::Health, Mark::Dropped).len(), 1);
}

#[test]
fn case_06_during_a_read_of_the_geometry() {
    let mut rig = stuck(Stuck {
        metrics: true,
        ..Stuck::default()
    });
    rig.fault(mirrorbridge_control::mock::Fault::GeometryChanged(None));
    rig.run(100 * MS);
    rig.frame();
    rig.run(300 * MS);
    assert!(!rig.times(|m| m == Method::Metrics, Mark::Called).is_empty());
    assert!(stop(&mut rig) < 10);
}

#[test]
fn case_07_while_a_gesture_waits_for_a_probe() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.run(300 * MS);
    rig.stage().probe_latency = None;
    let id = rig.give(None, tap());
    assert_eq!(rig.outcome(id), None, "it waits for a fresh picture");
    assert!(stop(&mut rig) < 10);
    assert!(rig.refusal(id).is_some());
}

/// The doubt outlives the session (ADR-0004), and the stop does not wait for it.
#[test]
fn case_08_with_an_unknown_command() {
    let mut rig = stuck(Stuck {
        execute: true,
        ..Stuck::default()
    });
    rig.begin(Some(7), button(true));
    rig.run(3_000 * MS);
    let doubt = *rig.state().doubt().expect("a doubt");
    assert!(stop(&mut rig) < 10);
    assert_eq!(rig.state().doubt(), Some(&doubt));
    assert_eq!(rig.calls(Method::Release), 0, "it was released before");
}

#[test]
fn case_09_with_a_full_inbox_and_a_full_queue() {
    let mut rig = stuck(STUCK);
    let running = rig.begin(None, tap());
    let mut waiting = Vec::new();
    for _ in 0..MAX_QUEUED {
        waiting.push(rig.give(None, tap()));
    }
    let mut last = Ok(0);
    while last.is_ok() {
        last = rig.submit(None, tap()); // The actor is not polled.
        waiting.extend(last.ok());
    }
    assert_eq!(last, Err(Refusal::QueueFull));
    assert_eq!(waiting.len(), 2 * MAX_QUEUED);
    let duration = stop(&mut rig);
    assert_eq!(duration, 1_800, "1,000 for the release, 800 for the link");
    assert_eq!(rig.delivery(running), Some(Delivery::Unknown));
    let refused = waiting.iter().all(|id| rig.refusal(*id).is_some());
    assert!(refused, "each of them has its result");
    assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 1);
}

#[test]
fn case_10_again_and_again() {
    let mut rig = stuck(STUCK);
    rig.begin(None, tap());
    let start = rig.now();
    rig.clear();
    for _ in 0..180 {
        rig.user(UserEvent::Stop);
        rig.run(10 * MS);
    }
    rig.run(1_000 * MS);
    let ends = rig.stage().ends.clone();
    assert_eq!(ends, [(start + 1_800 * MS, SESSION)], "no stop extends it");
    assert_eq!(rig.calls(Method::Release), 1);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    rig.check();
    rig.check_replay();
}

#[test]
fn rt_03_10_case_11_the_backend_never_answers() {
    let mut rig = stuck(STUCK);
    rig.begin(None, tap());
    let start = rig.now();
    assert_eq!(stop(&mut rig), 1_800);
    let release = start + 1_000 * MS;
    assert_eq!(rig.times(|m| m == Method::Release, Mark::Called), [start]);
    assert_eq!(
        rig.times(|m| m == Method::Release, Mark::Dropped),
        [release]
    );
    assert_eq!(
        rig.times(|m| m == Method::Disconnect, Mark::Called),
        [release]
    );
    assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 1, "CTL-002, once");
}

#[test]
fn case_12_the_receiver_never_answers() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().receiver_stops = false;
    assert_eq!(stop(&mut rig), 2_000);
    assert_eq!(
        rig.reports(Report::ReleaseUnconfirmed),
        0,
        "it was confirmed"
    );
}

#[test]
fn rt_03_10_case_13_neither_answers() {
    let mut rig = stuck(STUCK);
    rig.stage().receiver_stops = false;
    rig.begin(Some(7), long_press(5_000));
    assert_eq!(stop(&mut rig), 2_000);
    assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 1);
}

#[test]
fn case_14_the_release_answers_late() {
    for (latency, reports) in [(999, 0), (1_001, 1), (5_000, 1)] {
        let mut rig = Rig::active(CoordinateMode::Both, |script| {
            script.cleanups = [Outcome::Succeed, Outcome::SucceedAfterUs(latency * MS)].into();
        });
        rig.begin(None, tap());
        let duration = stop(&mut rig);
        assert!(
            (latency.min(1_000)..1_010).contains(&duration),
            "{duration}"
        );
        assert_eq!(rig.reports(Report::ReleaseUnconfirmed), reports);
    }
}

#[test]
fn case_15_the_disconnect_answers_late() {
    for latency in [799, 801, 5_000] {
        let mut rig = Rig::active(CoordinateMode::Both, |script| {
            script.disconnects = [Outcome::SucceedAfterUs(latency * MS)].into();
        });
        rig.begin(None, tap());
        let duration = stop(&mut rig);
        assert!((latency.min(800)..810).contains(&duration), "{duration}");
        assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 0);
    }
}

/// A start is refused while the old session ends (P10-02), so there is one connection at a
/// time. Right after the end, the next session works, and nothing of the old one reaches it.
#[test]
fn case_16_with_a_new_start_during_the_end() {
    let mut rig = stuck(Stuck {
        release: true,
        disconnect: true,
        ..Stuck::default()
    });
    rig.begin(Some(7), button(true));
    let start = rig.now();
    rig.clear();
    rig.user(UserEvent::Stop);
    rig.run(500 * MS);
    rig.session = SESSION + 1;
    rig.start();
    rig.run(1_000 * MS);
    assert_eq!(rig.calls(Method::Connect), 0, "one connection at a time");
    let state = rig.state();
    assert_eq!(state.snapshot().expect("a session").session_id, SESSION);
    rig.stage().stuck = Stuck::default();
    rig.run(1_000 * MS);
    let ends = rig.stage().ends.clone();
    assert_eq!(ends, [(start + 1_800 * MS, SESSION)]);
    assert!(!rig.is_live());
    rig.start();
    rig.go_live();
    rig.run(1_000 * MS);
    let view = rig.state().snapshot().expect("a session");
    assert_eq!(view.session_id, SESSION + 1);
    assert_eq!(rig.calls(Method::Connect), 1);
    assert!(rig.state().doubt().is_some(), "the doubt is older than it");
    assert!(!rig.is_open());
    assert_eq!(rig.executions(), 0, "nothing of the old session is sent");
    rig.check();
    rig.check_replay();
}

/// A stop is the only event that ends everything, so it also closes a link whose release is
/// already confirmed.
#[test]
fn a_stop_without_any_input_only_closes_the_link() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let id = rig.begin(None, scroll(Some(CENTER)));
    rig.run(100 * MS);
    assert!(rig.delivery(id).is_some_and(|d| d != Delivery::Unknown));
    assert!(stop(&mut rig) < 10);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    let steps = rig.steps();
    let ran = steps.iter().filter(|s| **s == TraceStep::RemoteExecuted);
    assert_eq!(ran.count(), 1);
}

/// Nobody is left who could send a stop, so the end of the last sender counts as one.
#[test]
fn the_actor_returns_after_the_last_sender_is_gone() {
    let mut rig = stuck(STUCK);
    rig.begin(None, tap());
    let start = rig.now();
    let (unused, _inbox) = mirrorbridge_orchestrator::inbox();
    drop(std::mem::replace(&mut rig.outbox, unused));
    rig.stage().outbox = None;
    rig.run(5_000 * MS);
    let ended = rig.ended.as_ref().expect("the actor returned");
    assert!(ended.doubt().is_some(), "and it hands the doubt on");
    let (end, _) = rig.stage().ends[0];
    assert!(end - start <= 2_000 * MS);
    rig.check();
}
