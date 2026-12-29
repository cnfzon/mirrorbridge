//! P1B2-P08-02: a failed release, a lost heartbeat and `Disconnected` together, with the real
//! actor, the real heartbeat and the mock. Level 2 has one story for each order that an actor can
//! produce. Level 3 has random stories, and it writes down which orders really occurred: an order
//! that never occurs is reported as such and never as passed.

mod support;

#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;

use std::cell::RefCell;
use std::collections::BTreeMap;

use mirrorbridge_contracts::{
    ControlError, ControlState, CoordinateMode, Delivery, ErrorKind, RecoveryReason, StreamState,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{ControlEvent, Effect, Event, Subsystem, UiEvent};
use proptest::prelude::*;
use proptest::sample::select;
use rig::{Mark, Method, Rig};
use support::{button, dpi, key, MS};

const S: u64 = 1_000 * MS;
const SEED: u64 = 0x4D42_0B35;

/// How the heartbeat gets lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beat {
    /// The backend does not answer at all. Each check ends after 1,500 ms.
    Hangs,
    /// It answers with this error.
    Fails(ErrorKind),
    /// It is fine. Only the other two failures happen.
    Works,
}

/// How a release goes from the beginning of the story up to the end of the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Release {
    Works,
    Hangs,
    Fails(ErrorKind),
}

/// Times are relative to the end of the third check, in microseconds.
#[derive(Debug, Clone, Copy)]
struct Story {
    mode: CoordinateMode,
    /// A command has an unknown result from before. Its release already goes wrong.
    in_doubt: bool,
    is_held: bool,
    beat: Beat,
    release: Release,
    /// The phone closes the link.
    cut: Option<i64>,
    /// The window changes its scaling, so a release is needed.
    poke: Option<i64>,
    /// How long nobody polls the actor from the end of the third check on.
    sleeps_us: u64,
}

const QUIET: Story = Story {
    mode: CoordinateMode::Both,
    in_doubt: false,
    is_held: true,
    beat: Beat::Hangs,
    release: Release::Fails(ErrorKind::Timeout),
    cut: None,
    poke: None,
    sleeps_us: 0,
};

/// When the reducer heard of each failure of the old connection, as places in the list of its
/// transitions. The judge counts the checks itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Heard {
    release: Option<usize>,
    heartbeat: Option<usize>,
    gone: Option<usize>,
}

impl Heard {
    fn read(rig: &Rig, epoch: u64) -> Self {
        let mut heard = Self::default();
        let mut failed_checks = 0;
        let stage = rig.stage();
        for (index, (_, events)) in stage.batches.iter().enumerate() {
            for event in events {
                let Event::Control {
                    control_epoch,
                    event,
                    ..
                } = event
                else {
                    continue;
                };
                if *control_epoch != epoch {
                    continue;
                }
                match event {
                    ControlEvent::StateRead { result, .. } => {
                        failed_checks = if result.is_ok() { 0 } else { failed_checks + 1 };
                        if failed_checks == 3 {
                            heard.heartbeat.get_or_insert(index);
                        }
                    }
                    ControlEvent::HealthChecked { .. } => failed_checks = 0,
                    ControlEvent::CleanupFinished { result: Err(_), .. } => {
                        heard.release.get_or_insert(index);
                    }
                    ControlEvent::Observed(snapshot) if snapshot.connection_ended() => {
                        heard.gone.get_or_insert(index);
                    }
                    _ => {}
                }
            }
        }
        heard
    }

    /// Such as `release < heartbeat = gone`.
    fn order(self) -> String {
        let mut all = [
            (self.release, "release"),
            (self.heartbeat, "heartbeat"),
            (self.gone, "gone"),
        ];
        all.sort();
        let mut text = String::new();
        let mut last = None;
        for (index, name) in all {
            let Some(index) = index else { continue };
            if let Some(last) = last {
                text += if last == index { " = " } else { " < " };
            }
            text += name;
            last = Some(index);
        }
        text
    }
}

fn connects(rig: &Rig) -> Vec<u64> {
    rig.times(|m| m == Method::Connect, Mark::Called)
}

