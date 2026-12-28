//! Checks that a backend makes before any I/O.
//!
//! Four levels exist, and this module holds the second and third:
//!
//! 1. Arguments and gesture ID of one command: `CommandEnvelope::validate`.
//! 2. Abilities of the backend: [`BackendPolicy::check`].
//! 3. Order of commands within gestures: [`CommandValidator`].
//! 4. Whether the command may be sent *now*: gate, deadline, geometry epoch,
//!    increasing sequence and evidence. This belongs to the orchestrator. A
//!    backend does not repeat it.

use std::collections::BTreeSet;

use mirrorbridge_contracts::{
    Capabilities, CommandEnvelope, ControlCommand, CoordinateMode, ErrorKind, Phase, PointerButton,
    Support,
};

/// Fixed properties of a backend that decide which abilities may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendPolicy {
    /// The backend provides an event receiver for each connection. It stays
    /// `true` after `take_events` handed the receiver over.
    pub reports_events: bool,
    /// The user turned on experimental abilities. Off by default.
    pub allow_experimental: bool,
}

impl BackendPolicy {
    /// Checks a command against the abilities of the backend.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::UnsupportedOperation`] if an ability is missing, or
    ///   experimental and not turned on. Nothing is replaced by another gesture.
    /// - [`ErrorKind::InvalidArgument`] for a `Scroll` without a position on an
    ///   absolute backend.
    pub fn check(
        self,
        command: &ControlCommand,
        capabilities: &Capabilities,
    ) -> Result<(), ErrorKind> {
        let absolute = capabilities.coordinate_mode.accepts_absolute();
        let relative = capabilities.coordinate_mode.accepts_relative();
        let atomic = capabilities.gesture_mode.accepts_atomic();
        let continuous = capabilities.gesture_mode.accepts_continuous();

        let (support, other_conditions) = match command {
            ControlCommand::Tap { .. } => (capabilities.tap, absolute),
            // A backend without events could not report a lock during these.
            ControlCommand::Swipe { .. } => (
                capabilities.swipe,
                absolute && atomic && self.reports_events,
            ),
            ControlCommand::LongPress { .. } => (
                capabilities.long_press,
                absolute && atomic && self.reports_events,
            ),
            ControlCommand::MultiTouch { contacts } => {
                let fingers: BTreeSet<u8> = contacts.iter().map(|c| c.id).collect();
                (
                    capabilities.multi_touch,
                    absolute
                        && atomic
                        && self.reports_events
                        && fingers.len() <= usize::from(capabilities.max_contacts),
                )
            }
            // The number of fingers depends on earlier commands.
            ControlCommand::Touch { .. } => (
                Support::Supported,
                absolute && continuous && capabilities.max_contacts > 0,
            ),
            ControlCommand::MoveRelative { .. } => (capabilities.relative_move, relative),
            ControlCommand::PointerButton { .. } => (
                capabilities.pointer_button,
                capabilities.coordinate_mode != CoordinateMode::None,
            ),
            ControlCommand::Scroll { .. } => (
                capabilities.scroll,
                capabilities.coordinate_mode != CoordinateMode::None,
            ),
            ControlCommand::Key { .. } => (capabilities.keyboard, true),
            // Typing text as single keys could produce other characters.
            ControlCommand::Text { .. } => (capabilities.unicode_text, true),
            ControlCommand::ClipboardRead => (capabilities.clipboard_read, true),
            ControlCommand::ClipboardWrite { .. } => (capabilities.clipboard_write, true),
            ControlCommand::CancelGesture { .. } => (capabilities.cancel_gesture, true),
            ControlCommand::ReleaseAll => (capabilities.release_all, true),
        };
        if !other_conditions || !self.allows(support) {
            return Err(ErrorKind::UnsupportedOperation);
        }
        if matches!(command, ControlCommand::Scroll { at: None, .. })
            && capabilities.coordinate_mode == CoordinateMode::Absolute
        {
            return Err(ErrorKind::InvalidArgument);
        }
        Ok(())
    }

