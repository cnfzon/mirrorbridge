//! The queue: limits, merging, rate, times and numbers, one step around each limit.
//! Virtual time and a scripted backend.

#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, Contact, ControlCommand, CoordinateMode, Delivery,
    ErrorKind, GestureMode, NormalizedPoint, Phase, RelativeMotion, Support,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    merge_relative, next_deadline, reduce, ClosingCause, CommandOutcome, ControlEvent, Effect,
    Event, Refusal, StreamEvent, Subsystem, TestCounter, UiEvent, UserEvent, EVIDENCE_WAIT_US,
    FRESH_FRAME_US, MAX_PRESSED_KEYS, MAX_QUEUED, MAX_QUEUED_BYTES, MOVE_TTL_US, PROBE_INTERVAL_US,
    SLOW_PROBE_US, TAP_TTL_US, TEXT_TTL_US,
};
use stream_model::{Fate, Model, SEND};
use support::{
    button, dpi, key, other_target, scroll, tap, target, Sim, ALL_VERIFIED, CENTER, E1_ON_REQUEST,
    MS,
};

const EXPIRED: Refusal = Refusal::Rejected(ErrorKind::Timeout);
const NOT_THERE: Refusal = Refusal::Rejected(ErrorKind::InvalidSequence);
const DRAG: Option<u64> = Some(7);
/// The first whole microsecond after a slot of 120 Hz.
const SLOT: u64 = 8_334;

fn is_probe(effect: &Effect) -> bool {
    matches!(effect, Effect::SendProbe { .. })
}

fn by(dx_counts: i32, dy_counts: i32) -> ControlCommand {
    ControlCommand::MoveRelative {
        motion: RelativeMotion {
            dx_counts,
            dy_counts,
        },
    }
}

fn wheel(horizontal_detents: i32, vertical_detents: i32) -> ControlCommand {
    ControlCommand::Scroll {
        horizontal_detents,
        vertical_detents,
        at: None,
    }
}

fn text(length: usize) -> ControlCommand {
    ControlCommand::Text {
        text: "x".repeat(length),
    }
}

fn touch(finger: u8, phase: Phase, x: f64) -> ControlCommand {
    ControlCommand::Touch {
        gesture_id: 7,
        contact: Contact {
            id: finger,
            point: NormalizedPoint { x, y: 0.5 },
            phase,
            offset_ms: 0,
        },
    }
}

fn open_with(mode: CoordinateMode, change: impl FnOnce(&mut Sim)) -> Sim {
    let mut sim = Sim::new(mode);
    change(&mut sim);
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.clear();
    sim
}

fn open_sim() -> Sim {
    open_with(CoordinateMode::Both, |_| {})
}

/// The backend is busy with something harmless, so everything else waits.
fn busy() -> Sim {
    let mut sim = open_sim();
    sim.submit(None, ControlCommand::ClipboardRead);
    assert_eq!(sim.sent.len(), 1);
    sim.clear();
    sim
}

fn quiet(age: u64) -> Model {
    let mut model = Model::open(Sim::new(CoordinateMode::Both), E1_ON_REQUEST);
    model.clear();
    while model.probes.last().is_none_or(|p| p.sent_us.is_none()) {
        model.run(MS);
    }
    let sent = model.probes[0].sent_us.expect("sent");
    model.run_until(sent + age);
    model.clear();
    model
}

/// Time passes, and the iPhone answers a probe every 100 ms.
fn stay_alive(sim: &mut Sim, duration: u64) {
    let end = sim.now + duration;
    while sim.now < end {
        sim.wait((100 * MS).min(end - sim.now));
        if sim.now < end {
            sim.probe(0);
        }
    }
}

/// The backend answers at once until nothing waits.
fn drain(sim: &mut Sim) {
    sim.backend_us = Some(0);
    sim.answer_command();
    for _ in 0..200 {
        sim.wait(SLOT);
        if sim.queue_len() == 0 {
            sim.wait(1);
            return;
        }
    }
    panic!("the queue does not end");
}

fn motion_sum(sent: &[(u64, CommandEnvelope)]) -> (i64, i64) {
    let motions = sent.iter().filter_map(|(_, e)| match e.command {
        ControlCommand::MoveRelative { motion } => Some(motion),
        _ => None,
    });
    motions.fold((0, 0), |(x, y), motion| {
        (
            x + i64::from(motion.dx_counts),
            y + i64::from(motion.dy_counts),
        )
    })
}

// --- Limits -------------------------------------------------------------------------

#[test]
fn the_65th_command_does_not_fit() {
    let mut sim = busy();
    for count in 1..=MAX_QUEUED {
        let id = sim.submit(None, tap());
        assert_eq!((sim.queue_len(), sim.outcome(id)), (count, None));
    }
    let id = sim.submit(None, tap());
    assert_eq!(sim.queue_len(), 64);
    assert_eq!(sim.refusal(id), Some(Refusal::QueueFull));
    // One place becomes free.
    sim.answer_command();
    sim.wait(SLOT);
    assert_eq!(sim.queue_len(), 63);
    let id = sim.submit(None, tap());
    assert_eq!((sim.queue_len(), sim.outcome(id)), (64, None));
}

#[test]
fn a_full_queue_drops_only_movements_that_nobody_needs() {
    // A free movement between other commands, and a finger whose position is followed by
    // a newer one.
    let mut sim = busy();
    let free = sim.submit(None, by(1, 0));
    let down = sim.submit(DRAG, touch(0, Phase::Down, 0.1));
    let older = sim.submit(DRAG, touch(0, Phase::Move, 0.2));
    sim.submit(None, tap());
    let newest = sim.submit(DRAG, touch(0, Phase::Move, 0.3));
    while sim.queue_len() < MAX_QUEUED {
        sim.submit(None, tap());
    }
    let up = sim.submit(DRAG, touch(0, Phase::Up, 0.3));
    assert_eq!(sim.refusal(free), Some(Refusal::Evicted));
    assert_eq!(sim.outcome(up), None);
    let next = sim.submit(None, tap());
    assert_eq!(sim.refusal(older), Some(Refusal::Evicted));
    assert_eq!(sim.outcome(next), None);
    // Nothing is left that can go.
    let last = sim.submit(None, tap());
    assert_eq!(sim.refusal(last), Some(Refusal::QueueFull));
    for id in [down, newest, up] {
        assert_eq!(
            sim.outcome(id),
            None,
            "never a press, its end or the last move"
        );
    }
    assert_eq!(sim.releases(), 0);
}

