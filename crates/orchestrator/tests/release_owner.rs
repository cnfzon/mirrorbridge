//! CR-57: whoever pressed something stays responsible for it, on every way on which input closes
//! (ADR-0012).
//!
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendKind, ControlError, CoordinateMode, Delivery, ErrorKind, Support,
};
use mirrorbridge_orchestrator::{
    next_deadline, ClosingCause, ControlEvent, Effect, Event, PipelineHealth, Refusal,
    ReleaseOwner, StreamEvent, TestCounter, UiEvent, UserEvent,
};
use rig::{Mark, Method, Rig};
use support::{
    button, dpi, key, motion, other_target, tap, target, Auto, Sim, ALL_VERIFIED, E1_ON_REQUEST, MS,
};

const DRAG: Option<u64> = Some(7);
/// One place at 120 commands per second, rounded up.
const SLOT: u64 = 8_334;

/// The first connection of the session.
const FIRST: Option<ReleaseOwner> = Some(ReleaseOwner {
    backend: BackendKind::Mock,
    control_epoch: 1,
});

/// Input is open, a button is down, and the backend answers nothing by itself.
fn dragging() -> Sim {
    hold(Sim::active(CoordinateMode::Relative))
}

fn hold(mut sim: Sim) -> Sim {
    sim.auto.read_state = false;
    sim.auto.release = false;
    sim.wait(1);
    let down = sim.submit(DRAG, button(true));
    assert!(sim.was_dispatched(down));
    sim.wait(2 * MS);
    sim.answer_command();
    sim
}

/// The same with a receiver that sends a probe only if the state asks for one.
fn dragging_on_request() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E1_ON_REQUEST;
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    for round in 0..5 {
        let view = sim.state.evidence_view().expect("a stream");
        let probe_id = view.requested_probe.expect("a request");
        let sent_us = sim.now;
        sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
        sim.stream(StreamEvent::ProbeAnswered { probe_id });
        if round < 4 {
            sim.wait(500 * MS);
        }
    }
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());
    hold(sim)
}

/// The requests for a release: control epoch, cleanup ID and attempt.
fn releases(sim: &Sim) -> Vec<(u64, u64, u32)> {
    let effects = sim.effects();
    let own = effects.iter().filter_map(|effect| match *effect {
        Effect::Release {
            control_epoch,
            cleanup_id,
            attempt,
            ..
        } => Some((control_epoch, cleanup_id, attempt)),
        _ => None,
    });
    own.collect()
}

// --- Abilities that contradict themselves ------------------------------------------------------

/// The end of a drag waits for its place, and a check takes the ability away without a new
/// revision. `old` is the connection that pressed the button.
fn refused_at_its_place() -> Sim {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.read_state = false;
    sim.auto.release = false;
    sim.clear();
    let is_check = |effect: &Effect| matches!(effect, Effect::ReadState { .. });
    while sim.count(is_check) == 0 {
        sim.wait(10 * MS);
        sim.probe(0);
    }
    let (_, request_id) = sim.last_state_request();
    let down = sim.submit(DRAG, button(true));
    assert!(sim.was_dispatched(down));
    let sent_us = sim.now;
    sim.wait(2 * MS);
    sim.answer_command();
    let began_us = sim.now;
    let up = sim.submit(DRAG, button(false));
    assert_eq!(sim.outcome(up), None, "it waits for its place");
    sim.wait(MS);
    sim.capabilities.pointer_button = Support::Unsupported;
    let result = Ok(Box::new(sim.state_reading()));
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result,
    });
    assert_eq!(releases(&sim), [], "the button may still go up by itself");
    sim.wait(sent_us + SLOT - sim.now);
    assert_eq!(
        sim.refusal(up),
        Some(Refusal::Rejected(ErrorKind::UnsupportedOperation))
    );
    sim
}

#[test]
fn the_connection_that_pressed_it_owes_the_release_after_a_refusal_at_its_place() {
    let sim = refused_at_its_place();
    assert!(!sim.is_open());
    assert_eq!(sim.state.release_owner(), FIRST);
    assert_eq!(releases(&sim).len(), 1, "one request for one end of input");
    assert_eq!(releases(&sim)[0].2, 1);
}

