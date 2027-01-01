//! Open findings of the integration review of P1B-3 (`docs/phase-1b3-integration-review.md`).
//!
//! Every test asserts what the contract asks for or, where two rules disagree, what the review
//! recommended. A correction removes the `#[ignore]` of its test and changes nothing else in it, and
//! from then on the test runs with all the others.
//!
//! Whatever is still ignored **fails today, on purpose**. It waits for a decision of the maintainer
//! and is never counted as passed. The test of CR-67 is not ignored and expects its own failure,
//! because one half of what it asks for is given up on purpose (ADR-0035).
//!
//! ```sh
//! cargo test -p mirrorbridge-orchestrator --test open_findings --locked -- --ignored
//! ```
//!
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CommandIdentity, ControlCommand, ControlError, ControlState, CoordinateMode,
    Delivery, DisplayAvailability, ErrorKind, Orientation, RelativeMotion, Support,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_control::mock::{Answer, CommandScript, Fault, Outcome, RemoteBehavior};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Event, PipelineHealth, Refusal, SenderAppearance,
    StreamEvent, Subsystem, UiEvent, UserEvent,
};
use rig::{Method, Rig};
use support::{
    area, button, dpi, key, landscape, motion, other_target, target, Auto, Sim, ALL_VERIFIED,
    E1_ON_REQUEST, LANDSCAPE_FRAME, MS,
};

const S: u64 = 1_000 * MS;
const HOUR: u64 = 3_600 * S;
const DRAG: Option<u64> = Some(7);
/// One place at 120 commands per second, rounded up.
const SLOT: u64 = 8_334;

// --- Helpers ---------------------------------------------------------------------------------

/// The first command of the session is in doubt for 10 ms. Its connection works, and no limit is
/// declared. `begins_us`: when the phone presses the key, or at once.
fn in_doubt(begins_us: Option<u64>, cleanups: Vec<Outcome>) -> Rig {
    let first = CommandIdentity {
        session_id: support::SESSION,
        control_epoch: 1,
        sequence: 1,
    };
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.longest_operation = None;
        script.cleanups = cleanups.into();
        let lost = CommandScript {
            dispatch_delay_us: 0,
            submit_delay_us: 0,
            remote: RemoteBehavior::Execute,
            answer: Answer::Lost,
        };
        let late = |us| CommandScript {
            remote: RemoteBehavior::ExecuteAfterUs(us),
            ..CommandScript::default()
        };
        script.commands.insert(first, begins_us.map_or(lost, late));
    });
    rig.is_strict = true;
    rig.clear();
    rig.begin(None, key(true));
    rig.run(1_510 * MS);
    assert!(rig.state().doubt().is_some());
    rig
}

fn open_sim(mode: CoordinateMode) -> Sim {
    let mut sim = Sim::new(mode);
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    assert!(sim.is_open());
    sim.clear();
    sim
}

fn state_requests(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::ReadState { .. }))
}

fn requested_probe(sim: &Sim) -> Option<u64> {
    sim.state.evidence_view()?.requested_probe
}

fn probe_requests(sim: &Sim) -> usize {
    sim.count(|effect| matches!(effect, Effect::SendProbe { .. }))
}

/// Input is open, the receiver sends probes only on request, and the last one was answered now.
fn on_request() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = E1_ON_REQUEST;
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    for _ in 0..4 {
        answer_probe(&mut sim);
        sim.wait(500 * MS);
    }
    answer_probe(&mut sim);
    sim.confirm();
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.clear();
    sim
}

/// The receiver serves the open request at once.
fn answer_probe(sim: &mut Sim) {
    let probe_id = requested_probe(sim).expect("a request");
    let sent_us = sim.now;
    sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
}

// --- CR-56 -----------------------------------------------------------------------------------

