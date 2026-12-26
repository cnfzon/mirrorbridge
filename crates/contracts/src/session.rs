use std::fmt;

/// Summary of a session for the user (spec section 3.1). Permits nothing.
///
/// It is always computed from the stream, the control and the closing causes
/// (ADR-0006). Nothing stores or assigns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// No session.
    Disconnected,
    /// Waits for the iPhone to start mirroring.
    Discovering,
    /// The iPhone is connected, and no picture was shown yet.
    StreamHandshaking,
    /// The picture is live, and control connects for the first time.
    ControlPairing,
    /// Everything the user asked for works.
    Active,
    /// Something is missing. The picture may continue.
    Degraded,
    /// The picture is lost and is being recovered.
    Reconnecting,
    /// Only the user can continue.
    Faulted,
}

/// State of the mirroring stream (spec section 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamState {
    /// No receiver runs.
    Offline,
    /// The receiver waits for the iPhone.
    Discovering,
    /// Connected, before the first picture.
    Handshaking,
    /// The picture can be trusted as far as the evidence allows.
    Live,
    /// The picture cannot be trusted.
    Stalled,
    /// The connection is being rebuilt.
    Recovering,
    /// Only the user can start it again.
    Failed,
}

/// State of the control connection (spec section 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlState {
    /// Mirror-only by choice.
    Disabled,
    /// Not started yet.
    Offline,
    /// Connects because of the user or the start of the session.
    Pairing,
    /// Connected, cleaned up and checked.
    Ready,
    /// Lost, or being checked again.
    Recovering,
    /// The user has to authorize again.
    Unauthorized,
    /// This backend cannot work here.
    Unsupported,
    /// Only the user can start it again.
    Failed,
}

/// The input gate as it is shown to the user (spec section 3.1).
///
/// It shows the most important closing cause only (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputGate {
    /// Input is possible. Every command is still checked at dispatch.
    Open,
    /// Closed for a reason without a value of its own.
    Closed,
    /// The geometry changed and is not confirmed yet.
    GeometryPending,
    /// The picture cannot be trusted.
    StreamStale,
    /// The user has to authorize the control again.
    AuthorizationRequired,
    /// The phone is locked.
    DeviceLocked,
    /// It is not confirmed that nothing is pressed on the phone.
    ReleasePending,
}

/// Whether the stream allows input (ADR-0002, point 1).
///
/// A visible picture never implies it. See [`DisplayAvailability`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEligibility {
    /// The iPhone proved that it still answers.
    Full,
    /// Only a fresh picture proves it, because the receiver has no other means.
    Limited,
    /// Input is not safe.
    Closed,
}

/// What the user sees (ADR-0002, point 1). Never a permission for input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayAvailability {
    /// The current picture.
    Showing,
    /// An old picture, which needs a warning.
    ShowingOld,
    /// No picture.
    NotShowing,
}

/// How the iPhone draws its interface (ADR-0005, point 2).
///
/// This is not how the phone is held, and it never follows from a
/// [`Rotation`](crate::Rotation) or an aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Orientation {
    /// Upright.
    Portrait,
    /// Turned by 180 degrees.
    PortraitUpsideDown,
    /// Interface orientation "landscape left".
    LandscapeLeft,
    /// Interface orientation "landscape right".
    LandscapeRight,
    /// The source cannot tell.
    Unknown,
}

/// How much an orientation reading is worth (ADR-0005, point 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reliability {
    /// Confirmed by a passed test W4 for this orientation and these versions.
    Verified,
    /// The phone or the user reported it.
    Reported,
    /// Derived from something else. Never used for mapping.
    Inferred,
    /// Worthless for mapping.
    None,
}

/// Where a session is between its start and its end.
///
/// It is separate from [`SessionState`]. While a session stops, the state can
/// still be `Active`, so a user interface shows the lifecycle first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLifecycle {
    /// Before the start and after the end.
    Stopped,
    /// Between `Start` and the first `UserStop`.
    Running,
    /// Input is closed, and the connections end. At most 2 s.
    Stopping,
}

/// Why control is `Recovering`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryReason {
    /// The connection has to be rebuilt.
    Reconnecting,
    /// The phone is locked. Waiting uses no attempt.
    WaitingForUnlock,
    /// A command has an unknown result, so it may still run on the phone.
    UnknownOperation,
}

/// The picture part of a [`SessionSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationStatus {
    /// State of the stream.
    pub stream: StreamState,
    /// What the user sees.
    pub display: DisplayAvailability,
}

/// The control part of a [`SessionSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlStatus {
    /// State of the control connection.
    pub state: ControlState,
    /// Why control is `Recovering`, if a reason exists.
    pub recovery: Option<RecoveryReason>,
    /// The displayed input gate. Information, not a permission.
    pub gate: InputGate,
    /// What the stream allows.
    pub stream_eligibility: StreamEligibility,
    /// The transform is valid, so commands with a position are possible.
    pub absolute_input: bool,
}

/// What a session looked like at one moment.
///
/// A copy for the user interface and the diagnostics. Changing it changes
/// nothing else, because nothing accepts a snapshot as input.
///
/// `Debug` leaves out the session ID. The type holds no device reference,
/// address, position, text or key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SessionSnapshot {
    /// The session.
    pub session_id: u128,
    /// Increases with every visible change of this session.
    pub revision: u64,
    /// Where the session is between its start and its end.
    pub lifecycle: SessionLifecycle,
    /// Summary for the user. Permits nothing.
    pub state: SessionState,
    /// The picture.
    pub presentation: PresentationStatus,
    /// The control.
    pub control: ControlStatus,
}

impl fmt::Debug for SessionSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionSnapshot")
            .field("revision", &self.revision)
            .field("lifecycle", &self.lifecycle)
            .field("state", &self.state)
            .field("presentation", &self.presentation)
            .field("control", &self.control)
            .finish_non_exhaustive()
    }
}
