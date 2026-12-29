//! CPU time of the actor. Run it with `cargo bench -p mirrorbridge-orchestrator --bench actor`.
//!
//! The real actor runs in virtual time with the mock backend and the ports of the test rig,
//! which only write down the effects. A sample is the time of the polls that one thing
//! needs, and of sending it where the name says so, on the machine that runs them. It
//! contains no I/O, no thread switch, no timer of an operating system and no phone. So it is
//! no latency of Windows or an iPhone, and nothing can be concluded about those.
//!
//! `reducer.rs` describes the method.

#[path = "../tests/support/rig.rs"]
mod rig;
#[path = "../tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::hint::black_box;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, ControlCommand, CoordinateMode, ErrorKind,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{
    Effect, Event, PipelineHealth, State, StreamEvent, UiEvent, UserEvent, MAX_QUEUED,
};
use rig::{finish, Method, Point, Rig};
use support::{dpi, key, scroll, tap, CENTER, MS, SESSION};

fn print(name: &str, mut samples: Vec<u64>) {
    samples.sort_unstable();
    let at = |permille: usize| samples[(samples.len() - 1) * permille / 1_000];
    println!(
        "| {name} | {} | {} | {} | {} | {} |",
        at(500),
        at(950),
        at(990),
        at(1_000),
        samples.len()
    );
}

/// Every sample gets its own input. Only `call` is timed.
fn sample<I, O>(
    name: &str,
    count: usize,
    mut prepare: impl FnMut() -> I,
    mut call: impl FnMut(&mut I) -> O,
) {
    for _ in 0..count / 20 {
        black_box(call(&mut prepare())); // Warm-up.
    }
    let samples = (0..count).map(|_| {
        let mut input = black_box(prepare());
        let started = Instant::now();
        let output = call(&mut input);
        let elapsed = started.elapsed();
        black_box(output);
        u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
    });
    print(name, samples.collect());
}

/// An open session with a fresh picture, whose rig writes nothing down.
fn quiet() -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(None, tap());
    rig.run(10 * MS); // It ends, and the pace allows the next command.
    rig.clear();
    rig.stage().is_quiet = true;
    rig
}

/// The same, with a command that runs until the end of the sample, or until `finish`.
fn running(gesture: Option<u64>, command: ControlCommand) -> Rig {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().is_manual = true;
    rig.begin(gesture, command);
    rig.run(5 * MS);
    assert_eq!(rig.executions(), 1);
    rig.clear();
    rig.stage().is_quiet = true;
    rig
}

fn is_called(rig: &Rig, method: Method) -> bool {
    rig.calls(method) == 1
}

fn ui(rig: &Rig, value: u32) {
    rig.ui(UiEvent::DpiChanged(dpi(value)));
}

/// A command with enough time for a grace period.
fn long() -> Rig {
    running(
        Some(7),
        ControlCommand::LongPress {
            at: CENTER,
            duration_ms: 5_000,
        },
    )
}

const MANY: usize = 100_000;
/// For samples that need a new session each time.
const FEW: usize = 10_000;