/// The end is reported and the release after it worked. The check loses one answer, and the next
/// one would be good. ADR-0028 keeps this connection, because only it can prove the end.
#[test]
fn cr_56_one_lost_answer_does_not_give_up_path_a() {
    let mut rig = in_doubt(None, vec![]);
    rig.run(500 * MS);
    let error = ControlError::new(ErrorKind::Transient, Delivery::NotSent);
    rig.stage().planned.push((Method::Health, Err(error)));
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.run(HOUR);
    assert_eq!(rig.calls(Method::Disconnect), 0, "the connection works");
    assert!(
        rig.state().doubt().is_none(),
        "end, release and good checks"
    );
}

// --- CR-57 -----------------------------------------------------------------------------------

/// The end of a drag waits for its place. Meanwhile an answer takes the ability away, without a
/// new revision of the abilities. The specification (2.2, rule 5) forbids that to a backend, but
/// the button is still down. ADR-0012 says that another backend cannot let go of it.
#[test]
fn cr_57_a_refusal_at_its_place_still_owes_the_release() {
    let mut sim = open_sim(CoordinateMode::Relative);
    sim.backend_us = None;
    sim.auto.read_state = false;
    sim.auto.release = false;
    while state_requests(&sim) == 0 {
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
    sim.wait(MS);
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
    sim.wait(sent_us + SLOT - sim.now);
    // The first backend releases nothing, and the user takes another one.
    let (epoch, cleanup, attempt) = sim.release();
    sim.finish_cleanup(epoch, cleanup, attempt, Err(ErrorKind::Timeout));
    sim.auto = Auto::ALL;
    sim.capabilities.pointer_button = Support::Supported;
    sim.user(UserEvent::SelectControl(other_target()));
    sim.run(500 * MS);
    sim.confirm();
    sim.frame();
    sim.run(500 * MS);
    assert!(!sim.is_open(), "the first backend still holds the button");
    assert!(sim.has(ClosingCause::ReleasePending));
}

// --- CR-58 -----------------------------------------------------------------------------------

/// RT-X-03: the phone locks while a release is pending, and the release fails. "The rebuild waits
/// for the unlock, and waiting uses no retry." Here the release times out instead of being refused.
#[test]
fn cr_58_a_release_that_times_out_on_a_locked_phone_uses_no_retry() {
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        script.cleanups = [vec![Outcome::Succeed], vec![Outcome::Hang; 20]]
            .concat()
            .into();
    });
    rig.begin(None, key(true));
    rig.run(50 * MS);
    rig.clear();
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(100 * MS);
    rig.fault(Fault::DeviceLocked);
    rig.run(200 * S);
    assert!(rig.has(ClosingCause::DeviceLocked));
    assert_eq!(rig.calls(Method::Connect), 0, "the phone is still locked");
}

/// The same, and what the user sees: control has given up, and the unlock changes nothing.
///
/// This one mixes two faults. Most of its planned hangs are left after the unlock, so its fault is a
/// lasting one, and ADR-0031 settles that by the normal limit. `lock_wait.rs` has a test for each
/// of the two, and `the_planned_hangs_of_cr_58_outlive_the_lock` shows where the hangs go. Nothing
/// is changed here until the maintainer has decided.
#[test]
#[ignore = "CR-58, its fault outlives the lock, which contradicts ADR-0031: the maintainer decides"]
fn cr_58_the_unlock_brings_control_back() {
    let mut rig = Rig::active(CoordinateMode::Both, |script| {
        script.cleanups = [vec![Outcome::Succeed], vec![Outcome::Hang; 20]]
            .concat()
            .into();
    });
    rig.begin(None, key(true));
    rig.run(50 * MS);
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(100 * MS);
    rig.fault(Fault::DeviceLocked);
    rig.run(200 * S);
    rig.fault(Fault::DeviceUnlocked);
    rig.run(600 * S);
    let state = rig.state().snapshot().expect("a session").control.state;
    assert_ne!(state, ControlState::Failed, "only the lock was in the way");
}

// --- CR-59 -----------------------------------------------------------------------------------

