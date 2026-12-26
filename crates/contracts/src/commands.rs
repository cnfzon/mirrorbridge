use std::fmt;

use crate::{ErrorKind, NormalizedPoint, RelativeMotion};

/// Shortest accepted gesture, in milliseconds. `[ASSUMPTION]`
pub const MIN_GESTURE_MS: u32 = 10;

/// Longest accepted gesture, in milliseconds. `[ASSUMPTION]`
pub const MAX_GESTURE_MS: u32 = 5_000;

/// Time that a command may take in addition to its own duration, in
/// milliseconds (ADR-0004, point 1). `[ASSUMPTION]`
const RESPONSE_ALLOWANCE_MS: u32 = 1_500;

/// One step in the life of a touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The finger touches the screen.
    Down,
    /// The finger moves.
    Move,
    /// The finger leaves the screen.
    Up,
    /// The touch ends without a result.
    Cancel,
}

/// A button of a pointing device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PointerButton {
    /// Usually the left button.
    Primary,
    /// Usually the right button.
    Secondary,
    /// Usually the wheel.
    Middle,
}

/// One step of one finger.
#[derive(Clone, Copy, PartialEq)]
pub struct Contact {
    /// Which finger.
    pub id: u8,
    /// Where. Sensitive.
    pub point: NormalizedPoint,
    /// What the finger does.
    pub phase: Phase,
    /// Time since the start of a `MultiTouch`, in milliseconds. `Touch` ignores it.
    pub offset_ms: u32,
}

impl fmt::Debug for Contact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contact")
            .field("phase", &self.phase)
            .field("offset_ms", &self.offset_ms)
            .finish_non_exhaustive()
    }
}

/// An input for the phone (spec section 2.3, with ADR-0004, point 9).
///
/// `Debug` prints only the variant. Even the length of a text is hidden, because
/// it would reveal the length of a password.
#[derive(Clone, PartialEq)]
pub enum ControlCommand {
    /// A short touch.
    Tap {
        /// Where.
        at: NormalizedPoint,
    },
    /// A straight movement of one finger.
    Swipe {
        /// Start.
        from: NormalizedPoint,
        /// End.
        to: NormalizedPoint,
        /// Length in milliseconds.
        duration_ms: u32,
    },
    /// A touch that stays in place.
    LongPress {
        /// Where.
        at: NormalizedPoint,
        /// Length in milliseconds.
        duration_ms: u32,
    },
    /// A complete gesture with one or more fingers, in order.
    MultiTouch {
        /// All steps. Every finger goes down first and ends with up or cancel.
        contacts: Vec<Contact>,
    },
    /// One step of a gesture that is sent step by step.
    Touch {
        /// The gesture. Must equal the ID in the envelope.
        gesture_id: u64,
        /// The step.
        contact: Contact,
    },
    /// Relative pointer movement.
    MoveRelative {
        /// How far.
        motion: RelativeMotion,
    },
    /// A pointer button goes down or up.
    PointerButton {
        /// Which button.
        button: PointerButton,
        /// `true` for down.
        pressed: bool,
    },
    /// Wheel movement.
    Scroll {
        /// Horizontal wheel steps.
        horizontal_detents: i32,
        /// Vertical wheel steps.
        vertical_detents: i32,
        /// Where. An absolute backend needs it, and a relative one ignores it.
        at: Option<NormalizedPoint>,
    },
    /// A key goes down or up.
    Key {
        /// HID usage of the key.
        usage_id: u16,
        /// `true` for down.
        pressed: bool,
    },
    /// Text to type.
    Text {
        /// The text.
        text: String,
    },
    /// Read the clipboard of the phone.
    ClipboardRead,
    /// Replace the clipboard of the phone.
    ClipboardWrite {
        /// The new contents.
        text: String,
    },
    /// End a gesture without a result.
    CancelGesture {
        /// The gesture. Must equal the ID in the envelope.
        gesture_id: u64,
    },
    /// Release everything. The core calls the backend's `release_all` method
    /// instead and never sends this command (ADR-0003).
    ReleaseAll,
}

