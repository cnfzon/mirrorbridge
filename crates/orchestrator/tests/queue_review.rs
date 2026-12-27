//! Regression tests for the findings of the independent AI review of P1B-3 S2.
//! `docs/phase-1b3-s2-design.md` lists the findings. Each test failed before its fix.

#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use mirrorbridge_contracts::{
    CommandEnvelope, Contact, ControlCommand, CoordinateMode, Delivery, ErrorKind, NormalizedPoint,
    Phase, PointerButton, RelativeMotion,
};
use mirrorbridge_orchestrator::{
    CommandOutcome, Refusal, MAX_QUEUED, MAX_QUEUED_BYTES, MOVE_TTL_US, TAP_TTL_US,
};
use stream_model::Model;
use support::{button, scroll, tap, target, Sim, ALL_VERIFIED, CENTER, E1_ON_REQUEST, MS};

const EXPIRED: Refusal = Refusal::Rejected(ErrorKind::Timeout);
const DRAG: Option<u64> = Some(7);
const SLOT: u64 = 8_334;
const LEFT_CTRL: u16 = 0xE0;
const LEFT_SHIFT: u16 = 0xE1;
const RIGHT_SHIFT: u16 = 0xE5;
const ENTER: u16 = 0x28;

fn by(dx_counts: i32) -> ControlCommand {
    let motion = RelativeMotion {
        dx_counts,
        dy_counts: 0,
    };
    ControlCommand::MoveRelative { motion }
}

fn press(usage_id: u16, pressed: bool) -> ControlCommand {
    ControlCommand::Key { usage_id, pressed }
}

fn second(pressed: bool) -> ControlCommand {
    ControlCommand::PointerButton {
        button: PointerButton::Secondary,
        pressed,
    }
}