/// The receiver reports a second sender without a proof that it is the same iPhone, and without
/// the end of the first one. Nobody confirmed that phone.
#[test]
#[ignore = "CR-59, waits for a decision of the maintainer"]
fn cr_59_a_second_sender_needs_its_own_confirmation() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.wait(10 * MS);
    sim.stream(StreamEvent::SenderConnected {
        support: sim.support,
        same_device: None,
        appearance: SenderAppearance {
            address: Some(99),
            name: Some(99),
        },
    });
    sim.frame();
    sim.prove(2);
    sim.run(500 * MS);
    let id = sim.submit(None, motion());
    assert!(sim.has(ClosingCause::TargetUnconfirmed));
    assert!(!sim.was_dispatched(id));
}

// --- CR-60 -----------------------------------------------------------------------------------

/// The receiver loses one request for a probe. It would answer every later one, and its picture
/// moves. Nothing asks again, so input stays closed, and nothing reconnects either.
#[test]
#[ignore = "CR-60, waits for a decision of the maintainer"]
fn cr_60_one_lost_probe_request_does_not_end_all_probes() {
    let mut sim = on_request();
    sim.wait(500 * MS);
    let lost = requested_probe(&sim);
    assert!(lost.is_some(), "this one never reaches the iPhone");
    for _ in 0..600 {
        sim.wait(100 * MS);
        sim.frame();
        if requested_probe(&sim).is_some_and(|id| Some(id) != lost) {
            answer_probe(&mut sim);
        }
    }
    assert!(probe_requests(&sim) > 1, "one request in a minute");
    assert!(sim.is_open(), "{:?}", sim.causes());
}

// --- CR-61 -----------------------------------------------------------------------------------

/// The event channel closes, and the link does not. ADR-0004 treats that as `Disconnected`, but
/// nobody has told the backend. The key stays down, and no later `connect` can work.
#[test]
fn cr_61_a_link_with_a_closed_channel_is_disconnected() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.begin(None, key(true));
    rig.run(50 * MS);
    rig.clear();
    rig.fault(Fault::EventsLost(u64::MAX - 1));
    rig.fault(Fault::EventsLost(u64::MAX - 1));
    rig.run(5 * S);
    assert_eq!(rig.calls(Method::Disconnect), 1);
    assert_eq!(rig.phone().pressed(), 0);
    assert!(rig.state().snapshot().expect("a session").control.state == ControlState::Ready);
}

/// `disconnect()` fails once. The state counts the link as closed, and the backend does not.
#[test]
fn cr_61_a_disconnect_that_fails_once_does_not_end_control() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let error = || Err(ControlError::not_sent(ErrorKind::Timeout));
    rig.stage().planned.push((Method::Disconnect, error()));
    // One failed release ends the connection, and the reconnect closes the old link first.
    rig.stage().planned.push((Method::Release, error()));
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(200 * S);
    let state = rig.state().snapshot().expect("a session").control.state;
    assert_eq!(state, ControlState::Ready);
}

// --- CR-62 -----------------------------------------------------------------------------------

/// `Both`, and the window is resized. The phone has not turned, and the application says so with
/// the time at which it last heard of the orientation. ADR-0005, point 8: relative input of `Both`
/// needs no orientation. Without any it stays open, and with an old one it does not. The row of
/// RT-05-09 says that `GeometryPending` stays and names no mode, so the two have to be reconciled.
#[test]
#[ignore = "CR-62, waits for a decision of the maintainer"]
fn cr_62_an_old_orientation_does_not_close_relative_input() {
    let mut sim = Sim::active(CoordinateMode::Both);
    let old = sim.geometry_reading();
    sim.auto.read_geometry = false;
    sim.wait(1);
    sim.clear();
    sim.ui(UiEvent::AreaChanged(Some(area(600.0, 900.0))));
    let mut answered = 0;
    for _ in 0..600 {
        sim.run(100 * MS);
        let reads = sim.count(|effect| matches!(effect, Effect::ReadGeometry { .. }));
        while reads > 0 && sim.geometry_request() > answered {
            answered = sim.geometry_request();
            sim.control(ControlEvent::GeometryRead {
                request_id: answered,
                reading: old,
            });
        }
    }
    assert!(answered > 0);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.accepts(None, motion()), Ok(()));
}