    const fn allows(self, support: Support) -> bool {
        match support {
            Support::Supported => true,
            Support::Experimental => self.allow_experimental,
            Support::Unsupported => false,
        }
    }
}

/// All checks of a backend, together with the gestures of its connection.
///
/// Call [`check`](Self::check) directly before the first I/O of a command and
/// [`record_dispatch`](Self::record_dispatch) after it passed.
///
/// It does not detect a repeated sequence. That is the orchestrator's dispatch
/// guard, and hiding its mistakes here would make them impossible to test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandValidator {
    policy: BackendPolicy,
    connection: Option<(u128, u64)>,
    touch: Option<TouchGesture>,
    pointer: Option<PointerGesture>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TouchGesture {
    gesture_id: u64,
    fingers: BTreeSet<u8>,
}

/// From the first button that goes down to the last one that goes up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PointerGesture {
    gesture_id: u64,
    buttons: BTreeSet<PointerButton>,
}

impl CommandValidator {
    /// A validator without a connection.
    #[must_use]
    pub const fn new(policy: BackendPolicy) -> Self {
        Self {
            policy,
            connection: None,
            touch: None,
            pointer: None,
        }
    }

    /// Starts a connection without any gesture.
    pub fn connected(&mut self, session_id: u128, control_epoch: u64) {
        self.released();
        self.connection = Some((session_id, control_epoch));
    }

    /// Ends the connection.
    pub fn disconnected(&mut self) {
        self.released();
        self.connection = None;
    }

    /// Forgets all gestures after a successful `release_all`.
    pub fn released(&mut self) {
        self.touch = None;
        self.pointer = None;
    }

    /// Decides whether the backend may start I/O for a command.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::TransportLost`] without a connection
    /// - [`ErrorKind::StaleSession`] for another session or control epoch
    /// - [`ErrorKind::CapabilityChanged`] for another capability revision
    /// - the errors of `CommandEnvelope::validate` and [`BackendPolicy::check`]
    /// - [`ErrorKind::InvalidSequence`] if the command does not fit the current
    ///   gestures
    pub fn check(
        &self,
        envelope: &CommandEnvelope,
        capabilities: &Capabilities,
    ) -> Result<(), ErrorKind> {
        let connection = self.connection.ok_or(ErrorKind::TransportLost)?;
        if connection != (envelope.session_id, envelope.control_epoch) {
            return Err(ErrorKind::StaleSession);
        }
        if envelope.capability_revision != capabilities.capability_revision {
            return Err(ErrorKind::CapabilityChanged);
        }
        envelope.validate()?;
        self.policy.check(&envelope.command, capabilities)?;
        self.check_gestures(envelope, capabilities)
    }

    /// Only the last part of [`check`](Self::check): whether the command fits the
    /// gestures. The orchestrator asks this again for commands that wait, when one
    /// before them is not sent.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidSequence`] if it does not
    /// - [`ErrorKind::UnsupportedOperation`] for more fingers than the backend allows
    pub fn check_gestures(
        &self,
        envelope: &CommandEnvelope,
        capabilities: &Capabilities,
    ) -> Result<(), ErrorKind> {
        let fits = match &envelope.command {
            ControlCommand::Touch {
                gesture_id,
                contact,
            } => {
                let same_gesture = self
                    .touch
                    .as_ref()
                    .is_none_or(|touch| touch.gesture_id == *gesture_id);
                let is_down = self
                    .touch
                    .as_ref()
                    .is_some_and(|touch| touch.fingers.contains(&contact.id));
                let starts = contact.phase == Phase::Down;
                if !same_gesture || starts == is_down {
                    return Err(ErrorKind::InvalidSequence);
                }
                let fingers = self.touch.as_ref().map_or(0, |touch| touch.fingers.len());
                if starts && fingers > 0 {
                    let fits = fingers < usize::from(capabilities.max_contacts);
                    if !fits || !self.policy.allows(capabilities.multi_touch) {
                        return Err(ErrorKind::UnsupportedOperation);
                    }
                }
                true
            }
            ControlCommand::PointerButton { button, pressed } => match &self.pointer {
                Some(pointer) => {
                    envelope.gesture_id == Some(pointer.gesture_id)
                        && pointer.buttons.contains(button) != *pressed
                }
                None => *pressed,
            },
            ControlCommand::MoveRelative { .. } => {
                envelope.gesture_id == self.pointer.as_ref().map(|pointer| pointer.gesture_id)
            }
            ControlCommand::CancelGesture { gesture_id } => self.is_active(*gesture_id),
            _ => true,
        };
        if fits {
            Ok(())
        } else {
            Err(ErrorKind::InvalidSequence)
        }
    }