fn main() {
    println!("| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |");
    println!("|---|---|---|---|---|---|");
    sample("Reading the clock", MANY, || (), |()| ());

    let shared = RefCell::new(quiet());
    let rig = || shared.borrow_mut();
    sample("Poll without any work", MANY, || (), |()| rig().poll_once());
    sample(
        "Batch with one event",
        MANY,
        || ui(&rig(), 96),
        |()| rig().poll_once(),
    );
    let several = || {
        let rig = rig();
        rig.ui(UiEvent::AreaChanged(Some(support::area(800.0, 1200.0))));
        ui(&rig, 96);
        rig.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
        rig.stream(StreamEvent::PeriodicMessage {
            received_us: rig.now(),
        });
        rig.stream(StreamEvent::ProbeAnswered { probe_id: 1 });
        rig.fault(Fault::Notices {
            count: 1,
            diagnostic_code: "SYN-001",
        });
    };
    sample("Batch with 6 events", MANY, several, |()| rig().poll_once());

    let crowd = || {
        let mut rig = quiet();
        for value in [120, 144] {
            ui(&rig, value);
            rig.ui(UiEvent::AreaChanged(Some(support::area(
                700.0,
                900.0 + f64::from(value),
            ))));
            rig.send(Event::VersionsChanged(None));
        }
        for health in [PipelineHealth::Impaired, PipelineHealth::Healthy] {
            rig.stream(StreamEvent::PipelineChanged(health));
        }
        for revision in 2..8 {
            let mut frame = rig.next_frame();
            frame.geometry_revision = revision;
            rig.stream(StreamEvent::FramePresented(frame));
        }
        for probe_id in 1..=4 {
            rig.stream(StreamEvent::ProbeAnswered { probe_id });
        }
        rig.fault(Fault::GeometryChanged(None));
        rig.send(Event::InputLost {
            session_id: SESSION,
        });
        rig.submit(None, tap()).expect("room");
        rig
    };
    sample("Batch with many closing reasons", FEW, crowd, |rig| {
        rig.poll_once()
    });

    sample("Send a command and start it", FEW, quiet, |rig| {
        rig.submit(None, tap()).expect("room");
        rig.poll_once();
    });
    let mut one = quiet();
    one.submit(None, tap()).expect("room");
    one.poll_once();
    assert_eq!(one.executions(), 1, "the sample above really starts it");

    sample(
        "The command ends, and the reducer hears it",
        FEW,
        || running(None, tap()),
        |rig| {
            finish(&rig.shared);
            rig.poll_once();
        },
    );
    let mut one = running(None, tap());
    assert!(one.stage().is_calling());
    finish(&one.shared);
    one.poll_once();
    assert!(!one.stage().is_calling(), "the sample above really ends it");
    sample(
        "Send a lock: drop the future, start the release",
        FEW,
        long,
        |rig| {
            rig.fault(Fault::DeviceLocked);
            rig.poll_once();
            assert!(is_called(rig, Method::Release));
        },
    );
    let in_grace = || {
        let mut rig = long();
        ui(&rig, 144);
        rig.poll_once();
        rig.clock.advance_by(500 * MS);
        rig
    };
    sample("The grace time ends", FEW, in_grace, |rig| {
        rig.poll_once();
        assert!(is_called(rig, Method::Release));
    });
    sample(
        "Send a lost input: request and start the release",
        FEW,
        quiet,
        |rig| {
            rig.send(Event::InputLost {
                session_id: SESSION,
            });
            rig.poll_once();
            assert!(is_called(rig, Method::Release));
        },
    );
    sample(
        "Send UserStop during a command: start the release",
        FEW,
        long,
        |rig| {
            rig.user(UserEvent::Stop);
            rig.poll_once();
            assert!(is_called(rig, Method::Release));
        },
    );
    let old_evidence = || {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.run(300 * MS);
        rig.clear();
        rig.stage().is_quiet = true;
        rig.submit(None, tap()).expect("room");
        rig
    };
    sample("A tap that needs a new probe", FEW, old_evidence, |rig| {
        rig.poll_once();
        let stage = rig.stage();
        let asks = |(_, effect): &(u64, Effect)| matches!(effect, Effect::SendProbe { .. });
        assert!(stage.performed.iter().any(asks));
    });

    heartbeats();
    gap();
    full(&mut quiet());
    channel();
    replay();
    sizes();
}

/// A quiet session shortly before its next heartbeat. The check of the mock takes as long as
/// `script` says.
fn before_a_check(script: impl FnOnce(&mut Rig)) -> Rig {
    thread_local! {
        /// Every rig runs the same way, so one search is enough.
        static LEFT_US: u64 = {
            let mut rig = quiet();
            let start = rig.now();
            while !is_called(&rig, Method::Health) {
                rig.run(MS);
            }
            rig.now() - start - 2 * MS
        };
    }
    let mut rig = quiet();
    rig.run(LEFT_US.with(|left_us| *left_us));
    rig.frame();
    rig.poll_once();
    rig.clear();
    script(&mut rig);
    rig
}

/// The check runs and waits for an answer that never comes.
fn during_a_check(script: impl FnOnce(&mut Rig)) -> Rig {
    let mut rig = before_a_check(|rig| rig.stage().stuck.health = true);
    let id = rig.now();
    rig.clock.advance_by(3 * MS);
    rig.poll_once();
    assert!(is_called(&rig, Method::Health), "due after {id}");
    script(&mut rig);
    rig
}

