//! What a late wakeup costs (ADR-0002, point 8). The lateness is injected into the timer of
//! the actor in virtual time. So these numbers follow from the design, and they say nothing
//! about how late Windows really is `[VERIFY_ON_DEVICE]`.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{CoordinateMode, Delivery};
use mirrorbridge_orchestrator::{Effect, Report, UiEvent, UserEvent};
use rig::{Mark, Method, Rig, Stuck};
use support::{button, dpi, tap, MS};

const LATENESS_MS: [u64; 16] = [
    0, 1, 5, 10, 20, 40, 47, 49, 50, 51, 100, 250, 500, 1_000, 1_500, 2_000,
];

fn set_late(rig: &Rig, late_ms: u64) {
    *rig.late_us.lock().expect("no panic") = late_ms * MS;
}

/// The network is cut at `phase` after a probe, on a quiet screen. Returns the time until
/// input closed, in microseconds. If the user taps meanwhile, the probes on request make
/// it shorter.
fn closure(phase_us: u64, late_ms: u64, is_used: bool) -> u64 {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().probe_latency = Some(MS); // An almost ideal link.
    set_late(&rig, late_ms);
    rig.run(3_000 * MS);
    let is_open = rig.is_open();
    rig.run(phase_us);
    if !is_open || !rig.is_open() {
        // So late that the answers of a working link do not count any more.
        assert!(late_ms >= 250, "{late_ms}");
        return 0;
    }
    rig.stage().probe_latency = None;
    rig.clear();
    let cut = rig.now();
    for _ in 0..20 {
        if is_used {
            rig.submit(None, tap()).expect("room");
        }
        rig.run(130 * MS);
    }
    rig.run(3_000 * MS);
    let closed = rig.stage().gates.first().copied().expect("input closed");
    assert!(!closed.1);
    // D4: a new effect needs an answer to a probe that is less than 250 ms old.
    let starts = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called);
    assert!(starts.iter().all(|at| *at < cut + 250 * MS), "{starts:?}");
    rig.check();
    rig.check_replay();
    closed.0 - cut
}

/// `probe interval + slow-probe threshold`, and each of the two timers can be late.
#[test]
fn a_cut_network_closes_input_within_the_budget_up_to_50_ms_of_lateness() {
    println!("late [ms] | worst closure [ms] | within 850 ms");
    for late_ms in LATENESS_MS {
        let worst = (0..=560).map(|phase| {
            if phase % 10 == 0 {
                assert!(closure(phase * MS, late_ms, true) <= (750 + 2 * late_ms + 1) * MS);
            }
            closure(phase * MS, late_ms, false)
        });
        let worst = worst.max().expect("a phase");
        let within = worst <= 850 * MS;
        if worst == 0 {
            println!("{late_ms:>9} | input does not stay open on a working link either");
            continue;
        }
        println!("{late_ms:>9} | {:>18} | {within}", worst.div_ceil(MS));
        assert!(worst <= (750 + 2 * late_ms + 1) * MS, "{late_ms}: {worst}");
        if late_ms < 50 {
            assert!(within, "{late_ms} ms late: {worst}");
        }
        if (51..250).contains(&late_ms) {
            assert!(!within, "the budget has no reserve: {worst}");
        }
    }
}

/// The process sleeps once, at the worst moment, and time jumps over several deadlines.
#[test]
fn one_stall_delays_the_closure_by_its_length_at_most() {
    for late_ms in LATENESS_MS {
        for before in (0..800).step_by(40) {
            let mut rig = Rig::active(CoordinateMode::Both, |_| {});
            rig.run(1_000 * MS);
            rig.stage().probe_latency = None;
            rig.clear();
            let cut = rig.now();
            rig.run(before * MS);
            let waiting = rig.submit(None, tap()).ok();
            rig.stall(late_ms * MS);
            rig.run(3_000 * MS);
            let (closed, _) = rig.stage().gates[0];
            let latency = (closed - cut) / MS;
            assert!(latency <= 771 + late_ms, "{before}, {late_ms}: {latency}");
            assert!(waiting.is_none_or(|id| rig.outcome(id).is_some()));
            rig.check();
            rig.check_replay();
        }
    }
}

#[test]
fn a_late_timer_delays_the_end_of_a_command_only_by_its_lateness() {
    for late_ms in LATENESS_MS {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().stuck.execute = true;
        let id = rig.begin(Some(7), button(true));
        let start = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)[0];
        set_late(&rig, late_ms);
        rig.run(5_000 * MS);
        let drops = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Dropped);
        // Very late probes close input before, and then the grace time ends it earlier.
        let limit = start + (1_500 + late_ms) * MS;
        assert!(drops[0] <= limit, "{late_ms}: {}", drops[0] - start);
        assert_eq!(
            (drops.len(), rig.delivery(id)),
            (1, Some(Delivery::Unknown))
        );
        rig.check();
        rig.check_replay();
    }
}

