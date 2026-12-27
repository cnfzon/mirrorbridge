//! The calls of the backend: which one comes next, and how each one ends.
//!
//! There is one place for each kind of call and no queue. A newer request takes the place
//! of an older one, whose answer would be stale. The order of the places is the order of
//! the calls, so a read never delays a release that waits.
//!
//! | Call | Waits while | Its place is cleared by | It is given up when | The state hears |
//! |---|---|---|---|---|
//! | Release | A command runs | A newer release | 1,000 ms passed, or its link has to close | `CleanupFinished`, always |
//! | Disconnect | A command runs, or a release waits | A newer disconnect | 800 ms passed | `Disconnected`, always |
//! | Connect | Any of the above | A newer connect, a disconnect, a stop | 5,000 ms passed, or one of these | `Connected` or `ConnectFailed` |
//! | Execute | Nothing: a read is given up for it | `DropCommand` | `DropCommand` | `CommandFinished`, always |
//! | Reads | Any of the above | A newer read, a new link, a stop | 1,500 ms passed, or anything else waits | The reading or an error |

use std::future::Future;

use mirrorbridge_contracts::{
    Capabilities, CommandAck, CommandEnvelope, CommandIdentity, ConnectContext, ControlError,
    DeviceMetrics, ErrorKind,
};
use mirrorbridge_control::{BackendEventReceiver, ControlBackend};

use crate::event::{ControlTarget, StateReading};

/// Limit for one `release_all()` (ADR-0004, point 4). `[ASSUMPTION]`
pub(crate) const RELEASE_CALL_US: u64 = 1_000_000;
/// Limit for one `disconnect()` (ADR-0004, point 4). `[ASSUMPTION]`
pub(crate) const DISCONNECT_CALL_US: u64 = 800_000;
/// Limit for one connection attempt. `[ASSUMPTION]`
pub(crate) const CONNECT_CALL_US: u64 = 5_000_000;
/// Limit for one read of the state or the geometry. `[ASSUMPTION]`
pub(crate) const READ_CALL_US: u64 = 1_500_000;

/// Session and control epoch of one connection.
pub(crate) type Link = (u128, u64);

/// One call of the backend, without the contents of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Release {
        link: Link,
        cleanup_id: u64,
        attempt: u32,
    },
    Disconnect {
        link: Link,
        /// The state asked for it. Otherwise it only clears up after a connection
        /// attempt that was given up.
        reported: bool,
    },
    Connect {
        link: Link,
        target: ControlTarget,
    },
    Execute(CommandIdentity),
    ReadState {
        link: Link,
        request_id: u64,
    },
    ReadGeometry {
        link: Link,
        request_id: u64,
    },
}

impl Purpose {
    const KINDS: usize = 6;

    /// Its place, and its turn.
    const fn rank(self) -> usize {
        match self {
            Self::Release { .. } => 0,
            Self::Disconnect { .. } => 1,
            Self::Connect { .. } => 2,
            Self::Execute(_) => 3,
            Self::ReadState { .. } => 4,
            Self::ReadGeometry { .. } => 5,
        }
    }

    /// `None` for a command, whose limit belongs to the state.
    pub const fn limit_us(self) -> Option<u64> {
        match self {
            Self::Release { .. } => Some(RELEASE_CALL_US),
            Self::Disconnect { .. } => Some(DISCONNECT_CALL_US),
            Self::Connect { .. } => Some(CONNECT_CALL_US),
            Self::Execute(_) => None,
            Self::ReadState { .. } | Self::ReadGeometry { .. } => Some(READ_CALL_US),
        }
    }

    pub const fn is_read(self) -> bool {
        matches!(self, Self::ReadState { .. } | Self::ReadGeometry { .. })
    }
}

/// The calls that wait.
#[derive(Debug, Default)]
pub(crate) struct Places {
    waiting: [Option<Purpose>; Purpose::KINDS],
    /// The command of a waiting [`Purpose::Execute`].
    command: Option<Box<CommandEnvelope>>,
}

impl Places {
    /// The newer request replaces the older one.
    pub fn put(&mut self, purpose: Purpose) {
        match purpose {
            Purpose::Disconnect { link, .. } => {
                // The release of the link goes first. Nothing else makes sense on it.
                self.forget(|other| match other {
                    Purpose::Connect { link: other, .. } => other.1 <= link.1,
                    other => other.is_read(),
                });
            }
            Purpose::Connect { .. } => self.forget(Purpose::is_read),
            _ => {}
        }
        self.waiting[purpose.rank()] = Some(purpose);
    }

    /// Puts a read back that had to make room. A newer one is already in its place.
    pub fn put_back(&mut self, purpose: Purpose) {
        self.waiting[purpose.rank()].get_or_insert(purpose);
    }

    pub fn put_command(&mut self, envelope: Box<CommandEnvelope>) {
        self.put(Purpose::Execute(envelope.identity()));
        self.command = Some(envelope);
    }