/// The press is not sent yet, so there is nothing to release.
#[test]
fn an_up_that_does_not_fit_takes_an_unsent_press_with_it() {
    for (gesture, down, up) in [
        (DRAG, button(true), button(false)),
        (None, key(true), key(false)),
    ] {
        let mut sim = busy();
        let down = sim.submit(gesture, down);
        while sim.queue_len() < MAX_QUEUED {
            sim.submit(None, tap());
        }
        let up = sim.submit(gesture, up);
        assert_eq!(sim.refusal(up), Some(Refusal::QueueFull));
        assert_eq!(sim.refusal(down), Some(Refusal::GestureEnded));
        assert_eq!((sim.releases(), sim.queue_len()), (0, MAX_QUEUED - 1));
    }
}

#[test]
fn the_variable_data_is_bounded() {
    let mut sim = busy();
    let id = sim.submit(None, text(MAX_QUEUED_BYTES + 1));
    assert_eq!(sim.refusal(id), Some(Refusal::TooLarge));
    let movement = sim.submit(None, by(1, 1));
    let first = sim.submit(None, text(MAX_QUEUED_BYTES - 1));
    let second = sim.submit(None, text(1));
    let third = sim.submit(None, text(1));
    assert_eq!((sim.outcome(first), sim.outcome(second)), (None, None));
    assert_eq!(sim.refusal(third), Some(Refusal::QueueFull));
    assert_eq!(sim.outcome(movement), None, "its loss would not help");
    // The room comes back.
    drain(&mut sim);
    sim.backend_us = None;
    sim.submit(None, tap());
    let id = sim.submit(None, text(MAX_QUEUED_BYTES));
    assert_eq!(sim.outcome(id), None);

    let mut sim = busy();
    let contacts = |count: usize| {
        let contact = |phase| Contact {
            id: 0,
            point: CENTER,
            phase,
            offset_ms: 20,
        };
        let mut contacts = vec![contact(Phase::Move); count];
        contacts[0] = contact(Phase::Down);
        contacts[count - 1] = contact(Phase::Up);
        ControlCommand::MultiTouch { contacts }
    };
    let limit = MAX_QUEUED_BYTES / size_of::<Contact>();
    let id = sim.submit(Some(1), contacts(limit + 1));
    assert_eq!(sim.refusal(id), Some(Refusal::TooLarge));
    let id = sim.submit(Some(1), contacts(limit));
    assert_eq!(sim.outcome(id), None);
}

#[test]
fn the_pressed_keys_are_bounded() {
    let mut sim = open_sim();
    sim.backend_us = Some(0);
    let press = |usage_id, pressed| ControlCommand::Key { usage_id, pressed };
    let limit = u16::try_from(MAX_PRESSED_KEYS).expect("small");
    for usage in 0..limit {
        let id = sim.submit(None, press(usage, true));
        sim.wait(SLOT);
        assert!(sim.was_dispatched(id));
    }
    let id = sim.submit(None, press(limit, true));
    assert_eq!(sim.refusal(id), Some(Refusal::TooManyKeys));
    let id = sim.submit(None, press(0, false));
    sim.wait(SLOT);
    assert!(sim.was_dispatched(id));
    let id = sim.submit(None, press(limit, true));
    sim.wait(SLOT);
    assert!(sim.was_dispatched(id));
}

// --- Times --------------------------------------------------------------------------

#[test]
fn every_command_expires_exactly_at_its_time() {
    let commands = [
        (tap(), TAP_TTL_US),
        (key(true), TAP_TTL_US),
        (scroll(None), TAP_TTL_US),
        (by(1, 1), MOVE_TTL_US),
        (text(1), TEXT_TTL_US),
    ];
    assert_eq!((TAP_TTL_US, MOVE_TTL_US), (200 * MS, 50 * MS));
    for (command, ttl) in commands {
        for (age, sent) in [(ttl - 1, true), (ttl, false), (ttl + 1, false)] {
            let mut sim = busy();
            let id = sim.submit(None, command.clone());
            stay_alive(&mut sim, age);
            sim.answer_command();
            assert_eq!(sim.was_dispatched(id), sent, "{command:?} after {age}");
            assert_eq!(sim.refusal(id), (!sent).then_some(EXPIRED));

            // The same if it arrives late.
            let mut sim = open_sim();
            let envelope = CommandEnvelope {
                sequence: 0,
                deadline_us: u64::MAX,
                ..sim.envelope(None, command.clone())
            };
            stay_alive(&mut sim, age);
            let id = sim.submit_envelope(envelope);
            assert_eq!(sim.was_dispatched(id), sent, "{command:?} at {age}");
        }
    }
}

#[test]
fn a_caller_can_shorten_a_deadline_and_never_extend_it() {
    let mut sim = busy();
    let own = |sim: &Sim, deadline_us| CommandEnvelope {
        sequence: 0,
        deadline_us,
        ..sim.envelope(None, tap())
    };
    let now = sim.now;
    sim.submit_envelope(own(&sim, now + 10));
    sim.submit_envelope(own(&sim, now + 10_000 * MS));
    let deadlines: Vec<u64> = sim.state.queued().map(|q| q.envelope.deadline_us).collect();
    assert_eq!(deadlines, [now + 10, now + TAP_TTL_US]);
    // A creation in the future would extend it too.
    let future = CommandEnvelope {
        created_us: now + 1,
        ..own(&sim, u64::MAX)
    };
    let id = sim.submit_envelope(future);
    let invalid = Refusal::Rejected(ErrorKind::InvalidArgument);
    assert_eq!(sim.refusal(id), Some(invalid));
    // Only the reducer gives a sequence.
    let numbered = CommandEnvelope {
        sequence: 5,
        ..own(&sim, u64::MAX)
    };
    let id = sim.submit_envelope(numbered);
    assert_eq!(sim.refusal(id), Some(invalid));
}

