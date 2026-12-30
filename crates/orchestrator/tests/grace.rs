//! How long a running command may go on (ADR-0004, points 1, 3 and 4), and who owns the
//! command that the reducer hands out. Everything is virtual time.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlCommand, CoordinateMode, Delivery, SessionLifecycle,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    next_deadline, reduce, reduce_batch, ControlEvent, Effect, Event, State, StreamEvent, UiEvent,
    UserEvent, GRACE_US,
};
use support::{button, dpi, tap, Sim, CENTER, MS};

/// Input is open and a gesture of 5 s runs. Its own limit is 6,500 ms.
fn gesture() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.wait(1);
    sim.clear();
    let press = ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 5_000,
    };
    let id = sim.submit(Some(7), press);
    assert!(sim.was_dispatched(id));
    sim.wait(10 * MS);
    sim.clear();
    sim
}

fn change_geometry(sim: &mut Sim, scale: u32) {
    sim.ui(UiEvent::DpiChanged(dpi(scale)));
}

fn report(sim: &mut Sim, kind: BackendEventKind) {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(kind, sim.now);
    sim.observe(receiver.read());
}

/// The session that has not ended.
fn live(state: &State) -> Option<u128> {
    let view = state.snapshot()?;
    (view.lifecycle != SessionLifecycle::Stopped).then_some(view.session_id)
}

/// When the command was given up, after `start`.
fn dropped(sim: &Sim, start: u64) -> Vec<u64> {
    let drops = sim.log.iter().filter_map(|(at, effect)| {
        let is_drop = matches!(effect, Effect::DropCommand(_));
        is_drop.then(|| at - start)
    });
    drops.collect()
}

#[test]
fn rt_04_23_a_lock_shortens_the_grace_time_of_a_geometry_change() {
    let mut sim = gesture();
    let start = sim.now;
    change_geometry(&mut sim, 144);
    sim.wait(100 * MS);
    assert_eq!(dropped(&sim, start), []);
    report(&mut sim, BackendEventKind::DeviceLocked);
    assert_eq!(dropped(&sim, start), [100 * MS]);
    sim.wait(1_000 * MS);
    assert_eq!(dropped(&sim, start), [100 * MS], "once");
    assert_eq!(sim.releases(), 1, "one request, from the geometry change");
}

#[test]
fn rt_04_23_a_stop_ends_the_grace_time_in_its_last_millisecond() {
    let mut sim = gesture();
    let start = sim.now;
    change_geometry(&mut sim, 144);
    sim.wait(499 * MS);
    sim.user(UserEvent::Stop);
    assert_eq!(dropped(&sim, start), [499 * MS]);
    sim.wait(MS);
    assert_eq!(dropped(&sim, start), [499 * MS]);
}

#[test]
fn rt_04_07_each_invalidation_has_its_grace_time() {
    let capabilities = |sim: &Sim| BackendEventKind::CapabilitiesChanged {
        capability_revision: sim.capabilities.capability_revision + 1,
    };
    type Cause = (&'static str, u64, Box<dyn Fn(&mut Sim)>);
    let causes: [Cause; 9] = [
        ("stop", 0, Box::new(|sim| drop(sim.user(UserEvent::Stop)))),
        (
            "disconnected",
            0,
            Box::new(|sim| report(sim, BackendEventKind::Disconnected)),
        ),
        (
            "authorization",
            0,
            Box::new(|sim| report(sim, BackendEventKind::AuthorizationLost)),
        ),
        (
            "locked",
            0,
            Box::new(|sim| report(sim, BackendEventKind::DeviceLocked)),
        ),
        (
            "geometry",
            GRACE_US,
            Box::new(|sim| report(sim, BackendEventKind::GeometryChanged)),
        ),
        (
            "window",
            GRACE_US,
            Box::new(|sim| change_geometry(sim, 144)),
        ),
        (
            "capabilities",
            GRACE_US,
            Box::new(move |sim| report(sim, capabilities(sim))),
        ),
        (
            "stream",
            GRACE_US,
            Box::new(|sim| drop(sim.stream(StreamEvent::TransportClosed))),
        ),
        // The gesture touches the screen, and the lost input may have been its end.
        (
            "input lost",
            0,
            Box::new(|sim| {
                let session_id = sim.session;
                sim.send(Event::InputLost { session_id });
            }),
        ),
    ];
    for (name, grace, apply) in causes {
        let mut sim = gesture();
        let start = sim.now;
        apply(&mut sim);
        assert!(!sim.is_open(), "{name}");
        sim.wait(grace.max(1) - 1);
        assert_eq!(
            dropped(&sim, start).len(),
            usize::from(grace == 0),
            "{name}"
        );
        sim.wait(2);
        assert_eq!(dropped(&sim, start), [grace], "{name}");
    }
}

/// The first change decides. Later ones neither extend the time nor begin a new one.
#[test]
fn several_geometry_changes_share_the_first_grace_time() {
    let mut sim = gesture();
    let start = sim.now;
    for (index, scale) in [144, 96, 120, 192].into_iter().enumerate() {
        assert_eq!(sim.now - start, u64::try_from(index).unwrap() * 120 * MS);
        change_geometry(&mut sim, scale);
        sim.wait(120 * MS);
    }
    assert_eq!(dropped(&sim, start), []);
    sim.wait(100 * MS);
    assert_eq!(dropped(&sim, start), [500 * MS]);
}

#[test]
fn a_command_that_ends_with_its_grace_time_keeps_its_result() {
    for late in [0, 1, 700 * MS] {
        let mut sim = gesture();
        change_geometry(&mut sim, 144);
        sim.wait(500 * MS - 1);
        sim.now += 1 + late;
        let (sequence, delivery) = (sim.sequence, Delivery::BackendAcknowledged);
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery,
            error: None,
            longest_us: None,
        });
        assert_eq!(dropped(&sim, 0), [], "{late}");
        assert!(sim.state.doubt().is_none(), "it finished");
    }
}

