//! Property tests: 100,000 random cases each, with a fixed seed.
//!
//! A case is a random mode and up to 24 random steps. One step is one or several
//! events, for example a second on a static screen. `Sim::step` checks the
//! invariants of the state after **every** transition of every case, so each
//! property here comes on top of them. A case is one random input and not a
//! separate test contract.
//!
//! `proptest` shrinks a failure to a small case and stores its seed next to this
//! file. Commit that file together with the fix.

#[path = "support/random.rs"]
mod random;
mod support;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt::Debug;
use std::time::Instant;

use mirrorbridge_contracts::{
    ControlState, CoordinateMode, Delivery, ErrorKind, InputGate, SessionLifecycle, SessionState,
};
use mirrorbridge_orchestrator::{
    next_deadline, reduce, ClosingCause, ClosingCauses, ControlEvent, Effect, Event,
    GeometryReading, StreamEvent, Subsystem, TargetConfirmation, UiEvent, UserEvent, MAX_EFFECTS,
    STOP_LIMIT_US,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::{FileFailurePersistence, RngAlgorithm, RngSeed, TestRunner};
use random::{mode, step, Step, World};
use support::{acknowledgement, dpi, key, other_target, Sim};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B02;
const MAX_STEPS: usize = 24;

/// Runs exactly `cases` cases and prints the count, so that a log proves it.
fn check_cases<S: Strategy>(
    name: &str,
    cases: u32,
    strategy: S,
    test: impl Fn(S::Value) -> Result<(), TestCaseError>,
) where
    S::Value: Debug,
{
    let started = Instant::now(); // Only for the report, never for a result.
    let passed = Cell::new(0_u32);
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(SEED),
        source_file: Some(file!()),
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..ProptestConfig::default()
    });
    let result = runner.run(&strategy, |value| {
        test(value)?;
        passed.set(passed.get() + 1);
        Ok(())
    });
    if let Err(error) = result {
        panic!("{name}: {error}");
    }
    println!(
        "{name}: {} cases, seed {SEED:#x}, {:.1} s",
        passed.get(),
        started.elapsed().as_secs_f64()
    );
    assert!(passed.get() >= cases);
}

