//! What happens between two polls: every event at every place in the code of the actor at
//! which something can arrive (R2, RT-04-03).
//!
//! [`Point`] lists the places. One run of a scenario counts them, and then the scenario runs
//! again for each place and each event. The actor is polled only if somebody wakes it, and
//! after every pause a further poll must find nothing. This enumerates the interleavings of
//! one thread. Real threads are tested in `src/inbox.rs`, and no run of theirs is complete.

#[path = "support/rig.rs"]
mod rig;
mod support;

use std::sync::{Arc, Mutex};

use mirrorbridge_contracts::{CoordinateMode, Delivery};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    CommandOutcome, Event, PipelineHealth, StreamEvent, UiEvent, UserEvent,
};
use rig::{finish, Mark, Method, Point, Rig, Shared};
use support::{capabilities, dpi, tap, MS, SESSION};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    Finish,
    Stop,
    Lock,
    LockAndUnlock,
    Disconnect,
    Authorization,
    AuthorizationAndBack,
    Capabilities,
    Geometry,
    Dpi,
    StreamClosed,
    ImpairedAndBack,
    Lost,
}

impl News {
    const ALL: [Self; 13] = [
        Self::Finish,
        Self::Stop,
        Self::Lock,
        Self::LockAndUnlock,
        Self::Disconnect,
        Self::Authorization,
        Self::AuthorizationAndBack,
        Self::Capabilities,
        Self::Geometry,
        Self::Dpi,
        Self::StreamClosed,
        Self::ImpairedAndBack,
        Self::Lost,
    ];

    fn happen(self, shared: &Shared) {
        let (outbox, phone) = {
            let stage = shared.lock().expect("no panic");
            let phone = stage.phones.last().expect("a backend").clone();
            (stage.outbox.clone().expect("a sender"), phone)
        };
        let send = |event| outbox.send(event).expect("there is room");
        let stream = |event| {
            send(Event::Stream {
                session_id: SESSION,
                stream_epoch: 1,
                event,
            });
        };
        match self {
            Self::Finish => finish(shared),
            Self::Stop => send(Event::User {
                session_id: SESSION,
                event: UserEvent::Stop,
            }),
            Self::Lock => phone.inject(Fault::DeviceLocked),
            Self::LockAndUnlock => {
                phone.inject(Fault::DeviceLocked);
                phone.inject(Fault::DeviceUnlocked);
            }
            Self::Disconnect => phone.inject(Fault::Disconnect),
            Self::Authorization => phone.inject(Fault::AuthenticationExpired),
            Self::AuthorizationAndBack => {
                phone.inject(Fault::AuthenticationExpired);
                phone.inject(Fault::Reauthorized);
            }
            Self::Capabilities => {
                let new = Box::new(capabilities(CoordinateMode::Both));
                phone.inject(Fault::CapabilitiesChanged(new));
            }
            Self::Geometry => phone.inject(Fault::GeometryChanged(None)),
            Self::Dpi => send(Event::Ui {
                session_id: SESSION,
                event: UiEvent::DpiChanged(dpi(144)),
            }),
            Self::StreamClosed => stream(StreamEvent::TransportClosed),
            Self::ImpairedAndBack => {
                stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired));
                stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
            }
            Self::Lost => send(Event::InputLost {
                session_id: SESSION,
            }),
        }
    }

    /// A completion opens nothing and closes nothing.
    fn closes(self) -> bool {
        self != Self::Finish
    }

    fn loses_the_link(self) -> bool {
        matches!(
            self,
            Self::Stop | Self::Disconnect | Self::Authorization | Self::AuthorizationAndBack
        )
    }
}

/// The points of a run, with the news that happened at them.
#[derive(Default)]
struct Log {
    points: Vec<Point>,
    times: Vec<u64>,
}

/// Two taps: one runs for a while, and the other waits for it. Returns the points of the run.
fn play(plan: &[(usize, News)], check: impl FnOnce(&Rig, [u64; 2], &Log)) -> usize {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.is_strict = true;
    rig.settle();
    rig.stage().is_manual = true;
    rig.clear();
    let log = Arc::new(Mutex::new(Log::default()));
    let (notes, clock) = (Arc::clone(&log), rig.clock.clone());
    let mut plan = plan.to_vec();
    rig.stage().hook = Some(Box::new(move |point, shared| {
        let index = {
            let mut log = notes.lock().expect("no panic");
            log.points.push(point);
            log.times
                .push(mirrorbridge_contracts::Clock::now_us(&clock));
            log.points.len() - 1
        };
        while let Some(place) = plan.iter().position(|(at, _)| *at == index) {
            plan.remove(place).1.happen(shared);
        }
    }));
    let first = rig.submit(None, tap()).expect("room");
    let second = rig.submit(None, tap()).expect("room");
    rig.settle();
    for _ in 0..2 {
        rig.run(30 * MS);
        finish(&rig.shared);
    }
    rig.run(3_000 * MS);
    rig.stage().hook = None;
    let log = std::mem::take(&mut *log.lock().expect("no panic"));
    rig.check();
    rig.check_replay();
    for id in [first, second] {
        let outcome = rig.outcome(id).expect("every command has a result");
        let ended = rig.delivery(id).is_some();
        let sent = matches!(outcome, CommandOutcome::Dispatched(_));
        assert_eq!(sent, ended, "a dispatch without an end\n{}", rig.story());
    }
    check(&rig, [first, second], &log);
    log.points.len()
}