#[test]
fn a_command_that_ends_with_its_own_limit_keeps_its_result() {
    for late in [0, 1, 1_000 * MS] {
        let mut sim = Sim::active(CoordinateMode::Both);
        sim.wait(1);
        sim.submit(None, tap());
        let limit = sim.now + 1_500 * MS;
        sim.run(1_500 * MS - 1);
        sim.now = limit + late;
        let (sequence, delivery) = (sim.sequence, Delivery::BackendAcknowledged);
        sim.control(ControlEvent::CommandFinished {
            sequence,
            delivery,
            error: None,
            longest_us: None,
        });
        assert_eq!(dropped(&sim, 0), [], "{late}");
        assert!(sim.state.doubt().is_none(), "it finished");
    }
}

/// The time of the teardown is over, and the result is here too. It is heard before the
/// session ends, or nobody would ever hear of it.
#[test]
fn a_command_that_ends_with_the_session_keeps_its_result() {
    for (delivery, is_doubt) in [
        (Delivery::BackendAcknowledged, false),
        (Delivery::Unknown, true),
    ] {
        let mut sim = gesture();
        sim.auto.stop_receiver = false;
        sim.auto.disconnect = false;
        sim.user(UserEvent::Stop);
        sim.wait(1_999 * MS);
        assert!(live(&sim.state).is_some());
        let finished = Event::Control {
            session_id: sim.session,
            control_epoch: sim.control_epoch(),
            event: ControlEvent::CommandFinished {
                sequence: sim.sequence,
                delivery,
                error: None,
                longest_us: None,
            },
        };
        let end = reduce_batch(&sim.state, [Event::Tick, finished], sim.now + MS).next;
        assert!(live(&end).is_none());
        assert_eq!(end.doubt().is_some(), is_doubt);
    }
}

/// The last thing that the old session waits for comes together with the next start.
#[test]
fn a_start_in_the_batch_that_ends_the_old_session_counts() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.stop_receiver = false;
    sim.user(UserEvent::Stop);
    sim.wait(100 * MS);
    let stopped = Event::Stream {
        session_id: sim.session,
        stream_epoch: sim.stream_epoch(),
        event: StreamEvent::Stopped,
    };
    let start = Event::Start {
        session_id: sim.session + 1,
        control: None,
        retry_seed: 0x4D42_0B35,
    };
    let next = Some(sim.session + 1);
    for batch in [
        [stopped.clone(), start.clone()],
        [start.clone(), stopped.clone()],
    ] {
        let together = reduce_batch(&sim.state, batch, sim.now);
        assert_eq!(live(&together.next), next);
    }
    // Without the last answer, the old session goes on.
    let alone = reduce_batch(&sim.state, [start], sim.now);
    assert_eq!(live(&alone.next), Some(sim.session));
}

/// Its own limit comes first if less than the grace time is left.
#[test]
fn the_grace_time_never_goes_past_the_limit_of_the_command() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.wait(1);
    sim.clear();
    sim.submit(Some(7), button(true));
    let start = sim.now;
    sim.run(1_300 * MS);
    change_geometry(&mut sim, 144);
    sim.wait(1_000 * MS);
    assert_eq!(dropped(&sim, start), [1_500 * MS]);
    assert_eq!(sim.releases(), 1);
}

/// The limit alone closes input, empties the queue and asks for one release. The result
/// follows from the actor.
#[test]
fn rt_04_06_the_limit_closes_drops_and_releases_in_one_transition() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.wait(1);
    sim.clear();
    sim.submit(Some(7), button(true));
    sim.run(1_500 * MS - 1);
    let waiting = sim.submit(None, tap());
    sim.clear();
    sim.now += 1;
    let effects = sim.send(Event::Tick);
    assert!(!sim.is_open());
    assert!(sim.refusal(waiting).is_some());
    let place = |find: fn(&Effect) -> bool| effects.iter().position(find);
    let drop = place(|e| matches!(e, Effect::DropCommand(_))).expect("dropped");
    let release = place(|e| matches!(e, Effect::Release { .. })).expect("released");
    assert!(drop < release);
    assert!(
        sim.state.doubt().is_none(),
        "the actor says what became of it"
    );
    let (sequence, delivery) = (sim.sequence, Delivery::Unknown);
    sim.control(ControlEvent::CommandFinished {
        sequence,
        delivery,
        error: None,
        longest_us: None,
    });
    assert!(sim.state.doubt().is_some());
    assert_eq!(sim.releases(), 1);
}

