//! RT-04-14 for the queue entry, the reducer events, the effects, the state and the
//! transition log (ADR-0004, point 8). All secrets are synthetic.

mod support;

use std::fmt::Debug;

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, Contact, ControlCommand, CoordinateMode, Delivery,
    ErrorKind, NormalizedPoint, Phase, PointerButton, RelativeMotion,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    reduce, ControlEvent, ControlTarget, DeviceHandle, Event, QueuedCommand, SenderAppearance,
    StreamEvent, UserEvent,
};
use support::{connect_failed, target, Sim, ALL_VERIFIED};

const TEXT: &str = "canary-typed-text";
const CLIPBOARD: &str = "canary-clipboard-contents";
const X: f64 = 0.123_456_7;
const Y: f64 = 0.765_432_1;
const USAGE: u16 = 54_321;
const MOTION: i32 = 98_765;
const DEVICE: u64 = 918_273_645_546;
const ADDRESS: u64 = 827_364_554_637;
const NAME: u64 = 736_455_463_728;
/// How long both texts are. A length says something about a password.
const LENGTH: usize = 7_919;

const POINT: NormalizedPoint = NormalizedPoint { x: X, y: Y };

/// No secret appears, neither in decimal nor in hexadecimal form.
fn assert_no_canary(value: &impl Debug) {
    for output in [format!("{value:?}"), format!("{value:#?}")] {
        let length = u64::try_from(LENGTH).expect("small");
        for number in [DEVICE, ADDRESS, NAME, u64::from(USAGE), 98_765, length] {
            assert!(!output.contains(&number.to_string()), "{output}");
            assert!(!output.contains(&format!("{number:x}")), "{output}");
        }
        for secret in ["canary", "1234567", "7654321"] {
            assert!(!output.contains(secret), "{secret} appears in {output}");
        }
    }
}

/// The same text, filled up to a length that occurs nowhere else.
fn filled(text: &str) -> String {
    format!("{text:x<LENGTH$}")
}

fn commands() -> Vec<(Option<u64>, ControlCommand)> {
    let contact = |phase, offset_ms| Contact {
        id: 0,
        point: POINT,
        phase,
        offset_ms,
    };
    vec![
        (None, ControlCommand::Tap { at: POINT }),
        (
            Some(1),
            ControlCommand::Swipe {
                from: POINT,
                to: POINT,
                duration_ms: 100,
            },
        ),
        (
            Some(1),
            ControlCommand::LongPress {
                at: POINT,
                duration_ms: 650,
            },
        ),
        (
            Some(1),
            ControlCommand::MultiTouch {
                contacts: vec![contact(Phase::Down, 0), contact(Phase::Up, 50)],
            },
        ),
        (
            Some(1),
            ControlCommand::Touch {
                gesture_id: 1,
                contact: contact(Phase::Down, 0),
            },
        ),
        (
            None,
            ControlCommand::MoveRelative {
                motion: RelativeMotion {
                    dx_counts: MOTION,
                    dy_counts: -MOTION,
                },
            },
        ),
        (
            Some(1),
            ControlCommand::PointerButton {
                button: PointerButton::Primary,
                pressed: true,
            },
        ),
        (
            None,
            ControlCommand::Scroll {
                horizontal_detents: MOTION,
                vertical_detents: MOTION,
                at: Some(POINT),
            },
        ),
        (
            None,
            ControlCommand::Key {
                usage_id: USAGE,
                pressed: true,
            },
        ),
        (None, ControlCommand::Text { text: filled(TEXT) }),
        (None, ControlCommand::ClipboardRead),
        (
            None,
            ControlCommand::ClipboardWrite {
                text: filled(CLIPBOARD),
            },
        ),
        (Some(1), ControlCommand::CancelGesture { gesture_id: 1 }),
        (None, ControlCommand::ReleaseAll),
    ]
}

