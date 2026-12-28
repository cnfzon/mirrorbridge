//! How much one poll of the actor can do, whatever happens around it.
//!
//! The actor shares its thread. If one poll could go on for ever, the window and every other
//! task of that executor would stop. So a poll takes at most 8 turns, and then the actor wakes
//! itself and returns. Every test here tries to keep it busy without a pause.

#[path = "support/rig.rs"]
mod rig;
mod support;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use mirrorbridge_contracts::CoordinateMode;
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    Event, PipelineHealth, StreamEvent, UiEvent, UserEvent, MAX_QUEUED,
};
use rig::{Mark, Method, Point, Rig, Shared};
use support::{capabilities, dpi, key, motion, tap, MS, SESSION};

/// Turns of the actor in one poll.
const MOST_TURNS: usize = 8;
/// Calls of the backend that can begin between two turns: one for each of the six places,
/// the disconnect that a broken attempt leaves behind, and a read that begins again.
const MOST_CALLS_PER_TURN: usize = 6 + 2;
/// After so many rounds, a test ends its own attack. Otherwise a failure would never return.
const ROUNDS: u32 = 1_000;

/// The most that one poll did.
#[derive(Debug, Clone, Copy, Default)]
struct Load {
    turns: usize,
    /// How often a call of the backend was polled.
    call_polls: usize,
    calls: usize,
    /// How many polls it took until the actor slept.
    polls: u32,
}

/// Input is open, and every call of the backend returns in its first poll.
fn instant() -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |script| script.latency_us = 0);
    rig.frame();
    rig.run(20 * MS);
    rig.clear();
    rig
}

/// Calls the attack at every place that the actor passes, until it was successful so often.
fn attack(
    rig: &Rig,
    mut act: impl FnMut(Point, &Shared, u32) -> bool + Send + 'static,
) -> Arc<AtomicU32> {
    let rounds = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&rounds);
    rig.stage().hook = Some(Box::new(move |point, shared| {
        let round = count.load(Ordering::SeqCst);
        if round < ROUNDS && act(point, shared, round) {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }));
    rounds
}

/// Polls by hand as long as somebody wakes the actor. A second task of the same executor
/// gets its turn after every poll, so `polls` is also how often that one ran.
fn drain(rig: &mut Rig) -> Load {
    let mut load = Load::default();
    let count = |rig: &Rig| {
        let stage = rig.stage();
        let calls = stage.calls.iter();
        let calls = calls.filter(|(.., mark)| *mark == Mark::Called).count();
        (stage.turns.len(), stage.call_polls, calls)
    };
    for polls in 1..20_000 {
        let before = count(rig);
        rig.poll_once();
        let after = count(rig);
        load.turns = load.turns.max(after.0 - before.0);
        load.call_polls = load.call_polls.max(after.1 - before.1);
        load.calls = load.calls.max(after.2 - before.2);
        load.polls = polls;
        if rig.take_wakes() == 0 {
            return load;
        }
    }
    panic!("the actor never sleeps");
}

/// The bound that `docs/phase-1b3-s3-design.md` derives, and that everything ends well.
fn assert_bounded(mut rig: Rig, rounds: &AtomicU32, load: Load, name: &str) {
    println!("{name}: {load:?}");
    assert_eq!(
        rounds.load(Ordering::SeqCst),
        ROUNDS,
        "{name}: a weak attack"
    );
    assert!(load.turns <= MOST_TURNS, "{name}: {load:?}");
    let calls = (MOST_TURNS + 1) * MOST_CALLS_PER_TURN;
    assert!(load.calls <= calls, "{name}: {load:?}");
    assert!(
        load.call_polls <= 2 * (MOST_TURNS + calls),
        "{name}: {load:?}"
    );
    assert!(
        load.polls as usize * MOST_TURNS >= ROUNDS as usize / 4,
        "{name}"
    );
    // Nothing was lost: whoever finds something now has missed a wakeup.
    rig.stage().hook = None;
    rig.is_strict = true;
    rig.settle();
    rig.run(3_000 * MS);
    rig.check();
    rig.check_replay();
}

fn change_capabilities(shared: &Shared) {
    let phone = shared.lock().expect("no panic").phones[0].clone();
    let new = Box::new(capabilities(CoordinateMode::Both));
    phone.inject(Fault::CapabilitiesChanged(new));
}

fn send(shared: &Shared, event: Event) {
    let outbox = shared.lock().expect("no panic").outbox.clone();
    let _ = outbox.expect("a sender").send(event);
}

fn stream(shared: &Shared, stream_epoch: u64, event: StreamEvent) {
    send(
        shared,
        Event::Stream {
            session_id: SESSION,
            stream_epoch,
            event,
        },
    );
}

fn change_dpi(shared: &Shared, round: u32) {
    let event = UiEvent::DpiChanged(dpi(if round.is_multiple_of(2) { 144 } else { 96 }));
    send(
        shared,
        Event::Ui {
            session_id: SESSION,
            event,
        },
    );
}