/// Runs until two checks in a row have failed, and says when the third one ends if nothing
/// comes between: checks begin 1,000 ms after each other, and one that hangs has 1,500 ms.
fn third_check_ends(rig: &mut Rig, story: &Story) -> u64 {
    let limit = rig.now() + 20 * S;
    while rig.stage().state.failed_checks() != Some(2) {
        rig.run(10 * MS);
        assert!(rig.now() < limit, "{story:?}\n{}", rig.story());
    }
    let began = rig.times(|m| m == Method::Health, Mark::Called);
    if story.beat == Beat::Hangs {
        // The third one began at the moment in which the second one was given up.
        began.last().expect("a check") + 1_500 * MS
    } else {
        began.last().expect("a check") + S + MS
    }
}

fn is_lost(rig: &Rig) -> bool {
    let status = rig.stage().state.retry_status(Subsystem::Control);
    let status = status.expect("a session");
    status.next_start_us.is_some() || status.automatic_starts > 0
}

/// Lets the time pass. As soon as the old connection is given up, the phone is well again, so
/// the next connection works. Stops when that one begins.
fn go(rig: &mut Rig, end: u64) {
    while rig.now() < end && connects(rig).is_empty() {
        rig.run((10 * MS).min(end - rig.now()));
        if is_lost(rig) {
            let mut stage = rig.stage();
            stage.stuck = rig::Stuck::default();
            stage.health_fails = None;
            stage.planned.clear();
        }
    }
}

/// Plays the story up to two seconds after the new connection, and returns the order.
fn play(story: Story) -> Result<String, TestCaseError> {
    let mut rig = Rig::active(story.mode, |_| {});
    let fail = |rig: &Rig| {
        let mut stage = rig.stage();
        match story.release {
            Release::Works => {}
            Release::Hangs => stage.stuck.release = true,
            Release::Fails(kind) => {
                let error = ControlError::not_sent(kind);
                stage.planned = vec![(Method::Release, Err(error)); 8];
            }
        }
    };
    if story.is_held {
        rig.begin(Some(1), button(true));
        rig.run(20 * MS);
    }
    if story.in_doubt {
        fail(&rig);
        let error = ControlError::new(ErrorKind::Transient, Delivery::Unknown);
        rig.stage().errors.push_back(error);
        rig.begin(None, key(true));
        rig.run(1_100 * MS);
        prop_assert!(rig.state().doubt().is_some());
    }
    let doubt = rig.state().doubt().cloned();
    let old = rig.state().control_epoch().expect("a connection");
    let stream_epoch = rig.state().stream_epoch();
    let sent = rig.executions();
    rig.clear();
    {
        let mut stage = rig.stage();
        match story.beat {
            Beat::Hangs => stage.stuck.health = true,
            Beat::Fails(kind) => stage.health_fails = Some(kind),
            Beat::Works => {}
        }
    }
    let end = if story.beat == Beat::Works {
        rig.now() + 2 * S
    } else {
        third_check_ends(&mut rig, &story)
    };
    fail(&rig);
    let at = |offset: Option<i64>| offset.map(|offset| end.saturating_add_signed(offset));
    let mut steps = [(at(story.cut), 0), (at(story.poke), 1), (Some(end), 2)];
    steps.sort();
    for (at, what) in steps {
        let Some(at) = at else { continue };
        // The clock may reach the moment before the actor looks, as in a race.
        if at > rig.now() {
            go(&mut rig, at - 1);
            rig.clock.advance_by(1);
        }
        if !connects(&rig).is_empty() {
            break;
        }
        match what {
            0 => rig.fault(Fault::Disconnect),
            1 => rig.ui(UiEvent::DpiChanged(dpi(144))),
            _ => rig.clock.advance_by(story.sleeps_us),
        }
        if what == 2 {
            rig.settle();
        }
    }
    rig.settle();
    let now = rig.now();
    go(&mut rig, now + 10 * S);
    if !is_lost(&rig) {
        // Nothing ended the connection: a doubt keeps it, or every release worked.
        prop_assert!(story.beat == Beat::Works && story.cut.is_none());
        return Ok(String::from("the connection stays"));
    }
    let limit = rig.now() + 5 * S;
    while connects(&rig).is_empty() && rig.now() < limit {
        rig.run(10 * MS);
    }
    rig.run(2 * S);

    let state = rig.state();
    let view = state.snapshot().expect("a session");
    let status = state.retry_status(Subsystem::Control).expect("a session");
    prop_assert_eq!(connects(&rig).len(), 1, "{}", rig.story());
    prop_assert_eq!((status.automatic_starts, status.used_attempts), (1, 1));
    prop_assert_eq!(status.next_start_us, None);
    let connected = connects(&rig)[0];
    let first = |method| {
        let times = rig.times(|m| m == method, Mark::Called);
        times.into_iter().find(|at| *at >= connected)
    };
    prop_assert!(first(Method::Release).is_some());
    prop_assert!(first(Method::Release) < first(Method::Health));
    let closes = rig.times(|m| m == Method::Disconnect, Mark::Called);
    prop_assert!(closes.len() <= 1, "one for each connection");
    prop_assert_eq!(rig.phone().pressed(), 0);
    prop_assert_eq!(rig.executions(), 0, "{} were sent before", sent);
    prop_assert_eq!(state.doubt().cloned(), doubt);
    prop_assert!(!(rig.is_open() && story.in_doubt));
    if story.in_doubt {
        prop_assert_eq!(view.control.state, ControlState::Recovering);
        prop_assert_eq!(
            view.control.recovery,
            Some(RecoveryReason::UnknownOperation)
        );
    } else {
        prop_assert_eq!(view.control.state, ControlState::Ready);
    }
    // After a longer sleep the evidence of the stream is old, and that is its own affair.
    if story.sleeps_us <= 100 * MS {
        prop_assert!(
            rig.is_open() != story.in_doubt,
            "{:?}",
            state.closing_causes()
        );
        prop_assert_eq!(view.presentation.stream, StreamState::Live);
        prop_assert_eq!(state.stream_epoch(), stream_epoch);
        let stream = state.retry_status(Subsystem::Stream).expect("a session");
        prop_assert_eq!((stream.automatic_starts, stream.used_attempts), (0, 0));
        let is_receiver = |(_, e): &(u64, Effect)| matches!(e, Effect::StartReceiver { .. });
        prop_assert!(!rig.stage().performed.iter().any(is_receiver));
    }
    rig.check();
    rig.check_replay();
    Ok(Heard::read(&rig, old).order())
}

