//! P1B2-P08-02: a failed release, a lost heartbeat and `Disconnected` together, level 1.
//! The reducer gets every order, also those that no actor can produce. `actor_three_failures.rs`
//! has the levels 2 and 3 with a real loss of the heartbeat, and neither file replaces the other.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlState, CoordinateMode, ErrorKind, RecoveryReason,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{ClosingCause, ControlEvent, Effect, Event, Subsystem, UiEvent};
use support::{dpi, Sim, MS};

const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];
/// 0: the release fails. 1: the third check fails. 2: the link is gone.
const ORDERS: [[u8; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

fn requested(sim: &Sim) -> Vec<u64> {
    let checks = sim.log.iter().filter_map(|(_, effect)| match effect {
        Effect::ReadState { request_id, .. } => Some(*request_id),
        _ => None,
    });
    checks.collect()
}

fn next_check(sim: &mut Sim) -> u64 {
    let before = requested(sim).len();
    while requested(sim).len() == before {
        sim.run(MS);
    }
    requested(sim)[before]
}

/// Two checks have failed, the third one runs, and so does a release. With a doubt, the release
/// belongs to a command whose result is unknown.
fn before_the_failures(mode: CoordinateMode, in_doubt: bool) -> (Sim, [Event; 3]) {
    let mut sim = Sim::active(mode);
    sim.auto.read_state = false;
    let failed = |id, began_us| ControlEvent::StateRead {
        request_id: id,
        began_us,
        result: Err(ErrorKind::Timeout.into()),
    };
    for _ in 0..2 {
        let id = next_check(&mut sim);
        let now = sim.now;
        sim.control(failed(id, now));
    }
    let third = next_check(&mut sim);
    sim.auto.release = false;
    sim.clear();
    if in_doubt {
        sim.lose_a_command();
    } else {
        sim.ui(UiEvent::DpiChanged(dpi(144)));
    }
    assert_eq!(sim.state.doubt().is_some(), in_doubt);
    assert_eq!(sim.state.failed_checks(), Some(2));
    let (epoch, cleanup_id, attempt) = sim.release();
    let (sender, mut channel) = backend_events(sim.session, epoch);
    sender.send(BackendEventKind::Disconnected, sim.now);
    let signals = [
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us: sim.now,
            result: Err(ErrorKind::Timeout.into()),
        },
        failed(third, sim.now),
        ControlEvent::Observed(Box::new(channel.read())),
    ];
    let signals = signals.map(|event| Event::Control {
        session_id: sim.session,
        control_epoch: epoch,
        event,
    });
    (sim, signals)
}

fn count(sim: &Sim, matches: impl Fn(&Effect) -> bool) -> usize {
    sim.log.iter().filter(|(_, e)| matches(e)).count()
}

/// One failure has planned the attempt. Another signal of the old connection comes 1 us before
/// its start, or at the same time. There is still one start, at the same time.
#[test]
fn p1b2_p08_02_a_signal_just_before_the_start() {
    let connect = |e: &Effect| matches!(e, Effect::Connect { .. });
    for mode in MODES {
        for (first, second) in [(2, 0), (2, 1), (0, 2), (0, 1), (1, 0), (1, 2)] {
            for early_us in [1, 0] {
                let context = format!("{mode:?} {first} {second} {early_us}");
                let (mut sim, signals) = before_the_failures(mode, false);
                sim.clear();
                sim.auto.connect = false;
                sim.send(signals[first].clone());
                if first == 1 {
                    // The third failed check leaves a last release, which is over at once.
                    sim.send(signals[if second == 0 { 2 } else { 0 }].clone());
                }
                let status = sim.state.retry_status(Subsystem::Control);
                let planned = status.and_then(|status| status.next_start_us);
                let planned = planned.expect("a schedule");
                sim.wait(planned - early_us - 1 - sim.now);
                assert_eq!(count(&sim, connect), 0, "{context}");
                sim.now += 1;
                sim.send(signals[second].clone());
                if early_us > 0 {
                    assert_eq!(count(&sim, connect), 0, "{context}");
                }
                sim.wait(early_us);
                assert_eq!(count(&sim, connect), 1, "{context}");
                assert_eq!(sim.now, planned, "{context}");
                sim.wait(4 * 1_000 * MS);
                assert_eq!(count(&sim, connect), 1, "{context}");
                let status = sim.state.retry_status(Subsystem::Control);
                assert_eq!(status.expect("a session").automatic_starts, 1);
            }
        }
    }
}

/// Level 1. Every order, in one transition or in three, each signal once or twice, with and
/// without a doubt from before.
#[test]
fn p1b2_p08_02_every_order_leads_to_one_connection() {
    let variants = MODES
        .into_iter()
        .flat_map(|mode| ORDERS.map(|order| (mode, order)))
        .flat_map(|(mode, order)| [false, true].map(|in_doubt| (mode, order, in_doubt)))
        .flat_map(|(mode, order, in_doubt)| {
            [(false, 1), (false, 2), (true, 1), (true, 2)]
                .map(|(in_one_batch, times)| (mode, order, in_doubt, in_one_batch, times))
        });
    for (mode, order, in_doubt, in_one_batch, times) in variants {
        let context = format!("{mode:?} {order:?} doubt {in_doubt} {in_one_batch} {times}");
        let (mut sim, signals) = before_the_failures(mode, in_doubt);
        let (sequence, old) = (sim.sequence, sim.control_epoch());
        let stream = (sim.view().presentation, sim.stream_epoch());
        let stream_budget = sim.state.retry_status(Subsystem::Stream);
        let doubt = sim.state.doubt().cloned();
        sim.clear();
        sim.auto.connect = false;
        let mut story = Vec::new();
        for signal in order {
            for _ in 0..times {
                story.push(signals[usize::from(signal)].clone());
            }
        }
        let mut needed = Vec::new();
        if in_one_batch {
            sim.send_batch(story);
            needed.extend(sim.state.needed_attempt(Subsystem::Control));
        } else {
            for event in story {
                sim.send(event);
                needed.extend(sim.state.needed_attempt(Subsystem::Control));
                sim.now += 1;
            }
        }
        needed.dedup();
        assert_eq!(needed.len(), 1, "{context}: {needed:?}");
        let status = sim.state.retry_status(Subsystem::Control);
        let status = status.expect("a session");
        assert_eq!((status.automatic_starts, status.used_attempts), (0, 0));
        let planned = status.next_start_us.expect("a schedule");
        assert_eq!(sim.view().control.state, ControlState::Recovering);
        assert!(sim.has(ClosingCause::ReleasePending), "{context}");

        // The start comes at its time and once.
        let connect = |e: &Effect| matches!(e, Effect::Connect { .. });
        sim.wait(planned - 1 - sim.now);
        assert_eq!(count(&sim, connect), 0, "{context}");
        sim.wait(1);
        assert_eq!(count(&sim, connect), 1, "{context}");
        assert!(sim.control_epoch() > old, "{context}");
        let status = sim.state.retry_status(Subsystem::Control);
        assert_eq!(status.expect("a session").automatic_starts, 1);

        // Whatever still arrives from the old connection changes nothing.
        let before = sim.state.clone();
        for signal in &signals {
            sim.send(signal.clone());
        }
        sim.send_batch(signals.to_vec());
        assert!(before.same_core(&sim.state), "{context}: stale");

        // The new connection releases before it asks anything.
        sim.auto = support::Auto::ALL;
        sim.auto.release = false;
        sim.clear();
        sim.connected();
        sim.run(100 * MS);
        assert_eq!(sim.releases(), 1, "{context}");
        assert_eq!(
            requested(&sim).len(),
            0,
            "{context}: the release goes first"
        );
        assert!(sim.has(ClosingCause::ReleasePending), "{context}");
        assert_ne!(sim.view().control.state, ControlState::Ready, "{context}");
        let (epoch, id, attempt) = sim.release();
        sim.auto.release = true;
        sim.finish_cleanup(epoch, id, attempt, Ok(()));
        sim.run(500 * MS);
        assert_eq!(count(&sim, connect), 0, "{context}: no second one");
        assert!(!sim.has(ClosingCause::ReleasePending), "{context}");
        let status = sim.state.retry_status(Subsystem::Control);
        let status = status.expect("a session");
        assert_eq!((status.automatic_starts, status.used_attempts), (1, 1));
        assert_eq!(sim.state.doubt(), doubt.as_ref(), "{context}");
        if in_doubt {
            // Path B. Nothing but S6 or the user ends the doubt.
            assert!(!sim.is_open(), "{context}");
            assert_eq!(sim.view().control.state, ControlState::Recovering);
            let reason = sim.view().control.recovery;
            assert_eq!(reason, Some(RecoveryReason::UnknownOperation));
        } else {
            // Path A.
            assert_eq!(sim.view().control.state, ControlState::Ready, "{context}");
            assert!(sim.is_open(), "{context}: {:?}", sim.causes());
        }
        assert_eq!(sim.sequence, sequence, "{context}: nothing is sent again");
        let is_dispatch = |e: &Effect| matches!(e, Effect::Dispatch(_));
        assert_eq!(count(&sim, is_dispatch), 0, "{context}");
        let before = sim.state.clone();
        for signal in &signals {
            sim.send(signal.clone());
        }
        assert!(before.same_core(&sim.state), "{context}: stale after all");
        assert_eq!((sim.view().presentation, sim.stream_epoch()), stream);
        assert_eq!(sim.state.retry_status(Subsystem::Stream), stream_budget);
    }
}