/// A session whose device has a known number.
fn session() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Both);
    sim.verify(ALL_VERIFIED);
    sim.start(Some(ControlTarget {
        device: Some(DeviceHandle::new(DEVICE)),
        ..target()
    }));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    assert!(sim.is_open());
    sim
}

#[test]
fn rt_04_14_no_command_is_visible_anywhere_in_the_orchestrator() {
    let mut dispatched = 0;
    for (gesture_id, command) in commands() {
        let mut sim = session();
        let envelope = sim.envelope(gesture_id, command.clone());
        assert_no_canary(&QueuedCommand {
            envelope: envelope.clone(),
            queued_us: sim.now,
        });
        assert_no_canary(&sim.admit(&envelope));

        // The whole life of the command: event, state, effects and result.
        let mut log = Vec::new();
        for event in [
            ControlEvent::CommandDispatched(Box::new(envelope.clone())),
            ControlEvent::CommandFinished {
                sequence: envelope.sequence,
                delivery: Delivery::Unknown,
                error: None,
                longest_us: None,
            },
            connect_failed(ErrorKind::Transient),
        ] {
            let event = Event::Control {
                session_id: sim.session,
                control_epoch: sim.control_epoch(),
                event,
            };
            let transition = reduce(&sim.state, event.clone(), sim.now);
            sim.state = transition.next.clone();
            log.push((event, transition));
        }
        assert_no_canary(&log);
        assert_no_canary(&sim);
        dispatched += usize::from(sim.state.doubt().is_some());

        sim.session += 1;
        assert_no_canary(&reduce(
            &sim.state,
            Event::User {
                session_id: sim.session - 1,
                event: UserEvent::Stop,
            },
            sim.now,
        ));
    }
    // Everything except a cancel without a gesture, and ReleaseAll.
    assert_eq!(dispatched, commands().len() - 2);
}

/// The same for the way through the queue: the submission, the waiting command, its
/// results and what the backend gets.
#[test]
fn rt_04_14_no_waiting_command_is_visible() {
    let mut dispatched = 0;
    for (gesture_id, command) in commands() {
        let mut sim = session();
        sim.dispatch(None, ControlCommand::Tap { at: POINT }); // Makes the next one wait.
        let sequence = sim.sequence;
        let envelope = CommandEnvelope {
            sequence: 0,
            ..sim.envelope(gesture_id, command)
        };
        let event = Event::Command {
            stream_epoch: sim.stream_epoch(),
            input_id: 1,
            envelope: Box::new(envelope),
        };
        assert_no_canary(&event);
        assert_no_canary(&reduce(&sim.state, event.clone(), sim.now));
        sim.send(event);
        assert_no_canary(&sim);
        let waits = sim.queue_len() == 1;
        sim.finish(sequence, Delivery::BackendAcknowledged);
        sim.wait(10_000);
        assert_eq!(sim.state.queued().count(), 0);
        assert_eq!(sim.was_dispatched(1), waits);
        assert_no_canary(&sim);
        dispatched += usize::from(waits);
    }
    // Everything except a cancel without a gesture, and ReleaseAll.
    assert_eq!(dispatched, commands().len() - 2);
}

#[test]
fn rt_04_14_a_device_and_its_appearance_stay_hidden() {
    let mut sim = session();
    assert_no_canary(&sim.state);
    assert_no_canary(&sim.log);
    let start = Event::Start {
        session_id: 1,
        retry_seed: 0x4D42_0B35,
        control: Some(ControlTarget {
            device: Some(DeviceHandle::new(DEVICE)),
            ..target()
        }),
    };
    assert_no_canary(&start);
    let connected = StreamEvent::SenderConnected {
        support: sim.support,
        same_device: None,
        appearance: SenderAppearance {
            address: Some(ADDRESS),
            name: Some(NAME),
        },
    };
    assert_no_canary(&connected);
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::Disconnected, sim.now);
    assert_no_canary(&sim.observe(receiver.read()));
    assert_no_canary(&sim.state);
}
