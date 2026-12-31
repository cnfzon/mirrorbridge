//! CPU time of the recovery after an unknown result (step S6). Run it with
//! `cargo bench -p mirrorbridge-orchestrator --bench recovery`.
//!
//! The method and the limits are those of `reducer.rs`: pure computation on the machine that
//! runs it, no I/O, no actor and no phone. The bench checks that every transition does what its
//! name says.

// The world of the tests uses all of these, and a bench only a part.
#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;
use std::time::Instant;

use mirrorbridge_contracts::{
    BackendEventKind, CoordinateMode, Delivery, ErrorKind, OperationIsolation,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    next_deadline, reduce_batch, ControlEvent, Effect, Event, Path, RecoveryConfirmation,
    RecoveryQuestion, RecoveryStatus, Report, State, Way, PATH_A_US,
};
use support::{key, Sim, MS, YES};

const SAMPLES: usize = 200_000;
const GROUP: u32 = 100;
const LIMIT_US: u64 = 5_000 * MS;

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

/// The state after the event, and what has to be done.
type Outcome = (State, Vec<Effect>);

fn time(name: &str, sim: &Sim, events: &[Event], holds: impl Fn(&Outcome) -> bool) {
    let result = reduce_batch(&sim.state, events.to_vec(), sim.now);
    let outcome = (result.next, result.effects);
    assert!(holds(&outcome), "{name}: {events:?} {:?}", outcome.1);
    let run = || {
        let events = black_box(events.to_vec());
        let started = Instant::now();
        let result = reduce_batch(black_box(&sim.state), events, sim.now);
        let elapsed = started.elapsed();
        black_box(result);
        elapsed.as_nanos() as f64
    };
    for _ in 0..SAMPLES / 20 {
        run(); // Warm-up.
    }
    print(name, (0..SAMPLES).map(|_| run()).collect());
}

fn has((_, effects): &Outcome, what: fn(&Effect) -> bool) -> bool {
    effects.iter().any(what)
}

fn event(sim: &Sim, event: ControlEvent) -> Event {
    Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event,
    }
}

fn open(isolation: OperationIsolation) -> Sim {
    Sim::active_with(CoordinateMode::Both, |sim| {
        sim.isolation = isolation;
        sim.longest_us = Some(LIMIT_US);
    })
}

/// A command is in doubt, the first release has worked, and `after_us` have passed.
fn doubtful(isolation: OperationIsolation, after_us: u64) -> (Sim, u64) {
    let mut sim = open(isolation);
    let sequence = sim.lose_a_command();
    sim.run(after_us);
    (sim, sequence)
}

fn ended(sim: &Sim, command_sequence: u64) -> Event {
    let (sender, mut channel) = backend_events(sim.session, sim.control_epoch());
    sender.send(
        BackendEventKind::OperationEnded { command_sequence },
        sim.now,
    );
    event(sim, ControlEvent::Observed(Box::new(channel.read())))
}

fn answer(question: RecoveryQuestion) -> Event {
    Event::RecoveryConfirmed(Box::new(RecoveryConfirmation::new(question, YES, YES)))
}

fn main() {
    println!("| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |");
    println!("|---|---|---|---|---|---|");
    waiting();
    paths();
    an_hour();

    println!();
    println!("State: {} bytes", size_of::<State>());
    println!("Event: {} bytes", size_of::<Event>());
    println!("Effect: {} bytes", size_of::<Effect>());
    println!("RecoveryStatus: {} bytes", size_of::<RecoveryStatus>());
    println!("RecoveryQuestion: {} bytes", size_of::<RecoveryQuestion>());
    println!(
        "RecoveryConfirmation: {} bytes",
        size_of::<RecoveryConfirmation>()
    );
}

