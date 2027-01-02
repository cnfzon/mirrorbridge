//! The corrections of Master Task 007.6.3 at the same time: CR-56, CR-57, CR-58, CR-61, CR-67 and
//! KI-42, two or three in each story. Every correction alone has its own file.
//!
//! Mock backend, synthetic data and virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, CommandIdentity, ControlError, CoordinateMode, ErrorKind,
    Orientation, Support,
};
use mirrorbridge_control::mock::{Answer, CommandScript, Fault, RemoteBehavior};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, ControlEvent, Crop, Effect, Frame, Path, Refusal, ReleaseOwner,
    Report, StreamEvent, Subsystem,
};
use rig::{Mark, Method, Rig};
use support::{button, key, landscape, tap, Auto, Sim, LANDSCAPE_FRAME, MS};

const S: u64 = 1_000 * MS;
const HOUR: u64 = 3_600 * S;
const WITH_POSITIONS: [CoordinateMode; 2] = [CoordinateMode::Absolute, CoordinateMode::Both];
/// The connection that pressed something.
const FIRST: Option<ReleaseOwner> = Some(ReleaseOwner {
    backend: BackendKind::Mock,
    control_epoch: 1,
});

// --- The reducer alone ---------------------------------------------------------------------------

struct Story {
    sim: Sim,
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
}

impl Story {
    /// A command is in doubt, its end was reported, and the release after that runs.
    fn releasing() -> Self {
        let mut sim = Sim::active(CoordinateMode::Relative);
        let command_sequence = sim.lose_a_command();
        sim.run(200 * MS);
        let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
        sim.auto.release = false;
        sim.clear();
        let mut story = Self {
            sim,
            sender,
            receiver,
        };
        story.says(BackendEventKind::OperationEnded { command_sequence });
        assert_eq!(story.sim.releases(), 1);
        story
    }

    fn says(&mut self, kind: BackendEventKind) {
        self.sender.send(kind, self.sim.now);
        let snapshot = self.receiver.read();
        self.sim.observe(snapshot);
    }

    fn ended(&self) -> usize {
        let end = Report::DoubtEnded(Path::ReportedEnd);
        self.sim.reports(end)
    }

    /// The next check after this one.
    fn next_check(&mut self) {
        let is_check = |effect: &Effect| matches!(effect, Effect::ReadState { .. });
        let before = self.sim.count(is_check);
        while self.sim.count(is_check) == before {
            self.sim.run(50 * MS);
        }
    }

    fn connections(&self) -> usize {
        let is_one = |e: &Effect| matches!(e, Effect::Disconnect { .. } | Effect::Connect { .. });
        self.sim.count(is_one)
    }
}

/// CR-58 and KI-42: the release after the report runs out of time on a locked phone, and the next
/// one fails after the unlock. Both reasons repeat the same request, and they share two repetitions.
#[test]
fn a_lock_and_a_fault_share_two_repetitions() {
    let mut story = Story::releasing();
    story.sim.locked = Some(true);
    story.says(BackendEventKind::DeviceLocked);
    story.sim.answer_release(Err(ErrorKind::Timeout));
    story.sim.run(90 * S);
    assert_eq!(story.sim.releases(), 1, "a locked phone is left alone");
    story.sim.locked = Some(false);
    story.says(BackendEventKind::DeviceUnlocked);
    story.sim.wait(MS);
    assert_eq!(story.sim.releases(), 2, "the unlock allows one");
    story.sim.answer_release(Err(ErrorKind::Transient));
    story.next_check();
    assert_eq!(story.sim.releases(), 3, "a good check allows one more");
    story.sim.answer_release(Err(ErrorKind::Transient));
    story.sim.run(HOUR);
    assert_eq!(story.sim.releases(), 3, "and that was the last one");
    // Not even another lock brings more of them.
    story.sim.locked = Some(true);
    story.says(BackendEventKind::DeviceLocked);
    story.sim.run(S);
    story.sim.locked = Some(false);
    story.says(BackendEventKind::DeviceUnlocked);
    story.sim.run(S);
    assert_eq!((story.sim.releases(), story.ended()), (3, 0));
    assert_eq!(story.connections(), 0);
    assert_eq!(story.sim.state.automatic_starts(Subsystem::Control), 0);
    assert!(story.sim.state.doubt().is_some() && !story.sim.is_open());
    let recovery = story.sim.state.recovery().expect("a doubt");
    assert!(recovery.awaits_release_after_end && !recovery.hears_end);
}