/// The three steps of a stop have limits of their own. The last one counts from the stop, so
/// late timers do not add up.
#[test]
fn a_stop_is_late_by_one_lateness_at_most() {
    for late_ms in LATENESS_MS {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().stuck = Stuck {
            release: true,
            disconnect: true,
            execute: true,
            ..Stuck::default()
        };
        rig.stage().receiver_stops = false;
        rig.begin(None, tap());
        set_late(&rig, late_ms);
        let start = rig.now();
        rig.user(UserEvent::Stop);
        rig.run(10_000 * MS);
        let (end, _) = rig.stage().ends[0];
        let duration = (end - start) / MS;
        assert!((2_000..=2_000 + late_ms).contains(&duration), "{duration}");
        assert_eq!(rig.reports(Report::ReleaseUnconfirmed), 1);
        rig.check();
        rig.check_replay();
    }
}

/// Events never stop, and no timer ever fires. The limits still hold, because every turn
/// looks at the clock.
#[test]
fn a_storm_of_events_does_not_starve_a_time_limit() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().stuck.execute = true;
    rig.begin(Some(7), button(true));
    let start = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)[0];
    set_late(&rig, 1_000_000);
    rig.clear();
    for step in 0..4_000_u32 {
        rig.ui(UiEvent::DpiChanged(dpi(96)));
        rig.ui(UiEvent::DpiChanged(dpi(96)));
        if step == 3_000 {
            rig.user(UserEvent::Stop);
        }
        rig.run(MS);
    }
    let drops = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Dropped);
    let late = drops[0] - (start + 1_500 * MS);
    assert!(late <= MS, "{late}");
    let probes = rig.stage().performed.clone();
    let probes: Vec<u64> = probes
        .iter()
        .filter(|(_, effect)| matches!(effect, Effect::SendProbe { .. }))
        .map(|(at, _)| *at)
        .collect();
    let gaps: Vec<u64> = probes.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(gaps.iter().all(|gap| *gap <= 501 * MS), "{gaps:?}");
    assert!(!rig.is_live());
    rig.check();
    rig.check_replay();
}

/// The actor reports how late it was. The shell can warn about a machine that is too slow.
#[test]
fn the_actor_measures_its_lateness() {
    for late_ms in [0, 1, 49, 100] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        set_late(&rig, late_ms);
        rig.run(1_000 * MS); // The timers from before are gone.
        rig.clear();
        rig.run(10_000 * MS);
        let turns = rig.stage().turns.clone();
        let late: Vec<u64> = turns.iter().map(|turn| turn.late_us).collect();
        assert_eq!(late.iter().max(), Some(&(late_ms * MS)));
        assert!(late.contains(&0), "a turn for an event is not late");
    }
}

/// Lateness does not add up over many probes, and an idle actor does little.
#[test]
fn an_idle_hour_drifts_by_one_lateness_for_each_probe_and_does_not_spin() {
    for late_ms in [0, 10, 49] {
        let mut rig = Rig::active(CoordinateMode::Both, |_| {});
        rig.stage().keeps_batches = false;
        set_late(&rig, late_ms);
        rig.clear();
        let polls = rig.polls;
        rig.run(600_000 * MS);
        let probes = |(_, effect): &&(u64, Effect)| matches!(effect, Effect::SendProbe { .. });
        let count = rig.stage().performed.iter().filter(probes).count() as u64;
        // A turn for the heartbeat can come in time for a probe whose own timer is late.
        let (fewest, most) = (600_000 / (500 + late_ms), 600_000 / 500);
        assert!(
            (fewest - 2..=most + 2).contains(&count),
            "{late_ms}: {count} for {fewest} to {most}"
        );
        let checks = rig.calls(Method::Health) as u64;
        let (fewest, most) = (600_000 / (1_000 + late_ms), 600_000 / 1_000);
        assert!(
            (fewest - 2..=most + 1).contains(&checks),
            "{late_ms}: {checks} for {fewest} to {most}"
        );
        assert_eq!(rig.stage().gates, [], "input never closed");
        let polls = rig.polls - polls;
        let turns = count + checks;
        assert!(polls <= turns * 8, "{polls} polls for {turns} reasons");
        rig.check();
    }
}