/// The evidence is an answered probe, 250 ms after its sending.
#[test]
fn recent_evidence_ends_exactly_after_250_ms() {
    assert_eq!((SLOW_PROBE_US, FRESH_FRAME_US), (250 * MS, 250 * MS));
    for (age, sent) in [
        (SLOW_PROBE_US - 1, true),
        (SLOW_PROBE_US, false),
        (SLOW_PROBE_US + 1, false),
    ] {
        let mut model = quiet(age);
        let id = model.sim.submit(None, tap());
        assert_eq!(model.sim.was_dispatched(id), sent, "{age}");
        assert_eq!(model.sim.count(is_probe), usize::from(!sent));
    }
}

/// A periodic probe and one for a command never double each other.
#[test]
fn around_the_periodic_time_there_is_one_request() {
    for age in [
        PROBE_INTERVAL_US - 1,
        PROBE_INTERVAL_US,
        PROBE_INTERVAL_US + 1,
    ] {
        let mut model = quiet(PROBE_INTERVAL_US - 2);
        // Nobody wakes up in between, so the tap comes together with the due probe.
        let at = model.now + age + 2 - PROBE_INTERVAL_US;
        model.now = at;
        model.sim.now = at;
        let id = model.sim.submit(None, tap());
        assert_eq!(model.sim.count(is_probe), 1, "{age}");
        assert_eq!(model.sim.outcome(id), None);
        model.settle();
        model.run(20 * MS + SEND);
        assert!(model.sim.was_dispatched(id));
        assert_eq!(model.sim.count(is_probe), 1, "{age}");
    }
}

/// Text may wait for longer than the 250 ms of ADR-0002, point 6, so the window of the
/// evidence ends first. The answer comes too late, and nothing is sent.
#[test]
fn nobody_waits_for_evidence_longer_than_250_ms() {
    let mut model = quiet(260 * MS);
    let at = model.now;
    let id = model.sim.submit(None, text(3));
    assert_eq!(
        model.sim.state.awaits_evidence_until(),
        Some(at + EVIDENCE_WAIT_US)
    );
    // The request is served late, so its probe is not slow yet when the time is over.
    let probe_id = model
        .sim
        .state
        .evidence_view()
        .and_then(|v| v.requested_probe)
        .expect("requested");
    let sim = &mut model.sim;
    sim.now = at + 100 * MS;
    sim.stream(StreamEvent::ProbeSent {
        probe_id,
        sent_us: sim.now,
    });
    for (now, expected) in [
        (at + EVIDENCE_WAIT_US - 1, None),
        (at + EVIDENCE_WAIT_US, Some(Refusal::NoRecentEvidence)),
    ] {
        sim.now = now;
        sim.send(Event::Tick);
        assert_eq!(sim.refusal(id), expected);
    }
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
    assert!(sim.is_open());
    assert!(sim.sent.is_empty(), "a late answer revives nothing");

    // The same with the answer in the last moment, and in the moment after it.
    for (now, sent) in [(EVIDENCE_WAIT_US - 1, true), (EVIDENCE_WAIT_US, false)] {
        let mut model = quiet(260 * MS);
        let at = model.now;
        let id = model.sim.submit(None, text(3));
        let sim = &mut model.sim;
        sim.now = at + 100 * MS;
        sim.stream(StreamEvent::ProbeSent {
            probe_id,
            sent_us: sim.now,
        });
        sim.now = at + now;
        sim.stream(StreamEvent::ProbeAnswered { probe_id });
        assert_eq!(sim.was_dispatched(id), sent, "{now}");
    }
}

/// The evidence arrived in time, but the backend is busy until it is old again.
#[test]
fn evidence_that_got_old_again_is_asked_for_again() {
    let mut model = quiet(260 * MS);
    let at = model.now;
    let letter = model.sim.submit(None, text(1));
    model.settle();
    // A key-up passes and keeps the backend busy.
    model.run(22 * MS);
    assert!(model.sim.was_dispatched(letter));
    let second = model.sim.submit(None, text(1));
    model.run(300 * MS);
    assert_eq!(model.sim.outcome(second), None, "the backend is busy");
    assert!(!model.sim.state.has_recent_evidence(model.now));
    model.sim.answer_command();
    model.settle();
    assert_eq!(model.sim.outcome(second), None);
    assert!(model.sim.state.awaits_evidence_until().is_some());
    model.run(22 * MS);
    assert!(model.sim.was_dispatched(second));
    assert_eq!(model.sim.count(is_probe), 2);
    assert!(model.now < at + TEXT_TTL_US);
}

// --- Probes and their reports -------------------------------------------------------

/// The report of the sending comes after the answer, or not at all.
#[test]
fn an_answer_before_the_report_of_its_sending_sends_nothing() {
    let mut model = quiet(260 * MS);
    let id = model.sim.submit(None, tap());
    let probe_id = model
        .sim
        .state
        .evidence_view()
        .and_then(|v| v.requested_probe)
        .expect("requested");
    let sim = &mut model.sim;
    sim.wait(10 * MS);
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
    assert_eq!(sim.outcome(id), None, "nobody knows when it was sent");
    let sent_us = sim.now;
    sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    assert_eq!(sim.outcome(id), None, "sent is not answered");
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
    assert!(sim.was_dispatched(id));
    for _ in 0..3 {
        sim.stream(StreamEvent::ProbeAnswered { probe_id });
        sim.answer_command();
        sim.wait(SLOT);
    }
    assert_eq!(sim.sent.len(), 1);
}

/// Four unanswered probes are remembered. Probes for commands do not push out one that
/// could still matter (see the design, "Four probes are still enough").
#[test]
fn a_probe_for_a_command_never_pushes_out_a_young_one() {
    let mut model = quiet(260 * MS);
    let mut remembered = 0;
    for round in 0..200_u64 {
        // Two answers, then losses, so that the oldest one is a probe for a command.
        if round % 7 > 2 {
            model.fates.push_back(Fate::Lost);
        }
        if model.sim.is_open() {
            model.sim.submit(None, tap());
            model.sim.answer_command();
        }
        model.settle();
        model.run(130 * MS + round * 1_037 % (170 * MS));
        let Some(view) = model.sim.state.evidence_view() else {
            model = quiet(260 * MS); // The stream reconnects.
            continue;
        };
        if model.sim.state.automatic_starts(Subsystem::Stream) > 0 {
            model = quiet(260 * MS); // The probes of the old epoch mean nothing now.
            continue;
        }
        remembered = remembered.max(view.remembered_probes);
        let now = model.now;
        let young = model.probes.iter().filter(|p| {
            let sent = p.sent_us.is_some_and(|at| now < at + 2_000 * MS);
            let newest_answered = model.probes.iter().rev().find(|p| p.answered_us.is_some());
            sent && newest_answered.is_none_or(|a| p.id > a.id)
        });
        assert!(view.remembered_probes <= 4);
        assert!(young.count() <= view.remembered_probes, "round {round}");
    }
    assert!(remembered >= 3, "{remembered}");
}

