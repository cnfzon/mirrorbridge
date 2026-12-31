//! How long news may hold back a command that the reducer has decided to send
//! (ADR-0004, point 2, and CR-17).
//!
//! The rule of `MAX_LOOKS`: before `execute`, the actor looks for news. If there is some, it
//! takes a turn first, at most four times. If the fifth look still finds some, the command
//! is `NotSent`. No turn moves the deadline, and nothing sends the command again.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{Clock, CommandEnvelope, CoordinateMode, Delivery, ErrorKind};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Event, OtherTraffic, Refusal, StreamEvent, UiEvent, UserEvent,
};
use rig::{Method, Point, Rig, Shared};
use support::{button, dpi, key, motion, other_target, tap, E1_ON_REQUEST, MS, SESSION};

/// So often the actor lets news go first.
const MOST_DEFERRALS: usize = 4;

/// What a run did with the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Record {
    /// Looks at the inbox and the channel with the command in hand.
    looks: usize,
    /// Turns that the actor took before it decided.
    deferred: usize,
    executions: usize,
    delivery: Option<Delivery>,
    /// Why the actor kept the command.
    withheld: Option<Refusal>,
}

/// The stage, while a hook runs.
fn enter(shared: &Shared) -> std::sync::MutexGuard<'_, rig::Stage> {
    shared.lock().expect("no panic")
}

fn open() -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.frame();
    rig.run(1);
    rig.clear();
    rig
}

fn send(shared: &Shared, event: Event) {
    let outbox = enter(shared).outbox.clone();
    outbox.expect("a sender").send(event).expect("room");
}

fn stream(shared: &Shared, event: StreamEvent) {
    send(
        shared,
        Event::Stream {
            session_id: SESSION,
            stream_epoch: 1,
            event,
        },
    );
}

fn change_dpi(shared: &Shared, value: u32) {
    send(
        shared,
        Event::Ui {
            session_id: SESSION,
            event: UiEvent::DpiChanged(dpi(value)),
        },
    );
}

/// Submits a tap. The rest is in [`watch`].
fn tap_with(rig: &mut Rig, act: impl FnMut(usize, &Shared) + Send + 'static) -> (u64, Record) {
    let id = rig.submit(None, tap()).expect("room");
    let record = watch(rig, id, act);
    (id, record)
}

/// Lets the actor take the command, and calls `act` with the number of the turn, from 0 on, before the actor
/// looks for the first time and again after every turn. Turn 0 decides to send it.
fn watch(rig: &mut Rig, id: u64, mut act: impl FnMut(usize, &Shared) + Send + 'static) -> Record {
    let decided = std::sync::Arc::new(std::sync::Mutex::new(None));
    let result = std::sync::Arc::clone(&decided);
    let before = rig.executions();
    let mut turns = 0;
    rig.stage().hook = Some(Box::new(move |point, shared| {
        let is_over = !enter(shared).withheld.is_empty();
        if is_over || matches!(point, Point::Called(Method::Execute(_))) {
            let mut decided = decided.lock().expect("no panic");
            decided.get_or_insert(turns);
        }
        if point == Point::Transitioned {
            let hears_the_end = {
                let stage = enter(shared);
                let (_, events) = stage.batches.last().expect("a turn");
                events.iter().any(is_end)
            };
            if hears_the_end {
                // The reducer itself took the command back one turn before, without a look.
                decided.lock().expect("no panic").get_or_insert(turns - 1);
            }
            act(turns, shared);
            turns += 1;
        }
    }));
    rig.settle();
    rig.run(400 * MS);
    rig.stage().hook = None;
    let looks = result.lock().expect("no panic").expect("a decision");
    let record = Record {
        looks,
        deferred: looks.saturating_sub(1),
        executions: rig.executions() - before,
        delivery: rig.delivery(id),
        withheld: rig.withheld(id),
    };
    rig.check();
    rig.check_replay();
    record
}

fn is_end(event: &Event) -> bool {
    matches!(
        event,
        Event::Control {
            event: ControlEvent::CommandFinished { .. },
            ..
        }
    )
}