/// The loop slept across every limit. Everything happens once.
#[test]
fn a_stall_across_several_limits_gives_up_once() {
    for stall in [500 * MS, 2_000 * MS, 10_000 * MS, 3_600_000 * MS] {
        let mut sim = gesture();
        change_geometry(&mut sim, 144);
        let start = sim.now;
        sim.now += stall;
        sim.send(Event::Tick);
        assert_eq!(dropped(&sim, start), [stall], "seen when the loop runs");
        assert_eq!(sim.releases(), 1);
    }
}

#[test]
fn the_limits_do_not_overflow_at_the_end_of_the_clock() {
    let mut sim = gesture();
    sim.now = u64::MAX - 100 * MS;
    sim.send(Event::Tick); // The stream is long dead, so input is closed.
    assert_eq!(dropped(&sim, 0).len(), 1);
    // With an open gate: the limit saturates at the end.
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.now = u64::MAX - 1_000 * MS;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(support::target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    assert!(sim.is_open());
    let id = sim.submit(None, tap());
    assert!(sim.was_dispatched(id));
    let deadline = next_deadline(&sim.state);
    assert!(deadline.is_none_or(|at| at > sim.now));
    sim.now = u64::MAX;
    sim.send(Event::Tick);
}

/// ADR-0003, G3. Whatever the user holds, one request releases it, and nothing that
/// waited is sent.
#[test]
fn a_lost_input_closes_and_releases_once() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.release = false;
    sim.wait(1);
    sim.clear();
    sim.submit(Some(7), button(true));
    sim.answer_command();
    let session_id = sim.session;
    sim.send(Event::InputLost { session_id });
    assert!(!sim.is_open());
    assert_eq!(sim.releases(), 1);
    sim.send(Event::InputLost { session_id });
    assert_eq!(sim.releases(), 1, "nothing can be pressed since");
    let old = sim.state.clone();
    sim.send(Event::InputLost {
        session_id: !session_id,
    });
    assert!(sim.state.same_core(&old), "another session");
}

// --- Who owns the outgoing command --------------------------------------------------

#[test]
fn the_outgoing_command_is_taken_once() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.wait(1);
    sim.submit(None, tap());
    let identity = sim.state.outgoing().expect("dispatched").identity();
    let taken = sim.state.take_outgoing().expect("dispatched");
    assert_eq!(taken.identity(), identity);
    assert!(sim.state.take_outgoing().is_none());
    assert!(sim.state.outgoing().is_none());
}

/// Taking it is no input of the reducer.
#[test]
fn taking_the_command_changes_no_replay() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.wait(1);
    sim.submit(Some(7), button(true));
    let kept = sim.state.clone();
    let mut taken = sim.state.clone();
    assert!(taken.take_outgoing().is_some());
    let (session_id, control_epoch) = (sim.session, sim.control_epoch());
    let finished = Event::Control {
        session_id,
        control_epoch,
        event: ControlEvent::CommandFinished {
            sequence: sim.sequence,
            delivery: Delivery::Submitted,
            error: None,
            longest_us: None,
        },
    };
    let mut states: [State; 2] = [kept, taken];
    for (event, at) in [(Event::Tick, 5), (finished, 9), (Event::Tick, 3_000_000)] {
        let results = states.map(|state| reduce(&state, event.clone(), sim.now + at));
        assert_eq!(results[0], results[1]);
        states = results.map(|result| result.next);
    }
}

#[test]
fn a_batch_without_events_is_a_tick_and_one_event_is_reduce() {
    let sim = gesture();
    let at = sim.now + 700 * MS;
    let tick = reduce(&sim.state, Event::Tick, at);
    assert_eq!(reduce_batch(&sim.state, [], at), tick);
    let stop = Event::User {
        session_id: sim.session,
        event: UserEvent::Stop,
    };
    let one = reduce(&sim.state, stop.clone(), at);
    assert_eq!(reduce_batch(&sim.state, [stop], at), one);
}

/// The end of another command says nothing about the one that runs.
#[test]
fn only_the_end_of_the_running_command_counts() {
    let mut sim = gesture();
    let finished = |sim: &Sim, sequence| Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event: ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::BackendAcknowledged,
            error: None,
            longest_us: None,
        },
    };
    let sequence = 1;
    for other in [0, sequence + 1, u64::MAX] {
        let before = sim.state.counters().stale;
        sim.send(finished(&sim, other));
        assert_eq!(sim.state.counters().stale, before + 1, "{other}");
    }
    change_geometry(&mut sim, 144);
    sim.wait(500 * MS);
    assert_eq!(
        sim.log
            .iter()
            .filter(|(_, e)| matches!(e, Effect::DropCommand(_)))
            .count(),
        1
    );
}
