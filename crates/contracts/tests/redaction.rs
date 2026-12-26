//! RT-04-14 and RT-04-30, the parts for the shared types (ADR-0004, point 8).
//!
//! All secrets are synthetic. The expected output is compared as a whole, so any
//! additional field makes the test fail.

use std::fmt::Debug;

use mirrorbridge_contracts::{
    CommandAck, CommandEnvelope, ConnectContext, Contact, ControlCommand, ControlError, Delivery,
    DevicePoint, ErrorKind, NormalizedPoint, Phase, PointerButton, RelativeMotion,
};

const TEXT: &str = "canary-typed-text";
const CLIPBOARD: &str = "canary-clipboard-contents";
const DEVICE: &str = "canary-device-00008140";
const X: f64 = 0.123_456_7;
const Y: f64 = 0.765_432_1;
const USAGE: u16 = 54_321;
const MOTION: i32 = 98_765;

/// Everything that must not appear, including lengths, hexadecimal forms and
/// digits of the numbers.
fn assert_no_canary(output: &str) {
    let lengths = [TEXT.len(), CLIPBOARD.len(), DEVICE.len()].map(|n| n.to_string());
    let secrets = [
        "canary", "00008140", "1234567", "7654321", "54321", "d431", "D431", "98765", "181cd",
        "181CD",
    ];
    for secret in secrets
        .into_iter()
        .chain(lengths.iter().map(String::as_str))
    {
        assert!(!output.contains(secret), "{secret} appears in {output}");
    }
}

const POINT: NormalizedPoint = NormalizedPoint { x: X, y: Y };

fn commands() -> Vec<ControlCommand> {
    let contact = Contact {
        id: 0,
        point: POINT,
        phase: Phase::Down,
        offset_ms: 0,
    };
    vec![
        ControlCommand::Tap { at: POINT },
        ControlCommand::Swipe {
            from: POINT,
            to: POINT,
            duration_ms: 100,
        },
        ControlCommand::LongPress {
            at: POINT,
            duration_ms: 650,
        },
        ControlCommand::MultiTouch {
            contacts: vec![contact; 3],
        },
        ControlCommand::Touch {
            gesture_id: 1,
            contact,
        },
        ControlCommand::MoveRelative {
            motion: RelativeMotion {
                dx_counts: MOTION,
                dy_counts: -MOTION,
            },
        },
        ControlCommand::PointerButton {
            button: PointerButton::Primary,
            pressed: true,
        },
        ControlCommand::Scroll {
            horizontal_detents: MOTION,
            vertical_detents: MOTION,
            at: Some(POINT),
        },
        ControlCommand::Key {
            usage_id: USAGE,
            pressed: true,
        },
        ControlCommand::Text { text: TEXT.into() },
        ControlCommand::ClipboardRead,
        ControlCommand::ClipboardWrite {
            text: CLIPBOARD.into(),
        },
        ControlCommand::CancelGesture { gesture_id: 1 },
        ControlCommand::ReleaseAll,
    ]
}

fn envelope(command: ControlCommand) -> CommandEnvelope {
    CommandEnvelope {
        session_id: 1,
        control_epoch: 2,
        geometry_epoch: 3,
        capability_revision: 4,
        sequence: 5,
        gesture_id: Some(6),
        created_us: 7,
        deadline_us: 8,
        command,
    }
}

/// Stand-ins for types of later phases that contain commands and derive `Debug`.
/// The real queue entry, reducer event, effect and transition log do not exist
/// yet, and need this test again when they do.
#[derive(Debug)]
#[allow(dead_code)]
struct Outer<T> {
    queue: Vec<T>,
    pending: Option<Box<T>>,
}

fn formats(value: &impl Debug) -> [String; 2] {
    [format!("{value:?}"), format!("{value:#?}")]
}

#[test]
fn a_command_prints_only_its_name() {
    let names = [
        "Tap",
        "Swipe",
        "LongPress",
        "MultiTouch",
        "Touch",
        "MoveRelative",
        "PointerButton",
        "Scroll",
        "Key",
        "Text",
        "ClipboardRead",
        "ClipboardWrite",
        "CancelGesture",
        "ReleaseAll",
    ];
    let commands = commands();
    assert_eq!(commands.len(), names.len());
    for (command, name) in commands.iter().zip(names) {
        assert_eq!(formats(command), [name, name]);
        assert_eq!(command.name(), name);
    }
}

#[test]
fn an_envelope_prints_only_epochs_sequence_and_times() {
    for command in commands() {
        let name = command.name();
        assert_eq!(
            format!("{:?}", envelope(command)),
            format!(
                "CommandEnvelope {{ control_epoch: 2, geometry_epoch: 3, \
                 capability_revision: 4, sequence: 5, created_us: 7, deadline_us: 8, \
                 command: {name}, .. }}"
            )
        );
    }
}

#[test]
fn nested_values_stay_hidden() {
    for command in commands() {
        let nested = Outer {
            queue: vec![envelope(command.clone())],
            pending: Some(Box::new(envelope(command))),
        };
        for output in formats(&nested) {
            assert_no_canary(&output);
        }
    }
    let point = DevicePoint { x_pt: X, y_pt: Y };
    let contact = Contact {
        id: 0,
        point: POINT,
        phase: Phase::Move,
        offset_ms: 3,
    };
    for output in formats(&Some((POINT, point, contact))) {
        assert_no_canary(&output);
    }
}

#[test]
fn an_answer_hides_the_clipboard_and_that_there_is_one() {
    let ack = |clipboard_text| CommandAck {
        sequence: 5,
        control_epoch: 2,
        delivery: Delivery::BackendAcknowledged,
        completed_us: 9,
        clipboard_text,
    };
    let with_text = format!("{:?}", ack(Some(CLIPBOARD.into())));
    assert_eq!(
        with_text,
        "CommandAck { sequence: 5, control_epoch: 2, delivery: BackendAcknowledged, \
         completed_us: 9, .. }"
    );
    assert_eq!(with_text, format!("{:?}", ack(None)));
}

#[test]
fn a_connect_context_hides_the_device() {
    let context = ConnectContext {
        session_id: 1,
        control_epoch: 2,
        device_ref: DEVICE.into(),
        timeout_ms: 3,
    };
    assert_eq!(
        format!("{context:?}"),
        "ConnectContext { control_epoch: 2, timeout_ms: 3, .. }"
    );
}

/// `ControlError` has no field that could hold a foreign message, so its output
/// is fixed by its kind, delivery and code.
#[test]
fn an_error_prints_only_classification() {
    let error = ControlError::new(ErrorKind::Timeout, Delivery::Unknown);
    assert_eq!(error.to_string(), "Timeout, delivery Unknown, code CTL-001");
    assert_eq!(
        format!("{error:?}"),
        "ControlError { kind: Timeout, delivery: Unknown, diagnostic_code: \"CTL-001\", \
         retry_after_ms: None }"
    );
}
