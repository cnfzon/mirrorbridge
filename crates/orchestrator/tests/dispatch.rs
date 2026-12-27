//! The contracts of P1B-3, step S2: which command is sent, when, and what happens to
//! all others. The backend is a script and the time is virtual, so nothing here is
//! evidence about a phone.

#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use mirrorbridge_contracts::{
    BackendEventKind, Contact, ControlCommand, CoordinateMode, Delivery, ErrorKind, InputGate,
    Phase,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    reduce, ClosingCause, CommandOutcome, Effect, Event, EvidenceSupport, Refusal, StreamEvent,
    UiEvent, UserEvent, FRESH_FRAME_US, MAX_QUEUED, MOVE_TTL_US, TAP_TTL_US,
};
use stream_model::{Fate, Model, SEND};
use support::{
    button, dpi, key, motion, tap, Sim, BOTH, CENTER, E1_ON_REQUEST, E2, MS, NO_EVIDENCE,
};

const EXPIRED: Refusal = Refusal::Rejected(ErrorKind::Timeout);
const DRAG: Option<u64> = Some(7);

fn is_probe(effect: &Effect) -> bool {
    matches!(effect, Effect::SendProbe { .. })
}

/// Input is open and nobody needs a probe. The backend answers at once.
fn open_sim(mode: CoordinateMode) -> Sim {
    let mut sim = Sim::active(mode);
    sim.wait(1);
    sim.clear();
    sim
}

/// Input is open on a static screen, and the last probe was sent `age` ago. A receiver
/// without probes gets its periodic messages.
fn quiet(support: EvidenceSupport, age: u64) -> Model {
    let mut model = Model::open(Sim::new(CoordinateMode::Both), support);
    model.clear();
    if !support.probe_answers {
        model.run(age);
        assert!(model.sim.is_open() && model.probes.is_empty());
        return model;
    }
    while model.probes.last().is_none_or(|p| p.sent_us.is_none()) {
        model.run(MS);
    }
    let sent = model.probes[0].sent_us.expect("sent");
    model.run_until(sent + age);
    model.clear();
    model
}

fn submit(
    model: &mut Model,
    gesture: Option<u64>,
    command: mirrorbridge_contracts::ControlCommand,
) -> u64 {
    let id = model.sim.submit(gesture, command);
    model.settle();
    id
}

/// The backend finishes what runs, and time passes until the next slot.
fn next_slot(sim: &mut Sim) {
    sim.answer_command();
    sim.wait(8_334);
}

// --- RT-02 --------------------------------------------------------------------------

#[test]
fn rt_02_07_a_tap_from_before_the_closure_is_never_dispatched() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, key(true)); // Runs, so the tap has to wait.
    let waiting = sim.submit(None, tap());
    let created = sim.now;
    let late = sim.envelope(None, tap());
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    assert!(!sim.is_open());
    assert_eq!(
        sim.refusal(waiting),
        Some(Refusal::GateClosed(InputGate::ReleasePending))
    );
    sim.answer_command();
    sim.wait(60 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert!(
        sim.now < created + TAP_TTL_US,
        "its deadline has not passed"
    );

    // One that the window submits only now, with current numbers.
    let late = mirrorbridge_contracts::CommandEnvelope {
        sequence: 0,
        geometry_epoch: sim.state.geometry_epoch().expect("a session"),
        ..late
    };
    let late = sim.submit_envelope(late);
    assert_eq!(sim.refusal(late), Some(Refusal::CreatedBeforeOpening));
    sim.run(1_000 * MS);
    assert_eq!(sim.sent_names(), ["Key"], "neither of the taps");
}

#[test]
fn rt_02_14_without_evidence_a_frame_allows_a_dispatch_for_less_than_250_ms() {
    for (age, allowed) in [
        (249 * MS, true),
        (FRESH_FRAME_US - 1, true),
        (FRESH_FRAME_US, false),
        (FRESH_FRAME_US + 1, false),
    ] {
        // The tap arrives at this moment, or it waited for the backend until then.
        for waits in [false, true] {
            let mut sim = Sim::new(CoordinateMode::Both);
            sim.support = NO_EVIDENCE;
            sim.verify(support::ALL_VERIFIED);
            sim.start(Some(support::target()));
            sim.go_live();
            sim.run(300 * MS);
            sim.confirm();
            sim.wait(1);
            sim.frame();
            let shown = sim.now;
            assert!(sim.is_open());
            if waits {
                sim.wait(100 * MS);
                sim.submit(None, key(true));
                sim.wait(age - 110 * MS);
                let id = sim.submit(None, tap());
                assert_eq!(sim.outcome(id), None, "the backend is busy");
                sim.now = shown + age;
                sim.answer_command();
                assert_eq!(sim.was_dispatched(id), allowed, "{age}");
            } else {
                sim.now = shown + age;
                let id = sim.submit(None, tap());
                assert_eq!(sim.was_dispatched(id), allowed, "{age}");
            }
        }
    }
}