impl ControlCommand {
    /// The name of the variant, which is safe to log.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Tap { .. } => "Tap",
            Self::Swipe { .. } => "Swipe",
            Self::LongPress { .. } => "LongPress",
            Self::MultiTouch { .. } => "MultiTouch",
            Self::Touch { .. } => "Touch",
            Self::MoveRelative { .. } => "MoveRelative",
            Self::PointerButton { .. } => "PointerButton",
            Self::Scroll { .. } => "Scroll",
            Self::Key { .. } => "Key",
            Self::Text { .. } => "Text",
            Self::ClipboardRead => "ClipboardRead",
            Self::ClipboardWrite { .. } => "ClipboardWrite",
            Self::CancelGesture { .. } => "CancelGesture",
            Self::ReleaseAll => "ReleaseAll",
        }
    }

    /// The planned length of the gesture in milliseconds. `None` for commands
    /// without a duration.
    #[must_use]
    pub fn duration_ms(&self) -> Option<u32> {
        match self {
            Self::Swipe { duration_ms, .. } | Self::LongPress { duration_ms, .. } => {
                Some(*duration_ms)
            }
            Self::MultiTouch { contacts } => {
                Some(contacts.iter().map(|c| c.offset_ms).max().unwrap_or(0))
            }
            _ => None,
        }
    }

    /// How long a backend may take before the result counts as unknown, in
    /// milliseconds.
    #[must_use]
    pub fn timeout_ms(&self) -> u32 {
        self.duration_ms()
            .unwrap_or(0)
            .saturating_add(RESPONSE_ALLOWANCE_MS)
    }

    /// Checks the arguments without any knowledge of a backend.
    ///
    /// Nothing is clamped or repaired.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidArgument`] for a position outside `[0.0, 1.0]`, a
    ///   duration outside 10 to 5,000 ms, or a `MultiTouch` without contacts.
    /// - [`ErrorKind::InvalidSequence`] for a `MultiTouch` in which a finger
    ///   moves or ends before it went down, goes down twice, goes back in time or
    ///   stays down at the end.
    pub fn validate(&self) -> Result<(), ErrorKind> {
        match self {
            Self::Tap { at } => {
                at.validate()?;
            }
            Self::Swipe { from, to, .. } => {
                from.validate()?;
                to.validate()?;
            }
            Self::LongPress { at, .. } => {
                at.validate()?;
            }
            Self::MultiTouch { contacts } => validate_contacts(contacts)?,
            Self::Touch { contact, .. } => {
                contact.point.validate()?;
            }
            Self::Scroll { at: Some(at), .. } => {
                at.validate()?;
            }
            Self::Scroll { at: None, .. }
            | Self::MoveRelative { .. }
            | Self::PointerButton { .. }
            | Self::Key { .. }
            | Self::Text { .. }
            | Self::ClipboardRead
            | Self::ClipboardWrite { .. }
            | Self::CancelGesture { .. }
            | Self::ReleaseAll => {}
        }
        match self.duration_ms() {
            Some(ms) if !(MIN_GESTURE_MS..=MAX_GESTURE_MS).contains(&ms) => {
                Err(ErrorKind::InvalidArgument)
            }
            _ => Ok(()),
        }
    }
}

fn validate_contacts(contacts: &[Contact]) -> Result<(), ErrorKind> {
    if contacts.is_empty() {
        return Err(ErrorKind::InvalidArgument);
    }
    // For each finger: whether it is down, and the time of its last step.
    let mut fingers = [(false, 0_u32); 256];
    for contact in contacts {
        contact.point.validate()?;
        let (down, last_ms) = &mut fingers[usize::from(contact.id)];
        let starts = contact.phase == Phase::Down;
        if starts == *down || contact.offset_ms < *last_ms {
            return Err(ErrorKind::InvalidSequence);
        }
        *down = matches!(contact.phase, Phase::Down | Phase::Move);
        *last_ms = contact.offset_ms;
    }
    if fingers.iter().any(|(down, _)| *down) {
        return Err(ErrorKind::InvalidSequence);
    }
    Ok(())
}

impl fmt::Debug for ControlCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