/// Everything that a check can cause (step S4).
fn heartbeats() {
    let due = |rig: &mut Rig| {
        rig.clock.advance_by(3 * MS);
        rig.poll_once();
    };
    // The call begins, the health part ends, and the metrics end.
    let whole = |rig: &mut Rig| {
        for _ in 0..3 {
            due(rig);
        }
    };
    let late = |rig: &mut Rig| {
        rig.clock.advance_by(1_500 * MS);
        rig.poll_once();
    };
    let missing = |rig: &mut Rig| {
        let failed = Some(Err(ErrorKind::Transient));
        rig.stage().metrics_fail = failed;
    };
    let has_metrics = |rig: &Rig| {
        let state = rig.state();
        let geometry = state.geometry();
        geometry.is_some_and(|geometry| geometry.metrics().is_some())
    };

    let stuck = || before_a_check(|rig| rig.stage().stuck.health = true);
    sample("Heartbeat: due, the call begins", FEW, stuck, |rig| {
        due(rig);
        assert!(is_called(rig, Method::Health));
    });
    let good = || before_a_check(|_| {});
    sample("Heartbeat: a whole good one, 3 polls", FEW, good, |rig| {
        whole(rig);
        assert!(is_called(rig, Method::Metrics));
    });
    let running = || during_a_check(|_| {});
    sample("Heartbeat: the time limit", FEW, running, late);
    let failures = |mut rig: Rig| {
        rig.stage().is_quiet = false; // So it writes down the state.
        late(&mut rig);
        rig.state().failed_checks()
    };
    assert_eq!(failures(running()), Some(1), "the sample above is one");
    let without = || before_a_check(missing);
    sample(
        "Heartbeat: the metrics fail, 3 polls",
        FEW,
        without,
        |rig| {
            whole(rig);
            assert!(is_called(rig, Method::Metrics));
        },
    );
    let returning = |is_quiet: bool| {
        let mut rig = before_a_check(missing);
        rig.stage().is_quiet = is_quiet;
        whole(&mut rig);
        rig.run(985 * MS);
        rig.frame();
        rig.poll_once();
        rig.clear();
        rig.stage().metrics_fail = None;
        rig.clock.advance_by(15 * MS);
        rig
    };
    sample(
        "Heartbeat: the metrics return, 3 polls",
        FEW,
        || returning(true),
        |rig| {
            whole(rig);
            assert!(is_called(rig, Method::Metrics));
        },
    );
    let mut one = returning(false);
    assert!(!has_metrics(&one));
    whole(&mut one);
    for _ in 0..30 {
        one.frame(); // The barrier needs pictures.
        one.run(10 * MS);
    }
    assert!(has_metrics(&one), "the sample above brings them back");
    let tapped = || {
        during_a_check(|rig| {
            rig.submit(None, tap()).expect("room");
        })
    };
    sample("Heartbeat: a tap interrupts it", FEW, tapped, |rig| {
        rig.poll_once();
        assert_eq!(rig.executions(), 1);
    });
    let protected = || {
        during_a_check(|rig| {
            // Only a check that is overdue already goes before the tap.
            rig.clock.advance_by(1_010 * MS);
            rig.poll_once();
            rig.frame();
            rig.poll_once();
            rig.submit(None, tap()).expect("room");
        })
    };
    sample(
        "Heartbeat: a tap has to wait for it",
        FEW,
        protected,
        |rig| {
            rig.poll_once();
            assert_eq!(rig.executions(), 0);
        },
    );
    let third = || {
        let mut rig = before_a_check(|rig| rig.stage().stuck.health = true);
        rig.stage().is_quiet = false;
        // Pictures go on, so only the checks fail.
        let wait = |rig: &mut Rig| {
            rig.frame();
            rig.run(100 * MS);
        };
        while rig.state().failed_checks() != Some(2) {
            wait(&mut rig);
        }
        for _ in 0..13 {
            wait(&mut rig);
        }
        rig.clear();
        rig.stage().is_quiet = true;
        rig
    };
    sample("Heartbeat: the third failure in a row", FEW, third, |rig| {
        rig.clock.advance_by(200 * MS);
        rig.poll_once();
        assert!(is_called(rig, Method::Release));
    });
    sample("Heartbeat: UserStop during it", FEW, running, |rig| {
        rig.user(UserEvent::Stop);
        rig.poll_once();
        assert!(is_called(rig, Method::Release));
    });
    let news = || {
        during_a_check(|rig| {
            rig.fault(Fault::EventsLost(1));
            rig.fault(Fault::DeviceLocked);
            rig.fault(Fault::GeometryChanged(None));
            rig.send(Event::InputLost {
                session_id: SESSION,
            });
            rig.submit(None, tap()).expect("room");
        })
    };
    sample(
        "Heartbeat: four reasons to close at once",
        FEW,
        news,
        |rig| {
            rig.poll_once();
            assert_eq!(rig.executions(), 0);
            assert!(is_called(rig, Method::Release));
        },
    );
}