/// KI-42 and CR-56: the repetition works, and then the check after it fails up to three times. The
/// first two failures are heartbeats that failed. The third one ends the connection, as always.
#[test]
fn the_check_after_a_repetition_may_fail_twice() {
    for failures in 0..=3 {
        let mut story = Story::releasing();
        story.sim.answer_release(Err(ErrorKind::Transient));
        story.next_check();
        assert_eq!(story.sim.releases(), 2);
        story.sim.auto.read_state = false;
        story.sim.auto.connect = false;
        story.sim.answer_release(Ok(()));
        for _ in 0..failures {
            assert_eq!((story.ended(), story.connections()), (0, 0));
            story.sim.answer_state(Err(ErrorKind::Timeout));
            if story.connections() == 0 {
                story.next_check();
            }
        }
        if failures < 3 {
            story.sim.answer_state(Ok(()));
            assert_eq!((story.ended(), story.connections()), (1, 0), "{failures}");
            story.sim.auto = Auto::ALL;
            story.sim.frame();
            story.sim.run(300 * MS);
            assert!(story.sim.is_open(), "{:?}", story.sim.causes());
        } else {
            assert_eq!(
                story.ended(),
                0,
                "the connection is gone, and path A with it"
            );
            assert!(story.connections() > 0);
            assert!(story.sim.state.doubt().is_some() && !story.sim.is_open());
        }
        assert_eq!(story.sim.releases(), 2, "{failures}");
        assert!(story.sim.sent.is_empty(), "nothing is sent again");
    }
}

/// CR-57 and CR-58: an `Up` is refused at its place, so the connection owes the release, and the
/// phone is locked. The debt waits for the unlock with its owner, and no other request is made.
#[test]
fn a_refused_up_on_a_locked_phone_waits_for_the_unlock() {
    let mut sim = Sim::active(CoordinateMode::Relative);
    sim.auto.read_state = false;
    sim.auto.release = false;
    sim.clear();
    while sim.count(|effect| matches!(effect, Effect::ReadState { .. })) == 0 {
        sim.wait(10 * MS);
        sim.probe(0);
    }
    let (_, request_id) = sim.last_state_request();
    let down = sim.submit(Some(7), button(true));
    assert!(sim.was_dispatched(down));
    sim.wait(2 * MS);
    sim.answer_command();
    let began_us = sim.now;
    let up = sim.submit(Some(7), button(false));
    sim.wait(MS);
    sim.capabilities.pointer_button = Support::Unsupported;
    let result = Ok(Box::new(sim.state_reading()));
    sim.control(ControlEvent::StateRead {
        request_id,
        began_us,
        result,
    });
    sim.wait(20 * MS);
    assert!(sim.refusal(up).is_some() && sim.releases() == 1);
    assert_eq!(sim.state.release_owner(), FIRST);
    let request = sim.release();

    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::DeviceLocked, sim.now);
    sim.locked = Some(true);
    sim.observe(receiver.read());
    sim.answer_release(Err(ErrorKind::Timeout));
    sim.auto.read_state = true;
    sim.capabilities.pointer_button = Support::Supported;
    sim.run(100 * S);
    assert_eq!((sim.releases(), sim.connects()), (1, 0));
    assert_eq!(sim.state.automatic_starts(Subsystem::Control), 0);
    assert_eq!(sim.state.release_owner(), FIRST);
    sim.locked = Some(false);
    sender.send(BackendEventKind::DeviceUnlocked, sim.now);
    sim.auto.release = true;
    sim.observe(receiver.read());
    sim.run(300 * MS);
    let (epoch, cleanup_id, attempt) = request;
    assert_eq!(sim.release(), (epoch, cleanup_id, attempt + 1));
    assert_eq!(sim.state.release_owner(), None);
    sim.frame();
    sim.run(300 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
}