#[test]
fn rt_02_16_after_a_stall_the_dead_transport_comes_before_the_tap() {
    for support in [E1_ON_REQUEST, BOTH, E2] {
        let mut model = quiet(support, 10 * MS);
        model.sim.submit(None, key(true)); // Keeps the backend busy.
        model.sim.answers_at = None;
        let waiting = model.sim.submit(None, tap());
        model.cut();
        model.stall(1_500 * MS);
        assert_eq!(model.sim.refusal(waiting), Some(EXPIRED));
        // The tap that the user made just now. Its own deadline is far away.
        let fresh = submit(&mut model, None, tap());
        let refusal = model.sim.refusal(fresh);
        assert!(
            matches!(refusal, Some(Refusal::GateClosed(_))),
            "{refusal:?}"
        );
        assert!(model.sim.has(ClosingCause::StreamStale));

        // The same if the loop reads the tap as its very first event.
        let mut model = quiet(support, 10 * MS);
        model.cut();
        model.now += 1_500 * MS;
        model.sim.now = model.now;
        let first = model.sim.submit(None, tap());
        let refusal = model.sim.refusal(first);
        assert!(
            matches!(refusal, Some(Refusal::GateClosed(_))),
            "{refusal:?}"
        );
        assert!(model.sim.sent.is_empty());
    }
}

#[test]
fn rt_02_17_a_tap_on_a_quiet_screen_asks_for_one_probe_and_is_sent_once() {
    for support in [E1_ON_REQUEST, BOTH] {
        // Probe A left at 0 ms and was answered. The next periodic one is due at 500 ms.
        let mut model = quiet(support, 260 * MS);
        model.latency = 40 * MS;
        assert!(!model.sim.state.has_recent_evidence(model.now));
        let at = model.now;
        let id = submit(&mut model, None, tap());
        assert_eq!(model.times(is_probe), [at], "at once, not at 500 ms");
        assert_eq!(model.sim.outcome(id), None);
        model.run(40 * MS);
        assert_eq!(model.sim.outcome(id), None, "sent is not answered");
        model.run(MS);
        assert!(model.sim.was_dispatched(id));
        assert_eq!(model.sim.sent[0].0, at + SEND + 40 * MS);
        model.run(2_000 * MS);
        assert_eq!(model.sim.sent.len(), 1, "exactly once");
        assert_eq!(
            model.times(is_probe)[1],
            at + SEND + 500 * MS,
            "the periodic probes go on after the last sending"
        );
    }
}

#[test]
fn rt_02_18_an_answer_after_the_deadline_sends_nothing() {
    for latency in [200 * MS, 210 * MS, 240 * MS] {
        let mut model = quiet(E1_ON_REQUEST, 260 * MS);
        model.latency = latency;
        let at = model.now;
        let id = submit(&mut model, None, tap());
        while model.sim.outcome(id).is_none() {
            let deadlines: Vec<u64> = model
                .sim
                .state
                .queued()
                .map(|q| q.envelope.deadline_us)
                .collect();
            assert_eq!(deadlines, [at + TAP_TTL_US], "it never moves");
            model.run(MS);
        }
        assert_eq!(model.now, at + TAP_TTL_US);
        assert_eq!(model.sim.refusal(id), Some(EXPIRED));
        model.run(60 * MS);
        assert!(model.probes[0].answered_us.is_some(), "it did arrive");
        model.run(1_000 * MS);
        assert!(model.sim.sent.is_empty());
        assert_eq!(model.sim.releases(), 0, "nothing was pressed");
    }
}

