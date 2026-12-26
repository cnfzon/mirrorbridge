/// How far a backend supports one ability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    /// Not available. Commands that need it are rejected before any I/O.
    Unsupported,
    /// Available but not proven. Off until the user turns it on.
    Experimental,
    /// Proven by tests on a recorded device and version.
    Supported,
}

/// Which kinds of pointer position a backend accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinateMode {
    /// No pointer commands.
    None,
    /// Only relative movement, in HID counts.
    Relative,
    /// Only positions on the screen.
    Absolute,
    /// Both, each with its own evidence.
    Both,
}

impl CoordinateMode {
    /// Whether commands with a position on the screen are possible.
    #[must_use]
    pub const fn accepts_absolute(self) -> bool {
        matches!(self, Self::Absolute | Self::Both)
    }

    /// Whether relative movement is possible.
    #[must_use]
    pub const fn accepts_relative(self) -> bool {
        matches!(self, Self::Relative | Self::Both)
    }
}

/// How a backend performs gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureMode {
    /// No gestures.
    None,
    /// A complete gesture in one command.
    Atomic,
    /// A gesture in separate down, move and up commands.
    Continuous,
    /// Both forms.
    Both,
}

impl GestureMode {
    /// Whether one command can hold a complete gesture.
    #[must_use]
    pub const fn accepts_atomic(self) -> bool {
        matches!(self, Self::Atomic | Self::Both)
    }

    /// Whether a gesture can be sent step by step.
    #[must_use]
    pub const fn accepts_continuous(self) -> bool {
        matches!(self, Self::Continuous | Self::Both)
    }
}

/// What a backend can do on its current connection (spec section 2.2).
///
/// Read them again after every connect. The values of a mock say nothing about
/// a real device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// Accepted pointer positions.
    pub coordinate_mode: CoordinateMode,
    /// Accepted forms of a gesture.
    pub gesture_mode: GestureMode,

    /// `Tap`.
    pub tap: Support,
    /// `Swipe`.
    pub swipe: Support,
    /// `LongPress`.
    pub long_press: Support,
    /// `MultiTouch`, and `Touch` with more than one contact.
    pub multi_touch: Support,

    /// `PointerButton`.
    pub pointer_button: Support,
    /// `MoveRelative`.
    pub relative_move: Support,
    /// `Scroll`.
    pub scroll: Support,

    /// `Key`.
    pub keyboard: Support,
    /// `Text`.
    pub unicode_text: Support,

    /// `ClipboardRead`.
    pub clipboard_read: Support,
    /// `ClipboardWrite`.
    pub clipboard_write: Support,

    /// The backend reports the interface orientation.
    pub rotation_report: Support,
    /// The backend reports the size of the screen.
    pub viewport_report: Support,

    /// `CancelGesture`.
    pub cancel_gesture: Support,
    /// Release of everything that is pressed.
    pub release_all: Support,

    /// Largest number of simultaneous contacts.
    pub max_contacts: u8,
    /// Largest number of commands per second.
    pub max_event_rate_hz: u16,

    /// Increases with every change. A command that was created for an earlier
    /// revision is no longer valid.
    pub capability_revision: u64,
}

impl Capabilities {
    /// Capabilities that allow nothing, as a safe starting point.
    #[must_use]
    pub const fn none(capability_revision: u64) -> Self {
        Self {
            coordinate_mode: CoordinateMode::None,
            gesture_mode: GestureMode::None,
            tap: Support::Unsupported,
            swipe: Support::Unsupported,
            long_press: Support::Unsupported,
            multi_touch: Support::Unsupported,
            pointer_button: Support::Unsupported,
            relative_move: Support::Unsupported,
            scroll: Support::Unsupported,
            keyboard: Support::Unsupported,
            unicode_text: Support::Unsupported,
            clipboard_read: Support::Unsupported,
            clipboard_write: Support::Unsupported,
            rotation_report: Support::Unsupported,
            viewport_report: Support::Unsupported,
            cancel_gesture: Support::Unsupported,
            release_all: Support::Unsupported,
            max_contacts: 0,
            max_event_rate_hz: 0,
            capability_revision,
        }
    }
}