// --- CR-64 -----------------------------------------------------------------------------------

/// The receiver ends while it waits for an iPhone. ADR-0014: an ended process counts like a
/// transport that closed. Nothing starts another one, and the state shows no error.
#[test]
#[ignore = "CR-64, waits for a decision of the maintainer"]
fn cr_64_a_receiver_that_ends_before_a_sender_came_is_noticed() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.start(Some(target()));
    sim.wait(S);
    sim.clear();
    let before = sim.view();
    sim.stream(StreamEvent::TransportClosed);
    sim.wait(HOUR);
    assert!(
        !sim.receiver_starts().is_empty() || sim.view() != before,
        "nobody can connect to a receiver that is gone"
    );
}

// --- CR-65 -----------------------------------------------------------------------------------

/// A movement expires while the loop is late, and a click was made 5 ms after it. A click that
/// waited is dropped with the movement (S2, "A click after a lost movement is not sent"). This one
/// comes a moment later into the queue, and nobody can have seen the loss by then.
#[test]
#[ignore = "CR-65, waits for a decision of the maintainer"]
fn cr_65_a_click_made_before_the_loss_was_known_is_not_sent() {
    let far = ControlCommand::MoveRelative {
        motion: RelativeMotion {
            dx_counts: 300,
            dy_counts: 0,
        },
    };
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    rig.frame();
    rig.run(MS);
    rig.clear();
    let lost = rig.submit(None, far).expect("room");
    rig.clock.advance_by(5 * MS);
    let down = rig.submit(DRAG, button(true)).expect("room");
    rig.submit(DRAG, button(false)).expect("room");
    rig.stall(60 * MS);
    rig.run(100 * MS);
    let expired = Some(Refusal::Rejected(ErrorKind::Timeout));
    assert_eq!(rig.refusal(lost), expired);
    assert!(
        rig.identity(down).is_none(),
        "the pointer is 300 counts away"
    );
}

// --- CR-66 -----------------------------------------------------------------------------------

/// The loop is 260 ms late at the moment when a probe is due. The receiver was never asked, so it
/// cannot have been slow, and the picture is complete.
#[test]
#[ignore = "CR-66, waits for a decision of the maintainer"]
fn cr_66_a_late_loop_does_not_blame_a_probe_that_was_never_sent() {
    let mut sim = on_request();
    sim.wait(500 * MS - 1);
    assert_eq!(probe_requests(&sim), 0);
    sim.now += 260 * MS;
    sim.send(Event::Tick);
    assert_eq!(probe_requests(&sim), 1, "only now the receiver is asked");
    assert_eq!(sim.releases(), 0, "{:?}", sim.causes());
}

// --- CR-67 -----------------------------------------------------------------------------------

/// RT-02-05: a turn, one picture of it, and then a static screen. The phone turned 20 ms before the
/// picture came, and the backend says so, but the state hears both in the same moment. ADR-0005
/// asks for a picture from after the change. It compares with the time of hearing instead.
///
/// **Met for `Relative`, and not met for `Both` and `Absolute`.** With positions, input waits for the
/// next picture, because a half turn that nobody reports would look the same (CR-67A, ADR-0035). So
/// this test has to fail at `Both`. It is no proof that RT-02-05 is met, and it turns red as soon as
/// somebody opens input there again. The safety that took its place is in `stale_picture.rs`.
#[test]
#[should_panic(expected = "Both: {GeometryPending}")]
fn cr_67_the_picture_of_a_turn_counts_when_the_report_is_heard_with_it() {
    for mode in [CoordinateMode::Relative, CoordinateMode::Both] {
        let mut sim = Sim::active(mode);
        sim.wait(MS);
        let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
        sender.send(BackendEventKind::GeometryChanged, sim.now);
        sim.metrics = sim.metrics.map(|_| landscape());
        sim.orientation = sim.orientation.map(|_| Orientation::LandscapeLeft);
        sim.wait(20 * MS);
        sim.set_picture(LANDSCAPE_FRAME);
        sim.frame();
        sim.observe(receiver.read());
        sim.run(60 * S); // A static screen. Every probe is answered.
        assert!(sim.is_open(), "{mode:?}: {:?}", sim.causes());
    }
}