/// Nothing that happens while input is closed asks for another release or names another owner.
#[test]
fn a_second_reason_to_close_asks_for_no_second_release() {
    let mut sim = refused_at_its_place();
    let first = releases(&sim);
    let session_id = sim.session;
    sim.send(Event::InputLost { session_id });
    sim.send(Event::InputLost { session_id });
    let late = sim.submit(DRAG, button(false));
    assert!(matches!(sim.refusal(late), Some(Refusal::GateClosed(_))));
    sim.wait(20 * MS);
    assert_eq!(releases(&sim), first);
    assert_eq!(sim.state.release_owner(), FIRST);
}

/// The release of the first phone fails, and every release of the second one works.
#[test]
fn another_phone_never_pays_the_debt_of_the_first_one() {
    let mut sim = refused_at_its_place();
    sim.answer_release(Err(ErrorKind::Timeout));
    sim.auto = Auto::ALL;
    sim.capabilities.pointer_button = Support::Supported;
    sim.user(UserEvent::SelectControl(other_target()));
    sim.run(500 * MS);
    sim.confirm();
    sim.frame();
    sim.run(500 * MS);
    let other = releases(&sim).into_iter().filter(|(epoch, ..)| *epoch == 2);
    assert!(other.count() > 0, "the second phone released everything");
    assert!(!sim.is_open() && sim.has(ClosingCause::ReleasePending));
    assert_eq!(sim.state.release_owner(), FIRST);
    // The first phone again. Only its own release ends this.
    sim.user(UserEvent::SelectControl(target()));
    sim.run(500 * MS);
    assert_eq!(sim.state.release_owner(), None);
    sim.confirm();
    sim.frame();
    sim.run(500 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

/// The same with the actor and a backend that really breaks the rule about the revision. The
/// judge looks at the phone itself and not only at the gate.
#[test]
fn the_button_of_the_first_phone_stays_known_while_it_is_down() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    rig.is_strict = true;
    rig.run(3 * MS);
    rig.clear();
    // The next check begins a few milliseconds after the button went down.
    while rig.calls(Method::Health) == 0 {
        rig.run(MS);
    }
    let began_us = rig.times(|m| m == Method::Health, Mark::Called)[0];
    rig.run_until(began_us + 996 * MS);
    rig.frame();
    rig.clear();
    let started = rig.now();
    rig.begin(DRAG, button(true));
    while rig.calls(Method::Health) == 0 {
        rig.run(100);
    }
    let first = rig.phone();
    assert_eq!(first.pressed(), 1, "the phone holds the button");
    let up = rig.submit(DRAG, button(false)).expect("room");
    let mut abilities = support::capabilities(CoordinateMode::Relative);
    assert_eq!(rig.state().capability_revision(), Some(1));
    abilities.pointer_button = Support::Unsupported;
    rig.stage().abilities_are = Some(abilities);
    let error = ControlError::new(ErrorKind::Timeout, Delivery::Unknown);
    rig.stage().planned.push((Method::Release, Err(error)));
    rig.run(20 * MS);
    let refused = Some(Refusal::Rejected(ErrorKind::UnsupportedOperation));
    assert_eq!(rig.refusal(up), refused, "it came to its place too late");
    assert_eq!(rig.calls(Method::Release), 1);
    assert_eq!(first.pressed(), 1);
    assert_eq!(rig.state().release_owner(), FIRST);

    rig.stage().abilities_are = None;
    rig.user(UserEvent::SelectControl(other_target()));
    rig.run(500 * MS);
    rig.confirm();
    rig.frame();
    rig.run(2_000 * MS);
    rig.frame();
    rig.run(200 * MS);
    assert_eq!(rig.stage().phones.len(), 2, "another phone");
    assert_eq!(rig.phone().pressed(), 0);
    let cleanups = rig.cleanups(started);
    assert_eq!(cleanups.len(), 2, "one for each connection: {cleanups:?}");
    assert!(cleanups[1].0 > cleanups[0].0, "two requests");
    assert_eq!((cleanups[0].1, cleanups[1].1), (1, 1));
    assert_eq!(first.pressed(), 1, "nobody released the first phone");
    assert_eq!(rig.state().release_owner(), FIRST);
    assert!(!rig.is_open() && rig.has(ClosingCause::ReleasePending));
    rig.check();
    rig.check_replay();
}

/// The abilities change without a new revision. Every command is checked against the newest ones,
/// so nothing leaves that the backend has just called impossible.
#[test]
fn a_contradiction_about_the_abilities_lets_nothing_out_that_is_impossible_now() {
    for mode in [CoordinateMode::Absolute, CoordinateMode::Both] {
        let mut sim = Sim::active(mode);
        sim.wait(1);
        sim.capabilities.tap = Support::Unsupported;
        sim.capabilities.keyboard = Support::Unsupported;
        sim.run(1_200 * MS); // One heartbeat.
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
        sim.wait(1);
        for command in [tap(), key(true)] {
            let id = sim.submit(None, command);
            let refused = Some(Refusal::Rejected(ErrorKind::UnsupportedOperation));
            assert_eq!(sim.refusal(id), refused, "{mode:?}");
        }
        assert_eq!(sim.sent.len(), 0);
    }
}

/// The same for the mode: what has a position belongs to the old one, and the geometry begins
/// again.
#[test]
fn a_contradiction_about_the_mode_closes_input() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.wait(1);
    let old = sim.state.geometry_epoch();
    sim.capabilities.coordinate_mode = CoordinateMode::Relative;
    sim.auto.present = false;
    sim.run(1_200 * MS);
    assert!(!sim.is_open() && sim.has(ClosingCause::GeometryPending));
    assert_ne!(sim.state.geometry_epoch(), old);
    assert_eq!(sim.state.release_owner(), None, "released at once");
    let id = sim.submit(None, motion());
    assert!(matches!(sim.refusal(id), Some(Refusal::GateClosed(_))));
}