fn plays(story: Story, order: &str) {
    let found = play(story).unwrap_or_else(|error| panic!("{story:?}: {error}"));
    assert_eq!(found, order, "{story:?}");
}

// --- Level 2 ------------------------------------------------------------------------------

const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

/// The third check fails, so the link gets its last release, and that one fails too. Then the old
/// link is closed, and its channel with it: a report that comes later is not heard by anybody.
#[test]
fn p1b2_p08_02_the_heartbeat_and_then_the_release() {
    for mode in MODES {
        for in_doubt in [false, true] {
            for cut in [None, Some(500_000)] {
                let story = Story {
                    mode,
                    is_held: mode != CoordinateMode::Absolute,
                    in_doubt,
                    cut,
                    ..QUIET
                };
                let order = if in_doubt {
                    "release < heartbeat"
                } else {
                    "heartbeat < release"
                };
                plays(story, order);
            }
        }
    }
}

/// Every other order that an actor can produce, each with one story.
#[test]
fn p1b2_p08_02_every_order_of_an_actor() {
    let hangs = Release::Hangs;
    let fails = Release::Fails(ErrorKind::Transient);
    let (slow, quick) = (Beat::Hangs, Beat::Fails(ErrorKind::Transient));
    for (beat, in_doubt, release, cut, poke, order) in [
        // The report comes while the last release runs. Whatever that one says is stale then.
        (
            slow,
            false,
            hangs,
            300_000,
            None,
            "heartbeat < gone < release",
        ),
        (
            slow,
            false,
            fails,
            1_000,
            None,
            "heartbeat < gone = release",
        ),
        // The old link is closing already.
        (
            slow,
            false,
            fails,
            1_500,
            None,
            "heartbeat < release < gone",
        ),
        // The channel is read before a check that hangs is given up.
        (slow, false, fails, 0, None, "gone < heartbeat"),
        (quick, false, fails, 0, None, "gone = heartbeat"),
        // The release for the new scaling fails before the third check has ended.
        (
            slow,
            false,
            fails,
            -499_500,
            Some(-500_500),
            "gone = release",
        ),
        (
            slow,
            false,
            fails,
            -499_000,
            Some(-500_500),
            "release < gone",
        ),
        (
            slow,
            false,
            hangs,
            -400_000,
            Some(-500_000),
            "gone < release",
        ),
        // Only a doubt keeps the link after a failed release, so the check can still fail.
        (quick, true, fails, 0, None, "release < gone = heartbeat"),
        (slow, true, fails, 300, None, "release < heartbeat < gone"),
        (slow, true, fails, -1, None, "release < gone < heartbeat"),
    ] {
        let story = Story {
            beat,
            in_doubt,
            release,
            cut: Some(cut),
            poke,
            ..QUIET
        };
        plays(story, order);
    }
}

