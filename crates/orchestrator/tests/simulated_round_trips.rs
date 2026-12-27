//! KI-23: what the 50 ms of a movement cost on a quiet screen.
//!
//! **This is a simulation in virtual time.** The network answers each probe after exactly
//! the same time, and nothing is ever late. The numbers show at which round trip the rules
//! of ADR-0002 (D4) and the time to live of a movement begin to conflict. They say nothing
//! about an iPhone, a receiver or a Wi-Fi network, and are never evidence for M4.
//!
//! ```sh
//! cargo test -p mirrorbridge-orchestrator --test simulated_round_trips -- --nocapture
//! ```

#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use mirrorbridge_contracts::{ControlCommand, CoordinateMode, RelativeMotion};
use mirrorbridge_orchestrator::{CommandOutcome, MOVE_TTL_US, TAP_TTL_US};
use stream_model::Model;
use support::{button, tap, Sim, E1_ON_REQUEST, MS};

const ROUND_TRIPS_MS: [u64; 13] = [10, 20, 30, 40, 49, 50, 51, 60, 80, 100, 150, 200, 250];
/// The press comes at each of these times after the last periodic probe was sent, so the
/// whole interval between two probes is covered evenly.
const PHASES: u64 = 50;
const PHASE: u64 = 10 * MS;
const DRAG: Option<u64> = Some(7);
/// A drag takes this long.
const LENGTH: u64 = 240 * MS;

/// A static picture. Every probe takes the same time, also those before the press.
fn quiet(round_trip: u64) -> Model {
    let mut model = Model::open(Sim::new(CoordinateMode::Both), E1_ON_REQUEST);
    model.latency = round_trip;
    model.run(3_000 * MS);
    model.clear();
    while model.probes.last().is_none_or(|p| p.sent_us.is_none()) {
        model.run(MS);
    }
    model
}

/// The backend needs up to a millisecond for each command.
fn go(model: &mut Model, duration: u64) {
    for _ in 0..duration / MS {
        model.run(MS);
        model.sim.answer_command();
        model.settle();
    }
}

fn submit(model: &mut Model, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
    let id = model.sim.submit(gesture_id, command);
    model.settle();
    id
}

#[derive(Debug, Default)]
struct Row {
    /// Time from the click to the dispatch of each tap that was sent.
    taps_us: Vec<u64>,
    /// Drags that reached the phone completely.
    drags: u64,
    /// Drags that began on the phone and were cancelled there.
    cancelled: u64,
    moves: u64,
    /// Movements that were refused, for any reason.
    lost_moves: u64,
    /// Taps and drags at a moment when input was closed.
    closed: u64,
}

fn tap_once(mut model: Model, row: &mut Row) {
    if !model.sim.is_open() {
        row.closed += 1;
        return;
    }
    let clicked = model.now;
    let id = submit(&mut model, None, tap());
    go(&mut model, 300 * MS);
    if model.sim.was_dispatched(id) {
        let (at, _) = model.sim.sent[0];
        assert!(at < clicked + TAP_TTL_US);
        row.taps_us.push(at - clicked);
    }
    assert_eq!(model.sim.releases(), 0);
}

fn drag_once(mut model: Model, mouse: u64, row: &mut Row) {
    if !model.sim.is_open() {
        row.closed += 1;
        return;
    }
    let motion = RelativeMotion {
        dx_counts: 1,
        dy_counts: 0,
    };
    let down = submit(&mut model, DRAG, button(true));
    let mut moves = Vec::new();
    for _ in 0..LENGTH / mouse {
        go(&mut model, mouse);
        moves.push(submit(
            &mut model,
            DRAG,
            ControlCommand::MoveRelative { motion },
        ));
    }
    let up = submit(&mut model, DRAG, button(false));
    go(&mut model, 400 * MS);

    let refused = |id: &&u64| matches!(model.sim.outcome(**id), Some(CommandOutcome::NotSent(_)));
    let lost = moves.iter().filter(refused).count() as u64;
    row.moves += moves.len() as u64;
    row.lost_moves += lost;
    let (began, ended) = (model.sim.was_dispatched(down), model.sim.was_dispatched(up));
    row.drags += u64::from(began && ended && lost == 0);
    row.cancelled += u64::from(began && !ended);
    // Nothing wrong is ever sent: a drag is complete, cancelled, or absent.
    assert!(!ended || (began && lost == 0));
    assert_eq!(model.sim.releases(), usize::from(began && !ended));
}