// --- The ends of the counters ------------------------------------------------------------------

/// The last number of a kind is used up while a button is down. Control ends for good, and the
/// button must not stay down without anybody knowing.
#[test]
fn a_counter_that_ends_while_something_is_pressed_leaves_an_owner() {
    for counter in [
        TestCounter::RequestId,
        TestCounter::Sequence,
        TestCounter::GeometryEpoch,
    ] {
        let mut sim = dragging();
        sim.clear();
        sim.state = sim.state.clone().with_remaining(counter, 0);
        match counter {
            TestCounter::GeometryEpoch => {
                sim.ui(UiEvent::DpiChanged(dpi(144)));
            }
            // The next command cannot get a number.
            TestCounter::Sequence => {
                sim.submit(DRAG, button(false));
                sim.wait(10 * MS);
            }
            // The next heartbeat cannot get one.
            _ => sim.run(1_200 * MS),
        }
        assert!(!sim.is_open(), "{counter:?}");
        assert_eq!(sim.state.release_owner(), FIRST, "{counter:?}");
        let releases = releases(&sim);
        assert_eq!(releases.len(), 1, "{counter:?}: {releases:?}");
        assert!(sim.has(ClosingCause::ReleasePending), "{counter:?}");
    }
}

/// The transition that uses the last number up already says that a release is missing. Nobody has to
/// wait for the next one. Another geometry finds that out early in a transition, and a heartbeat that
/// is due finds it out late.
#[test]
fn the_last_number_and_the_missing_release_are_one_transition() {
    for counter in [TestCounter::GeometryEpoch, TestCounter::RequestId] {
        let mut sim = dragging();
        sim.state = sim.state.clone().with_remaining(counter, 0);
        if counter == TestCounter::GeometryEpoch {
            sim.step(Event::Ui {
                session_id: sim.session,
                event: UiEvent::DpiChanged(dpi(144)),
            });
        }
        let end = sim.now + 2_000 * MS;
        while sim.is_open() && sim.now < end {
            let due_us = next_deadline(&sim.state).expect("a heartbeat");
            sim.now = due_us.min(sim.now + 200 * MS);
            if sim.now == due_us {
                sim.step(Event::Tick);
            } else {
                sim.probe(0);
            }
        }
        assert!(!sim.is_open(), "{counter:?}");
        let causes = sim.causes();
        assert!(!causes.contains(ClosingCause::StreamStale), "{counter:?}");
        assert!(causes.contains(ClosingCause::ReleasePending), "{causes:?}");
    }
}

/// The same for the last probe: once because the next one is due, and once because a key has to wait
/// for it.
#[test]
fn the_last_probe_leaves_an_owner_too() {
    for presses_a_key in [false, true] {
        let mut sim = dragging_on_request();
        sim.clear();
        sim.state = sim.state.clone().with_remaining(TestCounter::ProbeId, 0);
        if presses_a_key {
            sim.wait(300 * MS);
            assert!(sim.is_open());
            sim.submit(None, key(true));
        } else {
            sim.wait(600 * MS);
        }
        assert!(!sim.is_open());
        assert_eq!(sim.state.release_owner(), FIRST, "{presses_a_key}");
        assert_eq!(releases(&sim).len(), 1, "{presses_a_key}");
        assert!(sim.has(ClosingCause::ReleasePending), "{presses_a_key}");
    }
}
