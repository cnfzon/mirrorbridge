//! The calls of the backend: which one comes next, and how each one ends.
//!
//! There is one place for each kind of call and no queue. A newer request takes the place
//! of an older one, whose answer would be stale. The order of the places is the order of
//! the calls, so a read never delays a release that waits.
//!
//! Every call waits while another one runs, and while one above it in this table waits.
//!
//! | Call | Its place is cleared by | It is given up when | The state hears |
//! |---|---|---|---|
//! | Release | A newer release | 1,000 ms passed, its link has to close or is gone | `CleanupFinished` |
//! | Disconnect | A newer disconnect | 800 ms passed | The last report of the link if nobody has read it, then `Disconnected`, at once if nobody called `connect` since the last one |
//! | Connect | A newer connect, a disconnect, a stop | 5,000 ms passed, or one of these | `Connected`; `ConnectFailed` if it failed by itself or in time; `ConnectWithheld` if it was not made (CR-54) |
//! | Execute | `DropCommand`, closed input, news before the start | `DropCommand` | `CommandFinished`, always |
//! | Reads | A newer read, a new link, a stop | 1,500 ms passed, any other call waits, or its link is gone | The reading or an error; nothing if it begins again or its link is gone |
//!
//! A check of the state has two parts with one limit: the health check and the metrics. The
//! state hears the result of the first one before the second one begins (CR-18).
//!
//! Only a command and a disconnect are never given up for another call.

use std::future::Future;

use mirrorbridge_contracts::{
    Capabilities, CommandAck, CommandEnvelope, CommandIdentity, ConnectContext, ControlError,
    DeviceMetrics, ErrorKind, HealthReport, OperationIsolation,
};
use mirrorbridge_control::{BackendEventReceiver, ControlBackend};

use crate::event::{ControlTarget, Failure};
use crate::heartbeat::CHECK_LIMIT_US;

/// Limit for one `release_all()` (ADR-0004, point 4). `[ASSUMPTION]`
pub(crate) const RELEASE_CALL_US: u64 = 1_000_000;
/// Limit for one `disconnect()` (ADR-0004, point 4). `[ASSUMPTION]`
pub(crate) const DISCONNECT_CALL_US: u64 = 800_000;
/// Limit for one connection attempt. `[ASSUMPTION]`
pub(crate) const CONNECT_CALL_US: u64 = 5_000_000;
/// Limit for one read of the state or the geometry.
pub(crate) const READ_CALL_US: u64 = CHECK_LIMIT_US;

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
    /// The second part of the same check. It has the place of the first one.
    ReadMetrics {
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
            Self::ReadState { .. } | Self::ReadMetrics { .. } => 4,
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
            Self::ReadState { .. } | Self::ReadMetrics { .. } | Self::ReadGeometry { .. } => {
                Some(READ_CALL_US)
            }
        }
    }

    pub const fn is_read(self) -> bool {
        matches!(
            self,
            Self::ReadState { .. } | Self::ReadMetrics { .. } | Self::ReadGeometry { .. }
        )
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
            Purpose::Disconnect { link } => {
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

    /// Puts a read back that had to make room, or its second part. A newer one is already in
    /// its place.
    ///
    /// A check always begins again from its start, because its first part is older than
    /// whatever interrupted it.
    pub fn put_back(&mut self, purpose: Purpose) {
        let purpose = match purpose {
            Purpose::ReadMetrics { link, request_id } => Purpose::ReadState { link, request_id },
            other => other,
        };
        self.waiting[purpose.rank()].get_or_insert(purpose);
    }

    /// The first part of a check has ended. The second one follows, if nothing else comes
    /// before it and no newer check waits.
    pub fn go_on(&mut self, link: Link, request_id: u64) {
        let purpose = Purpose::ReadMetrics { link, request_id };
        self.waiting[purpose.rank()].get_or_insert(purpose);
    }

    /// Something else is about to happen between the two parts of a check, so it begins again.
    pub fn restart_check(&mut self) {
        for place in &mut self.waiting {
            if let Some(Purpose::ReadMetrics { link, request_id }) = *place {
                *place = Some(Purpose::ReadState { link, request_id });
            }
        }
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
            Purpose::ReadState { .. }
            | Purpose::ReadMetrics { .. }
            | Purpose::ReadGeometry { .. } => !waiting.is_read(),
        })
    }
}