// --- Level 3 ------------------------------------------------------------------------------

fn stories() -> impl Strategy<Value = Story> {
    let kinds = || {
        select(vec![
            ErrorKind::Timeout,
            ErrorKind::Transient,
            ErrorKind::Internal,
        ])
    };
    let beat = prop_oneof![
        4 => Just(Beat::Hangs),
        4 => kinds().prop_map(Beat::Fails),
        1 => Just(Beat::Works),
    ];
    let release = prop_oneof![
        5 => kinds().prop_map(Release::Fails),
        3 => Just(Release::Hangs),
        1 => Just(Release::Works),
    ];
    // Near the third check, near the end of the release after it, and anywhere.
    let time = || {
        prop_oneof![
            4 => -2_i64..=2,
            3 => -2_100_i64..=2_100,
            2 => 999_000_i64..=1_001_000,
            3 => -1_600_000_i64..=1_600_000,
        ]
    };
    let maybe = |times: BoxedStrategy<i64>| prop::option::weighted(0.75, times);
    let sleep = prop_oneof![
        6 => Just(0_u64),
        1 => 1..=2 * MS,
        1 => 1..=3 * S,
        1 => 1..=600 * S,
    ];
    let cut = maybe(time().boxed());
    let poke = prop::option::weighted(0.4, time());
    (
        select(MODES.to_vec()),
        prop::bool::weighted(0.4),
        any::<bool>(),
        beat,
        release,
        cut,
        poke,
        sleep,
    )
        .prop_map(
            |(mode, in_doubt, is_held, beat, release, cut, poke, sleeps_us)| Story {
                mode,
                in_doubt,
                is_held: is_held && mode != CoordinateMode::Absolute,
                beat,
                release,
                cut,
                poke,
                sleeps_us,
            },
        )
}

/// Whatever the order: one request, one start, one charge, the release first, the doubt as
/// before, and a stream that notices nothing.
#[test]
fn p1b2_p08_02_random_stories_and_the_orders_that_occur() {
    let read = |name: &str| std::env::var(name).ok()?.parse().ok();
    let cases = read("RETRY_CASES").map_or(100_000, |cases: u64| cases as u32);
    let seed = read("RETRY_SEED").unwrap_or(SEED);
    let orders = RefCell::new(BTreeMap::<String, u32>::new());
    runner::check(file!(), seed, "P1B2-P08-02", cases, stories(), |story| {
        let order = play(story)?;
        *orders.borrow_mut().entry(order).or_default() += 1;
        Ok(())
    });
    let orders = orders.borrow();
    for (order, count) in orders.iter() {
        println!("  {count:>7} {order}");
    }
    // Two calls never run together, so their answers never share a transition.
    assert!(!orders
        .keys()
        .any(|order| order.contains("release = heartbeat")));
    // A check never begins on a link that is gone, and one that waits is forgotten.
    assert!(!orders.contains_key("gone < release < heartbeat"));
    if cases >= 100_000 {
        for order in [
            "heartbeat < release",
            "heartbeat < release < gone",
            "heartbeat < gone < release",
            "gone = heartbeat < release",
            "gone < heartbeat < release",
            "gone < release",
            "release < gone",
            "release < heartbeat < gone",
            "release < gone < heartbeat",
            "release < gone = heartbeat",
        ] {
            assert!(orders.get(order) >= Some(&100), "{order} is too rare");
        }
    }
}
