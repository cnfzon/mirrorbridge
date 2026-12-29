//! CPU time of the reducer. Run it with `cargo bench -p mirrorbridge-orchestrator`.
//!
//! This is a baseline of pure computation on the machine that runs it. It contains
//! no I/O, no thread switch and no phone, so it says nothing about the
//! delay between a click and the phone.
//!
//! Method: every sample times one call with the monotonic clock of the operating
//! system. Inputs are prepared before the clock starts, and results are dropped
//! after it stopped. Calls that are about as short as reading the clock are timed
//! in groups of 100 and divided, so their "max" is the slowest group. The cost of
//! reading the clock is measured and printed, and not subtracted.

#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;
use std::time::Instant;

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, Contact, ControlCommand, CoordinateMode, Delivery, Phase,
    SessionLifecycle,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    admit, next_deadline, reduce, ClosingCause, ClosingCauses, ControlEvent, Effect, Event,
    PartState, PipelineReport, QueuedCommand, State, StreamEvent, UiEvent, UserEvent, MAX_EFFECTS,
    MAX_QUEUED, MAX_QUEUED_BYTES, PROBE_INTERVAL_US, SLOW_PROBE_US, TAP_TTL_US,
};
use support::{acknowledgement, button, dpi, motion, scroll, tap, Sim, BOTH, CENTER, MS};

const SAMPLES: usize = 200_000;
const GROUP: u32 = 100;

fn print(name: &str, mut samples: Vec<f64>) {
    samples.sort_by(f64::total_cmp);
    let at = |share: f64| samples[((samples.len() - 1) as f64 * share).round() as usize];
    println!(
        "| {name} | {:.0} | {:.0} | {:.0} | {:.0} | {} |",
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
        samples.len()
    );
}

/// Times single calls. `prepare` is not timed.
fn single<I, O>(name: &str, mut prepare: impl FnMut() -> I, call: impl Fn(I) -> O) {
    for _ in 0..SAMPLES / 20 {
        black_box(call(prepare())); // Warm-up.
    }
    let samples = (0..SAMPLES)
        .map(|_| {
            let input = black_box(prepare());
            let started = Instant::now();
            let output = call(input);
            let elapsed = started.elapsed();
            black_box(output);
            elapsed.as_nanos() as f64
        })
        .collect();
    print(name, samples);
}

/// Times groups of calls that are too short for the clock.
fn grouped<O>(name: &str, call: impl Fn(u32) -> O) {
    let samples = (0..SAMPLES / 10)
        .map(|_| {
            let started = Instant::now();
            for index in 0..GROUP {
                black_box(call(black_box(index)));
            }
            started.elapsed().as_nanos() as f64 / f64::from(GROUP)
        })
        .collect();
    print(name, samples);
}

/// Times one transition. `check` proves that it does what its name says.
fn transition(name: &str, sim: &Sim, event: &Event, check: impl Fn(&State, &[Effect]) -> bool) {
    let result = reduce(&sim.state, event.clone(), sim.now);
    assert!(check(&result.next, &result.effects), "{name}");
    single(
        name,
        || event.clone(),
        |event| reduce(&sim.state, event, sim.now),
    );
}