/// What the backend says about a new connection.
pub(crate) struct Connection {
    /// Boxed, because they are large.
    pub capabilities: Box<Capabilities>,
    pub events: Option<BackendEventReceiver>,
    pub isolation: OperationIsolation,
}

/// What a call returned.
pub(crate) enum Answer {
    Released(Result<(), Failure>),
    /// Whether it worked or not, the link is not used again. If it did not, neither is the backend
    /// object (ADR-0030).
    Disconnected(Result<(), Failure>),
    Connected(Result<Connection, Failure>),
    Executed(Result<CommandAck, ControlError>),
    /// Boxed, because the abilities are large.
    Health(Result<Box<(HealthReport, Capabilities)>, Failure>),
    Metrics(Result<Option<DeviceMetrics>, Failure>),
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
            Answer::Released(result.map_err(|error| Failure::from(&error)))
        }
        Purpose::Disconnect { .. } => {
            let result = backend.disconnect().await;
            Answer::Disconnected(result.map_err(|error| Failure::from(&error)))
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
                    Answer::Connected(Ok(Connection {
                        capabilities: Box::new(capabilities),
                        events,
                        isolation: backend.operation_isolation(),
                    }))
                }
                Err(error) => Answer::Connected(Err(Failure::from(&error))),
            }
        }
        Purpose::Execute(_) => match command {
            Some(command) => Answer::Executed(backend.execute(*command).await),
            None => Answer::Executed(Err(ControlError::not_sent(ErrorKind::Internal))),
        },
        Purpose::ReadState { .. } => Answer::Health(match backend.health_check().await {
            Ok(health) => Ok(Box::new((health, backend.capabilities()))),
            Err(error) => Err(Failure::from(&error)),
        }),
        Purpose::ReadMetrics { .. } | Purpose::ReadGeometry { .. } => {
            let metrics = backend.device_metrics().await;
            Answer::Metrics(metrics.map_err(|error| Failure::from(&error)))
        }
    }
}

/// A call in progress.
pub(crate) type Running<'a> = std::pin::Pin<&'a mut (dyn Future<Output = Answer> + Send)>;

#[cfg(test)]
mod tests {
    use mirrorbridge_contracts::{BackendKind, ControlCommand};

    use super::*;

    const LINK: Link = (7, 3);

    fn release(attempt: u32) -> Purpose {
        Purpose::Release {
            link: LINK,
            cleanup_id: 1,
            attempt,
        }
    }

    fn disconnect(epoch: u64) -> Purpose {
        Purpose::Disconnect {
            link: (LINK.0, epoch),
        }
    }

    fn connect(epoch: u64) -> Purpose {
        Purpose::Connect {
            link: (LINK.0, epoch),
            target: ControlTarget {
                backend: BackendKind::Mock,
                device: None,
                allow_experimental: false,
            },
        }
    }

    fn state(request_id: u64) -> Purpose {
        Purpose::ReadState {
            link: LINK,
            request_id,
        }
    }

    fn geometry(request_id: u64) -> Purpose {
        Purpose::ReadGeometry {
            link: LINK,
            request_id,
        }
    }

    fn command(sequence: u64) -> Box<CommandEnvelope> {
        Box::new(CommandEnvelope {
            session_id: LINK.0,
            control_epoch: LINK.1,
            geometry_epoch: 1,
            capability_revision: 1,
            sequence,
            gesture_id: None,
            created_us: 0,
            deadline_us: 1,
            command: ControlCommand::Text {
                text: String::new(),
            },
        })
    }

    fn places(purposes: &[Purpose]) -> Places {
        let mut places = Places::default();
        for purpose in purposes {
            places.put(*purpose);
        }
        places
    }