/// After the news are visible, no command starts. The only chance is the moment between the
/// last look and the call itself.
fn assert_no_late_start(log: &Log, at: usize, context: &str) {
    let starts = log.points.iter().enumerate();
    let starts = starts.filter(|(_, p)| matches!(p, Point::Called(Method::Execute(_))));
    for (start, _) in starts.filter(|(start, _)| *start > at) {
        let in_the_gap = start == at + 1 && log.points[at] == Point::Clock;
        assert!(in_the_gap, "{context}: a start at {start}");
    }
}

fn check_one(rig: &Rig, ids: [u64; 2], log: &Log, at: usize, news: News) {
    let context = format!("{news:?} at {at} ({:?})", log.points.get(at));
    let now = log.times[at];
    if news == News::Finish {
        for id in ids {
            assert_eq!(
                rig.delivery(id),
                Some(Delivery::BackendAcknowledged),
                "{context}"
            );
        }
        return;
    }
    assert_no_late_start(log, at, &context);
    let first_start = log
        .points
        .iter()
        .position(|p| matches!(p, Point::Called(Method::Execute(_))));
    if first_start.is_none_or(|start| start > at + 1) {
        assert_eq!(rig.executions(), 0, "{context}");
        for id in ids {
            let never = matches!(rig.delivery(id), None | Some(Delivery::NotSent));
            assert!(never, "{context}: nobody called execute");
        }
    }
    // Whoever was dropped after the call is in doubt, and nobody else is.
    let dropped = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Dropped);
    let unknown = ids
        .iter()
        .filter(|id| rig.delivery(**id) == Some(Delivery::Unknown));
    assert_eq!(unknown.count(), dropped.len(), "{context}");
    if news.loses_the_link() {
        // It may open again on the next connection.
        let gates = rig.stage().gates.clone();
        assert!(
            gates.iter().any(|(at, opens)| !opens && *at >= now),
            "{context}"
        );
        // One reconnect after at most 600 ms, if the run is long enough to see it.
        let has_time = now + 700 * MS < rig.now();
        let connects = usize::from(news == News::Disconnect && has_time);
        assert!(
            rig.calls(Method::Connect) == connects || !has_time,
            "{context}"
        );
    }
    if news == News::Stop {
        let (end, _) = rig.stage().ends[0];
        assert!(end <= now + 2_000 * MS, "{context}");
        let calls = rig.calls(Method::Disconnect);
        assert_eq!(calls, 1, "{context}");
    }
    if matches!(news, News::Lock | News::LockAndUnlock) {
        assert!(!rig.cleanups(now).is_empty(), "{context}");
    }
    assert_eq!(rig.phone().pressed(), 0, "{context}");
}

#[test]
fn rt_04_03_every_event_at_every_point_of_the_actor() {
    let points = play(&[], |rig, ids, log| {
        for id in ids {
            assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
        }
        let kinds: std::collections::HashSet<_> =
            log.points.iter().map(std::mem::discriminant).collect();
        assert_eq!(kinds.len(), 7, "every kind of place");
    });
    assert!(points > 40, "{points}");
    let mut runs = 0;
    let mut dropped = 0;
    for news in News::ALL {
        for at in 0..points {
            play(&[(at, news)], |rig, ids, log| {
                check_one(rig, ids, log, at, news);
                dropped += rig
                    .times(|m| matches!(m, Method::Execute(_)), Mark::Dropped)
                    .len();
            });
            runs += 1;
        }
    }
    assert!(dropped > 50, "{dropped} of {runs} runs dropped a future");
    println!("{points} points, {runs} runs, {dropped} dropped futures");
}

/// A command that ended before the other event arrived has its real result (KI-14, rule 5).
fn check_finished(rig: &Rig, id: u64, log: &Log, plan: &[(usize, News); 2]) {
    let place = |finish| {
        plan.iter()
            .position(|(_, news)| (*news == News::Finish) == finish)
    };
    let (Some(finish), Some(other)) = (place(true), place(false)) else {
        return;
    };
    let is_start = |p: &Point| matches!(p, Point::Called(Method::Execute(_)));
    let Some(start) = log.points.iter().position(is_start) else {
        return;
    };
    let comes_first = (plan[finish].0, finish) < (plan[other].0, other);
    // The mock itself needs 2 ms for a tap.
    let has_ended =
        plan[finish].0 < log.times.len() && log.times[plan[finish].0] > log.times[start] + 2 * MS;
    if comes_first && has_ended {
        let expected = Some(Delivery::BackendAcknowledged);
        assert_eq!(rig.delivery(id), expected, "{plan:?}\n{}", rig.story());
    }
}

#[test]
fn two_events_at_any_two_points() {
    let points = play(&[], |_, _, _| {});
    let pairs = [
        (News::Finish, News::Stop),
        (News::Finish, News::Lock),
        (News::Dpi, News::Lock),
        (News::Geometry, News::Stop),
        (News::LockAndUnlock, News::Stop),
    ];
    let run = |first: News, second: News| {
        let mut runs = 0;
        for early in 0..points {
            for late in early..points {
                for plan in [
                    [(early, first), (late, second)],
                    [(early, second), (late, first)],
                ] {
                    play(&plan, |rig, ids, log| {
                        check_finished(rig, ids[0], log, &plan);
                        for (at, news) in plan {
                            // The first event can make the run shorter.
                            if news.closes() && at < log.points.len() {
                                assert_no_late_start(log, at, &format!("{plan:?}"));
                            }
                        }
                        assert_eq!(rig.phone().pressed(), 0);
                    });
                    runs += 1;
                }
            }
        }
        runs
    };
    let runs: u32 = std::thread::scope(|scope| {
        let threads = pairs.map(|(first, second)| scope.spawn(move || run(first, second)));
        threads
            .map(|thread| thread.join().expect("no panic"))
            .iter()
            .sum()
    });
    println!("{runs} runs");
    assert!(runs > 5_000, "{runs}");
}
