use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::time::Duration;

use mirrorbridge_contracts::{
    BackendEvent, Capabilities, CommandIdentity, CoordinateMode, DeviceMetrics, ErrorKind,
    GestureMode, OperationIsolation, Rotation, Support,
};

/// Everything that decides how a [`MockBackend`](super::MockBackend) behaves.
///
/// The same script, the same calls and the same clock movement give the same
/// trace.
#[derive(Clone)]
pub struct MockScript {
    /// Seed of the random part of the latency.
    pub seed: u64,
    /// Time for one trip to the phone, in microseconds.
    pub latency_us: u64,
    /// Largest random addition to the latency of a command, in microseconds.
    pub jitter_us: u64,

    /// Abilities at the start. They describe the simulation and are no evidence
    /// for a real device.
    pub capabilities: Capabilities,
    /// Size and rotation at the start. `None` for a backend without metrics.
    pub metrics: Option<DeviceMetrics>,
    /// What the backend declares, and how the simulated phone behaves.
    pub isolation: OperationIsolation,
    /// What the backend declares for every command as the longest time that it can still act
    /// after its result became unknown. The simulated phone does not look at it, so a script
    /// can also break the promise.
    pub longest_operation: Option<Duration>,
    /// Whether the backend provides an event receiver.
    pub reports_events: bool,
    /// Whether the user turned on experimental abilities.
    pub allow_experimental: bool,
    /// Contents of the phone's clipboard. Use synthetic text only.
    pub clipboard: String,

    /// Results of the next calls to `connect`. Afterwards they succeed.
    pub connects: VecDeque<Outcome>,
    /// The same for `health_check`.
    pub health_checks: VecDeque<Outcome>,
    /// The same for `device_metrics`.
    pub metrics_reads: VecDeque<Outcome>,
    /// The same for `release_all`.
    pub cleanups: VecDeque<Outcome>,
    /// The same for `disconnect`.
    pub disconnects: VecDeque<Outcome>,

    /// Behavior of single commands. The key includes the session, because epochs
    /// and sequences can repeat in another session.
    pub commands: BTreeMap<CommandIdentity, CommandScript>,
    /// Events that happen at a given virtual time.
    pub faults: Vec<ScheduledFault>,
}

impl Default for MockScript {
    /// A fast and faultless backend that supports everything.
    fn default() -> Self {
        Self {
            seed: 1,
            latency_us: 1_000,
            jitter_us: 0,
            capabilities: Self::full_capabilities(),
            metrics: Some(DeviceMetrics {
                width_pt: 390.0,
                height_pt: 844.0,
                scale: 3.0,
                rotation: Rotation::R0,
            }),
            isolation: OperationIsolation::NotGuaranteed,
            longest_operation: None,
            reports_events: true,
            allow_experimental: false,
            clipboard: String::new(),
            connects: VecDeque::new(),
            health_checks: VecDeque::new(),
            metrics_reads: VecDeque::new(),
            cleanups: VecDeque::new(),
            disconnects: VecDeque::new(),
            commands: BTreeMap::new(),
            faults: Vec::new(),
        }
    }
}

impl MockScript {
    /// Capabilities with every ability `Supported`, in revision 1.
    #[must_use]
    pub fn full_capabilities() -> Capabilities {
        Capabilities {
            coordinate_mode: CoordinateMode::Both,
            gesture_mode: GestureMode::Both,
            tap: Support::Supported,
            swipe: Support::Supported,
            long_press: Support::Supported,
            multi_touch: Support::Supported,
            pointer_button: Support::Supported,
            relative_move: Support::Supported,
            scroll: Support::Supported,
            keyboard: Support::Supported,
            unicode_text: Support::Supported,
            clipboard_read: Support::Supported,
            clipboard_write: Support::Supported,
            rotation_report: Support::Supported,
            viewport_report: Support::Supported,
            cancel_gesture: Support::Supported,
            release_all: Support::Supported,
            max_contacts: 5,
            max_event_rate_hz: 120,
            capability_revision: 1,
        }
    }
}

impl fmt::Debug for MockScript {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockScript")
            .field("seed", &self.seed)
            .field("commands", &self.commands)
            .field("faults", &self.faults)
            .finish_non_exhaustive()
    }
}

/// Result of a call that is not a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Works after the normal latency.
    Succeed,
    /// Works after this time in microseconds, or times out before.
    SucceedAfterUs(u64),
    /// Fails after the normal latency.
    Fail(ErrorKind),
    /// Never answers. The call ends with its time limit.
    Hang,
}

/// What happens to one command after it passed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CommandScript {
    /// Wait inside the backend before any I/O, in microseconds.
    pub dispatch_delay_us: u64,
    /// Time from the start of the I/O until the transport has the command, in
    /// microseconds.
    pub submit_delay_us: u64,
    /// What the phone does.
    pub remote: RemoteBehavior,
    /// How the backend learns about it.
    pub answer: Answer,
}

/// What the simulated phone does with a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemoteBehavior {
    /// Carries it out.
    #[default]
    Execute,
    /// Carries it out, but starts this much later, in microseconds.
    ExecuteAfterUs(u64),
    /// Never receives it.
    NeverArrives,
    /// Receives it and refuses.
    Refuse(ErrorKind),
}

/// When the backend gets an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Answer {
    /// After the operation ended.
    #[default]
    AfterCompletion,
    /// This many microseconds after the operation ended.
    DelayedUs(u64),
    /// When the phone received the command, before the operation ends.
    OnArrival,
    /// Never expected. The command ends as `Submitted`, as with a BLE report.
    NotExpected,
    /// The answer is lost.
    Lost,
}

/// A [`Fault`] with its virtual time.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledFault {
    /// When it happens, in microseconds.
    pub at_us: u64,
    /// What happens.
    pub fault: Fault,
}

/// Something that happens to the phone or the connection by itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// The transport closes and reports it.
    Disconnect,
    /// The transport closes without an event. Only the channel closes.
    SilentDisconnect,
    /// The authorization ends.
    AuthenticationExpired,
    /// The user authorizes again.
    Reauthorized,
    /// The phone is locked and refuses commands.
    DeviceLocked,
    /// The phone is unlocked.
    DeviceUnlocked,
    /// Size or rotation changes.
    GeometryChanged(Option<DeviceMetrics>),
    /// The abilities change. The mock sets the next revision itself.
    CapabilitiesChanged(Box<Capabilities>),
    /// Many notices at once.
    Notices {
        /// How many.
        count: u32,
        /// Their code.
        diagnostic_code: &'static str,
    },
    /// Events are lost before the backend sees them.
    EventsLost(u64),
    /// The backend reports the end of an operation, whether or not it is true.
    OperationEnded {
        /// Sequence of the command.
        command_sequence: u64,
    },
    /// A callback of an earlier connection or session arrives now.
    StaleCallback(BackendEvent),
}