    /// The calls in the order in which they would be made.
    fn order(mut places: Places) -> Vec<Purpose> {
        let mut order = Vec::new();
        while let Some(purpose) = places.first() {
            order.push(purpose);
            places.remove(purpose);
        }
        order
    }

    #[test]
    fn a_release_is_first_and_a_read_is_last() {
        let mut all = places(&[geometry(1), state(2), release(1)]);
        all.put_command(command(4));
        let execute = Purpose::Execute(command(4).identity());
        assert_eq!(order(all), [release(1), execute, state(2), geometry(1)]);
    }

    #[test]
    fn a_newer_request_replaces_the_older_one() {
        let all = places(&[release(1), state(1), release(2), state(2)]);
        assert_eq!(order(all), [release(2), state(2)]);
    }

    /// The release still belongs to the link that closes, and a read on it is useless. A
    /// connection that the disconnect was meant for is gone, a later one is not.
    #[test]
    fn a_disconnect_clears_what_it_ends() {
        let all = places(&[release(1), state(1), connect(3), disconnect(3)]);
        assert_eq!(order(all), [release(1), disconnect(3)]);
        let all = places(&[connect(4), disconnect(3)]);
        assert_eq!(order(all), [disconnect(3), connect(4)]);
    }

    #[test]
    fn a_stop_opens_and_reads_nothing_any_more() {
        let mut all = places(&[release(1), disconnect(3), connect(4)]);
        all.put(state(1));
        all.put(geometry(2));
        all.stop();
        assert_eq!(order(all), [release(1), disconnect(3)]);
    }

    #[test]
    fn a_command_is_taken_once_and_only_by_its_name() {
        let mut all = Places::default();
        all.put_command(command(4));
        assert!(all.take_command(command(5).identity()).is_none());
        assert!(all.command().is_some());
        assert!(all.take_command(command(4).identity()).is_some());
        assert!(all.take_command(command(4).identity()).is_none());
        assert!(all.is_empty() && all.command().is_none());
    }

    /// A read that had to make room begins again, unless a newer one waits or its link
    /// goes away.
    #[test]
    fn an_interrupted_read_never_replaces_a_newer_one() {
        let mut all = places(&[state(2)]);
        all.put_back(state(1));
        all.put_back(geometry(1));
        assert_eq!(all.first(), Some(state(2)));
        assert!(all.keeps(LINK));
        assert!(!places(&[disconnect(3)]).keeps(LINK));
        assert!(!places(&[connect(4)]).keeps(LINK));
    }

    /// The table in the documentation of this module.
    #[test]
    fn only_these_calls_make_room() {
        let execute = Purpose::Execute(command(4).identity());
        let running = [
            release(1),
            disconnect(3),
            connect(3),
            execute,
            state(1),
            geometry(1),
        ];
        let expected = [
            // Waits: release, disconnect, connect, execute, state, geometry.
            [false, true, false, false, false, false],
            [false; 6],
            [false, true, true, false, false, false],
            [false; 6],
            [true, true, true, true, false, false],
            [true, true, true, true, false, false],
        ];
        for (running, expected) in running.into_iter().zip(expected) {
            let waiting = [
                release(2),
                disconnect(3),
                connect(4),
                execute,
                state(2),
                geometry(2),
            ];
            let found = waiting.map(|other| places(&[other]).preempts(running));
            assert_eq!(found, expected, "{running:?}");
        }
    }

    /// Every call has a limit of its own, except a command: the state has its limit.
    #[test]
    fn every_call_has_a_limit() {
        let execute = Purpose::Execute(command(4).identity());
        assert_eq!(execute.limit_us(), None);
        for (purpose, limit_ms) in [
            (release(1), 1_000),
            (disconnect(3), 800),
            (connect(3), 5_000),
            (state(1), 1_500),
            (geometry(1), 1_500),
        ] {
            assert_eq!(purpose.limit_us(), Some(limit_ms * 1_000));
        }
    }
}