#[test]
fn rt_02_19_a_press_that_expires_takes_its_gesture_with_it() {
    // The rest arrives while the press waits, or only after it expired.
    for rest_after in [160 * MS, 205 * MS] {
        let mut model = quiet(E1_ON_REQUEST, 260 * MS);
        model.latency = 230 * MS;
        let down = submit(&mut model, DRAG, button(true));
        model.run(rest_after);
        let movement = submit(&mut model, DRAG, motion());
        model.run(MS);
        let up = submit(&mut model, DRAG, button(false));
        model.run(1_000 * MS);
        assert_eq!(model.sim.refusal(down), Some(EXPIRED));
        assert!(model.sim.refusal(movement).is_some());
        assert!(model.sim.refusal(up).is_some());
        assert!(model.sim.sent.is_empty(), "nothing reaches the backend");
        assert_eq!(model.sim.releases(), 0, "so there is nothing to release");
        assert!(model.sim.is_open());
    }
}

/// The movement of a short drag expires before its press is sent. Without it the drag
/// would end in the wrong place, so nothing of it is sent.
#[test]
fn a_short_drag_that_waits_too_long_is_not_sent_in_parts() {
    let mut model = quiet(E1_ON_REQUEST, 260 * MS);
    model.latency = 100 * MS;
    let down = submit(&mut model, DRAG, button(true));
    let movement = submit(&mut model, DRAG, motion());
    let up = submit(&mut model, DRAG, button(false));
    model.run(MOVE_TTL_US);
    assert_eq!(model.sim.refusal(movement), Some(EXPIRED));
    assert_eq!(model.sim.refusal(down), Some(Refusal::GestureEnded));
    assert_eq!(model.sim.refusal(up), Some(Refusal::GestureEnded));
    model.run(1_000 * MS);
    assert!(model.sim.sent.is_empty());
    assert_eq!(model.sim.releases(), 0);
}

#[test]
fn rt_02_20_an_up_and_a_cleanup_do_not_wait_for_a_probe() {
    // A drag is in progress, and a tap waits for a probe.
    let pressed = || {
        let mut model = quiet(E1_ON_REQUEST, 100 * MS);
        submit(&mut model, DRAG, button(true));
        model.sim.answer_command();
        model.run(160 * MS);
        model.latency = 100 * MS;
        let waiting = submit(&mut model, None, tap());
        assert_eq!(model.sim.outcome(waiting), None);
        (model, waiting)
    };

    let (mut model, waiting) = pressed();
    let at = model.now;
    let movement = submit(&mut model, DRAG, motion());
    let up = submit(&mut model, DRAG, button(false));
    assert!(
        model.sim.was_dispatched(movement),
        "it belongs before the up"
    );
    model.sim.answer_command();
    model.run(9 * MS);
    assert!(model.sim.was_dispatched(up));
    assert!(model.now < at + 10 * MS, "long before the answer");
    assert_eq!(model.sim.outcome(waiting), None, "the tap still waits");
    model.sim.answer_command();
    model.run(100 * MS);
    assert!(model.sim.was_dispatched(waiting));
    assert_eq!(model.sim.releases(), 0);

    let (mut model, waiting) = pressed();
    let at = model.now;
    model.sim.ui(UiEvent::DpiChanged(dpi(144)));
    let release = |e: &Effect| matches!(e, Effect::Release { .. });
    assert_eq!(model.times(release), [at], "at once");
    assert!(matches!(
        model.sim.refusal(waiting),
        Some(Refusal::GateClosed(_))
    ));
}

#[test]
fn rt_02_21_many_taps_share_one_probe() {
    let mut model = quiet(E1_ON_REQUEST, 260 * MS);
    model.latency = 40 * MS;
    let mut ids = Vec::new();
    for _ in 0..10 {
        ids.push(submit(&mut model, None, tap()));
        model.run(MS);
    }
    assert_eq!(model.times(is_probe).len(), 1);
    for _ in 0..130 {
        model.sim.answer_command();
        model.run(MS);
    }
    assert_eq!(model.times(is_probe).len(), 1, "still the same one");
    let dispatched: Vec<u64> = model
        .sim
        .results
        .iter()
        .filter(|(_, r)| matches!(r.outcome, CommandOutcome::Dispatched(_)))
        .map(|(_, r)| r.input.input_id)
        .collect();
    assert_eq!(dispatched, ids, "all of them, in their order");

    // The limit of the queue holds while a probe is awaited.
    let mut model = quiet(E1_ON_REQUEST, 260 * MS);
    model.latency = 40 * MS;
    let ids: Vec<u64> = (0..70).map(|_| submit(&mut model, None, tap())).collect();
    assert_eq!(model.sim.queue_len(), MAX_QUEUED);
    for (index, id) in ids.iter().enumerate() {
        let expected = (index >= MAX_QUEUED).then_some(Refusal::QueueFull);
        assert_eq!(model.sim.refusal(*id), expected, "{index}");
    }
    assert_eq!(model.times(is_probe).len(), 1);
}