fn touch(finger: u8, phase: Phase) -> ControlCommand {
    let contact = Contact {
        id: finger,
        point: CENTER,
        phase,
        offset_ms: 0,
    };
    ControlCommand::Touch {
        gesture_id: 7,
        contact,
    }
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

/// The backend works on something harmless, so everything else waits.
fn busy(mode: CoordinateMode) -> Sim {
    let mut sim = open_sim(mode);
    sim.submit(None, ControlCommand::ClipboardRead);
    assert_eq!(sim.sent.len(), 1);
    sim.clear();
    sim
}

/// A quiet screen, `age` after the last probe was sent.
fn quiet(age: u64, latency: u64) -> Model {
    let mut model = Model::open(Sim::new(CoordinateMode::Both), E1_ON_REQUEST);
    model.clear();
    while model.probes.last().is_none_or(|p| p.sent_us.is_none()) {
        model.run(MS);
    }
    let sent = model.probes[0].sent_us.expect("sent");
    model.run_until(sent + age);
    model.latency = latency;
    model.clear();
    model
}

fn submit(model: &mut Model, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
    let id = model.sim.submit(gesture_id, command);
    model.settle();
    id
}

/// Time passes, and the backend answers within a millisecond.
fn go(model: &mut Model, duration: u64) {
    for _ in 0..duration / MS {
        model.run(MS);
        model.sim.answer_command();
        model.settle();
    }
}

/// A command with less time than usual.
fn short(sim: &mut Sim, gesture: Option<u64>, command: ControlCommand, time: u64) -> u64 {
    let envelope = CommandEnvelope {
        sequence: 0,
        deadline_us: sim.now + time,
        ..sim.envelope(gesture, command)
    };
    sim.submit_envelope(envelope)
}

/// The backend answers at once for some slots.
fn drain(sim: &mut Sim) {
    sim.backend_us = Some(0);
    sim.answer_command();
    for _ in 0..MAX_QUEUED {
        sim.wait(SLOT);
        sim.probe(0);
    }
}

fn motion_of(sim: &Sim) -> i32 {
    let counts = sim.sent.iter().map(|(_, envelope)| match envelope.command {
        ControlCommand::MoveRelative { motion } => motion.dx_counts,
        _ => 0,
    });
    counts.sum()
}

/// CR2-01 (P1). The length of a password and the pressed modifiers are secrets.
#[test]
fn cr2_01_debug_shows_neither_a_length_nor_a_modifier() {
    let shown = |modifier: u16, length: usize| {
        let mut sim = open_sim(CoordinateMode::Both);
        sim.backend_us = Some(0);
        sim.submit(None, press(modifier, true));
        sim.wait(SLOT);
        sim.backend_us = None;
        sim.submit(None, ControlCommand::ClipboardRead);
        sim.submit(None, tap());
        let text = "x".repeat(length);
        sim.submit(None, ControlCommand::Text { text });
        assert_eq!(sim.queue_len(), 2);
        format!("{:?}", sim.state)
    };
    assert_eq!(shown(LEFT_SHIFT, 12_345), shown(LEFT_CTRL, 6));
}

/// CR2-02 (P1). A press of a second finger or button waits for a probe. Its own end
/// waits behind it, and the gesture that goes on is not cancelled.
#[test]
fn cr2_02_an_end_does_not_pass_its_own_press() {
    for (first, down, up) in [
        (
            touch(0, Phase::Down),
            touch(1, Phase::Down),
            touch(1, Phase::Up),
        ),
        (button(true), second(true), second(false)),
    ] {
        let mut model = quiet(100 * MS, 40 * MS);
        submit(&mut model, DRAG, first);
        go(&mut model, 160 * MS);
        let down = submit(&mut model, DRAG, down);
        go(&mut model, 10 * MS);
        let up = submit(&mut model, DRAG, up);
        assert_eq!(model.sim.outcome(down), None, "it waits for the answer");
        assert_eq!(model.sim.outcome(up), None, "it waits for its press");
        go(&mut model, 60 * MS);
        assert!(model.sim.was_dispatched(down) && model.sim.was_dispatched(up));
        assert_eq!(model.sim.releases(), 0);
        assert!(model.sim.is_open());
    }
}

/// CR2-02. The movement of the finger that is not down yet does not pass either, but the
/// end of the other one does.
#[test]
fn cr2_02_only_the_finger_that_is_down_passes() {
    let mut model = quiet(100 * MS, 40 * MS);
    submit(&mut model, DRAG, touch(0, Phase::Down));
    go(&mut model, 160 * MS);
    submit(&mut model, DRAG, touch(1, Phase::Down));
    submit(&mut model, DRAG, touch(1, Phase::Move));
    let last = submit(&mut model, DRAG, touch(0, Phase::Move));
    let up = submit(&mut model, DRAG, touch(0, Phase::Up));
    go(&mut model, 20 * MS);
    assert!(model.sim.was_dispatched(last) && model.sim.was_dispatched(up));
    assert_eq!(model.sim.releases(), 0);
}

/// CR2-08 (P2). Two fingers that were down together never become two single taps.
#[test]
fn cr2_08_a_press_that_was_passed_by_the_end_of_its_gesture_is_not_sent() {
    let mut model = quiet(100 * MS, 40 * MS);
    submit(&mut model, DRAG, touch(0, Phase::Down));
    go(&mut model, 160 * MS);
    let late = submit(&mut model, DRAG, touch(1, Phase::Down));
    let up = submit(&mut model, DRAG, touch(0, Phase::Up));
    assert!(model.sim.was_dispatched(up));
    assert_eq!(model.sim.refusal(late), Some(Refusal::GestureEnded));
    submit(&mut model, DRAG, touch(1, Phase::Up));
    go(&mut model, 100 * MS);
    assert_eq!(model.sim.sent.len(), 2);
    assert_eq!(model.sim.releases(), 0);
}

/// CR2-03 (P1). A click that was aimed with a lost movement would hit something else.
#[test]
fn cr2_03_a_click_behind_a_lost_movement_is_not_sent() {
    for mode in [CoordinateMode::Relative, CoordinateMode::Both] {
        for scrolls in [false, true] {
            let mut sim = busy(mode);
            let lost = sim.submit(None, by(300));
            sim.wait(5 * MS);
            let aimed = if scrolls {
                vec![sim.submit(None, scroll(None))]
            } else {
                vec![
                    sim.submit(DRAG, button(true)),
                    sim.submit(DRAG, button(false)),
                ]
            };
            // Neither a tap nor a key depends on the pointer.
            let letter = sim.submit(None, press(4, true));
            sim.wait(MOVE_TTL_US);
            assert_eq!(sim.refusal(lost), Some(EXPIRED));
            for id in aimed {
                assert_eq!(sim.refusal(id), Some(Refusal::GestureEnded));
            }
            assert_eq!(sim.outcome(letter), None);
            assert_eq!(sim.releases(), 0, "nothing of it was sent");
        }
    }
}

/// CR2-03. A scroll with a position of its own is aimed at that one.
#[test]
fn cr2_03_a_scroll_with_a_position_does_not_need_the_pointer() {
    let mut sim = busy(CoordinateMode::Both);
    sim.submit(None, by(300));
    let own = sim.submit(None, scroll(Some(CENTER)));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.outcome(own), None);

    // A relative backend ignores the position (ADR-0010).
    let mut sim = busy(CoordinateMode::Relative);
    sim.submit(None, by(300));
    let own = sim.submit(None, scroll(Some(CENTER)));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(own), Some(Refusal::GestureEnded));
}

