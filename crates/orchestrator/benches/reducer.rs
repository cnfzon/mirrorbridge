//! CPU time of the reducer. Run it with `cargo bench -p mirrorbridge-orchestrator`.
//!
//! This is a baseline of pure computation on the machine that runs it. It contains
//! no I/O, no queue, no thread switch and no phone, so it says nothing about the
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

use mirrorbridge_contracts::{BackendEventKind, CoordinateMode, SessionLifecycle};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    admit, reduce, ClosingCause, ClosingCauses, ControlEvent, Effect, Event, State, StreamEvent,
    UiEvent, MAX_EFFECTS,
};
use support::{acknowledgement, dpi, motion, tap, Sim, MS};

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

    replay();

    println!();
    println!("State: {} bytes", size_of::<State>());
    println!("Event: {} bytes", size_of::<Event>());
    println!("Effect: {} bytes", size_of::<Effect>());
    println!("Limit of effects in one transition: {MAX_EFFECTS}");
}

/// Replays the events of a long session: ten minutes with a probe every 200 ms, and
/// a window that changes every five seconds.
fn replay() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let start = sim.state.clone();
    sim.keep_history = usize::MAX; // All of them.;
    let mut times = Vec::new();
    for round in 0..120_u32 {
        for _ in 0..25 {
            sim.run(200 * MS);
            times.resize(sim.history.len(), sim.now);
        }
        sim.ui(UiEvent::DpiChanged(dpi(96 + (round % 4) * 24)));
        times.resize(sim.history.len(), sim.now);
    }
    let events: Vec<(Event, u64)> = sim.history.iter().cloned().zip(times).collect();
    let replay = || {
        let mut state = start.clone();
        for (event, now_us) in &events {
            state = reduce(&state, event.clone(), *now_us).next;
        }
        state
    };
    let expected = replay();
    let samples = (0..500)
        .map(|_| {
            let started = Instant::now();
            let state = replay();
            let elapsed = started.elapsed().as_nanos() as f64;
            assert!(state == expected, "a replay must give the same state");
            elapsed / events.len() as f64
        })
        .collect();
    let name = format!("Replay of {} events, for each event", events.len());
    print(&name, samples);
}