fn main() {
    println!("| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |");
    println!("|---|---|---|---|---|---|");
    single("Reading the clock", || (), |()| ());

    let sim = Sim::active(CoordinateMode::Both);
    let inputs = sim.state.session_inputs().expect("a session");
    grouped("Session derivation (groups of 100)", |_| {
        black_box(inputs).state()
    });
    let causes = ClosingCauses::from_iter([ClosingCause::GeometryPending]);
    grouped("Gate evaluation (groups of 100)", |_| {
        black_box(causes).gate(SessionLifecycle::Running)
    });
    let mut admitted = sim.clone();
    admitted.wait(1);
    let command = admitted.envelope(None, tap());
    assert_eq!(admitted.admit(&command), Ok(()));
    single(
        "Admission of a command",
        || command.clone(),
        |command| admit(&admitted.state, &command, admitted.now),
    );

    let stream = |sim: &Sim, event| Event::Stream {
        session_id: sim.session,
        stream_epoch: sim.stream_epoch(),
        event,
    };
    let control = |sim: &Sim, event| Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event,
    };
    transition("Transition: time only", &sim, &Event::Tick, |_, _| true);
    let mut framed = sim.clone();
    framed.wait(1);
    let frame = framed.next_frame();
    let event = stream(&framed, StreamEvent::FramePresented(frame));
    transition("Transition: a new frame", &framed, &event, |next, _| {
        !next.same_core(&framed.state) && next.counters().ignored == framed.state.counters().ignored
    });
    let envelope = Box::new(admitted.envelope(None, motion()));
    let event = control(&admitted, ControlEvent::CommandDispatched(envelope));
    transition(
        "Transition: a command is dispatched",
        &admitted,
        &event,
        |next, effects| effects.is_empty() && !next.same_core(&admitted.state),
    );
    let mut foreign = sim.clone();
    foreign.session += 1;
    let event = stream(
        &foreign,
        StreamEvent::PeriodicMessage {
            received_us: sim.now,
        },
    );
    transition("Transition: a stale event", &sim, &event, |next, _| {
        next.same_core(&sim.state)
    });

    let mut closing = sim.clone();
    closing.auto.release = false;
    closing.auto.present = false;
    let ui = |event| Event::Ui {
        session_id: sim.session,
        event,
    };
    let resize = ui(UiEvent::DpiChanged(dpi(144)));
    transition(
        "Geometry: a change closes input",
        &closing,
        &resize,
        |next, _| next.is_closed_by(ClosingCause::ReleasePending),
    );
    closing.clear();
    closing.send(resize);
    let (_, cleanup_id, attempt) = closing.release();
    let event = control(
        &closing,
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            began_us: 0,
            result: Ok(()),
        },
    );
    transition(
        "Cleanup: a release returned",
        &closing,
        &event,
        |next, _| !next.is_closed_by(ClosingCause::ReleasePending),
    );
    closing.wait(50 * MS);
    let event = acknowledgement(&closing.presentation());
    transition(
        "Geometry: the acknowledgement asks for the second reading",
        &closing,
        &event,
        |_, effects| matches!(effects, [Effect::ReadGeometry { .. }]),
    );
    closing.auto.read_geometry = false;
    closing.send(event);
    let event = control(
        &closing,
        ControlEvent::GeometryRead {
            request_id: closing.geometry_request(),
            reading: closing.geometry_reading(),
        },
    );
    transition(
        "Geometry: the second reading commits",
        &closing,
        &event,
        |next, _| !next.is_closed_by(ClosingCause::GeometryPending),
    );

    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    let empty = control(&sim, ControlEvent::Observed(Box::new(receiver.read())));
    transition("Event snapshot without news", &sim, &empty, |next, _| {
        next.same_core(&sim.state)
    });
    for kind in [
        BackendEventKind::DeviceLocked,
        BackendEventKind::DeviceUnlocked,
        BackendEventKind::GeometryChanged,
    ] {
        sender.send(kind, sim.now);
    }
    let full = control(&sim, ControlEvent::Observed(Box::new(receiver.read())));
    transition(
        "Event snapshot with three events",
        &sim,
        &full,
        |next, _| next.is_closed_by(ClosingCause::DeviceLocked),
    );

    probes();
    replay();
    probe_replay();
    commands();
    mouse_replay();

    println!();
    println!("State: {} bytes", size_of::<State>());
    println!("Event: {} bytes", size_of::<Event>());
    println!("Effect: {} bytes", size_of::<Effect>());
    println!("QueuedCommand: {} bytes", size_of::<QueuedCommand>());
    println!("Limit of effects in one transition: {MAX_EFFECTS}");
}

/// The next command of the window, as an event.
fn command(sim: &Sim, gesture: Option<u64>, command: ControlCommand) -> Event {
    Event::Command {
        stream_epoch: sim.stream_epoch(),
        input_id: u64::MAX,
        envelope: Box::new(CommandEnvelope {
            sequence: 0,
            ..sim.envelope(gesture, command)
        }),
    }
}

fn finger(gesture_id: u64, phase: Phase) -> ControlCommand {
    let contact = Contact {
        id: 0,
        point: CENTER,
        phase,
        offset_ms: 0,
    };
    ControlCommand::Touch {
        gesture_id,
        contact,
    }
}