// --- Merging ------------------------------------------------------------------------

#[test]
fn ut_i02_relative_movements_keep_their_sum() {
    let mut sim = open_sim();
    sim.backend_us = Some(2 * MS);
    let mut expected = (0, 0);
    for index in 0..1_000_i32 {
        let (dx, dy) = (index % 17 - 5, 3 - index % 11);
        expected = (expected.0 + i64::from(dx), expected.1 + i64::from(dy));
        sim.submit(None, by(dx, dy));
        sim.wait(MS);
        if index % 100 == 0 {
            sim.probe(0);
        }
    }
    sim.wait(20 * MS);
    assert_eq!(motion_sum(&sim.sent), expected);
    assert!(sim.sent.len() <= 123, "{}", sim.sent.len());
    // Every submitted command has its result.
    assert_eq!(sim.results.len(), 1_000);
}

/// Continuous touch, which only the mock offers (KI-15).
#[test]
fn ut_i01_absolute_movements_keep_the_last_position() {
    let mut sim = open_sim();
    sim.backend_us = Some(MS);
    sim.submit(DRAG, touch(0, Phase::Down, 0.0));
    sim.wait(SLOT);
    sim.sent.clear();
    let start = sim.now;
    let mut last = 0;
    for index in 1..=1_000 {
        last = sim.submit(DRAG, touch(0, Phase::Move, f64::from(index) / 1_000.0));
        sim.wait(MS);
        if index % 100 == 0 {
            sim.probe(0);
        }
    }
    let in_one_second = sim.sent.iter().filter(|(at, _)| at - start < 1_000 * MS);
    assert!(in_one_second.count() <= 120);
    sim.wait(20 * MS);
    let (_, envelope) = sim.sent.last().expect("sent");
    assert_eq!(envelope.command, touch(0, Phase::Move, 1.0));
    assert!(sim.was_dispatched(last), "the newest one survives a merge");
    let up = sim.submit(DRAG, touch(0, Phase::Up, 1.0));
    sim.wait(SLOT);
    assert!(sim.was_dispatched(up));
}

#[test]
fn ut_i03_nothing_is_merged_across_a_press() {
    let mut sim = busy();
    sim.submit(None, by(1, 0));
    sim.submit(DRAG, button(true));
    sim.submit(DRAG, by(2, 0));
    sim.submit(DRAG, by(4, 0));
    sim.submit(DRAG, button(false));
    sim.submit(None, by(8, 0));
    sim.submit(None, by(16, 0));
    drain(&mut sim);
    let moved: Vec<i64> = sim
        .sent
        .iter()
        .map(|e| motion_sum(std::slice::from_ref(e)).0)
        .collect();
    assert_eq!(moved, [1, 0, 6, 0, 24]);
    let names = sim.sent_names();
    assert_eq!((names[1], names[3]), ("PointerButton", "PointerButton"));
    let sequences: Vec<u64> = sim.sent.iter().map(|(_, e)| e.sequence).collect();
    assert_eq!(
        sequences,
        [2, 3, 4, 5, 6],
        "given after the merging, without a gap"
    );
}

#[test]
fn each_finger_keeps_its_own_movement() {
    let mut sim = open_sim();
    sim.submit(DRAG, touch(0, Phase::Down, 0.1));
    sim.answer_command();
    sim.wait(SLOT);
    sim.submit(DRAG, touch(1, Phase::Down, 0.9)); // Keeps the backend busy.
    for step in 1..=20 {
        let x = f64::from(step) / 100.0;
        sim.submit(DRAG, touch(0, Phase::Move, 0.1 + x));
        sim.submit(DRAG, touch(1, Phase::Move, 0.9 - x));
    }
    assert_eq!(sim.queue_len(), 2);
    sim.sent.clear();
    drain(&mut sim);
    let commands: Vec<_> = sim.sent.iter().map(|(_, e)| e.command.clone()).collect();
    let expected = [
        touch(0, Phase::Move, 0.1 + 0.2),
        touch(1, Phase::Move, 0.9 - 0.2),
    ];
    assert_eq!(commands, expected);
}

#[test]
fn ut_i11_a_movement_that_does_not_fit_stays_a_second_one() {
    let motion = |dx_counts, dy_counts| RelativeMotion {
        dx_counts,
        dy_counts,
    };
    let fits = merge_relative(motion(i32::MAX - 1, i32::MIN + 1), motion(1, -1));
    assert_eq!(fits, Some(motion(i32::MAX, i32::MIN)));
    assert_eq!(merge_relative(motion(i32::MAX, 0), motion(1, 0)), None);
    assert_eq!(merge_relative(motion(0, i32::MIN), motion(0, -1)), None);
    for (first, second) in [
        (by(i32::MAX, 5), by(1, 5)),
        (by(5, i32::MIN), by(5, -1)),
        (by(i32::MAX, i32::MAX), by(i32::MAX, i32::MAX)),
    ] {
        let mut sim = busy();
        sim.submit(None, first.clone());
        sim.submit(None, second.clone());
        assert_eq!(sim.queue_len(), 2);
        drain(&mut sim);
        let commands: Vec<_> = sim.sent.iter().map(|(_, e)| e.command.clone()).collect();
        assert_eq!(commands, [first, second], "nothing is cut off");
    }
}