/// From the last look at the clock, which decides whether the evidence is recent, to the
/// moment in which the backend is called (CR-15). Nothing else can hold up the command
/// there but the scheduler, whose pauses are in the last columns if there were any. The
/// notes of the rig are in all of it.
fn gap() {
    let samples: Arc<Mutex<Vec<u64>>> = Arc::default();
    for _ in 0..FEW {
        let mut rig = quiet();
        let samples = Arc::clone(&samples);
        let mut looked = Instant::now();
        rig.stage().hook = Some(Box::new(move |point, _| match point {
            Point::Clock => looked = Instant::now(),
            Point::Called(Method::Execute(_)) => {
                let elapsed = u64::try_from(looked.elapsed().as_nanos());
                samples
                    .lock()
                    .expect("no panic")
                    .push(elapsed.unwrap_or(u64::MAX));
            }
            _ => {}
        }));
        rig.submit(None, tap()).expect("room");
        rig.poll_once();
        assert_eq!(rig.executions(), 1);
    }
    let samples = std::mem::take(&mut *samples.lock().expect("no panic"));
    assert_eq!(samples.len(), FEW);
    print(
        "The last look at the evidence, until `execute` is called",
        samples,
    );
}

fn envelope(rig: &Rig, command: ControlCommand) -> Event {
    let envelope: CommandEnvelope = rig.envelope(None, command);
    Event::Command {
        stream_epoch: 1,
        input_id: u64::MAX,
        envelope: Box::new(envelope),
    }
}

fn full(rig: &mut Rig) {
    while rig.submit(None, scroll(Some(CENTER))).is_ok() {}
    let event = envelope(rig, tap());
    let outbox = &rig.outbox;
    let refuse = |event: &mut Option<Event>| outbox.send(event.take().expect("one"));
    sample(
        "Full inbox: refuse a tap",
        MANY,
        || Some(event.clone()),
        refuse,
    );
    let event = envelope(rig, key(false));
    sample(
        "Full inbox: refuse an end that is lost already",
        MANY,
        || Some(event.clone()),
        refuse,
    );
    let stale = Event::Stream {
        session_id: SESSION,
        stream_epoch: 0,
        event: StreamEvent::Fatal,
    };
    sample(
        "Reject an event of an old stream",
        MANY,
        || Some(stale.clone()),
        refuse,
    );
    let crowded = || {
        let mut rig = long();
        for _ in 0..2 {
            while rig.submit(None, tap()).is_ok() {}
            rig.settle(); // Into the queue, as far as there is room.
        }
        while rig.submit(None, tap()).is_ok() {}
        rig
    };
    sample(
        "Full inbox and full queue: one poll",
        FEW / 5,
        crowded,
        |rig| rig.poll_once(),
    );
    let mut one = crowded();
    one.stage().is_quiet = false;
    assert_eq!(one.state().queued().count(), 0, "nothing was noted yet");
    one.poll_once();
    let turns = one.stage().turns.len();
    let queued = one.state().queued().count();
    println!("\nThat poll took {turns} turns, and {queued} commands wait in the queue (limit {MAX_QUEUED}).\n");
}

fn channel() {
    let (sender, mut receiver) = backend_events(SESSION, 1);
    println!("| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |");
    println!("|---|---|---|---|---|---|");
    sample(
        "Read a snapshot of the event channel",
        MANY,
        || {
            sender.send(BackendEventKind::DeviceLocked, 1);
        },
        |()| receiver.read(),
    );
}

/// Ten minutes of a user who taps and scrolls, and changes the scaling every few seconds.
fn replay() {
    let mut rig = quiet();
    let start = rig.now();
    let polls = rig.polls;
    let started = Instant::now();
    for step in 0..60_000_u32 {
        let command = if step % 25 == 0 { tap() } else { scroll(None) };
        let _ = rig.submit(None, command);
        let resizes = step % 500 == 499;
        if resizes {
            ui(&rig, if step % 1_000 == 499 { 144 } else { 96 });
        }
        // The next commands need the new geometry, so the rig takes notes for a moment.
        rig.stage().is_quiet = !resizes;
        rig.run(10 * MS);
        if resizes {
            rig.stage().batches.clear();
            rig.stage().journal.clear();
        }
    }
    let elapsed = started.elapsed();
    let polls = rig.polls - polls;
    let virtual_s = (rig.now() - start) / 1_000_000;
    println!(
        "\nReplay: {virtual_s} s of virtual time in {} ms, {polls} polls, {} ns for each, {} commands sent",
        elapsed.as_millis(),
        elapsed.as_nanos() / u128::from(polls),
        rig.executions()
    );
}

fn sizes() {
    let rig = quiet();
    println!("\n| Type | Bytes |\n|---|---|");
    println!("| `State` | {} |", size_of::<State>());
    println!("| `Event` | {} |", size_of::<Event>());
    println!("| `Effect` | {} |", size_of::<Effect>());
    println!("| `CommandEnvelope` | {} |", size_of::<CommandEnvelope>());
    println!(
        "| Future of the actor with the ports of the bench | {} |",
        rig.future_size
    );
}