/// CR2-03. The same if the queue is full, or if the backend did not send the movement.
#[test]
fn cr2_03_a_click_keeps_its_movement_in_a_full_queue() {
    let mut sim = busy(CoordinateMode::Both);
    let aim = sim.submit(None, by(300));
    let down = sim.submit(DRAG, button(true));
    sim.submit(DRAG, button(false));
    let free = sim.submit(None, by(1));
    while sim.queue_len() < MAX_QUEUED {
        sim.submit(None, tap());
    }
    let next = sim.submit(None, tap());
    assert_eq!(sim.outcome(next), None, "the free movement made room");
    assert_eq!(sim.refusal(free), Some(Refusal::Evicted));
    let last = sim.submit(None, tap());
    assert_eq!(sim.refusal(last), Some(Refusal::QueueFull));
    assert_eq!((sim.outcome(aim), sim.outcome(down)), (None, None));

    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, by(300));
    let down = sim.submit(DRAG, button(true));
    sim.finish(sim.sequence, Delivery::NotSent);
    assert_eq!(sim.refusal(down), Some(Refusal::GestureEnded));
}

/// CR2-04 (P1). Distances add up, so no later movement of the pointer replaces a lost
/// one. The drag must not end normally at another place.
#[test]
fn cr2_04_a_drag_that_lost_distance_does_not_end_normally() {
    let mut sim = open_sim(CoordinateMode::Relative);
    sim.submit(DRAG, button(true));
    let lost = sim.submit(DRAG, by(500));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    sim.submit(DRAG, by(1));
    let up = sim.submit(DRAG, button(false));
    drain(&mut sim);
    assert!(!sim.was_dispatched(up));
    assert_eq!(sim.releases(), 1);

    // The press was not sent either: then the phone sees nothing of the drag.
    let mut sim = busy(CoordinateMode::Relative);
    let down = sim.submit(DRAG, button(true));
    sim.submit(DRAG, by(500));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(down), Some(Refusal::GestureEnded));
    sim.submit(DRAG, by(1));
    sim.submit(DRAG, button(false));
    drain(&mut sim);
    assert_eq!((sim.sent.len(), sim.releases()), (0, 0));
}

/// CR2-04. A full queue takes no distance out of a drag.
#[test]
fn cr2_04_a_full_queue_keeps_every_movement_of_a_drag() {
    let mut sim = busy(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    for part in [100, 20] {
        sim.submit(DRAG, by(part));
        sim.submit(None, press(4, part == 100));
    }
    while sim.queue_len() < MAX_QUEUED {
        let pressed = sim.queue_len() % 2 == 1;
        sim.submit(None, press(4, pressed));
    }
    let more = sim.submit(None, tap());
    assert_eq!(sim.refusal(more), Some(Refusal::QueueFull));
    sim.backend_us = Some(0);
    sim.answer_command();
    sim.wait(5 * SLOT);
    assert_eq!(motion_of(&sim), 120);
}

/// CR2-05 (P1). A movement of a gesture that is not there leaves no mark.
#[test]
fn cr2_05_foreign_movements_leave_nothing_behind() {
    let mut sim = open_sim(CoordinateMode::Both);
    let size = |sim: &Sim| format!("{:#?}", sim.state).lines().count();
    let mut before = None;
    for id in 1_000..2_000 {
        let envelope = CommandEnvelope {
            sequence: 0,
            deadline_us: sim.now,
            ..sim.envelope(Some(id), by(1))
        };
        let input = sim.submit_envelope(envelope);
        assert_eq!(sim.refusal(input), Some(EXPIRED));
        assert_eq!(size(&sim), *before.get_or_insert_with(|| size(&sim)));
    }
}

/// CR2-05. An end that expired and belongs to nothing changes nothing.
#[test]
fn cr2_05_a_foreign_end_cancels_no_gesture() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, touch(0, Phase::Down));
    let envelope = CommandEnvelope {
        sequence: 0,
        deadline_us: sim.now,
        ..sim.envelope(DRAG, touch(1, Phase::Up))
    };
    sim.submit_envelope(envelope);
    assert_eq!(sim.releases(), 0);
    assert!(sim.is_open());
}

