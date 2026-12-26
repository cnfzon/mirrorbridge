//! Checks that need nothing but the command (spec 2.3, ADR-0004 points 9 and 10).

use mirrorbridge_contracts::{
    CommandEnvelope, Contact, ControlCommand, ErrorKind, NormalizedPoint, Phase, PointerButton,
    RelativeMotion, MAX_GESTURE_MS, MIN_GESTURE_MS,
};

type Step = (u8, Phase, u32);

const CENTER: NormalizedPoint = NormalizedPoint { x: 0.5, y: 0.5 };

fn contact(id: u8, phase: Phase, offset_ms: u32) -> Contact {
    Contact {
        id,
        point: CENTER,
        phase,
        offset_ms,
    }
}

fn multi_touch(steps: &[Step]) -> ControlCommand {
    ControlCommand::MultiTouch {
        contacts: steps
            .iter()
            .map(|(id, phase, at)| contact(*id, *phase, *at))
            .collect(),
    }
}

fn envelope(gesture_id: Option<u64>, command: ControlCommand) -> CommandEnvelope {
    CommandEnvelope {
        session_id: 1,
        control_epoch: 1,
        geometry_epoch: 1,
        capability_revision: 1,
        sequence: 1,
        gesture_id,
        created_us: 0,
        deadline_us: 200_000,
        command,
    }
}

/// One command for every position that a command can hold, with `p` there.
fn commands_with_point(p: NormalizedPoint) -> Vec<ControlCommand> {
    let bad_contact = Contact {
        point: p,
        ..contact(0, Phase::Up, 20)
    };
    vec![
        ControlCommand::Tap { at: p },
        ControlCommand::Swipe {
            from: p,
            to: CENTER,
            duration_ms: 100,
        },
        ControlCommand::Swipe {
            from: CENTER,
            to: p,
            duration_ms: 100,
        },
        ControlCommand::LongPress {
            at: p,
            duration_ms: 650,
        },
        ControlCommand::MultiTouch {
            contacts: vec![contact(0, Phase::Down, 0), bad_contact],
        },
        ControlCommand::Touch {
            gesture_id: 1,
            contact: Contact {
                phase: Phase::Down,
                ..bad_contact
            },
        },
        ControlCommand::Scroll {
            horizontal_detents: 0,
            vertical_detents: 1,
            at: Some(p),
        },
    ]
}

#[test]
fn every_position_must_be_finite_and_inside() {
    for command in commands_with_point(NormalizedPoint { x: 1.0, y: 0.0 }) {
        assert_eq!(command.validate(), Ok(()), "{command:?}");
    }
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -f64::EPSILON,
        1.0 + f64::EPSILON,
    ] {
        for point in [
            NormalizedPoint { x: bad, y: 0.5 },
            NormalizedPoint { x: 0.5, y: bad },
        ] {
            for command in commands_with_point(point) {
                assert_eq!(
                    command.validate(),
                    Err(ErrorKind::InvalidArgument),
                    "{command:?} with {bad}"
                );
            }
        }
    }
}

#[test]
fn durations_are_limited() {
    let results = |duration_ms| {
        [
            ControlCommand::Swipe {
                from: CENTER,
                to: CENTER,
                duration_ms,
            }
            .validate(),
            ControlCommand::LongPress {
                at: CENTER,
                duration_ms,
            }
            .validate(),
            multi_touch(&[(0, Phase::Down, 0), (0, Phase::Up, duration_ms)]).validate(),
        ]
    };
    for good in [MIN_GESTURE_MS, 650, MAX_GESTURE_MS] {
        assert_eq!(results(good), [Ok(()); 3], "{good} ms");
    }
    for bad in [0, MIN_GESTURE_MS - 1, MAX_GESTURE_MS + 1, u32::MAX] {
        assert_eq!(
            results(bad),
            [Err(ErrorKind::InvalidArgument); 3],
            "{bad} ms"
        );
    }
}