#[test]
fn a_scroll_is_merged_only_in_one_direction_and_place() {
    let at = |x| ControlCommand::Scroll {
        horizontal_detents: 0,
        vertical_detents: 1,
        at: Some(NormalizedPoint { x, y: 0.5 }),
    };
    let merged = |sim: &mut Sim, commands: &[ControlCommand]| -> Vec<ControlCommand> {
        sim.backend_us = None;
        for command in commands {
            sim.submit(None, command.clone());
        }
        sim.state
            .queued()
            .map(|q| q.envelope.command.clone())
            .collect()
    };
    let cases = [
        (vec![wheel(0, 1), wheel(0, 2)], vec![wheel(0, 3)]),
        (vec![wheel(0, -1), wheel(0, -2)], vec![wheel(0, -3)]),
        (
            vec![wheel(0, 1), wheel(0, -1)],
            vec![wheel(0, 1), wheel(0, -1)],
        ),
        (vec![wheel(1, 0), wheel(0, 2)], vec![wheel(1, 2)]),
        (
            vec![wheel(1, 1), wheel(-1, 1)],
            vec![wheel(1, 1), wheel(-1, 1)],
        ),
        (
            vec![wheel(0, i32::MAX), wheel(0, 1)],
            vec![wheel(0, i32::MAX), wheel(0, 1)],
        ),
        (vec![at(0.2), at(0.3)], vec![at(0.2), at(0.3)]),
        (vec![wheel(0, 1), at(0.2)], vec![wheel(0, 1), at(0.2)]),
    ];
    for (commands, expected) in cases {
        assert_eq!(merged(&mut busy(), &commands), expected);
    }
    let mut same = busy();
    assert_eq!(merged(&mut same, &[at(0.2), at(0.2)]).len(), 1);
    // A relative backend ignores the position (ADR-0010).
    let mut relative = open_with(CoordinateMode::Relative, |_| {});
    relative.submit(None, ControlCommand::ClipboardRead);
    assert_eq!(merged(&mut relative, &[at(0.2), at(0.3)]).len(), 1);
}

/// Every other command keeps its place and its number.
#[test]
fn taps_keys_and_text_are_never_merged() {
    for (first, second) in [
        (tap(), tap()),
        (text(1), text(1)),
        (key(true), key(false)),
        (ControlCommand::ClipboardRead, ControlCommand::ClipboardRead),
    ] {
        let mut sim = busy();
        sim.submit(None, first.clone());
        sim.submit(None, second.clone());
        drain(&mut sim);
        let commands: Vec<_> = sim.sent.iter().map(|(_, e)| e.command.clone()).collect();
        assert_eq!(commands, [first, second]);
    }
}

/// A sum keeps the earlier deadline, so no part of it waits for longer than it may.
#[test]
fn an_expired_movement_is_never_part_of_a_newer_one() {
    let mut sim = busy();
    let old = sim.submit(None, by(1, 0));
    sim.wait(30 * MS);
    let merged = sim.submit(None, by(2, 0));
    assert_eq!(
        sim.outcome(merged),
        Some(CommandOutcome::MergedInto(sim.input(old)))
    );
    sim.wait(20 * MS - 1);
    assert_eq!(sim.outcome(old), None);
    // The deadline and the new movement come in the same moment.
    sim.now += 1;
    let new = sim.submit(None, by(4, 0));
    assert_eq!(sim.refusal(old), Some(EXPIRED));
    drain(&mut sim);
    assert_eq!(motion_sum(&sim.sent), (4, 0));
    assert!(sim.was_dispatched(new));

    // A position replaces the old one completely, so it has a deadline of its own.
    let mut sim = open_sim();
    sim.submit(DRAG, touch(0, Phase::Down, 0.1));
    sim.submit(DRAG, touch(0, Phase::Move, 0.2));
    sim.wait(30 * MS);
    let created = sim.now;
    let newest = sim.submit(DRAG, touch(0, Phase::Move, 0.3));
    sim.wait(MOVE_TTL_US - 1);
    assert_eq!(sim.outcome(newest), None);
    assert_eq!(next_deadline(&sim.state), Some(created + MOVE_TTL_US));
}

/// The same input with and without merging: the same place, and fewer commands.
#[test]
fn merging_changes_the_number_of_commands_and_not_their_effect() {
    let run = |merging: bool| {
        let mut sim = open_sim();
        if !merging {
            sim.state = sim.state.clone().without_merging();
        }
        sim.backend_us = Some(0);
        for index in 0..60 {
            sim.submit(None, by(index, -index));
            sim.submit(None, by(1, 1));
            sim.wait(17 * MS); // Slow enough for both ways.
            sim.probe(0);
        }
        sim
    };
    let (merged, single) = (run(true), run(false));
    assert_eq!(motion_sum(&merged.sent), motion_sum(&single.sent));
    assert_eq!(single.sent.len(), 120);
    assert_eq!(merged.sent.len(), 120, "a free slot sends at once");

    let burst = |merging: bool| {
        let mut sim = busy();
        if !merging {
            sim.state = sim.state.clone().without_merging();
        }
        for _ in 0..5 {
            sim.submit(None, by(3, 1));
        }
        drain(&mut sim);
        sim
    };
    let (merged, single) = (burst(true), burst(false));
    assert_eq!(motion_sum(&merged.sent), (15, 5));
    assert_eq!(motion_sum(&single.sent), (15, 5));
    assert_eq!((merged.sent.len(), single.sent.len()), (1, 5));
}

// --- Rate ---------------------------------------------------------------------------

/// A mouse with 1,000 Hz for one minute.
#[test]
fn a_fast_mouse_never_exceeds_the_rate() {
    for (declared, limit) in [(1_000, 120), (120, 120), (60, 60), (30, 30)] {
        let mut sim = open_with(CoordinateMode::Relative, |sim| {
            sim.capabilities.max_event_rate_hz = declared;
        });
        sim.backend_us = Some(0);
        let start = sim.now;
        for _ in 0..12 {
            for _ in 0..1_000 {
                sim.submit(None, by(1, 0));
                sim.wait(MS);
                if (sim.now - start).is_multiple_of(200 * MS) {
                    sim.probe(0);
                }
            }
        }
        let times: Vec<u64> = sim.sent.iter().map(|(at, _)| *at).collect();
        for window in times.windows(limit + 1) {
            assert!(window[limit] - window[0] >= 1_000 * MS, "{declared}");
        }
        assert!(times.len() >= 12 * limit * 9 / 10, "{}", times.len());
        assert_eq!(motion_sum(&sim.sent).0, 12_000 - waiting(&sim));
    }
}