/// The queue. The backend is busy unless a name says something else.
fn commands() {
    let idle = {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.wait(1);
        sim
    };
    let busy = {
        let mut sim = idle.clone();
        sim.submit(None, tap());
        assert!(sim.sent.len() == 1);
        sim
    };
    let filled = |count: usize| {
        let mut sim = busy.clone();
        while sim.queue_len() < count {
            sim.submit(None, tap());
        }
        sim
    };
    let gate_open = |state: &State| state.closing_causes().is_some_and(|c| c.is_empty());
    let waiting = |state: &State| state.queued().count();

    let event = command(&idle, None, tap());
    transition(
        "Queue: a command goes straight out",
        &idle,
        &event,
        |_, e| matches!(e, [Effect::Dispatch(_)]),
    );
    for count in [0, MAX_QUEUED - 1] {
        let sim = filled(count);
        let event = command(&sim, None, tap());
        let name = format!("Queue: a command waits behind {count}");
        transition(&name, &sim, &event, |next, _| waiting(next) == count + 1);
    }
    let full = filled(MAX_QUEUED);
    let event = command(&full, None, tap());
    transition(
        "Queue: a full queue refuses a command",
        &full,
        &event,
        |s, _| waiting(s) == MAX_QUEUED,
    );
    for (name, count) in [("1 command waits", 1), ("64 commands wait", MAX_QUEUED)] {
        let sim = filled(count);
        let name = format!("Queue: {name} and nothing is due");
        transition(&name, &sim, &Event::Tick, |s, _| waiting(s) == count);
        // The backend answered, and the next slot of the rate begins.
        let mut due = sim.clone();
        due.finish(due.sequence, Delivery::BackendAcknowledged);
        due.now += 8_334;
        let name = format!("Queue: the first of {count} is sent");
        transition(&name, &due, &Event::Tick, |s, e| {
            waiting(s) == count - 1 && matches!(e, [Effect::Dispatch(_)])
        });
    }

    let mut sim = busy.clone();
    sim.submit(None, motion());
    let event = command(&sim, None, motion());
    transition(
        "Queue: relative movements are added",
        &sim,
        &event,
        |s, _| waiting(s) == 1,
    );
    let mut sim = busy.clone();
    sim.submit(None, scroll(Some(CENTER)));
    let event = command(&sim, None, scroll(Some(CENTER)));
    transition("Queue: scrolls are added", &sim, &event, |s, _| {
        waiting(s) == 1
    });
    let mut sim = busy.clone();
    sim.submit(Some(9), finger(9, Phase::Down));
    sim.submit(Some(9), finger(9, Phase::Move));
    let event = command(&sim, Some(9), finger(9, Phase::Move));
    transition("Queue: the newest position stays", &sim, &event, |s, _| {
        waiting(s) == 2
    });

    // Built anew for each sample, because a clone has no spare memory.
    for (name, size, capacity) in [
        ("64 bytes", 64, 64),
        ("64 bytes in 1 MiB", 64, 1 << 20),
        ("64 KiB", MAX_QUEUED_BYTES, MAX_QUEUED_BYTES),
    ] {
        single(
            &format!("Queue: a text of {name} waits"),
            || {
                let mut text = String::with_capacity(capacity);
                text.extend(std::iter::repeat_n('x', size));
                command(&busy, None, ControlCommand::Text { text })
            },
            |event| {
                let result = reduce(&busy.state, event, busy.now);
                assert_eq!(result.next.queued().count(), 1);
                result
            },
        );
    }
    let mut ended = idle.clone();
    let event = command(&ended, None, tap());
    ended.user(UserEvent::Stop);
    transition(
        "Queue: a late command of the last session",
        &ended,
        &event,
        |s, _| s.results().len() == 1,
    );

    let mut late = filled(1);
    late.now += TAP_TTL_US;
    transition("Queue: 1 command expires", &late, &Event::Tick, |s, _| {
        waiting(s) == 0
    });
    let mut late = full.clone();
    late.now += TAP_TTL_US;
    transition("Queue: 64 commands expire", &late, &Event::Tick, |s, _| {
        waiting(s) == 0
    });
    let event = Event::Ui {
        session_id: full.session,
        event: UiEvent::DpiChanged(dpi(144)),
    };
    transition(
        "Queue: input closes with 64 commands",
        &full,
        &event,
        |s, _| waiting(s) == 0 && s.results().len() == MAX_QUEUED,
    );

    // The end of a drag does not fit, so the drag is cancelled.
    let mut drag = idle.clone();
    drag.submit(Some(9), button(true));
    while drag.queue_len() < MAX_QUEUED {
        drag.submit(None, tap());
    }
    let event = command(&drag, Some(9), button(false));
    transition("Queue: a lost end closes input", &drag, &event, |s, _| {
        !gate_open(s) && s.results().len() == MAX_QUEUED + 1
    });

    // Nothing moved for 260 ms, so a tap needs a probe.
    let mut quiet = probed();
    quiet.now += 260 * MS;
    quiet.send(Event::Tick);
    let event = command(&quiet, None, tap());
    transition(
        "D4: a tap asks for a probe and waits",
        &quiet,
        &event,
        |s, e| waiting(s) == 1 && matches!(e, [Effect::SendProbe { .. }]),
    );
    quiet.submit(None, tap());
    let event = command(&quiet, None, tap());
    transition(
        "D4: another tap waits for the same probe",
        &quiet,
        &event,
        |s, e| waiting(s) == 2 && e.is_empty(),
    );
    let (probe_id, sent_us) = (requested(&quiet), quiet.now);
    quiet.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    quiet.now += 40 * MS;
    let event = Event::Stream {
        session_id: quiet.session,
        stream_epoch: quiet.stream_epoch(),
        event: StreamEvent::ProbeAnswered { probe_id },
    };
    transition("D4: the answer sends the tap", &quiet, &event, |s, e| {
        waiting(s) == 0 && matches!(e, [Effect::Dispatch(_)])
    });
}