// --- RT-03 --------------------------------------------------------------------------

#[test]
fn rt_03_04_an_up_that_does_not_fit_causes_one_cleanup() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    let waiting: Vec<u64> = (0..MAX_QUEUED).map(|_| sim.submit(None, tap())).collect();
    assert_eq!(sim.queue_len(), MAX_QUEUED);
    assert_eq!(sim.releases(), 0);
    let up = sim.submit(DRAG, button(false));
    assert_eq!(sim.refusal(up), Some(Refusal::QueueFull));
    assert_eq!(sim.releases(), 1, "it needs no place in the queue");
    for id in waiting {
        assert!(matches!(sim.refusal(id), Some(Refusal::GateClosed(_))));
    }
    sim.answer_command();
    sim.run(1_000 * MS);
    assert!(sim.is_open());
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.sent_names(), ["PointerButton"]);
}

#[test]
fn rt_03_05_an_expired_up_and_a_capability_change_cause_one_cleanup_each() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true)); // The backend hangs.
    sim.wait(MS);
    let up = sim.submit(DRAG, button(false));
    sim.wait(TAP_TTL_US - 1);
    assert_eq!((sim.outcome(up), sim.releases()), (None, 0));
    sim.auto.release = false;
    sim.wait(1);
    assert_eq!(sim.refusal(up), Some(EXPIRED));
    assert_eq!(sim.releases(), 1);
    let mut releases = sim.log.iter().filter_map(|(_, effect)| match *effect {
        Effect::Release {
            control_epoch,
            cleanup_id,
            attempt,
            ..
        } => Some((control_epoch, cleanup_id, attempt)),
        _ => None,
    });
    let cleanup = releases.next_back().expect("just counted");
    // The release waits for the command, and nobody else can let go of the button. So the
    // command gets no grace time (ADR-0015).
    let is_drop = |e: &Effect| matches!(e, Effect::DropCommand(_));
    assert_eq!(sim.count(is_drop), 1);
    sim.finish(sim.sequence, Delivery::Unknown); // What the actor says about it.
    assert_eq!(sim.releases(), 1);
    sim.finish_cleanup(cleanup.0, cleanup.1, cleanup.2, Ok(()));
    sim.run(2_000 * MS);
    // The button is released, and the doubt stays.
    assert_eq!(
        sim.causes().iter().collect::<Vec<_>>(),
        [ClosingCause::ControlUnavailable]
    );
    assert!(sim.state.doubt().is_some());
    assert_eq!((sim.releases(), sim.count(is_drop)), (1, 1));

    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    sim.answer_command();
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    let changed = BackendEventKind::CapabilitiesChanged {
        capability_revision: sim.capabilities.capability_revision + 1,
    };
    sender.send(changed, sim.now);
    sim.capabilities.capability_revision += 1;
    sim.observe(receiver.read());
    assert_eq!(sim.releases(), 1);
    sim.run(2_000 * MS);
    assert!(sim.is_open(), "{:?}", sim.causes());
    assert_eq!(sim.releases(), 1);
    assert_eq!(sim.sent_names(), ["PointerButton"]);
}

// --- P1B2-D3-13 ---------------------------------------------------------------------