// --- KI-42 -----------------------------------------------------------------------------------

/// KI-42 with a key that the operation pressed late. The release after the end fails once. The
/// phone, the connection and the backend work, and nobody ever releases the key.
#[test]
fn ki_42_a_key_is_not_held_for_ever_after_one_failed_release() {
    let transient = Outcome::Fail(ErrorKind::Transient);
    let cleanups = vec![Outcome::Succeed, Outcome::Succeed, transient];
    let mut rig = in_doubt(Some(4 * S), cleanups);
    rig.run(HOUR);
    assert_eq!(rig.phone().pressed(), 0, "a key is down for an hour");
}

/// KI-42 with a locked phone that refuses the release. The unlock is reported, and nothing follows.
#[test]
fn ki_42_the_unlock_starts_the_release_again() {
    let locked = Outcome::Fail(ErrorKind::DeviceLocked);
    let mut rig = in_doubt(None, vec![Outcome::Succeed, Outcome::Succeed, locked]);
    rig.run(500 * MS);
    rig.fault(Fault::DeviceLocked);
    rig.run(100 * MS);
    rig.fault(Fault::OperationEnded {
        command_sequence: 1,
    });
    rig.run(60 * S);
    rig.fault(Fault::DeviceUnlocked);
    rig.run(HOUR);
    assert!(
        rig.state().doubt().is_none(),
        "{:?}",
        rig.state().recovery()
    );
}

// --- KI-44 -----------------------------------------------------------------------------------

/// The stream was lost, and another sender is connected. Nothing of it is on the screen yet.
/// ADR-0029 (proposed): the user can only confirm a phone whose picture they see.
#[test]
#[ignore = "KI-44, waits for a decision on ADR-0029"]
fn ki_44_a_phone_without_a_picture_cannot_be_confirmed() {
    for mode in [
        CoordinateMode::Relative,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
    ] {
        let mut sim = Sim::active(mode);
        sim.stream(StreamEvent::TransportClosed);
        sim.attempt(Subsystem::Stream);
        sim.connect_sender(None);
        sim.confirm();
        assert!(sim.has(ClosingCause::TargetUnconfirmed), "{mode:?}");
        sim.pipeline(PipelineHealth::Healthy);
        sim.frame();
        sim.prove(2);
        sim.run(300 * MS);
        assert!(!sim.is_open(), "{mode:?}: nobody has seen it yet");
    }
}

/// The same with a doubt. The question about the affected phone comes, and the answer ends the
/// doubt, although no picture of this phone was ever shown.
#[test]
#[ignore = "KI-44, waits for a decision on ADR-0029"]
fn ki_44_no_question_about_the_past_without_a_picture() {
    let mut sim = Sim::active_with(CoordinateMode::Relative, |sim| {
        sim.longest_us = Some(5 * S);
    });
    sim.lose_a_command();
    sim.run(8 * S);
    sim.stream(StreamEvent::TransportClosed);
    sim.attempt(Subsystem::Stream);
    sim.connect_sender(None);
    sim.confirm();
    assert_eq!(
        sim.view().presentation.display,
        DisplayAvailability::NotShowing
    );
    assert!(sim.question().is_none(), "the user sees no phone");
}