    /// Takes a command back that nobody has started.
    pub fn take_command(&mut self, identity: CommandIdentity) -> Option<Box<CommandEnvelope>> {
        let command = self
            .command
            .take_if(|envelope| envelope.identity() == identity);
        if command.is_some() {
            self.forget(|purpose| matches!(purpose, Purpose::Execute(_)));
        }
        command
    }

    pub fn command(&self) -> Option<&CommandEnvelope> {
        self.command.as_deref()
    }

    /// After the session began to end, nothing new is opened or read.
    pub fn stop(&mut self) {
        self.forget(|purpose| purpose.is_read() || matches!(purpose, Purpose::Connect { .. }));
    }

    fn forget(&mut self, which: impl Fn(Purpose) -> bool) {
        for place in &mut self.waiting {
            place.take_if(|purpose| which(*purpose));
        }
    }

    /// Whether the link stays, so that a read on it can begin again.
    pub fn keeps(&self, link: Link) -> bool {
        !self.waiting.iter().flatten().any(|waiting| match waiting {
            Purpose::Disconnect { .. } => true,
            Purpose::Connect { link: other, .. } => *other != link,
            _ => false,
        })
    }

    /// The call whose turn it is.
    pub fn first(&self) -> Option<Purpose> {
        self.waiting.iter().flatten().next().copied()
    }

    pub fn remove(&mut self, purpose: Purpose) {
        self.waiting[purpose.rank()] = None;
    }

    pub fn is_empty(&self) -> bool {
        self.first().is_none()
    }

    /// Whether the running call has to make room for one that waits.
    pub fn preempts(&self, running: Purpose) -> bool {
        self.waiting.iter().flatten().any(|waiting| match running {
            // Only `DropCommand` ends a command, and only its limit ends a disconnect.
            Purpose::Execute(_) | Purpose::Disconnect { .. } => false,
            Purpose::Release { .. } => matches!(waiting, Purpose::Disconnect { .. }),
            Purpose::Connect { .. } => {
                matches!(
                    waiting,
                    Purpose::Disconnect { .. } | Purpose::Connect { .. }
                )
            }
            Purpose::ReadState { .. } | Purpose::ReadGeometry { .. } => !waiting.is_read(),
        })
    }
}

/// What a call returned.
pub(crate) enum Answer {
    Released(Result<(), ErrorKind>),
    /// Whether it worked or not, the link is not used again.
    Disconnected,
    Connected(Result<(Box<Capabilities>, Option<BackendEventReceiver>), ErrorKind>),
    Executed(Result<CommandAck, ControlError>),
    State(Result<Box<StateReading>, ErrorKind>),
    Metrics(Option<DeviceMetrics>),
}

/// Makes one call. Nothing happens before the first poll, so a future that was never
/// polled has not called the backend.
///
/// It borrows the backend. Dropping it gives up the call and keeps the backend.
pub(crate) async fn perform(
    backend: &mut dyn ControlBackend,
    purpose: Purpose,
    command: Option<Box<CommandEnvelope>>,
    device_ref: String,
) -> Answer {
    match purpose {
        Purpose::Release { .. } => {
            let result = backend.release_all().await;
            Answer::Released(result.map_err(|error| error.kind))
        }
        Purpose::Disconnect { .. } => {
            let _ = backend.disconnect().await;
            Answer::Disconnected
        }
        Purpose::Connect { link, .. } => {
            let context = ConnectContext {
                session_id: link.0,
                control_epoch: link.1,
                device_ref,
                timeout_ms: CONNECT_CALL_US / 1_000,
            };
            match backend.connect(context).await {
                Ok(capabilities) => {
                    let events = backend.take_events();
                    Answer::Connected(Ok((Box::new(capabilities), events)))
                }
                Err(error) => Answer::Connected(Err(error.kind)),
            }
        }
        Purpose::Execute(_) => match command {
            Some(command) => Answer::Executed(backend.execute(*command).await),
            None => Answer::Executed(Err(ControlError::not_sent(ErrorKind::Internal))),
        },
        Purpose::ReadState { .. } => Answer::State(read_state(backend).await.map(Box::new)),
        Purpose::ReadGeometry { .. } => {
            Answer::Metrics(backend.device_metrics().await.ok().flatten())
        }
    }
}

async fn read_state(backend: &mut dyn ControlBackend) -> Result<StateReading, ErrorKind> {
    let health = backend.health_check().await.map_err(|error| error.kind)?;
    let metrics = backend.device_metrics().await.map_err(|error| error.kind)?;
    Ok(StateReading {
        health,
        capabilities: backend.capabilities(),
        metrics,
    })
}

/// A call in progress.
pub(crate) type Running<'a> = std::pin::Pin<&'a mut (dyn Future<Output = Answer> + Send)>;