// --- The actor and the mock ----------------------------------------------------------------------

/// Nobody knows whether the key went down. The phone presses it after 4 s, and then it says so.
fn presses_late(mode: CoordinateMode) -> Rig {
    let first = CommandIdentity {
        session_id: support::SESSION,
        control_epoch: 1,
        sequence: 1,
    };
    let mut rig = Rig::active(mode, |script| {
        script.longest_operation = None;
        let late = CommandScript {
            remote: RemoteBehavior::ExecuteAfterUs(4 * S),
            answer: Answer::AfterCompletion,
            ..CommandScript::default()
        };
        script.commands.insert(first, late);
    });
    rig.is_strict = true;
    rig.clear();
    rig.begin(None, key(true));
    rig.run(1_510 * MS);
    assert!(rig.state().doubt().is_some());
    rig
}

fn releases_fail(rig: &Rig, count: usize) {
    let error = || Err(ControlError::not_sent(ErrorKind::Transient));
    let planned = (0..count).map(|_| (Method::Release, error()));
    rig.stage().planned.extend(planned);
}

/// The phone turns, and its only picture arrives while the loop stands still. So the state hears of
/// both at once.
fn turns(rig: &mut Rig) {
    rig.fault(Fault::GeometryChanged(Some(landscape())));
    rig.stage().orientation = Some(Orientation::LandscapeLeft);
    rig.sleep(20 * MS);
    let frame = turned(rig.next_frame());
    rig.stream(StreamEvent::FramePresented(frame));
    rig.stall(5 * MS);
}

/// A picture of the phone in landscape.
fn turned(frame: Frame) -> Frame {
    Frame {
        geometry_revision: 2,
        size: LANDSCAPE_FRAME,
        crop: Crop {
            left_px: 0,
            top_px: 0,
            size: LANDSCAPE_FRAME,
        },
        ..frame
    }
}

/// The picture is from before the report, so it gives no positions (ADR-0035). With the next one,
/// input is open, and a tap arrives with the geometry of the turned phone.
fn is_turned(rig: &mut Rig, context: &str) {
    assert!(
        rig.has(ClosingCause::GeometryPending),
        "{context}: {:?}",
        rig.state().closing_causes()
    );
    let sent = rig.executions();
    let input = rig.give(None, tap());
    let refusal = rig.refusal(input);
    assert!(
        matches!(refusal, Some(Refusal::GateClosed(_))),
        "{context}: {refusal:?}"
    );
    let frame = turned(rig.next_frame());
    rig.stream(StreamEvent::FramePresented(frame));
    rig.run(300 * MS);
    assert_eq!(rig.executions(), sent, "{context}: nothing old is sent");
    assert!(
        rig.is_open(),
        "{context}: {:?}",
        rig.state().closing_causes()
    );
    let snapshot = *rig.state().geometry().expect("a snapshot");
    assert_eq!(snapshot.frame_size(), LANDSCAPE_FRAME, "{context}");
    let orientation = Some(Orientation::LandscapeLeft);
    assert_eq!(snapshot.orientation(), orientation, "{context}");
    assert!(snapshot.transform().is_some(), "{context}");
    let input = rig.give(None, tap());
    rig.run(50 * MS);
    let outcome = rig.outcome(input);
    let is_sent = matches!(outcome, Some(CommandOutcome::Dispatched(_)));
    assert!(is_sent, "{context}: {outcome:?}");
}

/// CR-67 and KI-42: the phone turns while the connection still owes the release after the report.
/// Both go on beside each other, and the next picture is enough in the end.
#[test]
fn a_turn_during_a_repetition() {
    for mode in WITH_POSITIONS {
        for turns_at in [3_900 * MS, 4_100 * MS, 4_600 * MS, 6 * S] {
            let mut rig = presses_late(mode);
            releases_fail(&rig, 1);
            let begun = rig.now() - 1_510 * MS;
            rig.run_until(begun + turns_at);
            turns(&mut rig);
            rig.run_until(begun + 9 * S);
            let context = format!("{mode:?}, {turns_at} us");
            assert!(rig.state().doubt().is_none(), "{context}");
            assert_eq!(rig.phone().pressed(), 0, "{context}");
            assert_eq!(rig.calls(Method::Connect), 0, "{context}");
            assert_eq!(rig.executions(), 1, "{context}: nothing is sent again");
            is_turned(&mut rig, &context);
            rig.check();
            rig.check_replay();
        }
    }
}