/// The window changes, and the barrier completes with the picture that is already
/// there. Showing it again proves nothing, so a tap needs evidence of its own.
#[test]
fn p1b2_d3_13_a_picture_that_is_shown_again_is_no_recent_evidence() {
    let mut model = quiet(E1_ON_REQUEST, 10 * MS);
    let frames = model.frames.len();
    model.sim.ui(UiEvent::DpiChanged(dpi(144)));
    model.settle();
    model.run(255 * MS);
    assert!(model.sim.is_open(), "{:?}", model.sim.causes());
    assert_eq!(model.frames.len(), frames, "no new picture");
    assert!(!model.sim.state.has_recent_evidence(model.now));
    model.latency = 30 * MS;
    let id = submit(&mut model, None, tap());
    assert_eq!(model.sim.outcome(id), None, "it waits");
    assert_eq!(model.times(is_probe).last(), Some(&model.now));
    model.run(31 * MS);
    assert!(model.sim.was_dispatched(id));

    // A receiver without any evidence: input is closed as soon as the picture is old.
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.support = NO_EVIDENCE;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(support::target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    sim.frame();
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    sim.wait(FRESH_FRAME_US);
    let id = sim.submit(None, tap());
    assert!(sim.refusal(id).is_some());
    assert!(sim.sent.is_empty());
}

// --- Receivers (ADR-0002, point 6) ---------------------------------------------------

/// A receiver that takes no requests: with `Alive`, its own evidence is accepted.
#[test]
fn a_receiver_without_requests_makes_nobody_wait() {
    for support in [E2, support::E1] {
        let mut sim = Sim::new(CoordinateMode::Both);
        sim.support = support;
        sim.verify(support::ALL_VERIFIED);
        sim.start(Some(support::target()));
        sim.go_live();
        sim.confirm();
        sim.wait(400 * MS);
        assert!(sim.is_open());
        assert!(!sim.state.has_recent_evidence(sim.now));
        let id = sim.submit(None, tap());
        assert!(sim.was_dispatched(id), "{support:?}");
        assert_eq!(sim.count(is_probe), 0);
    }
}

/// A periodic message is evidence for the transport and never for a new effect.
#[test]
fn a_periodic_message_ends_no_wait() {
    let mut model = quiet(BOTH, 260 * MS);
    model.latency = 100 * MS;
    let id = submit(&mut model, None, tap());
    let received_us = model.now;
    model
        .sim
        .stream(StreamEvent::PeriodicMessage { received_us });
    assert_eq!(model.sim.outcome(id), None);
    model.sim.wait(0);
    assert!(model.sim.sent.is_empty());
    // A fresh frame is.
    model.send_frame();
    model.run(20 * MS);
    assert!(model.sim.was_dispatched(id));
    assert_eq!(model.times(is_probe).len(), 1);
}

/// Movements belong to an effect that has started, or have none.
#[test]
fn a_movement_needs_no_probe() {
    let mut model = quiet(E1_ON_REQUEST, 260 * MS);
    let id = submit(&mut model, None, motion());
    assert!(model.sim.was_dispatched(id));
    assert_eq!(model.times(is_probe), []);
}

// --- Gestures and cleanup ------------------------------------------------------------

/// The key-up of a key whose press waits behind something else.
#[test]
fn a_release_passes_only_what_waits_for_evidence() {
    let mut model = quiet(E1_ON_REQUEST, 100 * MS);
    submit(&mut model, None, key(true));
    model.sim.answer_command();
    model.run(160 * MS);
    model.latency = 100 * MS;
    let waiting = submit(&mut model, None, tap());
    let up = submit(&mut model, None, key(false));
    assert!(model.sim.was_dispatched(up));
    assert_eq!(model.sim.outcome(waiting), None);
}

/// Shift goes up while the letter waits: the letter would become another one.
#[test]
fn a_command_never_runs_with_other_modifiers_than_it_was_made_with() {
    let shift = |pressed| mirrorbridge_contracts::ControlCommand::Key {
        usage_id: 0xE1,
        pressed,
    };
    let mut model = quiet(E1_ON_REQUEST, 100 * MS);
    submit(&mut model, None, shift(true));
    model.sim.answer_command();
    model.run(160 * MS);
    model.latency = 100 * MS;
    let letter = submit(&mut model, None, key(true));
    let up = submit(&mut model, None, shift(false));
    let letter_up = submit(&mut model, None, key(false));
    assert!(model.sim.was_dispatched(up));
    assert_eq!(model.sim.refusal(letter), Some(Refusal::GestureEnded));
    model.sim.answer_command();
    model.run(200 * MS);
    let nothing_pressed = Refusal::Rejected(ErrorKind::InvalidSequence);
    assert_eq!(model.sim.refusal(letter_up), Some(nothing_pressed));
    assert_eq!(model.sim.sent_names(), ["Key", "Key"]);
    assert_eq!(model.sim.releases(), 0);

    // The press of Shift expires, so the letter behind it is not sent alone.
    let mut model = quiet(E1_ON_REQUEST, 260 * MS);
    model.latency = 230 * MS;
    let down = submit(&mut model, None, shift(true));
    model.run(50 * MS);
    let letter = submit(&mut model, None, key(true));
    model.run(400 * MS);
    assert_eq!(model.sim.refusal(down), Some(EXPIRED));
    assert_eq!(model.sim.refusal(letter), Some(Refusal::GestureEnded));
    assert!(model.sim.sent.is_empty());
}

/// The last movement of a drag must be complete before the button goes up.
#[test]
fn a_drag_without_its_last_movement_is_cancelled() {
    let start = || {
        let mut sim = open_sim(CoordinateMode::Both);
        sim.submit(DRAG, button(true));
        next_slot(&mut sim);
        sim.submit(None, tap()); // Keeps the backend busy.
        sim.wait(MS);
        let lost = sim.submit(DRAG, motion());
        (sim, lost)
    };
    // The movement expires before the up arrives.
    let (mut sim, lost) = start();
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    assert_eq!(sim.releases(), 0, "a newer movement could still come");
    let up = sim.submit(DRAG, button(false));
    assert_eq!(sim.refusal(up), Some(Refusal::GestureEnded));
    assert_eq!(sim.releases(), 1);

    // The up already waits.
    let (mut sim, lost) = start();
    let up = sim.submit(DRAG, button(false));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    assert!(matches!(sim.refusal(up), Some(Refusal::GateClosed(_))));
    assert_eq!(sim.releases(), 1);

    // A newer distance does not replace the lost one.
    let (mut sim, _) = start();
    sim.wait(MOVE_TTL_US);
    let newer = sim.submit(DRAG, motion());
    assert_eq!(sim.outcome(newer), None);
    let up = sim.submit(DRAG, button(false));
    assert_eq!(sim.refusal(up), Some(Refusal::GestureEnded));
    assert_eq!(sim.releases(), 1);

    // A newer position of a finger does.
    let finger = |phase| ControlCommand::Touch {
        gesture_id: 7,
        contact: Contact {
            id: 0,
            point: CENTER,
            phase,
            offset_ms: 0,
        },
    };
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, finger(Phase::Down));
    let lost = sim.submit(DRAG, finger(Phase::Move));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    let newer = sim.submit(DRAG, finger(Phase::Move));
    let up = sim.submit(DRAG, finger(Phase::Up));
    sim.answer_command();
    next_slot(&mut sim);
    next_slot(&mut sim);
    assert!(sim.was_dispatched(newer) && sim.was_dispatched(up));
    assert_eq!(sim.releases(), 0);

    // The backend did not send the movement.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    next_slot(&mut sim);
    let id = sim.submit(DRAG, motion());
    assert!(sim.was_dispatched(id));
    sim.finish(sim.sequence, Delivery::NotSent);
    let up = sim.submit(DRAG, button(false));
    assert_eq!(sim.refusal(up), Some(Refusal::GestureEnded));
    assert_eq!(sim.releases(), 1);
}

