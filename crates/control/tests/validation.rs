//! Checks before any I/O that depend on the backend or on earlier commands.
//! Every case also asserts that a refused command causes no I/O.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, Capabilities, ControlCommand, CoordinateMode, Delivery, ErrorKind,
    GestureMode, NormalizedPoint, Phase, PointerButton, Support,
};
use mirrorbridge_control::mock::{MockBackend, MockHandle, MockScript, VirtualClock};
use mirrorbridge_control::ControlBackend;
use support::*;

struct Session {
    clock: VirtualClock,
    backend: MockBackend,
    handle: MockHandle,
    sequence: u64,
}

impl Session {
    fn new(change: impl FnOnce(&mut MockScript)) -> Self {
        let mut script = MockScript::default();
        change(&mut script);
        let (clock, backend, handle) = connected(script);
        Self {
            clock,
            backend,
            handle,
            sequence: 0,
        }
    }

    fn with_capabilities(change: impl FnOnce(&mut Capabilities)) -> Self {
        Self::new(|script| change(&mut script.capabilities))
    }

    /// Sends the next command. A refusal must be proven and without I/O.
    fn send(&mut self, gesture_id: Option<u64>, command: ControlCommand) -> Result<(), ErrorKind> {
        self.sequence += 1;
        let before = self.handle.counters().dispatched;
        let result = self
            .clock
            .block_on(
                self.backend
                    .execute(envelope(self.sequence, gesture_id, command)),
            )
            .map(|_| ());
        let dispatched = self.handle.counters().dispatched - before;
        if let Err(error) = &result {
            assert_eq!((error.delivery, dispatched), (Delivery::NotSent, 0));
        } else {
            assert_eq!(dispatched, 1);
        }
        result.map_err(|error| error.kind)
    }
}

const UNSUPPORTED: Result<(), ErrorKind> = Err(ErrorKind::UnsupportedOperation);
const WRONG_ORDER: Result<(), ErrorKind> = Err(ErrorKind::InvalidSequence);

type Ability = fn(&mut Capabilities) -> &mut Support;

/// The ability that each command needs, in the order of `every_command`.
const ABILITIES: [(&str, Ability); 14] = [
    ("Tap", |c| &mut c.tap),
    ("Swipe", |c| &mut c.swipe),
    ("LongPress", |c| &mut c.long_press),
    ("MultiTouch", |c| &mut c.multi_touch),
    // One finger needs no `multi_touch`. See the gesture mode below.
    ("Touch", |c| &mut c.multi_touch),
    ("MoveRelative", |c| &mut c.relative_move),
    ("PointerButton", |c| &mut c.pointer_button),
    ("Scroll", |c| &mut c.scroll),
    ("Key", |c| &mut c.keyboard),
    ("Text", |c| &mut c.unicode_text),
    ("ClipboardRead", |c| &mut c.clipboard_read),
    ("ClipboardWrite", |c| &mut c.clipboard_write),
    ("CancelGesture", |c| &mut c.cancel_gesture),
    ("ReleaseAll", |c| &mut c.release_all),
];

#[test]
fn each_command_needs_its_own_ability() {
    for ((gesture_id, command), (name, ability)) in every_command().into_iter().zip(ABILITIES) {
        assert_eq!(command.name(), name);
        if name == "Touch" {
            continue;
        }
        let is_cancel = name == "CancelGesture";
        let send = |support, allow_experimental| {
            let mut session = Session::new(|script| {
                *ability(&mut script.capabilities) = support;
                script.allow_experimental = allow_experimental;
            });
            if is_cancel {
                session.send(Some(1), touch(1, 0, Phase::Down)).unwrap();
            }
            session.send(gesture_id, command.clone())
        };
        assert_eq!(send(Support::Supported, false), Ok(()), "{name}");
        assert_eq!(send(Support::Unsupported, true), UNSUPPORTED, "{name}");
        assert_eq!(
            send(Support::Experimental, false),
            UNSUPPORTED,
            "{name}: experimental is off by default"
        );
        assert_eq!(send(Support::Experimental, true), Ok(()), "{name}");
    }
}