/// CR-58 and CR-67: a key is down, the phone is locked, and the release gets no answer. The phone
/// turns before the unlock, or in the same moment.
#[test]
fn a_turn_while_the_release_waits_for_the_unlock() {
    for mode in WITH_POSITIONS {
        for is_before in [true, false] {
            let mut rig = Rig::active(mode, |_| {});
            rig.is_strict = true;
            rig.stage().is_same_phone = true;
            rig.begin(None, key(true));
            rig.run(50 * MS);
            rig.clear();
            rig.stage().stuck.release = true;
            rig.fault(Fault::DeviceLocked);
            rig.run(40 * S);
            assert_eq!(rig.calls(Method::Release), 1);
            if is_before {
                turns(&mut rig);
                rig.run(40 * S);
                assert!(!rig.is_open() && rig.has(ClosingCause::DeviceLocked));
            }
            rig.stage().stuck.release = false;
            rig.fault(Fault::DeviceUnlocked);
            if !is_before {
                turns(&mut rig);
            }
            rig.run(S);
            let context = format!("{mode:?}, before the unlock: {is_before}");
            assert_eq!(rig.calls(Method::Release), 2, "{context}");
            assert_eq!(rig.calls(Method::Connect), 0, "{context}");
            assert_eq!(rig.phone().pressed(), 0, "{context}");
            assert_eq!(rig.state().release_owner(), None, "{context}");
            is_turned(&mut rig, &context);
            rig.check();
            rig.check_replay();
        }
    }
}

/// KI-42 and CR-61: both repetitions fail, then the link is lost, and closing it fails as well. So
/// another object takes its place, after that call and not before. The release works there, but the
/// report does not count any more, so the doubt stays.
#[test]
fn a_link_that_closes_late_after_two_repetitions() {
    let mut rig = presses_late(CoordinateMode::Relative);
    releases_fail(&rig, 3);
    rig.run(10 * S);
    assert_eq!(rig.calls(Method::Release), 4, "one, and two more");
    assert_eq!(rig.phone().pressed(), 1);
    let error = ControlError::not_sent(ErrorKind::Transient);
    rig.stage().planned.push((Method::Disconnect, Err(error)));
    rig.stage().is_same_phone = true;
    rig.fault(Fault::SilentDisconnect);
    rig.run(20 * S);
    let closed = rig.times(|m| m == Method::Disconnect, Mark::Returned);
    let started = rig.times(|m| m == Method::Connect, Mark::Called);
    assert_eq!((closed.len(), started.len()), (1, 1));
    assert!(
        closed[0] <= started[0],
        "first the old link, then the new one"
    );
    assert_eq!(rig.phone().pressed(), 0, "the new link let go of it");
    assert!(rig.state().doubt().is_some() && !rig.is_open());
    let recovery = rig.state().recovery().expect("a doubt");
    assert!(!recovery.awaits_release_after_end && !recovery.hears_end);
    assert_eq!(rig.executions(), 1, "nothing is sent again");
    rig.check();
    rig.check_replay();
}

/// Whatever happens to control, the stream goes on.
#[test]
fn the_stream_never_notices() {
    let mut rig = presses_late(CoordinateMode::Both);
    releases_fail(&rig, 9);
    rig.run(3 * S);
    rig.fault(Fault::DeviceLocked);
    turns(&mut rig);
    rig.run(20 * S);
    rig.fault(Fault::DeviceUnlocked);
    rig.fault(Fault::Disconnect);
    rig.run(60 * S);
    assert!(rig.is_live());
    assert_eq!(rig.state().automatic_starts(Subsystem::Stream), 0);
    rig.check();
    rig.check_replay();
}