/// The backend proves that a press or an up was not sent. The state thinks otherwise.
#[test]
fn a_press_or_up_that_was_not_sent_needs_a_cleanup() {
    for command in [button(true), button(false)] {
        let mut sim = open_sim(CoordinateMode::Both);
        if command == button(false) {
            sim.submit(DRAG, button(true));
            next_slot(&mut sim);
        }
        assert!({
            let id = sim.submit(DRAG, command);
            sim.was_dispatched(id)
        });
        sim.finish(sim.sequence, Delivery::NotSent);
        assert_eq!(sim.releases(), 1);
    }
    // A tap leaves nothing pressed.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, tap());
    sim.finish(sim.sequence, Delivery::NotSent);
    assert_eq!(sim.releases(), 0);
    assert!(sim.is_open());
}

#[test]
fn a_cancellation_goes_first() {
    let cancel = || mirrorbridge_contracts::ControlCommand::CancelGesture { gesture_id: 7 };
    // The press was sent: the cancellation passes everything that waits.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    let other = sim.submit(None, tap());
    let movement = sim.submit(DRAG, motion());
    let up = sim.submit(DRAG, button(false));
    let id = sim.submit(DRAG, cancel());
    assert_eq!(sim.refusal(movement), Some(Refusal::GestureEnded));
    assert_eq!(sim.refusal(up), Some(Refusal::GestureEnded));
    next_slot(&mut sim);
    assert!(sim.was_dispatched(id));
    assert_eq!(sim.outcome(other), None);
    next_slot(&mut sim);
    assert_eq!(sim.sent_names(), ["PointerButton", "CancelGesture", "Tap"]);
    assert_eq!(sim.releases(), 0);

    // The press still waits: nothing is sent at all.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, tap());
    let down = sim.submit(DRAG, button(true));
    let id = sim.submit(DRAG, cancel());
    assert_eq!(sim.refusal(down), Some(Refusal::GestureEnded));
    assert_eq!(sim.refusal(id), Some(Refusal::GestureEnded));
    assert_eq!(sim.queue_len(), 0);
    assert_eq!(sim.releases(), 0);

    // The backend cannot cancel: a cleanup does it.
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.capabilities.cancel_gesture = mirrorbridge_contracts::Support::Unsupported;
    sim.verify(support::ALL_VERIFIED);
    sim.start(Some(support::target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    sim.clear();
    sim.submit(DRAG, button(true));
    let id = sim.submit(DRAG, cancel());
    let unsupported = Refusal::Rejected(ErrorKind::UnsupportedOperation);
    assert_eq!(sim.refusal(id), Some(unsupported));
    assert_eq!(sim.releases(), 1);

    // A gesture that nobody knows.
    let mut sim = open_sim(CoordinateMode::Both);
    let id = sim.submit(DRAG, cancel());
    assert_eq!(sim.refusal(id), Some(Refusal::GestureEnded));
    assert_eq!((sim.sent.len(), sim.releases()), (0, 0));
}

/// Several reasons in one transition, and more while the cleanup runs.
#[test]
fn several_reasons_share_one_cleanup() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.auto.release = false;
    sim.submit(DRAG, button(true));
    sim.submit(DRAG, button(false));
    // The up expires, and the event of the same moment changes the geometry.
    sim.now += TAP_TTL_US;
    let changed = Event::Ui {
        session_id: sim.session,
        event: UiEvent::DpiChanged(dpi(144)),
    };
    sim.send(changed);
    assert_eq!(sim.releases(), 1);
    sim.ui(UiEvent::DpiChanged(dpi(120)));
    let id = sim.submit(DRAG, button(false));
    assert!(matches!(sim.refusal(id), Some(Refusal::GateClosed(_))));
    sim.wait(10 * MS);
    assert_eq!(sim.releases(), 1);
    let (epoch, cleanup_id, attempt) = sim.release();
    sim.answer_command();
    sim.finish_cleanup(epoch, cleanup_id, attempt, Ok(()));
    sim.run(500 * MS);
    assert!(sim.is_open());
    assert_eq!(sim.releases(), 1);
}

/// An up of an old connection ends nothing in the new one, also with the same numbers.
#[test]
fn an_old_up_does_nothing_to_a_new_connection() {
    let mut sim = open_sim(CoordinateMode::Both);
    let old = mirrorbridge_contracts::CommandEnvelope {
        sequence: 0,
        ..sim.envelope(DRAG, button(false))
    };
    sim.control(mirrorbridge_orchestrator::ControlEvent::Disconnected);
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    drop(sender);
    sim.observe(receiver.read());
    sim.attempt(mirrorbridge_orchestrator::Subsystem::Control);
    sim.run(500 * MS);
    sim.confirm();
    sim.wait(1);
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.clear();
    sim.submit(DRAG, button(true));
    sim.answer_command();
    let id = sim.submit_envelope(old);
    assert_eq!(
        sim.refusal(id),
        Some(Refusal::Rejected(ErrorKind::StaleSession))
    );
    assert_eq!(sim.releases(), 0);
    assert!(sim.is_open());
}

// --- Simultaneous events (K2) ---------------------------------------------------------

/// Everything that can forbid a dispatch, in the moment in which the dispatch is due.
#[test]
fn an_event_that_forbids_a_dispatch_comes_first() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, tap());
    let waiting = sim.submit(None, tap());
    sim.answer_command();
    sim.sent.clear();
    let slot = mirrorbridge_orchestrator::next_deadline(&sim.state).expect("a slot");
    assert_eq!(slot, sim.now + 8_334);
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    drop(sender);
    let (session_id, stream_epoch) = (sim.session, sim.stream_epoch());
    let events = [
        Event::User {
            session_id,
            event: UserEvent::Stop,
        },
        Event::Ui {
            session_id,
            event: UiEvent::DpiChanged(dpi(144)),
        },
        Event::Stream {
            session_id,
            stream_epoch,
            event: StreamEvent::TransportClosed,
        },
        Event::Control {
            session_id,
            control_epoch: sim.control_epoch(),
            event: mirrorbridge_orchestrator::ControlEvent::Observed(Box::new(receiver.read())),
        },
    ];
    for event in events {
        for at_us in [slot, slot + 1, slot + 100 * MS] {
            let result = reduce(&sim.state, event.clone(), at_us);
            let dispatched = |e: &Effect| matches!(e, Effect::Dispatch(_));
            assert!(!result.effects.iter().any(dispatched), "{event:?}");
            assert_eq!(result.next.outgoing(), None);
            assert_eq!(result.next.queued().count(), 0);
            let refused = result.next.results();
            assert_eq!(refused.len(), 1);
            assert_eq!(refused[0].input.input_id, waiting);
            assert!(matches!(
                refused[0].outcome,
                CommandOutcome::NotSent(Refusal::GateClosed(_))
            ));
        }
    }
    // Without such an event it is sent.
    assert!(reduce(&sim.state, Event::Tick, slot)
        .next
        .outgoing()
        .is_some());
}

