//! RT-04-22 through the actor: every subset and order of a completion, a timeout, a lock, a
//! disconnect, a stop and a change of the geometry in the same moment. `batch.rs` compares
//! the transitions of the reducer with a reference. Here the real channel, the inbox and the
//! future of the command deliver the events.

#[path = "support/rig.rs"]
mod rig;
mod support;

use std::collections::HashMap;

use mirrorbridge_contracts::{CoordinateMode, Delivery};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{Report, UiEvent, UserEvent};
use rig::{finish, Mark, Method, Rig};
use support::{button, dpi, tap, MS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Ready {
    Completion,
    Timeout,
    Lock,
    Disconnect,
    Stop,
    Geometry,
}

const ALL: [Ready; 6] = [
    Ready::Completion,
    Ready::Timeout,
    Ready::Lock,
    Ready::Disconnect,
    Ready::Stop,
    Ready::Geometry,
];

/// Everything that must not depend on the order.
#[derive(Debug, Clone, PartialEq)]
struct Outcome {
    delivery: Option<Delivery>,
    /// When the future was dropped, after the moment.
    dropped: Vec<u64>,
    causes: String,
    waiting: String,
    requests: usize,
    releases: usize,
    executions: usize,
    unknown: usize,
    ended: bool,
    pressed: usize,
}

/// A press runs and a tap waits. Everything in `order` happens in one moment, and the
/// actor is polled after it.
fn run(order: &[Ready]) -> Outcome {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.stage().is_manual = true;
    let running = rig.begin(Some(7), button(true));
    let start = rig.times(|m| matches!(m, Method::Execute(_)), Mark::Called)[0];
    // Without the timeout, everything happens 100 ms before it. The wait keeps the
    // evidence of the picture equally old.
    let is_late = order.contains(&Ready::Timeout);
    rig.run_until(start + (1_500 - if is_late { 1 } else { 100 }) * MS);
    let waiting = rig.submit(None, tap()).expect("room");
    rig.settle();
    rig.clear();
    let moment = rig.now() + if is_late { MS } else { 0 };
    // The time passes, and nobody polls the actor. The timeout is due from here on, so its
    // place in the order says nothing, and that is what the ADR demands.
    rig.clock.advance_to(moment);
    for ready in order {
        match ready {
            Ready::Completion => finish(&rig.shared),
            Ready::Timeout => {}
            Ready::Lock => rig.fault(Fault::DeviceLocked),
            Ready::Disconnect => rig.fault(Fault::Disconnect),
            Ready::Stop => rig.user(UserEvent::Stop),
            Ready::Geometry => rig.ui(UiEvent::DpiChanged(dpi(144))),
        }
    }
    rig.settle();
    let causes = format!("{:?}", rig.state().closing_causes());
    rig.run(900 * MS);
    rig.check();
    rig.check_replay();
    let is_execute = |m| matches!(m, Method::Execute(_));
    let dropped = rig.times(is_execute, Mark::Dropped);
    let ids: std::collections::BTreeSet<_> =
        rig.cleanups(moment).iter().map(|(id, _)| *id).collect();
    // The next connection releases too, but that is another story.
    let connects = rig.times(|m| m == Method::Connect, Mark::Called);
    let until = connects.first().copied().unwrap_or(u64::MAX);
    let mut releases = rig.times(|m| m == Method::Release, Mark::Called);
    releases.retain(|at| *at < until);
    let ended = !rig.is_live();
    Outcome {
        delivery: rig.delivery(running),
        dropped: dropped.iter().map(|at| at - moment).collect(),
        causes,
        waiting: format!("{:?}", rig.outcome(waiting)),
        requests: ids.len(),
        releases: releases.len(),
        executions: rig.executions(),
        unknown: rig.reports(Report::UnknownResult),
        ended,
        pressed: rig.phone().pressed(),
    }
}

/// What ADR-0004, points 3 and 4, say about a subset.
fn check(subset: &[Ready], outcome: &Outcome) {
    let has = |ready| subset.contains(&ready);
    let completed = has(Ready::Completion);
    let zero =
        has(Ready::Timeout) || has(Ready::Lock) || has(Ready::Disconnect) || has(Ready::Stop);
    let (delivery, dropped): (_, &[u64]) = match (completed, zero) {
        (true, _) => (Delivery::BackendAcknowledged, &[]),
        (false, true) => (Delivery::Unknown, &[0]),
        // 100 ms are left until its own limit, and that comes before the 500 ms of a
        // geometry change.
        (false, false) => (Delivery::Unknown, &[100 * MS]),
    };
    assert_eq!(outcome.delivery, Some(delivery), "{subset:?}");
    assert_eq!(outcome.dropped, dropped, "{subset:?}");
    assert_eq!(outcome.unknown, usize::from(!completed), "{subset:?}");
    assert_eq!(outcome.ended, has(Ready::Stop), "{subset:?}");
    // A command that ended in time does not run into its timeout.
    let harmless = [Ready::Completion, Ready::Timeout];
    let closes = !completed || subset.iter().any(|ready| !harmless.contains(ready));
    // The waiting tap runs only if nothing closed input.
    let runs = usize::from(completed && !closes);
    assert_eq!(outcome.executions, runs, "{subset:?}");
    if closes && !has(Ready::Disconnect) {
        assert_eq!(outcome.requests, 1, "{subset:?}: one cleanup");
        assert_eq!(outcome.pressed, 0, "{subset:?}");
    }
    if has(Ready::Disconnect) {
        assert_eq!(outcome.releases, 0, "{subset:?}: the link is gone");
    }
}

fn permutations(items: &mut Vec<Ready>, from: usize, visit: &mut dyn FnMut(&[Ready])) {
    if from == items.len() {
        return visit(items);
    }
    for index in from..items.len() {
        items.swap(from, index);
        permutations(items, from + 1, visit);
        items.swap(from, index);
    }
}

/// A phone without a link reports no lock, so a lock after the disconnect never becomes an
/// event. The mock behaves like that. `batch.rs` has this order with both events.
fn arrives(order: &[Ready]) -> Vec<Ready> {
    let place = |ready| order.iter().position(|other| *other == ready);
    let is_mute = place(Ready::Disconnect)
        .zip(place(Ready::Lock))
        .is_some_and(|(disconnect, lock)| disconnect < lock);
    let mut subset = order.to_vec();
    subset.retain(|ready| !(is_mute && *ready == Ready::Lock));
    subset.sort();
    subset
}

#[test]
fn rt_04_22_every_subset_in_every_order_gives_the_same_result() {
    let mut runs = 0;
    let mut outcomes: HashMap<Vec<Ready>, Outcome> = HashMap::new();
    for mask in 0..64_u32 {
        let subset = ALL.iter().enumerate();
        let subset = subset.filter(|(bit, _)| mask & (1 << bit) != 0);
        let mut subset: Vec<Ready> = subset.map(|(_, ready)| *ready).collect();
        permutations(&mut subset, 0, &mut |order| {
            let outcome = run(order);
            let arrived = arrives(order);
            check(&arrived, &outcome);
            let expected = outcomes.entry(arrived).or_insert_with(|| outcome.clone());
            assert_eq!(outcome, *expected, "{order:?}");
            runs += 1;
        });
    }
    assert_eq!((outcomes.len(), runs), (64, 1_957));
}