/// Taps, and drags with a mouse that reports each `mouse` microseconds.
fn measure(round_trip: u64, mouse: u64) -> Row {
    let mut row = Row::default();
    let start = quiet(round_trip);
    for phase in 0..PHASES {
        let mut model = start.clone();
        go(&mut model, phase * PHASE);
        tap_once(model.clone(), &mut row);
        drag_once(model, mouse, &mut row);
    }
    row.taps_us.sort_unstable();
    row
}

fn percentile(sorted: &[u64], percent: usize) -> u64 {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted.get(rank.saturating_sub(1)).map_or(0, |us| us / MS)
}

/// The table for `docs/phase-1b3-s2-design.md`.
#[test]
fn ki_23_simulated_round_trips() {
    println!("SIMULATION in virtual time, no device evidence");
    println!("mouse, RTT ms | taps sent, at once, P50, P95 of the rest in ms | drags complete, cancelled | moves lost | closed");
    for mouse in [MS, 8 * MS] {
        for round_trip in ROUND_TRIPS_MS {
            let row = measure(round_trip * MS, mouse);
            let at_once = row.taps_us.partition_point(|us| *us == 0);
            let waited = &row.taps_us[at_once..];
            println!(
                "{:4} Hz {round_trip:3} | {:2}/{PHASES} {at_once:2} {:3} {:3} | {:2} {:2} | {:4}/{:4} | {:2}",
                1_000_000 / mouse,
                row.taps_us.len(),
                percentile(waited, 50),
                percentile(waited, 95),
                row.drags,
                row.cancelled,
                row.lost_moves,
                row.moves,
                row.closed / 2,
            );
            // A probe that takes 250 ms is slow, and closes input (ADR-0002).
            assert_eq!(row.closed, if round_trip < 250 { 0 } else { 2 * PHASES });
            if round_trip <= 40 {
                let all = (PHASES as usize, PHASES, 0);
                assert_eq!((row.taps_us.len(), row.drags, row.lost_moves), all);
            }
        }
    }
}

/// Where a gesture that has to wait for a whole round trip begins to fail. The probe
/// leaves after a millisecond, and the first movement needs the slot after the press.
#[test]
fn ki_23_simulated_thresholds() {
    const SLOT: u64 = 8_334;
    const LEAVES: u64 = MS;
    for mouse in [MS, 8 * MS] {
        for round_trip in (30..=70).map(|ms| ms * MS) {
            let mut model = quiet(round_trip);
            go(&mut model, 300 * MS);
            let mut row = Row::default();
            drag_once(model, mouse, &mut row);
            // The first movement comes one interval of the mouse after the press.
            let expires = mouse + MOVE_TTL_US;
            let pressed = LEAVES + round_trip;
            let complete = pressed + SLOT < expires;
            let cancelled = !complete && pressed < expires;
            let expected = (u64::from(complete), u64::from(cancelled));
            assert_eq!((row.drags, row.cancelled), expected, "{round_trip} {mouse}");
        }
    }
    for round_trip in (190..=210).map(|ms| ms * MS) {
        let mut model = quiet(round_trip);
        go(&mut model, 300 * MS);
        let mut row = Row::default();
        tap_once(model, &mut row);
        let sent = LEAVES + round_trip < TAP_TTL_US;
        assert_eq!(row.taps_us.len(), usize::from(sent), "{round_trip}");
    }
}