#[test]
fn a_multi_touch_needs_a_complete_life_for_every_finger() {
    use Phase::{Cancel, Down, Move, Up};
    let good: [&[Step]; 3] = [
        &[(0, Down, 0), (1, Down, 0), (0, Up, 50), (1, Cancel, 50)],
        &[(255, Down, 0), (255, Move, 10), (255, Up, 20)],
        // The same finger may touch again.
        &[(0, Down, 0), (0, Up, 10), (0, Down, 20), (0, Up, 30)],
    ];
    for steps in good {
        assert_eq!(multi_touch(steps).validate(), Ok(()));
    }
    let bad: [(&str, &[Step]); 7] = [
        ("move before down", &[(0, Move, 0), (0, Up, 20)]),
        ("up before down", &[(0, Up, 20)]),
        ("down twice", &[(0, Down, 0), (0, Down, 10), (0, Up, 20)]),
        ("up twice", &[(0, Down, 0), (0, Up, 10), (0, Up, 20)]),
        ("never up", &[(0, Down, 0), (0, Move, 20)]),
        (
            "second finger never up",
            &[(0, Down, 0), (1, Down, 0), (0, Up, 20)],
        ),
        ("back in time", &[(0, Down, 30), (0, Up, 20)]),
    ];
    for (name, steps) in bad {
        assert_eq!(
            multi_touch(steps).validate(),
            Err(ErrorKind::InvalidSequence),
            "{name}"
        );
    }
    assert_eq!(
        multi_touch(&[]).validate(),
        Err(ErrorKind::InvalidArgument),
        "no finger"
    );
}

#[test]
fn the_timeout_is_the_duration_plus_an_allowance_and_never_overflows() {
    let swipe = |duration_ms| ControlCommand::Swipe {
        from: CENTER,
        to: CENTER,
        duration_ms,
    };
    assert_eq!(swipe(5_000).timeout_ms(), 6_500);
    assert_eq!(swipe(u32::MAX).timeout_ms(), u32::MAX);
    assert_eq!(ControlCommand::Tap { at: CENTER }.timeout_ms(), 1_500);
}

#[test]
fn sr_19_sequence_zero_is_never_valid() {
    let mut command = envelope(None, ControlCommand::Tap { at: CENTER });
    assert_eq!(command.validate(), Ok(()));
    command.sequence = 0;
    assert_eq!(command.validate(), Err(ErrorKind::InvalidSequence));
}

/// The part of RT-04-16 that needs no connection state.
#[test]
fn rt_04_16_presence_and_equality_of_the_gesture_id() {
    let own_id = [
        ControlCommand::Touch {
            gesture_id: 7,
            contact: contact(0, Phase::Down, 0),
        },
        ControlCommand::CancelGesture { gesture_id: 7 },
    ];
    let no_own_id = [
        ControlCommand::Swipe {
            from: CENTER,
            to: CENTER,
            duration_ms: 100,
        },
        ControlCommand::LongPress {
            at: CENTER,
            duration_ms: 650,
        },
        multi_touch(&[(0, Phase::Down, 0), (0, Phase::Up, 50)]),
        ControlCommand::PointerButton {
            button: PointerButton::Primary,
            pressed: true,
        },
    ];
    let no_gesture = [
        ControlCommand::Tap { at: CENTER },
        ControlCommand::Key {
            usage_id: 4,
            pressed: true,
        },
        ControlCommand::Text { text: "a".into() },
        ControlCommand::Scroll {
            horizontal_detents: 0,
            vertical_detents: 1,
            at: None,
        },
        ControlCommand::ClipboardRead,
        ControlCommand::ClipboardWrite { text: "a".into() },
        ControlCommand::ReleaseAll,
    ];
    let check = |id, command: &ControlCommand| envelope(id, command.clone()).validate();
    let wrong = Err(ErrorKind::InvalidSequence);

    for command in &own_id {
        assert_eq!(check(Some(7), command), Ok(()), "{command:?}");
        assert_eq!(check(Some(8), command), wrong, "{command:?}, other ID");
        assert_eq!(check(None, command), wrong, "{command:?}, no ID");
    }
    for command in &no_own_id {
        assert_eq!(check(Some(7), command), Ok(()), "{command:?}");
        assert_eq!(
            check(Some(8), command),
            Ok(()),
            "{command:?}, nothing to compare"
        );
        assert_eq!(check(None, command), wrong, "{command:?}, no ID");
    }
    for command in &no_gesture {
        assert_eq!(check(None, command), Ok(()), "{command:?}");
        assert_eq!(check(Some(7), command), wrong, "{command:?}, unexpected ID");
    }
    // Depends on the pressed buttons, which only the backend knows.
    let motion = ControlCommand::MoveRelative {
        motion: RelativeMotion {
            dx_counts: 1,
            dy_counts: 1,
        },
    };
    assert_eq!(check(None, &motion), Ok(()));
    assert_eq!(check(Some(7), &motion), Ok(()));
}