#[test]
fn the_coordinate_mode_decides_about_pointer_commands() {
    use CoordinateMode::{Absolute, Both, None, Relative};
    // Accepted modes. Commands that are not listed do not depend on the mode.
    let table: [(&str, &[CoordinateMode]); 9] = [
        ("Tap", &[Absolute, Both]),
        ("Swipe", &[Absolute, Both]),
        ("LongPress", &[Absolute, Both]),
        ("MultiTouch", &[Absolute, Both]),
        ("Touch", &[Absolute, Both]),
        ("MoveRelative", &[Relative, Both]),
        ("PointerButton", &[Relative, Absolute, Both]),
        ("Scroll", &[Relative, Absolute, Both]),
        ("Text", &[None, Relative, Absolute, Both]),
    ];
    for (name, accepted) in table {
        let (gesture_id, command) = every_command()
            .into_iter()
            .find(|(_, command)| command.name() == name)
            .unwrap();
        for mode in [None, Relative, Absolute, Both] {
            let mut session = Session::with_capabilities(|c| c.coordinate_mode = mode);
            let expected = if accepted.contains(&mode) {
                Ok(())
            } else {
                UNSUPPORTED
            };
            assert_eq!(
                session.send(gesture_id, command.clone()),
                expected,
                "{name} in {mode:?}"
            );
        }
    }
}

#[test]
fn the_gesture_mode_decides_about_gestures() {
    use GestureMode::{Atomic, Both, Continuous, None};
    for mode in [None, Atomic, Continuous, Both] {
        let send = |gesture_id, command| {
            Session::with_capabilities(|c| c.gesture_mode = mode).send(gesture_id, command)
        };
        let expect = |accepted| if accepted { Ok(()) } else { UNSUPPORTED };
        let atomic = expect(matches!(mode, Atomic | Both));
        assert_eq!(send(Some(1), swipe(100)), atomic, "{mode:?}");
        assert_eq!(send(Some(1), two_fingers()), atomic, "{mode:?}");
        assert_eq!(
            send(Some(1), touch(1, 0, Phase::Down)),
            expect(matches!(mode, Continuous | Both)),
            "{mode:?}"
        );
        assert_eq!(send(Option::None, tap()), Ok(()), "{mode:?}");
    }
}

/// UT-I10: a gesture with too many fingers is refused and never replaced.
#[test]
fn the_number_of_fingers_is_limited() {
    let send = |max_contacts| {
        Session::with_capabilities(|c| c.max_contacts = max_contacts).send(Some(1), two_fingers())
    };
    assert_eq!(send(2), Ok(()));
    assert_eq!(send(1), UNSUPPORTED);

    let mut session = Session::with_capabilities(|c| c.max_contacts = 2);
    assert_eq!(session.send(Some(1), touch(1, 0, Phase::Down)), Ok(()));
    assert_eq!(session.send(Some(1), touch(1, 1, Phase::Down)), Ok(()));
    assert_eq!(session.send(Some(1), touch(1, 2, Phase::Down)), UNSUPPORTED);
    assert_eq!(session.send(Some(1), touch(1, 1, Phase::Up)), Ok(()));
    assert_eq!(session.send(Some(1), touch(1, 2, Phase::Down)), Ok(()));

    let mut session = Session::with_capabilities(|c| c.multi_touch = Support::Unsupported);
    assert_eq!(session.send(Some(1), touch(1, 0, Phase::Down)), Ok(()));
    assert_eq!(session.send(Some(1), touch(1, 1, Phase::Down)), UNSUPPORTED);

    let mut session = Session::with_capabilities(|c| c.max_contacts = 0);
    assert_eq!(session.send(Some(1), touch(1, 0, Phase::Down)), UNSUPPORTED);
}

#[test]
fn rt_04_15_an_absolute_backend_needs_a_scroll_position() {
    for (mode, expected) in [
        (CoordinateMode::Absolute, Err(ErrorKind::InvalidArgument)),
        (CoordinateMode::Relative, Ok(())),
        (CoordinateMode::Both, Ok(())),
    ] {
        let mut session = Session::with_capabilities(|c| c.coordinate_mode = mode);
        assert_eq!(session.send(None, scroll(None)), expected, "{mode:?}");
        assert_eq!(session.send(None, scroll(Some(CENTER))), Ok(()), "{mode:?}");
    }
}