fn check<S: Strategy>(name: &str, strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: Debug,
{
    check_cases(name, CASES, strategy, test);
}

/// How often something interesting happened. A property that never meets its own
/// condition would prove nothing.
struct Met(&'static str, Cell<u32>);

impl Met {
    const fn new(what: &'static str) -> Self {
        Self(what, Cell::new(0))
    }

    fn count(&self, met: bool) {
        self.1.set(self.1.get() + u32::from(met));
    }

    fn at_least(&self, times: u32) {
        println!("  {}: {} times", self.0, self.1.get());
        assert!(self.1.get() >= times, "{} is too rare", self.0);
    }
}

type Case = (CoordinateMode, bool, Vec<Step>);

fn case() -> impl Strategy<Value = Case> {
    (
        mode(),
        prop::bool::weighted(0.75),
        vec(step(), 1..=MAX_STEPS),
    )
}

fn play((mode, active, steps): &Case) -> World {
    let mut world = World::new(*mode, *active);
    world.play(steps);
    world.sim.send(Event::Tick); // The last step may have been a jump.
    world
}

/// An effect that acts on the phone or on a connection.
fn acts(effect: &Effect) -> bool {
    !matches!(
        effect,
        Effect::ReadState { .. }
            | Effect::ReadGeometry { .. }
            | Effect::PresentGeometry(_)
            | Effect::Report(_)
    )
}

/// P1 and P1B2-P13-02, -03. The checks are in `Sim::step`.
#[test]
fn p1_no_sequence_of_events_breaks_an_invariant() {
    let open = Met::new("input is open at the end");
    let running = Met::new("a command runs at the end");
    let states = Cell::new(0_u16);
    check("P1 invariants", case(), |case| {
        let world = play(&case);
        let view = world.sim.view();
        open.count(world.sim.is_open());
        running.count(
            view.control.state == ControlState::Ready
                && world.sim.admit(&world.sim.envelope(None, key(true)))
                    == Err(mirrorbridge_orchestrator::Refusal::Busy),
        );
        states.set(states.get() | 1 << (view.state as u8));
        // One transition is complete: without time or events, nothing follows.
        let again = reduce(&world.sim.state, Event::Tick, world.sim.now);
        prop_assert!(again.effects.is_empty());
        prop_assert_eq!(&again.next, &world.sim.state);
        Ok(())
    });
    open.at_least(CASES / 20);
    running.at_least(CASES / 1_000);
    assert_eq!(states.get().count_ones(), 8, "all session states were met");
}

#[test]
fn p2_active_and_an_open_gate_mean_the_same_with_control() {
    let active = Met::new("a session with control is Active");
    let degraded = Met::new("a session with control is not Active");
    check("P2 active and open", case(), |(mode, start, steps)| {
        let mut world = World::new(mode, start);
        for step in steps {
            world.apply(step);
            let view = world.sim.view();
            let is_active = view.state == SessionState::Active;
            let is_open = view.control.gate == InputGate::Open;
            if view.lifecycle != SessionLifecycle::Running {
                prop_assert!(!is_open);
            } else if view.control.state == ControlState::Disabled {
                prop_assert!(!is_open, "mirror-only");
            } else {
                prop_assert_eq!(is_active, is_open);
                active.count(is_active);
                degraded.count(!is_active);
            }
        }
        Ok(())
    });
    active.at_least(CASES);
    degraded.at_least(CASES);
}

/// Every kind of event that carries an identity, with one part of it wrong.
fn forged(sim: &Sim) -> Vec<Event> {
    let id = sim.session;
    let (stream_epoch, control_epoch) = (sim.stream_epoch(), sim.control_epoch());
    let geometry_epoch = sim.state.geometry_epoch().unwrap_or(1);
    let other = 0xDEAD_BEEF;
    let mut events = vec![
        Event::User {
            session_id: other,
            event: UserEvent::Stop,
        },
        Event::Ui {
            session_id: other,
            event: UiEvent::AreaChanged(None),
        },
        Event::TargetConfirmed(TargetConfirmation::for_test(
            other,
            stream_epoch,
            control_epoch,
        )),
        Event::TargetConfirmed(TargetConfirmation::for_test(
            id,
            stream_epoch + 1,
            control_epoch,
        )),
        Event::TargetConfirmed(TargetConfirmation::for_test(
            id,
            stream_epoch,
            control_epoch + 1,
        )),
    ];
    for subsystem in [Subsystem::Stream, Subsystem::Control] {
        for (session_id, attempt_id) in [(other, 1), (id, u64::MAX)] {
            events.push(Event::AttemptDue {
                session_id,
                subsystem,
                attempt_id,
            });
        }
    }
    for (session_id, stream_epoch) in [
        (other, stream_epoch),
        (id, stream_epoch - 1),
        (id, stream_epoch + 1),
    ] {
        for event in [
            StreamEvent::Fatal,
            StreamEvent::TransportClosed,
            StreamEvent::PeriodicMessage,
            StreamEvent::Stopped,
        ] {
            events.push(Event::Stream {
                session_id,
                stream_epoch,
                event,
            });
        }
    }
    let foreign = [
        ControlEvent::ConnectFailed(ErrorKind::AuthExpired),
        ControlEvent::Disconnected,
        ControlEvent::CommandDispatched(Box::new(sim.envelope(None, key(true)))),
    ];
    for (session_id, control_epoch) in [
        (other, control_epoch),
        (id, control_epoch - 1),
        (id, control_epoch + 1),
    ] {
        for event in &foreign {
            events.push(Event::Control {
                session_id,
                control_epoch,
                event: event.clone(),
            });
        }
    }
    // The right connection, but another request.
    for event in [
        ControlEvent::StateRead {
            request_id: u64::MAX,
            result: Err(ErrorKind::AuthExpired),
        },
        ControlEvent::GeometryRead {
            request_id: u64::MAX,
            reading: GeometryReading::default(),
        },
        ControlEvent::CleanupFinished {
            cleanup_id: u64::MAX,
            attempt: 1,
            result: Ok(()),
        },
        ControlEvent::CommandFinished {
            sequence: u64::MAX,
            delivery: Delivery::Unknown,
        },
    ] {
        events.push(Event::Control {
            session_id: id,
            control_epoch,
            event,
        });
    }
    for wrong in 0..3 {
        let bump = |n| u64::from(wrong == n);
        events.push(Event::Ui {
            session_id: id,
            event: UiEvent::GeometryPresented {
                stream_epoch: stream_epoch + bump(0),
                control_epoch: control_epoch + bump(1),
                geometry_epoch: geometry_epoch + bump(2),
                geometry_revision: sim.revision,
                frame_id: sim.frame_id,
            },
        });
    }
    events
}

#[test]
fn p3_a_wrong_identity_changes_only_a_counter() {
    let forgeries = Met::new("a forged event was delivered");
    check("P3 identity", case(), |case| {
        let sim = play(&case).sim;
        for event in forged(&sim) {
            let after = reduce(&sim.state, event.clone(), sim.now + 1);
            prop_assert!(after.effects.is_empty(), "{:?}", event);
            prop_assert!(after.next.same_core(&sim.state), "{:?}", event);
            let (old, new) = (sim.state.counters(), after.next.counters());
            prop_assert_eq!(new.stale, old.stale + 1, "{:?}", event);
            forgeries.count(true);
        }
        Ok(())
    });
    forgeries.at_least(CASES);
}

#[test]
fn p4_the_same_steps_give_the_same_trace() {
    check("P4 determinism", case(), |case| {
        let (first, second) = (play(&case).sim, play(&case).sim);
        prop_assert_eq!(&first.state, &second.state);
        prop_assert_eq!(&first.log, &second.log);
        Ok(())
    });
}

/// A caller that serves deadlines late gets the same result as a punctual one.
#[test]
fn p4_late_deadlines_give_the_same_trace() {
    let several = Met::new("several deadlines had passed at once");
    check(
        "P4 late deadlines",
        (case(), 0..4_000_000_u64),
        |(case, late)| {
            let sim = play(&case).sim;
            let end = sim.now + late;
            let at_once = reduce(&sim.state, Event::Tick, end);

            let (mut state, mut effects, mut served) = (sim.state.clone(), Vec::new(), 0);
            while let Some(at) = next_deadline(&state).filter(|at| *at <= end) {
                let step = reduce(&state, Event::Tick, at);
                state = step.next;
                effects.extend(step.effects);
                served += 1;
            }
            let last = reduce(&state, Event::Tick, end);
            effects.extend(last.effects);
            prop_assert_eq!(at_once.next, last.next);
            prop_assert!(at_once.effects.len() <= MAX_EFFECTS);
            prop_assert_eq!(at_once.effects, effects);
            several.count(served > 1);
            Ok(())
        },
    );
    several.at_least(CASES / 5);
}

#[test]
fn p5_the_state_and_the_effects_are_bounded() {
    let most = Cell::new(0);
    let longest = Cell::new(0);
    check("P5 bounds", case(), |(mode, active, steps)| {
        let mut world = World::new(mode, active);
        world.sim.keep_history = 0;
        for step in steps {
            world.apply(step);
        }
        // Everything that the state holds, in text form.
        let size = format!("{:?}", world.sim.state).len();
        longest.set(longest.get().max(size));
        prop_assert!(size < 8_192, "{} bytes", size);
        prop_assert!(world.sim.most_effects <= MAX_EFFECTS);
        most.set(most.get().max(world.sim.most_effects));
        Ok(())
    });
    println!(
        "  most effects in one transition: {}, longest state in text form: {} bytes",
        most.get(),
        longest.get()
    );
}

#[test]
fn p6_an_old_release_never_ends_a_new_request() {
    let old_results = Met::new("an old release returned while a new one was pending");
    check("P6 cleanup attempts", case(), |case| {
        let sim = play(&case).sim;
        if !sim.has(ClosingCause::ReleasePending) {
            return Ok(());
        }
        let releases: Vec<(u64, u64, u32)> = sim
            .log
            .iter()
            .filter_map(|(_, effect)| match effect {
                Effect::Release {
                    control_epoch,
                    cleanup_id,
                    attempt,
                    ..
                } => Some((*control_epoch, *cleanup_id, *attempt)),
                _ => None,
            })
            .collect();
        for (index, (control_epoch, cleanup_id, attempt)) in releases.iter().enumerate() {
            if index + 1 == releases.len() {
                break;
            }
            for result in [Ok(()), Err(ErrorKind::Timeout)] {
                let event = Event::Control {
                    session_id: sim.session,
                    control_epoch: *control_epoch,
                    event: ControlEvent::CleanupFinished {
                        cleanup_id: *cleanup_id,
                        attempt: *attempt,
                        result,
                    },
                };
                let after = reduce(&sim.state, event, sim.now);
                prop_assert!(after.next.is_closed_by(ClosingCause::ReleasePending));
                prop_assert!(after.next.same_core(&sim.state));
                prop_assert!(after.effects.is_empty());
                old_results.count(true);
            }
        }
        Ok(())
    });
    old_results.at_least(CASES / 20);
}

#[test]
fn p7_an_old_acknowledgement_never_ends_a_new_barrier() {
    let old = Met::new("an old acknowledgement arrived during a newer barrier");
    check("P7 acknowledgements", case(), |case| {
        let sim = play(&case).sim;
        let current = sim.state.geometry_epoch();
        let pending = sim.has(ClosingCause::GeometryPending);
        for (_, effect) in &sim.log {
            let Effect::PresentGeometry(request) = effect else {
                continue;
            };
            if request.session_id == sim.session && Some(request.geometry_epoch) == current {
                continue;
            }
            let after = reduce(&sim.state, acknowledgement(request), sim.now);
            prop_assert!(after.next.same_core(&sim.state));
            prop_assert!(after.effects.is_empty());
            old.count(pending);
        }
        Ok(())
    });
    old.at_least(CASES / 10);
}

/// P8 and P1B2-D4-01.
#[test]
fn p8_a_doubt_never_ends_by_itself() {
    let restarted = Met::new("another session ran after the doubt");
    let reconnected = Met::new("another control connection was opened after the doubt");
    let steps = (mode(), vec(step(), 1..=MAX_STEPS));
    check("P8 unknown result", steps, |(mode, steps)| {
        let mut world = World::new(mode, true);
        world.sim.lose_a_command();
        let command = world.sim.state.doubt().map(|d| d.command());
        let (session, epoch) = (world.sim.session, world.sim.control_epoch());
        for step in steps {
            world.apply(step);
            prop_assert_eq!(world.sim.state.doubt().map(|d| d.command()), command);
            prop_assert!(!world.sim.is_open());
            prop_assert_ne!(world.sim.view().control.state, ControlState::Ready);
        }
        // Also not if everything else works again.
        world.recover();
        prop_assert_eq!(world.sim.state.doubt().map(|d| d.command()), command);
        prop_assert!(!world.sim.is_open());
        restarted.count(world.sim.session != session);
        reconnected.count(world.sim.control_epoch() != epoch);
        Ok(())
    });
    restarted.at_least(CASES / 20);
    reconnected.at_least(CASES / 5);
}

const ALL_CAUSES: [ClosingCause; 8] = [
    ClosingCause::ReleasePending,
    ClosingCause::DeviceLocked,
    ClosingCause::AuthorizationRequired,
    ClosingCause::StreamStale,
    ClosingCause::GeometryPending,
    ClosingCause::ControlUnavailable,
    ClosingCause::TargetUnconfirmed,
    ClosingCause::ValidationActive,
];

#[test]
fn p9_removing_a_cause_keeps_all_others() {
    // The set itself, compared with an ordinary set.
    let changes = vec((0..ALL_CAUSES.len(), any::<bool>()), 1..=64);
    check("P9 set of causes", changes, |changes| {
        let mut causes = ClosingCauses::new();
        let mut model = BTreeSet::new();
        for (index, insert) in changes {
            if insert {
                causes.insert(ALL_CAUSES[index]);
                model.insert(index);
            } else {
                causes.remove(ALL_CAUSES[index]);
                model.remove(&index);
            }
            for (index, cause) in ALL_CAUSES.into_iter().enumerate() {
                prop_assert_eq!(causes.contains(cause), model.contains(&index));
            }
            let open = causes.gate(SessionLifecycle::Running) == InputGate::Open;
            prop_assert_eq!(open, model.is_empty());
        }
        Ok(())
    });

    // The answers that remove a cause, in random states.
    let several = Met::new("an answer removed one of several causes");
    check("P9 answers", case(), |case| {
        let sim = play(&case).sim;
        let mut answers = vec![(
            ClosingCause::TargetUnconfirmed,
            Event::TargetConfirmed(TargetConfirmation::for_test(
                sim.session,
                sim.stream_epoch(),
                sim.control_epoch(),
            )),
        )];
        if sim.releases() > 0 {
            let (control_epoch, cleanup_id, attempt) = sim.release();
            answers.push((
                ClosingCause::ReleasePending,
                Event::Control {
                    session_id: sim.session,
                    control_epoch,
                    event: ControlEvent::CleanupFinished {
                        cleanup_id,
                        attempt,
                        result: Ok(()),
                    },
                },
            ));
        }
        if sim.count(|e| matches!(e, Effect::PresentGeometry(_))) > 0 {
            answers.push((
                ClosingCause::GeometryPending,
                acknowledgement(&sim.presentation()),
            ));
        }
        let before = sim.causes();
        for (cause, event) in answers {
            let after = reduce(&sim.state, event, sim.now).next;
            let after = after.closing_causes().unwrap_or_default();
            // It may add causes: after its release, a replaced backend connects.
            for other in ALL_CAUSES {
                if other != cause && before.contains(other) {
                    prop_assert!(after.contains(other), "{:?} removed {:?}", cause, other);
                }
            }
            let removed = before.contains(cause) && !after.contains(cause);
            several.count(removed && !after.is_empty());
        }
        Ok(())
    });
    several.at_least(CASES / 50);
}

/// Events that act in many states, and the history of the case.
fn repeatable(sim: &mut Sim) -> Vec<Event> {
    let (session_id, control_epoch) = (sim.session, sim.control_epoch());
    let user = |event| Event::User { session_id, event };
    let control = |event| Event::Control {
        session_id,
        control_epoch,
        event,
    };
    let frame = sim.next_frame();
    let mut events = vec![
        user(UserEvent::Stop),
        user(UserEvent::RetryControl),
        user(UserEvent::Reauthorized),
        user(UserEvent::SelectControl(other_target())),
        Event::Ui {
            session_id,
            event: UiEvent::DpiChanged(dpi(240)),
        },
        control(ControlEvent::ConnectFailed(ErrorKind::Timeout)),
        control(ControlEvent::Disconnected),
        control(ControlEvent::CommandDispatched(Box::new(
            sim.envelope(None, key(true)),
        ))),
        control(ControlEvent::CommandFinished {
            sequence: sim.sequence,
            delivery: Delivery::Unknown,
        }),
    ];
    for event in [
        StreamEvent::FramePresented(frame),
        StreamEvent::FramesMissing,
        StreamEvent::TransportClosed,
        StreamEvent::Fatal,
    ] {
        events.push(Event::Stream {
            session_id,
            stream_epoch: sim.stream_epoch(),
            event,
        });
    }
    for subsystem in [Subsystem::Stream, Subsystem::Control] {
        if let Some(attempt_id) = sim.state.needed_attempt(subsystem) {
            events.push(Event::AttemptDue {
                session_id,
                subsystem,
                attempt_id,
            });
        }
    }
    if sim.releases() > 0 {
        let (_, cleanup_id, attempt) = sim.release();
        for result in [Ok(()), Err(ErrorKind::Timeout)] {
            events.push(control(ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                result,
            }));
        }
    }
    events.extend(sim.history.iter().cloned());
    events
}

#[test]
fn p10_a_repeated_event_has_no_second_effect() {
    let first = Met::new("the first delivery acted on the phone or a connection");
    check("P10 repetition", case(), |case| {
        let mut sim = play(&case).sim;
        for event in &repeatable(&mut sim) {
            let once = reduce(&sim.state, event.clone(), sim.now);
            let twice = reduce(&once.next, event.clone(), sim.now);
            first.count(once.effects.iter().any(acts));
            prop_assert!(
                !twice.effects.iter().any(acts),
                "{:?} causes {:?}",
                event,
                twice.effects
            );
        }
        Ok(())
    });
    first.at_least(CASES);
}

/// RT-06-09, P1B2-P10-01 and P1B2-P10-03.
#[test]
fn rt_06_09_a_stop_ends_every_session_within_two_seconds() {
    let stopping = Met::new("the teardown waited for an answer");
    let empty = Met::new("no closing cause was left during the teardown");
    let steps = (case(), any::<u8>(), vec(step(), 0..=MAX_STEPS));
    check("RT-06-09 stop", steps, |(case, automatic, later)| {
        let mut world = play(&case);
        if world.sim.view().lifecycle == SessionLifecycle::Stopped {
            return Ok(());
        }
        world.apply(Step::Automatic(automatic));
        let session = world.sim.session;
        world.sim.user(UserEvent::Stop);
        let limit = world.sim.now + STOP_LIMIT_US;
        world.sim.clear();
        stopping.count(world.sim.view().lifecycle == SessionLifecycle::Stopping);
        for step in later {
            if matches!(step, Step::Start { .. } | Step::Recover) {
                continue;
            }
            world.apply(step);
            prop_assert!(!world.sim.is_open());
            let ending = world.sim.view().lifecycle == SessionLifecycle::Stopping;
            empty.count(ending && world.sim.causes().is_empty());
            // After a jump, the state learns the time with the next event.
            if world.sim.state.now_us() >= limit {
                prop_assert_eq!(world.sim.view().lifecycle, SessionLifecycle::Stopped);
            }
        }
        prop_assert_eq!(world.sim.connects(), 0, "every attempt was cancelled");
        world.sim.wait(limit.saturating_sub(world.sim.now));
        prop_assert_eq!(world.sim.view().session_id, session);
        prop_assert_eq!(world.sim.view().lifecycle, SessionLifecycle::Stopped);
        prop_assert_eq!(world.sim.view().state, SessionState::Disconnected);
        for subsystem in [Subsystem::Stream, Subsystem::Control] {
            prop_assert_eq!(world.sim.state.needed_attempt(subsystem), None);
        }

        // Nothing that belongs to it has an effect any more. Only a new session does.
        for event in &world.sim.history {
            if matches!(event, Event::Start { .. }) {
                continue;
            }
            let after = reduce(&world.sim.state, event.clone(), world.sim.now);
            prop_assert!(after.effects.is_empty(), "{:?}", event);
        }
        Ok(())
    });
    stopping.at_least(CASES / 5);
    empty.at_least(CASES / 1_000);
}

/// Few cases, but each has 20,000 steps.
#[test]
fn long_traces_keep_every_invariant_and_do_not_grow() {
    let steps = (mode(), vec(step(), 20_000));
    check_cases("Long traces", 16, steps, |(mode, steps)| {
        let play = || {
            let mut world = World::new(mode, true);
            let mut opened = 0;
            let mut longest = 0;
            for chunk in steps.chunks(100) {
                world.play(chunk);
                world.play(&[Step::Recover]);
                opened += u32::from(world.sim.is_open());
                longest = longest.max(format!("{:?}", world.sim.state).len());
            }
            (world.sim.state, opened, longest)
        };
        let first = play();
        prop_assert!(first.2 < 8_192, "{} bytes", first.2);
        prop_assert_eq!(first, play());
        Ok(())
    });
}