fn waiting(sim: &Sim) -> i64 {
    let queued = sim.state.queued().map(|q| (0, q.envelope.clone()));
    motion_sum(&queued.collect::<Vec<_>>()).0
}

#[test]
fn a_stall_of_1500_ms_causes_no_burst() {
    let mut sim = open_with(CoordinateMode::Relative, |sim| sim.support = support::E2);
    sim.backend_us = Some(0);
    sim.submit(None, by(1, 0));
    // The loop stands still. Then it reads everything at once.
    let events: Vec<CommandEnvelope> = (0..1_500)
        .map(|ms| CommandEnvelope {
            created_us: sim.now + ms * MS,
            sequence: 0,
            deadline_us: u64::MAX,
            ..sim.envelope(None, by(1, 0))
        })
        .collect();
    sim.sent.clear();
    let mut shorter = sim.clone();
    // Nobody read any evidence in time, so input is closed.
    sim.now += 1_500 * MS;
    for event in &events {
        sim.submit_envelope(event.clone());
    }
    assert!(sim.sent.is_empty());
    assert!(sim.has(ClosingCause::StreamStale));

    // With a connection that stayed alive until the stall ended: 900 ms.
    shorter.now += 900 * MS;
    for event in events.iter().take(901) {
        shorter.submit_envelope(event.clone());
    }
    shorter.wait(0);
    assert!(shorter.sent.len() <= 1, "one slot, not 108 of them");
    let results = shorter.results.iter();
    let expired = results.filter(|(_, r)| r.outcome == CommandOutcome::NotSent(EXPIRED));
    assert_eq!(expired.count(), 851, "older than 50 ms");
}