/// CR2-06 (P2). A mark ends with its gesture, so the number can be used again.
#[test]
fn cr2_06_a_mark_does_not_outlive_its_gesture() {
    // The gesture was cancelled.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    sim.submit(DRAG, by(5));
    sim.wait(MOVE_TTL_US);
    let cancel = sim.submit(DRAG, ControlCommand::CancelGesture { gesture_id: 7 });
    let down = sim.submit(DRAG, button(true));
    let up = sim.submit(DRAG, button(false));
    drain(&mut sim);
    for id in [cancel, down, up] {
        assert!(sim.was_dispatched(id), "{:?}", sim.outcome(id));
    }
    assert_eq!(sim.releases(), 0);

    // A movement arrived after the end.
    let mut sim = open_sim(CoordinateMode::Both);
    sim.backend_us = Some(0);
    let late = CommandEnvelope {
        sequence: 0,
        deadline_us: sim.now + 1,
        ..sim.envelope(DRAG, by(5))
    };
    for command in [button(true), button(false)] {
        sim.submit(DRAG, command);
        sim.wait(SLOT);
    }
    sim.submit_envelope(late);
    for command in [button(true), button(false)] {
        let id = sim.submit(DRAG, command);
        sim.wait(SLOT);
        assert!(sim.was_dispatched(id), "{:?}", sim.outcome(id));
    }
    assert_eq!(sim.releases(), 0);
}

/// CR2-07 (P2). The user holds Shift, but its press was lost. Enter alone could send a
/// message that is not finished.
#[test]
fn cr2_07_a_key_without_its_lost_modifier_is_not_sent() {
    for modifier in [LEFT_SHIFT, RIGHT_SHIFT] {
        let mut sim = busy(CoordinateMode::Both);
        let lost = sim.submit(None, press(modifier, true));
        sim.wait(100 * MS);
        sim.probe(0);
        sim.wait(TAP_TTL_US - 100 * MS);
        assert_eq!(sim.refusal(lost), Some(EXPIRED));
        let enter = sim.submit(None, press(ENTER, true));
        assert_eq!(sim.refusal(enter), Some(Refusal::GestureEnded));
        let pointer = sim.submit(None, by(1));
        assert_eq!(
            sim.outcome(pointer),
            None,
            "a movement has no meaning to change"
        );
        // The user lets go. The key-up belongs to nothing on the phone.
        sim.submit(None, press(modifier, false));
        let enter = sim.submit(None, press(ENTER, true));
        assert_eq!(sim.outcome(enter), None);
        // A new press is complete again.
        let again = sim.submit(None, press(modifier, true));
        assert_eq!(sim.outcome(again), None);
    }
}

/// CR2-07. A modifier that the backend cannot press takes nothing with it.
#[test]
fn cr2_07_an_unsupported_modifier_blocks_nothing() {
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.capabilities.keyboard = mirrorbridge_contracts::Support::Unsupported;
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    sim.submit(None, press(LEFT_SHIFT, true));
    let id = sim.submit(None, tap());
    assert!(sim.was_dispatched(id), "{:?}", sim.outcome(id));
}

/// CR2-07. Control goes up while Shift waits. Shift does not depend on Control.
#[test]
fn cr2_07_a_modifier_does_not_depend_on_another_one() {
    let mut model = quiet(100 * MS, 40 * MS);
    submit(&mut model, None, press(LEFT_CTRL, true));
    go(&mut model, 160 * MS);
    let shift = submit(&mut model, None, press(LEFT_SHIFT, true));
    let up = submit(&mut model, None, press(LEFT_CTRL, false));
    assert!(model.sim.was_dispatched(up), "an end waits for nothing");
    go(&mut model, 60 * MS);
    assert!(model.sim.was_dispatched(shift));
    let enter = submit(&mut model, None, press(ENTER, true));
    go(&mut model, 60 * MS);
    assert!(model.sim.was_dispatched(enter));
}