/// A mouse with 1,000 Hz for one minute. The backend needs 1 ms for a command.
fn mouse_replay() {
    let mut sim = probed();
    sim.backend_us = Some(MS);
    let start = sim.state.clone();
    sim.keep_history = usize::MAX;
    let mut times = Vec::new();
    for count in 0..60_000_u32 {
        if count % 200 == 0 {
            sim.frame();
        }
        sim.submit(None, motion());
        times.resize(sim.history.len(), sim.now);
        sim.wait(MS);
        times.resize(sim.history.len(), sim.now);
        let view = sim.state.evidence_view().expect("connected");
        if view.requested_probe.is_some() {
            serve(&mut sim);
            times.resize(sim.history.len(), sim.now);
        }
    }
    assert!(sim.is_open());
    let sent = sim.sent.len();
    print_replay("A mouse with 1,000 Hz", &start, &sim, times, 50);
    println!("60000 movements became {sent} commands.");
}

/// Times the replay of everything that `sim` got since `start`.
fn print_replay(name: &str, start: &State, sim: &Sim, times: Vec<u64>, samples: usize) {
    let events: Vec<(Event, u64)> = sim.history.iter().cloned().zip(times).collect();
    let replay = || {
        let mut state = start.clone();
        for (event, now_us) in &events {
            state = reduce(&state, event.clone(), *now_us).next;
        }
        state
    };
    let expected = replay();
    let samples = (0..samples)
        .map(|_| {
            let started = Instant::now();
            let state = replay();
            let elapsed = started.elapsed().as_nanos() as f64;
            assert!(state == expected, "a replay must give the same state");
            elapsed / events.len() as f64
        })
        .collect();
    let name = format!("{name}: {} events, for each event", events.len());
    print(&name, samples);
}

/// Replays the events of a long session: ten minutes with a probe every 200 ms, and
/// a window that changes every five seconds.
fn replay() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let start = sim.state.clone();
    sim.keep_history = usize::MAX;
    let mut times = Vec::new();
    for round in 0..120_u32 {
        for _ in 0..25 {
            sim.run(200 * MS);
            times.resize(sim.history.len(), sim.now);
        }
        sim.ui(UiEvent::DpiChanged(dpi(96 + (round % 4) * 24)));
        times.resize(sim.history.len(), sim.now);
    }
    print_replay("Replay", &start, &sim, times, 500);
}

/// Input is open, and the receiver takes requests. The last probe was answered now.
fn probed() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.support = BOTH;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(support::target()));
    sim.connect_sender(None);
    sim.pipeline(mirrorbridge_orchestrator::PipelineHealth::Healthy);
    sim.frame();
    for _ in 0..3 {
        serve(&mut sim);
        sim.wait(PROBE_INTERVAL_US);
    }
    serve(&mut sim);
    sim.confirm();
    assert!(sim.is_open());
    sim
}

/// The requested probe leaves and is answered at once.
fn serve(sim: &mut Sim) {
    let probe_id = requested(sim);
    let sent_us = sim.now;
    sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
}

