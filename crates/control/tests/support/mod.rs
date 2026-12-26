//! Fixtures shared by the tests of this crate.
#![allow(dead_code)] // Each test binary uses only a part.

use mirrorbridge_contracts::{
    CommandEnvelope, ConnectContext, Contact, ControlCommand, NormalizedPoint, Phase,
    PointerButton, RelativeMotion,
};
use mirrorbridge_control::mock::{MockBackend, MockHandle, MockScript, TraceStep, VirtualClock};
use mirrorbridge_control::ControlBackend;

pub const SESSION: u128 = 0xA11CE;
pub const CENTER: NormalizedPoint = NormalizedPoint { x: 0.5, y: 0.5 };

pub fn context(control_epoch: u64) -> ConnectContext {
    ConnectContext {
        session_id: SESSION,
        control_epoch,
        device_ref: "synthetic-device".into(),
        timeout_ms: 5_000,
    }
}

/// A command for epoch 1 and capability revision 1, with a far deadline.
pub fn envelope(
    sequence: u64,
    gesture_id: Option<u64>,
    command: ControlCommand,
) -> CommandEnvelope {
    CommandEnvelope {
        session_id: SESSION,
        control_epoch: 1,
        geometry_epoch: 1,
        capability_revision: 1,
        sequence,
        gesture_id,
        created_us: 0,
        deadline_us: u64::MAX,
        command,
    }
}

pub fn tap() -> ControlCommand {
    ControlCommand::Tap { at: CENTER }
}

pub fn swipe(duration_ms: u32) -> ControlCommand {
    ControlCommand::Swipe {
        from: CENTER,
        to: CENTER,
        duration_ms,
    }
}

pub fn contact(id: u8, phase: Phase, offset_ms: u32) -> Contact {
    Contact {
        id,
        point: CENTER,
        phase,
        offset_ms,
    }
}

pub fn touch(gesture_id: u64, id: u8, phase: Phase) -> ControlCommand {
    ControlCommand::Touch {
        gesture_id,
        contact: contact(id, phase, 0),
    }
}

pub fn button(pressed: bool) -> ControlCommand {
    ControlCommand::PointerButton {
        button: PointerButton::Primary,
        pressed,
    }
}

pub fn motion() -> ControlCommand {
    ControlCommand::MoveRelative {
        motion: RelativeMotion {
            dx_counts: 3,
            dy_counts: -4,
        },
    }
}

pub fn scroll(at: Option<NormalizedPoint>) -> ControlCommand {
    ControlCommand::Scroll {
        horizontal_detents: 0,
        vertical_detents: 1,
        at,
    }
}

pub fn two_fingers() -> ControlCommand {
    ControlCommand::MultiTouch {
        contacts: vec![
            contact(0, Phase::Down, 0),
            contact(1, Phase::Down, 0),
            contact(0, Phase::Up, 50),
            contact(1, Phase::Up, 50),
        ],
    }
}

/// One valid command of every kind, with the gesture ID its envelope needs.
/// `CancelGesture` is not valid on its own, because no gesture is active.
pub fn every_command() -> Vec<(Option<u64>, ControlCommand)> {
    vec![
        (None, tap()),
        (Some(1), swipe(100)),
        (
            Some(1),
            ControlCommand::LongPress {
                at: CENTER,
                duration_ms: 650,
            },
        ),
        (Some(1), two_fingers()),
        (Some(1), touch(1, 0, Phase::Down)),
        (None, motion()),
        (Some(1), button(true)),
        (None, scroll(Some(CENTER))),
        (
            None,
            ControlCommand::Key {
                usage_id: 4,
                pressed: true,
            },
        ),
        (
            None,
            ControlCommand::Text {
                text: "synthetic".into(),
            },
        ),
        (None, ControlCommand::ClipboardRead),
        (
            None,
            ControlCommand::ClipboardWrite {
                text: "synthetic".into(),
            },
        ),
        (Some(1), ControlCommand::CancelGesture { gesture_id: 1 }),
        (None, ControlCommand::ReleaseAll),
    ]
}

/// A mock that is connected in epoch 1.
pub fn connected(script: MockScript) -> (VirtualClock, MockBackend, MockHandle) {
    let clock = VirtualClock::new();
    let (mut backend, handle) = MockBackend::new(script, &clock);
    clock.block_on(backend.connect(context(1))).unwrap();
    (clock, backend, handle)
}

/// The steps of one command, without their times.
pub fn steps(handle: &MockHandle, sequence: u64) -> Vec<TraceStep> {
    handle
        .trace()
        .iter()
        .filter(|entry| entry.sequence == Some(sequence))
        .map(|entry| entry.step)
        .collect()
}