/// CR2-09 (P2). A second result for the same number would contradict the first one.
#[test]
fn cr2_09_a_repeated_number_gets_no_second_result() {
    let mut sim = busy(CoordinateMode::Both);
    let id = sim.submit(None, tap());
    let ignored = sim.state.counters().ignored;
    sim.input_id -= 1;
    assert_eq!(sim.submit(None, tap()), id);
    assert_eq!(sim.outcome(id), None, "the first one still waits");
    assert_eq!(sim.state.counters().ignored, ignored + 1);
    drain(&mut sim);
    assert!(sim.was_dispatched(id)); // `outcome` checks that there is only one.
    assert_eq!(sim.sent.len(), 1);
}

/// CR2-10 (P2, tests). The backend did not send a key or a finger: the state and the
/// phone disagree about what is pressed.
#[test]
fn cr2_10_a_key_or_finger_that_was_not_sent_needs_a_cleanup() {
    for (gesture, down, up) in [
        (None, press(LEFT_SHIFT, true), press(LEFT_SHIFT, false)),
        (DRAG, touch(0, Phase::Down), touch(0, Phase::Up)),
        (DRAG, second(true), second(false)),
    ] {
        for ends in [false, true] {
            let mut sim = open_sim(CoordinateMode::Both);
            sim.submit(gesture, down.clone());
            if ends {
                sim.answer_command();
                sim.wait(SLOT);
                let up = sim.submit(gesture, up.clone());
                assert!(sim.was_dispatched(up));
            }
            sim.finish(sim.sequence, Delivery::NotSent);
            assert_eq!(sim.releases(), 1);
        }
    }
}

/// CR2-10. The lost end of any button, finger or key is released.
#[test]
fn cr2_10_the_lost_end_of_every_part_is_released() {
    for (gesture, down, up) in [
        (None, press(RIGHT_SHIFT, true), press(RIGHT_SHIFT, false)),
        (DRAG, touch(3, Phase::Down), touch(3, Phase::Cancel)),
        (DRAG, second(true), second(false)),
    ] {
        // Sent, so only a cleanup helps. Waiting, so nothing was pressed.
        for sent in [true, false] {
            let mut sim = open_sim(CoordinateMode::Both);
            if !sent {
                sim.submit(None, ControlCommand::ClipboardRead);
            }
            let down = sim.submit(gesture, down.clone());
            assert_eq!(sim.was_dispatched(down), sent);
            let end = CommandEnvelope {
                sequence: 0,
                deadline_us: sim.now + 60 * MS,
                ..sim.envelope(gesture, up.clone())
            };
            let end = sim.submit_envelope(end);
            sim.wait(60 * MS);
            assert_eq!(sim.refusal(end), Some(EXPIRED));
            assert_eq!(sim.releases(), usize::from(sent));
            assert_eq!(sim.was_dispatched(down), sent);
            drain(&mut sim);
            assert_eq!(sim.was_dispatched(down), sent, "it could never end");
        }
    }
}

/// CR2-10. Of two presses of the same key, the one that lost its end goes.
#[test]
fn cr2_10_a_lost_key_up_takes_its_own_press() {
    let mut sim = busy(CoordinateMode::Both);
    let first = sim.submit(None, press(4, true));
    let end = CommandEnvelope {
        sequence: 0,
        deadline_us: sim.now + 10 * MS,
        ..sim.envelope(None, press(4, false))
    };
    sim.submit_envelope(end);
    let second = sim.submit(None, press(4, true));
    let last = sim.submit(None, press(4, false));
    sim.wait(10 * MS);
    assert_eq!(sim.refusal(first), Some(Refusal::GestureEnded));
    drain(&mut sim);
    assert!(sim.was_dispatched(second) && sim.was_dispatched(last));
}