fn waiting() {
    let mut sim = open(OperationIsolation::NotGuaranteed);
    let sequence = sim.dispatch(None, key(true));
    let lost = ControlEvent::CommandFinished {
        sequence,
        delivery: Delivery::Unknown,
        error: Some(ErrorKind::Timeout.into()),
        longest_us: Some(LIMIT_US),
    };
    let lost = event(&sim, lost);
    time("A result is unknown", &sim, &[lost], |(state, _)| {
        state.doubt().is_some()
    });

    let (mut sim, sequence) = doubtful(OperationIsolation::NotGuaranteed, 1_000 * MS);
    sim.wait(1);
    time("Nothing is due in doubt", &sim, &[Event::Tick], |it| {
        it.0.doubt().is_some() && it.1.is_empty()
    });
    let samples = (0..SAMPLES / 10).map(|_| {
        let started = Instant::now();
        for _ in 0..GROUP {
            black_box(next_deadline(black_box(&sim.state)));
        }
        started.elapsed().as_nanos() as f64 / f64::from(GROUP)
    });
    print("Next deadline in doubt (groups of 100)", samples.collect());
    let recovery = (0..SAMPLES / 10).map(|_| {
        let started = Instant::now();
        for _ in 0..GROUP {
            black_box(black_box(&sim.state).recovery());
        }
        started.elapsed().as_nanos() as f64 / f64::from(GROUP)
    });
    print("What the window shows (groups of 100)", recovery.collect());
    let wrong = ended(&sim, sequence + 1);
    time("The end of another operation", &sim, &[wrong], |it| {
        it.0.doubt().is_some() && it.1.is_empty()
    });
}

fn paths() {
    let releases = |it: &Outcome| has(it, |effect| matches!(effect, Effect::Release { .. }));
    let (sim, sequence) = doubtful(OperationIsolation::NotGuaranteed, 1_000 * MS);
    let end = ended(&sim, sequence);
    time("A: the end is reported", &sim, &[end], releases);

    let (mut sim, _) = doubtful(OperationIsolation::Verified, PATH_A_US - 1);
    sim.now += 1;
    let closes = |it: &Outcome| has(it, |effect| matches!(effect, Effect::Disconnect { .. }));
    time("B: the time is over", &sim, &[Event::Tick], closes);

    let (mut sim, _) = doubtful(OperationIsolation::NotGuaranteed, LIMIT_US - 1);
    sim.now += 1;
    let asks = |it: &Outcome| has(it, |effect| matches!(effect, Effect::AskRecovery(_)));
    time("C: the user is asked", &sim, &[Event::Tick], asks);

    let (mut sim, _) = doubtful(OperationIsolation::NotGuaranteed, LIMIT_US);
    let question = sim.question().expect("a question");
    time("C: the user answers", &sim, &[answer(question)], releases);

    sim.auto.read_state = false;
    sim.confirm_recovery();
    time(
        "An answer that is used up",
        &sim,
        &[answer(question)],
        |it| it.0.doubt().is_some() && it.1.is_empty(),
    );
    let request_id = sim.state_request();
    let reading = ControlEvent::StateRead {
        request_id,
        began_us: sim.now,
        result: Ok(Box::new(sim.state_reading())),
    };
    let reading = event(&sim, reading);
    time(
        "The check ends the doubt",
        &sim,
        &[reading],
        |(_, effects)| effects.contains(&Effect::Report(Report::DoubtEnded(Path::User))),
    );
}

/// An hour in which nobody answers.
fn an_hour() {
    let (mut sim, _) = doubtful(OperationIsolation::NotGuaranteed, LIMIT_US);
    sim.clear();
    let started = Instant::now();
    sim.run(3_600_000 * MS);
    let elapsed = started.elapsed();
    let status = sim.state.recovery().expect("a doubt");
    assert_eq!(status.doubt, Some(Way::Offered));
    let asked = sim.log.iter();
    let asked = asked.filter(|(_, effect)| matches!(effect, Effect::AskRecovery(_)));
    println!();
    println!(
        "An hour in doubt: {} effects, {} new questions, {:.0} ms with the test world.",
        sim.log.len(),
        asked.count(),
        elapsed.as_secs_f64() * 1e3
    );
}