/// A backend that declares no rate gets no command. A new rate takes effect at once.
#[test]
fn the_declared_rate_decides() {
    let mut sim = open_with(CoordinateMode::Relative, |sim| {
        sim.capabilities.max_event_rate_hz = 0;
    });
    let id = sim.submit(None, tap());
    let unsupported = Refusal::Rejected(ErrorKind::UnsupportedOperation);
    assert_eq!(sim.refusal(id), Some(unsupported));
    let id = sim.submit(None, by(1, 1));
    assert_eq!(sim.refusal(id), Some(unsupported));

    let mut sim = open_sim();
    sim.submit(None, by(1, 1));
    sim.answer_command();
    let first = sim.now;
    change_capabilities(&mut sim, |capabilities| capabilities.max_event_rate_hz = 5);
    sim.wait(60 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    let id = sim.submit(None, text(1));
    sim.wait(first + 200 * MS - 1 - sim.now);
    assert_eq!(sim.outcome(id), None);
    sim.wait(1);
    assert!(sim.was_dispatched(id), "200 ms after the last one");
}

fn change_capabilities(
    sim: &mut Sim,
    change: impl FnOnce(&mut mirrorbridge_contracts::Capabilities),
) {
    change(&mut sim.capabilities);
    sim.capabilities.capability_revision += 1;
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    let kind = BackendEventKind::CapabilitiesChanged {
        capability_revision: sim.capabilities.capability_revision,
    };
    sender.send(kind, sim.now);
    sim.observe(receiver.read());
}

// --- Numbers ------------------------------------------------------------------------

#[test]
fn ut_i05_a_number_is_used_once() {
    let mut sim = busy();
    let id = sim.submit(None, tap());
    let again = Event::Command {
        stream_epoch: sim.stream_epoch(),
        input_id: id,
        envelope: Box::new(CommandEnvelope {
            sequence: 0,
            ..sim.envelope(None, tap())
        }),
    };
    let before = sim.state.clone();
    let result = reduce(&sim.state, again, sim.now);
    assert!(result.next.results().is_empty(), "no second result");
    assert!(result.next.same_core(&before), "the first one is untouched");
    drain(&mut sim);
    assert_eq!(sim.sent_names(), ["Tap"]);
}

#[test]
fn a_sequence_never_comes_back() {
    let mut sim = open_sim();
    sim.state = sim.state.clone().with_remaining(TestCounter::Sequence, 1);
    let last = sim.submit(None, tap());
    assert!(sim.was_dispatched(last));
    assert_eq!(sim.sent[0].1.sequence, u64::MAX);
    sim.answer_command();
    sim.wait(SLOT);
    let next = sim.submit(None, tap());
    assert!(matches!(sim.refusal(next), Some(Refusal::GateClosed(_))));
    assert!(sim.has(ClosingCause::ControlUnavailable));
    assert_eq!(sim.releases(), 1);
    sim.run(5_000 * MS);
    assert!(!sim.is_open());
    assert_eq!(sim.sent.len(), 1);
}

#[test]
fn no_probe_id_is_left_for_a_command() {
    let mut model = quiet(260 * MS);
    let state = model.sim.state.clone();
    model.sim.state = state.with_remaining(TestCounter::ProbeId, 0);
    let id = model.sim.submit(None, tap());
    assert!(matches!(
        model.sim.refusal(id),
        Some(Refusal::GateClosed(_))
    ));
    assert_eq!((model.sim.sent.len(), model.sim.count(is_probe)), (0, 0));
    assert_eq!(model.sim.releases(), 1);
}

/// The last microseconds of the clock: no overflow, and no command after its deadline.
#[test]
fn the_end_of_the_clock_is_no_special_case() {
    for left in [0, 1, 7_000, 300 * MS] {
        let mut sim = open_with(CoordinateMode::Relative, |sim| {
            sim.now = u64::MAX - left - 600 * MS;
            sim.support = support::E1;
        });
        sim.wait(u64::MAX - left - sim.now);
        sim.probe(0);
        sim.prove(1);
        let id = sim.submit(None, tap());
        sim.answer_command();
        let next = sim.submit(None, tap());
        sim.now = u64::MAX;
        sim.send(Event::Tick);
        assert!(sim.outcome(id).is_some());
        assert!(left == 300 * MS || !sim.was_dispatched(next));
        assert!(sim.sent.iter().all(|(at, e)| *at < e.deadline_us));
    }
}

// --- Invalidation -------------------------------------------------------------------

/// Every way to close the gate while a drag is in progress and more of it waits.
#[test]
fn whatever_closes_the_gate_ends_the_drag_once() {
    type Change = fn(&mut Sim);
    let changes: [(&str, Change); 7] = [
        ("geometry", |sim| {
            sim.ui(UiEvent::DpiChanged(dpi(144)));
        }),
        ("another backend", |sim| {
            sim.user(UserEvent::SelectControl(other_target()));
        }),
        ("capabilities", |sim| {
            change_capabilities(sim, |c| c.pointer_button = Support::Unsupported);
        }),
        ("lock", |sim| event(sim, BackendEventKind::DeviceLocked)),
        ("authorization", |sim| {
            event(sim, BackendEventKind::AuthorizationLost);
        }),
        ("unknown result", |sim| {
            sim.finish(sim.sequence, Delivery::Unknown);
        }),
        ("stop", |sim| {
            sim.user(UserEvent::Stop);
        }),
    ];
    for (name, change) in changes {
        let mut sim = open_sim();
        sim.auto.release = false;
        sim.submit(DRAG, button(true));
        let movement = sim.submit(DRAG, by(1, 1));
        let up = sim.submit(DRAG, button(false));
        change(&mut sim);
        for id in [movement, up] {
            let refusal = sim.refusal(id);
            assert!(matches!(refusal, Some(Refusal::GateClosed(_))), "{name}");
        }
        assert_eq!(sim.releases(), 1, "{name}");
        assert_eq!(sim.sent.len(), 1, "{name}");
        let late = sim.submit(DRAG, button(false));
        assert!(sim.refusal(late).is_some(), "{name}");
        assert_eq!(sim.releases(), 1, "{name}");
        assert_eq!(sim.queue_len(), 0, "{name}");
    }
}

fn event(sim: &mut Sim, kind: BackendEventKind) {
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(kind, sim.now);
    sim.observe(receiver.read());
}

/// The connection ends while a command runs and others wait. Its result is unknown, and
/// nothing is sent again afterwards.
#[test]
fn a_disconnect_during_a_dispatch_repeats_nothing() {
    let mut sim = open_sim();
    let running = sim.submit(None, tap());
    let waiting = sim.submit(None, tap());
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    drop(sender);
    sim.observe(receiver.read());
    assert!(sim.was_dispatched(running));
    assert!(matches!(sim.refusal(waiting), Some(Refusal::GateClosed(_))));
    // The actor gives up the call, and only then the next connection may start.
    sim.attempt(Subsystem::Control);
    assert_eq!(sim.connects(), 0);
    sim.finish(sim.sent[0].1.sequence, Delivery::Unknown);
    assert_eq!(sim.connects(), 1);
    sim.run(3_000 * MS);
    assert!(sim.state.doubt().is_some(), "unknown and never not sent");
    assert_eq!(sim.sent.len(), 1);
}

/// The backend can do less after a change, while a command waits for a probe.
#[test]
fn a_smaller_ability_during_a_wait_sends_nothing() {
    let mut model = quiet(260 * MS);
    model.latency = 100 * MS;
    let id = model.sim.submit(None, tap());
    model.settle();
    change_capabilities(&mut model.sim, |c| c.tap = Support::Unsupported);
    model.settle();
    model.run(500 * MS);
    assert!(matches!(
        model.sim.refusal(id),
        Some(Refusal::GateClosed(_))
    ));
    assert!(model.sim.is_open(), "{:?}", model.sim.causes());
    let id = model.sim.submit(None, tap());
    let unsupported = Refusal::Rejected(ErrorKind::UnsupportedOperation);
    assert_eq!(model.sim.refusal(id), Some(unsupported));
    assert!(model.sim.sent.is_empty());
}

/// Commands with the numbers of another session or epoch.
#[test]
fn a_foreign_command_changes_nothing() {
    let mut sim = busy();
    let own = CommandEnvelope {
        sequence: 0,
        ..sim.envelope(None, tap())
    };
    let stale = |kind| Some(Refusal::Rejected(kind));
    let cases = [
        (
            CommandEnvelope {
                control_epoch: own.control_epoch + 1,
                ..own.clone()
            },
            stale(ErrorKind::StaleSession),
        ),
        (
            CommandEnvelope {
                geometry_epoch: own.geometry_epoch - 1,
                ..own.clone()
            },
            stale(ErrorKind::StaleGeometry),
        ),
        (
            CommandEnvelope {
                capability_revision: own.capability_revision + 1,
                ..own.clone()
            },
            stale(ErrorKind::CapabilityChanged),
        ),
    ];
    for (envelope, refusal) in cases {
        let id = sim.submit_envelope(envelope);
        assert_eq!(sim.refusal(id), refusal);
    }
    let old_stream = Event::Command {
        stream_epoch: sim.stream_epoch() + 1,
        input_id: 99,
        envelope: Box::new(own),
    };
    sim.send(old_stream);
    assert_eq!(sim.refusal(99), stale(ErrorKind::StaleSession));
    assert_eq!((sim.queue_len(), sim.releases()), (0, 0));

    // Nobody knows whether a command of an unknown session had a result (CR-12).
    let unknown = CommandEnvelope {
        session_id: 1,
        sequence: 0,
        ..sim.envelope(None, tap())
    };
    let (before, count) = (sim.state.clone(), sim.results.len());
    sim.submit_envelope(unknown);
    assert!(sim.state.same_core(&before) && sim.results.len() == count);
    assert_eq!(sim.state.counters().stale, before.counters().stale + 1);

    // Without any session.
    let nothing = mirrorbridge_orchestrator::State::new();
    let event = Event::Command {
        stream_epoch: 1,
        input_id: 1,
        envelope: Box::new(sim.envelope(None, tap())),
    };
    let result = reduce(&nothing, event, 5);
    assert!(result.effects.is_empty() && result.next.same_core(&nothing));
    assert!(result.next.results().is_empty());
    assert_eq!(result.next.counters().stale, 1);
}

/// An up with an old geometry cannot pass the guard any more (ADR-0003, point 4).
#[test]
fn an_up_that_cannot_pass_the_guard_causes_a_cleanup() {
    let mut sim = open_sim();
    sim.submit(DRAG, button(true));
    let old = CommandEnvelope {
        sequence: 0,
        geometry_epoch: sim.envelope(None, tap()).geometry_epoch - 1,
        ..sim.envelope(DRAG, button(false))
    };
    let id = sim.submit_envelope(old);
    let stale = Refusal::Rejected(ErrorKind::StaleGeometry);
    assert_eq!(sim.refusal(id), Some(stale));
    assert_eq!(sim.releases(), 1);
    // Never a whole release by command.
    let mut sim = open_sim();
    let id = sim.submit(None, ControlCommand::ReleaseAll);
    let invalid = Refusal::Rejected(ErrorKind::InvalidArgument);
    assert_eq!(sim.refusal(id), Some(invalid));
}

/// The mode of the gestures decides whether a touch can be sent step by step.
#[test]
fn an_atomic_backend_gets_no_single_steps() {
    let mut sim = open_with(CoordinateMode::Absolute, |sim| {
        sim.capabilities.gesture_mode = GestureMode::Atomic;
    });
    let id = sim.submit(DRAG, touch(0, Phase::Down, 0.5));
    let unsupported = Refusal::Rejected(ErrorKind::UnsupportedOperation);
    assert_eq!(sim.refusal(id), Some(unsupported));
    let id = sim.submit(DRAG, touch(0, Phase::Move, 0.5));
    assert!(sim.refusal(id).is_some());
    let id = sim.submit(DRAG, touch(0, Phase::Up, 0.5));
    assert!(sim.refusal(id).is_some());
    assert_eq!((sim.sent.len(), sim.releases()), (0, 0));
}

/// A key that repeats, and one that goes up without having gone down.
#[test]
fn a_key_goes_down_once_and_up_once() {
    let mut sim = busy();
    let up = sim.submit(None, key(false));
    assert_eq!(sim.refusal(up), Some(NOT_THERE));
    sim.submit(None, key(true));
    let repeated = sim.submit(None, key(true));
    assert_eq!(sim.refusal(repeated), Some(NOT_THERE));
    sim.submit(None, key(false));
    let up = sim.submit(None, key(false));
    assert_eq!(sim.refusal(up), Some(NOT_THERE));
    drain(&mut sim);
    assert_eq!(sim.sent_names(), ["Key", "Key"]);
    assert_eq!(sim.releases(), 0);
}

/// The result of a command that the reducer did not send says nothing.
#[test]
fn a_result_without_a_command_changes_nothing() {
    let mut sim = open_sim();
    sim.submit(None, tap());
    let sequence = sim.sequence;
    let delivery = Delivery::BackendAcknowledged;
    sim.finish(sequence, delivery);
    let before = sim.state.clone();
    sim.control(ControlEvent::CommandFinished {
        sequence,
        delivery,
        error: None,
        longest_us: None,
    });
    assert!(sim.state.same_core(&before));
}

// --- A finger that comes back -------------------------------------------------------

/// Two fingers are down on the phone, and the backend is busy with a third command.
fn two_fingers_down() -> Sim {
    let mut sim = open_sim();
    sim.backend_us = Some(0);
    for finger in [0, 1] {
        sim.submit(DRAG, touch(finger, Phase::Down, 0.1));
        sim.wait(SLOT);
    }
    sim.backend_us = None;
    sim.submit(DRAG, touch(1, Phase::Move, 0.2));
    assert_eq!(sim.sent.len(), 3);
    sim
}

/// The finger goes up, down and moves again within the same gesture. That movement does
/// not replace the lost one from before.
#[test]
fn a_movement_after_the_next_press_replaces_no_lost_one() {
    let mut sim = two_fingers_down();
    let lost = sim.submit(DRAG, touch(0, Phase::Move, 0.3));
    let up = sim.submit(DRAG, touch(0, Phase::Up, 0.3));
    sim.wait(20 * MS);
    sim.submit(DRAG, touch(0, Phase::Down, 0.6));
    sim.submit(DRAG, touch(0, Phase::Move, 0.7));
    sim.wait(30 * MS);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    assert!(!sim.was_dispatched(up), "the last position never arrived");
    assert_eq!(sim.releases(), 1);
}

/// The same for a full queue: the last movement before the end is no candidate.
#[test]
fn a_full_queue_keeps_the_last_movement_of_every_press() {
    let mut sim = two_fingers_down();
    let last = sim.submit(DRAG, touch(0, Phase::Move, 0.3));
    sim.submit(DRAG, touch(0, Phase::Up, 0.3));
    sim.submit(DRAG, touch(0, Phase::Down, 0.6));
    sim.submit(DRAG, touch(0, Phase::Move, 0.7));
    while sim.queue_len() < MAX_QUEUED {
        sim.submit(None, tap());
    }
    let more = sim.submit(None, tap());
    assert_eq!(sim.refusal(more), Some(Refusal::QueueFull));
    assert_eq!(sim.outcome(last), None);
}

/// A cancelled contact needs no last position, and neither does the next one.
#[test]
fn a_cancelled_contact_leaves_no_mark() {
    let mut sim = two_fingers_down();
    let lost = sim.submit(DRAG, touch(0, Phase::Move, 0.3));
    sim.wait(50 * MS);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    let cancel = sim.submit(DRAG, touch(0, Phase::Cancel, 0.3));
    let down = sim.submit(DRAG, touch(0, Phase::Down, 0.6));
    let up = sim.submit(DRAG, touch(0, Phase::Up, 0.6));
    drain(&mut sim);
    for id in [cancel, down, up] {
        assert!(sim.was_dispatched(id), "{:?}", sim.outcome(id));
    }
    assert_eq!(sim.releases(), 0);
}

/// The user saw closed input until the moment of the opening, so a command of exactly
/// that moment is refused.
#[test]
fn a_command_from_the_moment_of_the_opening_is_refused() {
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    assert!(sim.is_open());
    let envelope = sim.envelope(None, tap());
    assert_eq!(sim.admit(&envelope), Err(Refusal::CreatedBeforeOpening));
    let id = sim.submit(None, tap());
    assert_eq!(sim.refusal(id), Some(Refusal::CreatedBeforeOpening));
    sim.wait(1);
    let id = sim.submit(None, tap());
    assert!(sim.was_dispatched(id));
}