/// CR2-11 (P2, tests). D4 for every command that starts something (ADR-0002, point 6).
#[test]
fn cr2_11_every_new_effect_needs_recent_evidence() {
    let up = NormalizedPoint { x: 0.5, y: 0.2 };
    let contact = |id, phase, offset_ms| Contact {
        id,
        point: CENTER,
        phase,
        offset_ms,
    };
    let text = || String::from("x");
    for (gesture, command) in [
        (None, tap()),
        (
            Some(1),
            ControlCommand::Swipe {
                from: CENTER,
                to: up,
                duration_ms: 100,
            },
        ),
        (
            Some(1),
            ControlCommand::LongPress {
                at: CENTER,
                duration_ms: 600,
            },
        ),
        (
            Some(1),
            ControlCommand::MultiTouch {
                contacts: vec![contact(0, Phase::Down, 0), contact(0, Phase::Up, 50)],
            },
        ),
        (DRAG, touch(0, Phase::Down)),
        (DRAG, button(true)),
        (DRAG, second(true)),
        (None, scroll(None)),
        (None, press(4, true)),
        (None, ControlCommand::Text { text: text() }),
        (None, ControlCommand::ClipboardRead),
        (None, ControlCommand::ClipboardWrite { text: text() }),
    ] {
        let name = command.name();
        let mut model = quiet(260 * MS, 40 * MS);
        let id = submit(&mut model, gesture, command);
        assert_eq!(model.sim.outcome(id), None, "{name} waits");
        assert_eq!(model.probes.len(), 1, "{name} asks for one probe");
        go(&mut model, 60 * MS);
        assert!(model.sim.was_dispatched(id), "{name}");
    }
}

/// CR2-11. The limit counts clipboard contents and contacts too.
#[test]
fn cr2_11_every_kind_of_variable_data_counts() {
    let mut sim = busy(CoordinateMode::Both);
    let text = "x".repeat(MAX_QUEUED_BYTES - 8);
    let id = sim.submit(None, ControlCommand::ClipboardWrite { text });
    assert_eq!(sim.outcome(id), None);
    let contact = |phase, offset_ms| Contact {
        id: 0,
        point: CENTER,
        phase,
        offset_ms,
    };
    for command in [
        ControlCommand::Text {
            text: "y".repeat(9),
        },
        ControlCommand::MultiTouch {
            contacts: vec![contact(Phase::Down, 0), contact(Phase::Up, 50)],
        },
    ] {
        let gesture = matches!(command, ControlCommand::MultiTouch { .. }).then_some(1);
        let id = sim.submit(gesture, command);
        assert_eq!(
            sim.outcome(id),
            Some(CommandOutcome::NotSent(Refusal::QueueFull))
        );
    }
}

// --- Found by the judge after it became stricter ------------------------------------