    /// Whether no button and no finger is down.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        self.touch.is_none() && self.pointer.is_none()
    }

    /// Whether a button or finger of the gesture is down.
    #[must_use]
    pub fn is_active(&self, gesture_id: u64) -> bool {
        self.touch
            .as_ref()
            .is_some_and(|touch| touch.gesture_id == gesture_id)
            || self
                .pointer
                .as_ref()
                .is_some_and(|pointer| pointer.gesture_id == gesture_id)
    }

    /// Whether this command belongs to a gesture that is held: a movement, another finger or
    /// another button of the same one. A touch and a pointer gesture are different, also if they
    /// have the same ID.
    #[must_use]
    pub fn continues_gesture(&self, envelope: &CommandEnvelope) -> bool {
        match &envelope.command {
            ControlCommand::Touch { gesture_id, .. } => self
                .touch
                .as_ref()
                .is_some_and(|touch| touch.gesture_id == *gesture_id),
            ControlCommand::PointerButton { .. } | ControlCommand::MoveRelative { .. } => self
                .pointer
                .as_ref()
                .is_some_and(|pointer| envelope.gesture_id == Some(pointer.gesture_id)),
            _ => false,
        }
    }

    /// Whether this finger of a touch gesture is down.
    #[must_use]
    pub fn is_finger_down(&self, gesture_id: u64, finger: u8) -> bool {
        self.touch
            .as_ref()
            .is_some_and(|touch| touch.gesture_id == gesture_id && touch.fingers.contains(&finger))
    }

    /// Records that I/O for a checked command begins.
    ///
    /// The gesture changes now and not when the command succeeds, because the
    /// phone may act on it even if no answer arrives.
    pub fn record_dispatch(&mut self, envelope: &CommandEnvelope) {
        match &envelope.command {
            ControlCommand::Touch {
                gesture_id,
                contact,
            } => {
                let touch = self.touch.get_or_insert_with(|| TouchGesture {
                    gesture_id: *gesture_id,
                    fingers: BTreeSet::new(),
                });
                match contact.phase {
                    Phase::Down => {
                        touch.fingers.insert(contact.id);
                    }
                    Phase::Move => {}
                    Phase::Up | Phase::Cancel => {
                        touch.fingers.remove(&contact.id);
                    }
                }
                if touch.fingers.is_empty() {
                    self.touch = None;
                }
            }
            ControlCommand::PointerButton { button, pressed } => {
                let pointer = self.pointer.get_or_insert_with(|| PointerGesture {
                    gesture_id: envelope.gesture_id.unwrap_or_default(),
                    buttons: BTreeSet::new(),
                });
                if *pressed {
                    pointer.buttons.insert(*button);
                } else {
                    pointer.buttons.remove(button);
                }
                if pointer.buttons.is_empty() {
                    self.pointer = None;
                }
            }
            ControlCommand::CancelGesture { gesture_id } => {
                self.touch.take_if(|touch| touch.gesture_id == *gesture_id);
                self.pointer
                    .take_if(|pointer| pointer.gesture_id == *gesture_id);
            }
            ControlCommand::ReleaseAll => self.released(),
            _ => {}
        }
    }
}