fn requested(sim: &Sim) -> u64 {
    let view = sim.state.evidence_view().expect("connected");
    view.requested_probe.expect("requested")
}

fn probes() {
    let sim = probed();
    let stream = |sim: &Sim, event| Event::Stream {
        session_id: sim.session,
        stream_epoch: sim.stream_epoch(),
        event,
    };
    let stale = |state: &State| state.is_closed_by(ClosingCause::StreamStale);
    // A heartbeat is due at the same time (step S4).
    let is_probe = |effect: &Effect| matches!(effect, Effect::SendProbe { .. });
    let probe = |effects: &[Effect]| effects.iter().any(is_probe);

    grouped("Next deadline (groups of 100)", |_| {
        next_deadline(black_box(&sim.state))
    });
    grouped("Liveness evaluation (groups of 100)", |_| {
        black_box(&sim.state)
            .stream_conditions()
            .map(|c| c.assess())
    });

    let mut due = sim.clone();
    due.now += PROBE_INTERVAL_US;
    transition(
        "Probe: the next one is requested",
        &due,
        &Event::Tick,
        |_, effects| probe(effects),
    );
    let closed = stream(&due, StreamEvent::TransportClosed);
    transition(
        "Probe: one is due and the stream ends",
        &due,
        &closed,
        |next, _| next.evidence_view().is_none(),
    );
    due.send(Event::Tick);
    let probe_id = requested(&due);
    let sent_us = due.now;
    let event = stream(&due, StreamEvent::ProbeSent { probe_id, sent_us });
    transition("Probe: it was sent", &due, &event, |next, _| {
        !next.same_core(&due.state)
    });
    let mut waiting = due.clone();
    waiting.send(event);
    let answer = stream(&waiting, StreamEvent::ProbeAnswered { probe_id });
    transition("Probe: it was answered", &waiting, &answer, |next, _| {
        !next.same_core(&waiting.state)
    });
    let old = Event::Stream {
        session_id: sim.session,
        stream_epoch: sim.stream_epoch() - 1,
        event: StreamEvent::ProbeAnswered { probe_id },
    };
    transition(
        "Probe: an answer of an old epoch",
        &waiting,
        &old,
        |next, _| next.same_core(&waiting.state),
    );
    let mut answered = waiting.clone();
    answered.send(answer.clone());
    transition(
        "Probe: an answer arrives twice",
        &answered,
        &answer,
        |next, _| next.same_core(&answered.state),
    );

    let mut slow = waiting.clone();
    slow.now += SLOW_PROBE_US;
    transition(
        "Liveness: a slow probe closes input",
        &slow,
        &Event::Tick,
        |next, _| stale(next),
    );
    slow.send(Event::Tick);
    slow.wait(PROBE_INTERVAL_US);
    serve(&mut slow);
    slow.wait(PROBE_INTERVAL_US);
    let probe_id = requested(&slow);
    let sent_us = slow.now;
    slow.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    let event = stream(&slow, StreamEvent::ProbeAnswered { probe_id });
    transition(
        "Liveness: the second fast probe opens input",
        &slow,
        &event,
        |next, _| !stale(next),
    );
    let failed = PipelineReport {
        decoder: PartState::Failed,
        renderer: PartState::Working,
        ..PipelineReport::default()
    };
    let event = stream(&sim, StreamEvent::PipelineReported(failed));
    transition(
        "Pipeline: the decoder fails and input closes",
        &sim,
        &event,
        |next, _| stale(next),
    );
    let mut stalled = sim.clone();
    stalled.now += 60_000 * MS;
    transition(
        "Catch-up after a loop that stood still for 60 s",
        &stalled,
        &Event::Tick,
        |_, effects| {
            let starts = |effect: &Effect| matches!(effect, Effect::StartReceiver { .. });
            effects.iter().any(starts)
        },
    );
}

/// One hour of virtual time on a static screen, with a probe every 500 ms.
fn probe_replay() {
    let mut sim = probed();
    let start = sim.state.clone();
    sim.keep_history = usize::MAX;
    let mut times = Vec::new();
    for _ in 0..7_200 {
        sim.wait(PROBE_INTERVAL_US);
        times.resize(sim.history.len(), sim.now);
        serve(&mut sim);
        times.resize(sim.history.len(), sim.now);
    }
    assert!(sim.is_open());
    print_replay("One hour with probes", &start, &sim, times, 200);
}