/// A probe on request is due in the same moment as a stop.
#[test]
fn a_stop_comes_before_a_probe_for_a_command() {
    let mut model = quiet(E1_ON_REQUEST, 250 * MS);
    let sim = &mut model.sim;
    sim.submit(None, motion()); // Uses the slot, so the tap waits for the next one.
    sim.answer_command();
    let id = sim.submit(None, tap());
    let slot = sim.sent.last().expect("sent").0 + 8_334;
    let tick = reduce(&sim.state, Event::Tick, slot);
    assert!(tick.effects.iter().any(is_probe), "due at this moment");
    let stop = Event::User {
        session_id: sim.session,
        event: UserEvent::Stop,
    };
    let stopped = reduce(&sim.state, stop, slot);
    assert!(!stopped.effects.iter().any(is_probe));
    assert_eq!(stopped.next.results()[0].input.input_id, id);

    // And a stop while the tap waits for the answer.
    let mut model = quiet(E1_ON_REQUEST, 260 * MS);
    let id = submit(&mut model, None, tap());
    model.sim.user(UserEvent::Stop);
    model.run(3_000 * MS);
    assert!(matches!(
        model.sim.refusal(id),
        Some(Refusal::GateClosed(_))
    ));
    assert!(model.sim.sent.is_empty());
}