/// The part of RT-04-16 that depends on earlier commands.
#[test]
fn rt_04_16_one_pointer_gesture_keeps_its_id_until_the_last_button_is_up() {
    let secondary = |pressed| ControlCommand::PointerButton {
        button: PointerButton::Secondary,
        pressed,
    };
    let mut s = Session::new(|_| {});
    assert_eq!(s.send(None, motion()), Ok(()));
    assert_eq!(s.send(Some(1), motion()), WRONG_ORDER, "no button is down");
    assert_eq!(
        s.send(Some(1), button(false)),
        WRONG_ORDER,
        "up before down"
    );
    assert_eq!(s.send(None, button(true)), WRONG_ORDER, "no ID");

    assert_eq!(s.send(Some(1), button(true)), Ok(()));
    assert_eq!(s.send(Some(1), button(true)), WRONG_ORDER, "down twice");
    assert_eq!(s.send(Some(1), motion()), Ok(()));
    assert_eq!(s.send(Some(2), motion()), WRONG_ORDER, "other ID");
    assert_eq!(s.send(None, motion()), WRONG_ORDER, "missing ID");
    assert_eq!(s.send(Some(2), secondary(true)), WRONG_ORDER, "other ID");
    assert_eq!(s.send(Some(1), secondary(true)), Ok(()));
    assert_eq!(s.send(Some(2), button(false)), WRONG_ORDER, "other ID");
    assert_eq!(s.send(Some(1), button(false)), Ok(()));
    assert_eq!(
        s.send(Some(1), motion()),
        Ok(()),
        "one button is still down"
    );
    assert_eq!(s.send(Some(1), secondary(false)), Ok(()));
    assert_eq!(s.send(None, motion()), Ok(()));
    assert_eq!(s.send(Some(2), button(true)), Ok(()), "a new gesture");
}

#[test]
fn a_finger_goes_down_before_anything_else() {
    let mut s = Session::new(|_| {});
    for phase in [Phase::Move, Phase::Up, Phase::Cancel] {
        assert_eq!(s.send(Some(1), touch(1, 0, phase)), WRONG_ORDER);
    }
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Down)), Ok(()));
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Down)), WRONG_ORDER);
    assert_eq!(s.send(Some(1), touch(1, 1, Phase::Move)), WRONG_ORDER);
    assert_eq!(s.send(Some(2), touch(2, 0, Phase::Move)), WRONG_ORDER);
    assert_eq!(s.send(Some(2), touch(2, 1, Phase::Down)), WRONG_ORDER);
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Move)), Ok(()));
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Cancel)), Ok(()));
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Up)), WRONG_ORDER);
    assert_eq!(s.send(Some(2), touch(2, 0, Phase::Down)), Ok(()));
}

#[test]
fn only_an_active_gesture_can_be_cancelled() {
    let cancel = |gesture_id| ControlCommand::CancelGesture { gesture_id };
    let mut s = Session::new(|_| {});
    assert_eq!(s.send(Some(1), cancel(1)), WRONG_ORDER);
    s.send(Some(1), touch(1, 0, Phase::Down)).unwrap();
    assert_eq!(s.send(Some(2), cancel(2)), WRONG_ORDER);
    assert_eq!(s.send(Some(1), cancel(1)), Ok(()));
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Move)), WRONG_ORDER);

    s.send(Some(3), button(true)).unwrap();
    assert_eq!(s.send(Some(3), cancel(3)), Ok(()));
    assert_eq!(s.send(None, motion()), Ok(()), "no button is down any more");
}

#[test]
fn a_release_ends_all_gestures() {
    for by_command in [false, true] {
        let mut s = Session::new(|_| {});
        s.send(Some(1), touch(1, 0, Phase::Down)).unwrap();
        s.send(Some(2), button(true)).unwrap();
        assert_eq!(s.handle.pressed(), 2);
        if by_command {
            s.send(None, ControlCommand::ReleaseAll).unwrap();
        } else {
            s.clock.block_on(s.backend.release_all()).unwrap();
        }
        assert_eq!(s.handle.pressed(), 0);
        assert_eq!(s.send(Some(1), touch(1, 0, Phase::Move)), WRONG_ORDER);
        assert_eq!(s.send(None, motion()), Ok(()));
    }
}

#[test]
fn rt_04_29_a_backend_without_events_accepts_no_long_command() {
    let long_press = ControlCommand::LongPress {
        at: CENTER,
        duration_ms: 650,
    };
    let mut s = Session::new(|script| script.reports_events = false);
    assert!(s.backend.take_events().is_none());
    for command in [swipe(100), long_press, two_fingers()] {
        assert_eq!(s.send(Some(1), command), UNSUPPORTED);
    }
    assert_eq!(s.send(None, tap()), Ok(()), "short commands still work");
    assert_eq!(s.send(Some(1), touch(1, 0, Phase::Down)), Ok(()));
}