/// Something that arrives.
type Source = (&'static str, fn(usize, &Shared));

/// News that change nothing about the command. The actor cannot know that before it has
/// taken them.
fn harmless() -> Vec<Source> {
    vec![
        ("window", |_, shared| change_dpi(shared, 96)), // It is 96 already.
        ("lost frame", |_, shared| {
            stream(shared, StreamEvent::GeometryRevised { revision: 0 })
        }),
        ("periodic message", |_, shared| {
            let received_us = 1; // Old, so it changes nothing.
            stream(shared, StreamEvent::PeriodicMessage { received_us });
        }),
        ("notice of the backend", |_, shared| {
            let phone = enter(shared).phones[0].clone();
            phone.inject(Fault::Notices {
                count: 1,
                diagnostic_code: "test",
            });
        }),
    ]
}

/// What the inbox does not even pass on is no news either.
#[test]
fn traffic_without_a_meaning_does_not_hold_a_command_back() {
    let mut rig = open();
    let (_, record) = tap_with(&mut rig, |turn, shared| {
        if turn < 1_000 {
            stream(shared, StreamEvent::Other(OtherTraffic::KeepAlive));
        }
    });
    assert_eq!((record.looks, record.withheld), (1, None));
    assert_eq!(record.executions, 1);
}

/// The cases of the review: no news, one to four times news and then none, and five times
/// news or more.
#[test]
fn the_fifth_look_decides() {
    for (name, arrive) in harmless() {
        for noisy in 0..=8_usize {
            let mut rig = open();
            let (id, record) = tap_with(&mut rig, move |turn, shared| {
                if turn < noisy {
                    arrive(turn, shared);
                }
            });
            let deferred = noisy.min(MOST_DEFERRALS);
            let is_sent = noisy <= MOST_DEFERRALS;
            let (delivery, withheld) = if is_sent {
                (Delivery::BackendAcknowledged, None)
            } else {
                (Delivery::NotSent, Some(Refusal::Unsettled))
            };
            println!("{name}, {noisy} times news: {record:?}");
            let expected = Record {
                looks: deferred + 1,
                deferred,
                executions: usize::from(is_sent),
                delivery: Some(delivery),
                withheld,
            };
            assert_eq!(record, expected, "{name}, {noisy} times news");
            assert!(rig.identity(id).is_some(), "the reducer did dispatch it");
        }
    }
}

/// A user who moves the mouse as fast as possible does not hold back what waits: more
/// commands are not news, because none of them can start before this one.
#[test]
fn more_commands_do_not_hold_a_command_back() {
    let mut rig = open();
    let mut next_id = 1_000;
    let clock = rig.clock.clone();
    let (_, record) = tap_with(&mut rig, move |turn, shared| {
        if turn >= 1_000 {
            return;
        }
        for _ in 0..8 {
            next_id += 1;
            let geometry_epoch = enter(shared).state.geometry_epoch();
            let envelope = CommandEnvelope {
                session_id: SESSION,
                control_epoch: 1,
                geometry_epoch: geometry_epoch.expect("a session"),
                capability_revision: 1,
                sequence: 0,
                gesture_id: None,
                created_us: clock.now_us(),
                deadline_us: u64::MAX,
                command: motion(),
            };
            let outbox = enter(shared).outbox.clone();
            let _ = outbox.expect("a sender").send(Event::Command {
                stream_epoch: 1,
                input_id: next_id,
                envelope: Box::new(envelope),
            });
        }
    });
    assert_eq!((record.looks, record.withheld), (1, None));
    assert_eq!(record.delivery, Some(Delivery::BackendAcknowledged));
}

/// The deadline runs on while the actor takes news. The command has 10 ms, so nothing else
/// is too old then.
#[test]
fn waiting_does_not_move_the_deadline() {
    for turn_of_deadline in 0..=MOST_DEFERRALS {
        for early_us in [0, 1] {
            let mut rig = open();
            let mut envelope = rig.envelope(None, tap());
            let deadline_us = rig.now() + 10 * MS;
            envelope.deadline_us = deadline_us;
            rig.input_id += 1;
            let id = rig.input_id;
            rig.send(Event::Command {
                stream_epoch: 1,
                input_id: id,
                envelope: Box::new(envelope),
            });
            let clock = rig.clock.clone();
            let record = watch(&mut rig, id, move |turn, shared| {
                if turn < MOST_DEFERRALS {
                    change_dpi(shared, 96);
                }
                if turn == turn_of_deadline {
                    clock.advance_by(deadline_us - early_us - clock.now_us());
                }
            });
            println!("turn {turn_of_deadline}, {early_us} us before the deadline: {record:?}");
            assert_eq!(record.executions, early_us as usize);
            if early_us == 0 {
                assert_eq!(record.delivery, Some(Delivery::NotSent));
                let refusal = Refusal::Rejected(ErrorKind::Timeout);
                assert_eq!(record.withheld, Some(refusal));
                assert!(record.deferred <= turn_of_deadline + 1, "{record:?}");
            }
        }
    }
}

/// The phone is locked, or the user stops, while the actor takes news. Both count in the
/// next turn, whatever the number of the look is.
#[test]
fn a_lock_and_a_stop_behind_news_count() {
    for stops in [false, true] {
        for hits_after in 0..=MOST_DEFERRALS {
            let mut rig = open();
            let (id, record) = tap_with(&mut rig, move |turn, shared| {
                if turn < hits_after {
                    change_dpi(shared, 96);
                } else if turn == hits_after && stops {
                    send(
                        shared,
                        Event::User {
                            session_id: SESSION,
                            event: UserEvent::Stop,
                        },
                    );
                } else if turn == hits_after {
                    let phone = enter(shared).phones[0].clone();
                    phone.inject(Fault::DeviceLocked);
                }
            });
            let name = if stops { "stop" } else { "lock" };
            println!("{name} at look {}: {record:?}", hits_after + 1);
            assert_eq!(record.executions, 0, "{name} {hits_after}");
            assert_eq!(record.delivery, Some(Delivery::NotSent));
            if hits_after < MOST_DEFERRALS {
                // The reducer closed input and took the command back itself.
                assert_eq!(record.withheld, None, "{name} {hits_after}");
                assert_eq!(record.looks, hits_after + 1, "{name}");
            } else {
                // The fifth look finds it and does not know what it is.
                assert_eq!(record.withheld, Some(Refusal::Unsettled));
            }
            if stops {
                assert!(!rig.is_live(), "{name} {hits_after}");
            } else {
                assert!(rig.has(ClosingCause::DeviceLocked), "{name} {hits_after}");
            }
            assert!(rig.identity(id).is_some());
        }
    }
}

/// The user stops or chooses another phone after the decision to send the command. The command
/// is over in the same moment. It waits neither for the release nor for the end of the link,
/// and the next backend never sees it.
#[test]
fn a_stop_and_another_target_take_the_command_back_at_once() {
    for event in [UserEvent::Stop, UserEvent::SelectControl(other_target())] {
        let mut rig = open();
        rig.stage().stuck.release = true;
        let id = rig.submit(None, tap()).expect("room");
        let mut is_sent = false;
        rig.stage().hook = Some(Box::new(move |point, shared| {
            if point == Point::Transitioned && !is_sent {
                is_sent = true;
                let session_id = SESSION;
                send(shared, Event::User { session_id, event });
            }
        }));
        let start = rig.now();
        rig.settle();
        rig.stage().hook = None;
        assert_eq!(rig.now(), start);
        assert!(rig.identity(id).is_some(), "{event:?}: it was dispatched");
        assert_eq!(rig.delivery(id), Some(Delivery::NotSent), "{event:?}");
        assert_eq!(rig.withheld(id), None, "{event:?}: the state knew it first");
        rig.stage().stuck.release = false;
        rig.run(3_000 * MS);
        if event != UserEvent::Stop {
            rig.confirm();
            rig.frame();
            rig.run(1_000 * MS);
            // The old backend never released what may have been pressed (ADR-0012).
            assert!(!rig.is_open() && rig.has(ClosingCause::ReleasePending));
            rig.confirm_recovery();
            rig.run(1_000 * MS);
            assert!(rig.is_open(), "{:?}", rig.state().closing_causes());
        }
        assert_eq!(rig.executions(), 0, "{event:?}");
        assert_eq!(rig.delivery(id), Some(Delivery::NotSent), "{event:?}");
        rig.check();
        rig.check_replay();
    }
}

/// News that never end cost a command four turns, and not one more.
#[test]
fn endless_news_do_not_keep_a_command_for_ever() {
    const ROUNDS: usize = 500;
    let mut rig = open();
    let before = rig.stage().batches.len();
    let (_, record) = tap_with(&mut rig, |turn, shared| {
        if turn < ROUNDS {
            change_dpi(shared, 96);
        }
    });
    assert_eq!((record.looks, record.deferred), (5, 4));
    assert_eq!(record.withheld, Some(Refusal::Unsettled));
    let (turns, heard) = {
        let stage = rig.stage();
        let mut batches = stage.batches.iter().skip(before);
        let heard = batches.position(|(_, events)| events.iter().any(is_end));
        (stage.turns.len(), heard)
    };
    // The news go on, and the result of the command did not wait for their end.
    assert!(turns >= ROUNDS, "{turns}");
    assert_eq!(heard, Some(5), "the turn right after the fifth look");
}

/// Refused at the fifth look means over: nobody sends the command again, and its input
/// cannot come back. What the user does next is a new command.
#[test]
fn a_command_that_was_kept_never_comes_back() {
    let mut rig = open();
    let news = |turn: usize, shared: &Shared| {
        if turn <= MOST_DEFERRALS {
            change_dpi(shared, 96);
        }
    };
    let old = rig.envelope(None, tap());
    let (id, record) = tap_with(&mut rig, news);
    assert_eq!(record.withheld, Some(Refusal::Unsettled));
    let sequence = rig.identity(id).expect("it was dispatched").sequence;
    // The same input arrives again, with another command behind it.
    rig.send(Event::Command {
        stream_epoch: 1,
        input_id: id,
        envelope: Box::new(old),
    });
    rig.run(1_000 * MS);
    assert_eq!(rig.executions(), 0, "nobody sends it again");
    rig.outcome(id); // Checks that the input has one result.
    let new = rig.begin(None, tap());
    rig.run(100 * MS);
    assert_eq!(rig.executions(), 1);
    assert_eq!(rig.delivery(new), Some(Delivery::BackendAcknowledged));
    assert!(rig.identity(new).expect("sent").sequence > sequence);
    rig.check();
    rig.check_replay();
}

/// The end of a press is refused at the fifth look. The phone still holds the button, so
/// the actor releases it without the user.
#[test]
fn a_kept_end_of_a_press_is_released() {
    let presses = [
        (Some(7), button(true), button(false)),
        (None, key(true), key(false)),
    ];
    for (gesture_id, down, up) in presses {
        let mut rig = open();
        rig.begin(gesture_id, down);
        rig.run(20 * MS);
        rig.frame();
        rig.run(1);
        assert_eq!(rig.executions(), 1);
        let id = rig.submit(gesture_id, up).expect("room");
        let record = watch(&mut rig, id, |turn, shared| {
            if turn <= MOST_DEFERRALS {
                change_dpi(shared, 96);
            }
        });
        assert_eq!(record.withheld, Some(Refusal::Unsettled));
        assert_eq!(record.executions, 0, "the end itself never ran");
        assert_eq!(rig.calls(Method::Release), 1, "one release");
    }
}

/// The evidence is checked at the last look, and not at the first one.
#[test]
fn waiting_does_not_keep_the_evidence_young() {
    let mut rig = Rig::new(CoordinateMode::Both, |_| {});
    rig.support = E1_ON_REQUEST;
    rig.open();
    rig.run(20 * MS);
    rig.stage().probe_latency = None; // The last answer gets older.
    while rig.state().has_recent_evidence(rig.now() + 70 * MS) {
        rig.run(MS);
    }
    rig.clear();
    assert!(rig.is_open());
    let clock = rig.clock.clone();
    let (_, record) = tap_with(&mut rig, move |turn, shared| {
        if turn < MOST_DEFERRALS {
            change_dpi(shared, 96);
            clock.advance_by(20 * MS); // More than 250 ms together.
        }
    });
    println!("{record:?}");
    assert_eq!(record.executions, 0);
    assert_eq!(record.delivery, Some(Delivery::NotSent));
    assert_eq!(record.withheld, Some(Refusal::NoRecentEvidence));
}