#[test]
fn a_deadline_comes_before_the_answer_of_the_same_moment() {
    for (early, sent) in [(1, true), (0, false)] {
        let mut model = quiet(E1_ON_REQUEST, 260 * MS);
        model.fates.push_back(Fate::Lost);
        let at = model.now;
        let id = submit(&mut model, None, tap());
        model.run(MS);
        let probe_id = model.probes[0].id;
        let sim = &mut model.sim;
        sim.now = at + TAP_TTL_US - early;
        sim.stream(StreamEvent::ProbeAnswered { probe_id });
        assert_eq!(sim.was_dispatched(id), sent);
        sim.stream(StreamEvent::ProbeAnswered { probe_id });
        assert_eq!(
            sim.sent.len(),
            usize::from(sent),
            "a second answer is nothing"
        );
    }
}

/// 64 commands wait when the gate closes. Each one is traceable, and the cleanup is
/// not among the effects that a limit could cut off.
#[test]
fn a_full_queue_empties_in_one_transition() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    let ids: Vec<u64> = (0..MAX_QUEUED).map(|_| sim.submit(None, tap())).collect();
    sim.results.clear();
    let effects = sim.ui(UiEvent::DpiChanged(dpi(144)));
    let release = |e: &Effect| matches!(e, Effect::Release { .. });
    assert!(effects.iter().any(release));
    assert!(effects.len() <= 2, "{effects:?}");
    let results = sim.results.iter().map(|(_, r)| r.input.input_id);
    assert_eq!(results.collect::<Vec<_>>(), ids);

    // All of them expire at once, or with a stop far too late.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    let ids: Vec<u64> = (0..MAX_QUEUED).map(|_| sim.submit(None, tap())).collect();
    let stop = Event::User {
        session_id: sim.session,
        event: UserEvent::Stop,
    };
    for (event, at_us) in [
        (Event::Tick, sim.now + TAP_TTL_US),
        (stop, sim.now + 5_000 * MS),
    ] {
        let result = reduce(&sim.state, event, at_us);
        let results = result.next.results().iter().map(|r| r.input.input_id);
        assert_eq!(results.collect::<Vec<_>>(), ids);
    }
}