/// A whole drag is lost. The next press was aimed from where the drag would have ended.
#[test]
fn cr2_12_a_press_behind_a_lost_drag_is_not_sent() {
    let mut sim = busy(CoordinateMode::Both);
    let down = sim.submit(DRAG, button(true));
    let lost = sim.submit(DRAG, by(300));
    let up = sim.submit(DRAG, button(false));
    let next = sim.submit(Some(8), button(true));
    let end = sim.submit(Some(8), button(false));
    sim.wait(MOVE_TTL_US);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    for id in [down, up, next, end] {
        assert_eq!(sim.refusal(id), Some(Refusal::GestureEnded));
    }
    assert_eq!((sim.queue_len(), sim.releases()), (0, 0));

    // The same if the end of the drag is what gets lost.
    let mut sim = busy(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    sim.submit(DRAG, by(300));
    let up = short(&mut sim, DRAG, button(false), 1);
    let next = sim.submit(Some(8), button(true));
    sim.wait(1);
    assert_eq!(sim.refusal(up), Some(EXPIRED));
    assert_eq!(sim.refusal(next), Some(Refusal::GestureEnded));
    assert_eq!(sim.queue_len(), 0);
}

/// The queue is full, and the command that wants a place was aimed with the movement
/// that would make it.
#[test]
fn cr2_13_a_movement_makes_no_place_for_what_it_aimed() {
    let mut sim = busy(CoordinateMode::Both);
    while sim.queue_len() < MAX_QUEUED - 1 {
        sim.submit(None, tap());
    }
    let aim = sim.submit(None, by(300));
    for aimed in [scroll(None), button(true)] {
        let gesture = matches!(aimed, ControlCommand::PointerButton { .. }).then_some(7);
        let id = sim.submit(gesture, aimed);
        assert_eq!(sim.refusal(id), Some(Refusal::QueueFull));
    }
    assert_eq!(sim.outcome(aim), None);
    // Nobody aimed this one.
    let next = sim.submit(None, tap());
    assert_eq!(sim.outcome(next), None);
    assert_eq!(sim.refusal(aim), Some(Refusal::Evicted));
}

/// The phone still holds the key from an earlier press, whose end waits. The lost end
/// belongs to a second press that also waits, so nothing has to be cleaned up.
#[test]
fn cr2_14_a_lost_key_up_ends_only_its_own_press() {
    let mut sim = open_sim(CoordinateMode::Both);
    let first = sim.submit(None, press(4, true));
    let first_up = sim.submit(None, press(4, false));
    let second = sim.submit(None, press(4, true));
    let second_up = short(&mut sim, None, press(4, false), 1);
    sim.wait(1);
    assert_eq!(sim.refusal(second_up), Some(EXPIRED));
    assert_eq!(sim.refusal(second), Some(Refusal::GestureEnded));
    assert_eq!(sim.releases(), 0);
    drain(&mut sim);
    assert!(sim.was_dispatched(first) && sim.was_dispatched(first_up));
    assert_eq!((sim.releases(), sim.is_open()), (0, true));
}

/// A later movement and the end of the drag wait already when the first one is lost.
#[test]
fn cr2_15_a_waiting_end_does_not_hide_a_lost_distance() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(DRAG, button(true));
    let lost = sim.submit(DRAG, by(300));
    sim.submit(None, press(4, true)); // Keeps the two movements apart.
    sim.wait(5 * MS);
    let later = sim.submit(DRAG, by(1));
    let up = sim.submit(DRAG, button(false));
    sim.wait(MOVE_TTL_US - 5 * MS);
    assert_eq!(sim.refusal(lost), Some(EXPIRED));
    assert_eq!(sim.releases(), 1);
    drain(&mut sim);
    assert!(!sim.was_dispatched(later) && !sim.was_dispatched(up));
}

/// CR2-16 (P3). The press of a second finger was lost together with its movement. The
/// next press of that finger has nothing to do with them.
#[test]
fn cr2_16_a_mark_does_not_outlive_its_finger() {
    for modifier_lost in [false, true] {
        let mut sim = open_sim(CoordinateMode::Both);
        sim.submit(DRAG, touch(0, Phase::Down));
        if modifier_lost {
            // The finger goes down with Shift, and Shift is lost before it.
            short(&mut sim, None, press(0xE1, true), 60 * MS);
        }
        let down = sim.submit(DRAG, touch(1, Phase::Down));
        let movement = sim.submit(DRAG, touch(1, Phase::Move));
        sim.wait(TAP_TTL_US);
        for id in [down, movement] {
            assert!(sim.refusal(id).is_some());
        }
        sim.submit(None, press(0xE1, false));
        sim.probe(0);
        sim.answer_command();
        for command in [
            touch(1, Phase::Down),
            touch(1, Phase::Up),
            touch(0, Phase::Up),
        ] {
            let id = sim.submit(DRAG, command);
            sim.wait(SLOT);
            sim.answer_command();
            assert!(sim.was_dispatched(id), "{:?}", sim.outcome(id));
        }
        assert_eq!(sim.releases(), 0);
        assert!(sim.is_open());
    }
}

/// CR2-02. The end of a finger that is down passes, also behind the end of one whose
/// press still waits.
#[test]
fn cr2_02_a_waiting_finger_does_not_hold_back_another_one() {
    let mut model = quiet(100 * MS, 40 * MS);
    submit(&mut model, DRAG, touch(0, Phase::Down));
    go(&mut model, 160 * MS);
    let down = submit(&mut model, DRAG, touch(1, Phase::Down));
    let up = submit(&mut model, DRAG, touch(1, Phase::Up));
    let last = submit(&mut model, DRAG, touch(0, Phase::Up));
    assert!(model.sim.was_dispatched(last));
    for id in [down, up] {
        assert_eq!(model.sim.refusal(id), Some(Refusal::GestureEnded));
    }
    assert_eq!(model.sim.releases(), 0);
}