/// A receiver that was handed over is not a missing receiver.
#[test]
fn rt_04_29_a_taken_receiver_still_means_that_events_are_supported() {
    let mut s = Session::new(|_| {});
    assert_eq!(s.send(Some(1), swipe(100)), Ok(()), "not taken yet");
    let mut receiver = s.backend.take_events().unwrap();
    assert_eq!(s.send(Some(1), swipe(100)), Ok(()), "taken");
    assert!(s.backend.take_events().is_none());
    assert_eq!(s.send(Some(1), two_fingers()), Ok(()), "asked twice");
    s.handle
        .inject(mirrorbridge_control::mock::Fault::DeviceLocked);
    assert_eq!(
        receiver.read().lock.latest.map(|event| event.kind),
        Some(BackendEventKind::DeviceLocked)
    );
    drop(receiver);
    s.handle
        .inject(mirrorbridge_control::mock::Fault::DeviceUnlocked);
    assert_eq!(s.send(Some(1), swipe(100)), Ok(()), "dropped by the actor");
}

#[test]
fn invalid_arguments_never_reach_the_transport() {
    let mut s = Session::new(|_| {});
    for bad in [f64::NAN, f64::INFINITY, -0.01, 1.01] {
        let at = NormalizedPoint { x: bad, y: 0.5 };
        assert_eq!(
            s.send(None, ControlCommand::Tap { at }),
            Err(ErrorKind::InvalidArgument)
        );
    }
    assert_eq!(
        s.send(Some(1), swipe(5_001)),
        Err(ErrorKind::InvalidArgument)
    );
    assert_eq!(s.handle.counters().submitted, 0);
}

/// Finding B3: a gesture that is sent step by step.
///
/// The contract has no ability for `Touch` besides the gesture mode, and ADR-0004
/// asks for events only for commands with a duration. A caller can therefore build
/// a swipe from steps although `swipe` is not supported. This test records that
/// open question (KI-15) and does not call it safe.
#[test]
fn single_steps_can_form_a_gesture_that_the_backend_does_not_offer() {
    for reports_events in [true, false] {
        let mut s = Session::new(|script| {
            script.reports_events = reports_events;
            script.capabilities.gesture_mode = GestureMode::Continuous;
            script.capabilities.swipe = Support::Unsupported;
            script.capabilities.long_press = Support::Experimental;
            script.capabilities.multi_touch = Support::Experimental;
        });
        assert_eq!(s.send(Some(1), swipe(100)), UNSUPPORTED);
        for phase in [Phase::Down, Phase::Move, Phase::Up] {
            assert_eq!(s.send(Some(1), touch(1, 0, phase)), Ok(()));
        }
        // More than one finger needs `multi_touch`, whatever the way.
        assert_eq!(s.send(Some(2), touch(2, 0, Phase::Down)), Ok(()));
        assert_eq!(s.send(Some(2), touch(2, 1, Phase::Down)), UNSUPPORTED);
    }
}

/// `max_contacts` counts different fingers in a `MultiTouch`, even if they are
/// never down together. `Touch` counts the fingers that are down.
#[test]
fn fingers_are_counted_by_id_in_a_multi_touch() {
    let one_after_the_other = |second| ControlCommand::MultiTouch {
        contacts: vec![
            contact(0, Phase::Down, 0),
            contact(0, Phase::Up, 10),
            contact(second, Phase::Down, 20),
            contact(second, Phase::Up, 30),
        ],
    };
    let mut s = Session::with_capabilities(|c| c.max_contacts = 1);
    assert_eq!(s.send(Some(1), one_after_the_other(0)), Ok(()));
    assert_eq!(s.send(Some(1), one_after_the_other(1)), UNSUPPORTED);
}

/// ASCII text is not replaced by key presses.
#[test]
fn ascii_text_also_needs_unicode_text() {
    for text in ["ascii", "\u{6ce8}\u{97f3}"] {
        let command = ControlCommand::Text { text: text.into() };
        let mut s = Session::with_capabilities(|c| c.unicode_text = Support::Unsupported);
        assert_eq!(s.send(None, command.clone()), UNSUPPORTED);
        assert_eq!(Session::new(|_| {}).send(None, command), Ok(()));
    }
}