/// A backend that reports a change whenever its state is read. Every read returns at once,
/// and the change makes the next one necessary. Before the fix, one poll took every round.
#[test]
fn a_read_that_asks_for_the_next_read_does_not_hold_the_thread() {
    let mut rig = instant();
    let rounds = attack(&rig, |point, shared, _| {
        let reads = point == Point::Called(Method::Health);
        reads.then(|| change_capabilities(shared)).is_some()
    });
    let new = Box::new(capabilities(CoordinateMode::Both));
    rig.fault(Fault::CapabilitiesChanged(new));
    let load = drain(&mut rig);
    assert_bounded(rig, &rounds, load, "state reads");
}

/// The same with the geometry.
#[test]
fn a_geometry_that_changes_with_every_read_does_not_hold_the_thread() {
    let mut rig = instant();
    let (clock, mut frame) = (rig.clock.clone(), rig.next_frame());
    let rounds = attack(&rig, move |point, shared, _| {
        if point == Point::Transitioned {
            // A read needs a picture that is younger than the change, and a pause after it.
            clock.advance_by(51 * MS);
            frame.frame_id += 1;
            frame.received_us = mirrorbridge_contracts::Clock::now_us(&clock);
            stream(shared, 1, StreamEvent::FramePresented(frame));
        }
        let reads = point == Point::Called(Method::Metrics);
        if reads {
            let phone = shared.lock().expect("no panic").phones[0].clone();
            phone.inject(Fault::GeometryChanged(Some(support::portrait())));
        }
        reads
    });
    rig.fault(Fault::GeometryChanged(Some(support::portrait())));
    let load = drain(&mut rig);
    assert_bounded(rig, &rounds, load, "geometry reads");
}

/// The computer is so slow that the next command may go in every turn. Each of them ends at
/// once, and the user is faster than the actor.
#[test]
fn commands_that_end_at_once_do_not_hold_the_thread() {
    let mut rig = instant();
    let clock = rig.clock.clone();
    let mut input_id = 0;
    let rounds = attack(&rig, move |point, shared, _| {
        if point != Point::Transitioned {
            return false;
        }
        clock.advance_by(9 * MS);
        let (mut envelope, outbox) = {
            let stage = shared.lock().expect("no panic");
            let state = &stage.state;
            let envelope = mirrorbridge_contracts::CommandEnvelope {
                session_id: SESSION,
                control_epoch: 1,
                geometry_epoch: state.geometry_epoch().expect("a session"),
                capability_revision: 1,
                sequence: 0,
                gesture_id: None,
                created_us: 0,
                deadline_us: u64::MAX,
                command: motion(),
            };
            (envelope, stage.outbox.clone().expect("a sender"))
        };
        envelope.created_us = mirrorbridge_contracts::Clock::now_us(&clock);
        input_id += 1;
        let _ = outbox.send(Event::Command {
            stream_epoch: 1,
            input_id,
            envelope: Box::new(envelope),
        });
        true
    });
    rig.ui(UiEvent::DpiChanged(dpi(96)));
    let load = drain(&mut rig);
    assert!(rig.executions() > 400, "{}", rig.executions());
    rig.input_id = 10_000;
    assert_bounded(rig, &rounds, load, "commands");
}

/// Something new in every turn: an effect for the window, events of an old stream, the end
/// of the session again and again, and all of them together.
#[test]
fn news_in_every_turn_do_not_hold_the_thread() {
    for kind in 0..5 {
        let mut rig = instant();
        rig.submit(None, tap()).expect("room");
        let rounds = attack(&rig, move |point, shared, round| {
            if point != Point::Transitioned {
                return false;
            }
            if kind == 0 || kind == 4 {
                change_dpi(shared, round);
            }
            if kind == 1 || kind == 4 {
                stream(shared, 0, StreamEvent::FramesMissing);
                let health = PipelineHealth::Healthy;
                stream(shared, 1, StreamEvent::PipelineChanged(health));
            }
            if kind == 2 || (kind == 4 && round > 500) {
                send(
                    shared,
                    Event::User {
                        session_id: SESSION,
                        event: UserEvent::Stop,
                    },
                );
                change_dpi(shared, round);
            }
            if kind == 3 {
                change_capabilities(shared);
            }
            // After the end, nobody listens to the session. The process goes on.
            send(shared, Event::VersionsChanged(None));
            let versions = support::VERSIONS;
            send(shared, Event::VersionsChanged(Some(versions)));
            true
        });
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        let load = drain(&mut rig);
        assert_bounded(rig, &rounds, load, &format!("news {kind}"));
    }
}

/// The queue of the state and the inbox are full, everything returns at once, and more
/// arrives in every turn.
#[test]
fn a_full_inbox_and_a_full_queue_do_not_hold_the_thread() {
    let mut rig = instant();
    for _ in 0..2 {
        // Keys are not merged. The first round fills the queue, and the second one the inbox.
        for index in 0..MAX_QUEUED {
            let _ = rig.submit(None, key(index % 2 == 0));
        }
        rig.poll_once();
    }
    for _ in 0..MAX_QUEUED {
        let _ = rig.submit(None, tap());
    }
    let rounds = attack(&rig, |point, shared, round| {
        if point == Point::Transitioned {
            change_dpi(shared, round);
            stream(shared, 1, StreamEvent::FramesMissing);
            change_capabilities(shared);
        }
        point == Point::Transitioned
    });
    let load = drain(&mut rig);
    let results = rig.stage().results.len();
    assert!(results > MAX_QUEUED, "{results}");
    assert_bounded(rig, &rounds, load, "full");
}
