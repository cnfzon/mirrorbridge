//! Everything that the actor hears from outside, in fixed memory.
//!
//! The window, the receiver and the reconnect scheduler send [`Event`]s from any thread.
//! The backend has a channel of its own (ADR-0004, point 7).
//!
//! # What can be lost, and what cannot
//!
//! Every kind of event has a few places. A newer event takes the place of an older one of
//! its kind, so nobody can push out something of another kind.
//!
//! - **A state that was passed on the way** stays visible. If a value goes from A to B and
//!   back to A, B is kept next to the last value, because the reducer has to close input
//!   for it. The same holds for a pipeline that was impaired for a moment.
//! - **An end is final.** `UserStop`, a closed transport, a fatal error and a stopped
//!   receiver have places of their own, and nothing replaces them.
//! - **A command that finds no room** is refused at once with
//!   [`Refusal::QueueFull`]. If it was the end of something pressed, a movement or a
//!   modifier, [`Event::InputLost`] takes its place. That closes input, releases everything
//!   once and refuses whatever still waits (ADR-0003, G3). So no emergency queue is needed,
//!   and no key stays pressed.
//! - **An event of an old stream or session** is counted and dropped, so that it cannot take
//!   the place of a current one.
//!
//! # What this guarantees, and what it does not
//!
//! The memory is fixed, and a sender never waits for room. All state sits behind one
//! mutex, which is held for a short copy. So this is **not** lock-free or wait-free: a
//! sender can wait for the mutex, and the operating system decides how long a thread that
//! holds it is paused. Wakers are foreign code, so they run and are dropped without the
//! mutex.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Waker};

use mirrorbridge_contracts::{CommandEnvelope, ErrorKind};

use crate::admission::Refusal;
use crate::event::{Event, StreamEvent, Subsystem, UiEvent, UserEvent, MAX_BATCH_EVENTS};
use crate::liveness::{Frame, PartState, PipelineHealth};
use crate::queue::{discard_spare_memory, Rules, MAX_QUEUED, MAX_QUEUED_BYTES};

/// Sessions that can have events in the inbox at the same time: the one that runs, the one
/// that the reducer is about to start, and the one that waits to be started.
const SESSIONS: usize = 3;
/// Places for the events of one session, without its commands: `UserStop`, three other
/// decisions of the user, the lost input, the confirmed target, the area and the scaling
/// with one earlier value each, the picture that was shown, and two reconnects.
const PER_SESSION: usize = 1 + 3 + 1 + 1 + 2 + 2 + 1 + 2;
/// Places for the events of the current stream, as in [`Kind::rule`]. A sender and a
/// revision, two of each kind of pipeline report, one gap, one periodic message, four
/// frames, four probes, four answers and three kinds of end.
const PER_STREAM: usize = 1 + 1 + 2 + 2 + 1 + 1 + 4 + 4 + 4 + 3;
/// Largest number of events that wait, without the commands: also one start, and two
/// records and versions each.
pub(crate) const MAX_WAITING: usize = SESSIONS * PER_SESSION + PER_STREAM + 1 + 2 + 2;
/// What the actor adds: one command, one read of the channel, the results of calls, and
/// one stop. See `Core::turn`.
const _: () = assert!(MAX_WAITING + 12 <= MAX_BATCH_EVENTS);

/// Creates the inbox of one actor.
#[must_use]
pub fn inbox() -> (InboxSender, Inbox) {
    let shared = Arc::new(Mutex::new(Shared {
        senders: 1,
        ..Shared::default()
    }));
    let sender = InboxSender {
        shared: Arc::clone(&shared),
    };
    (sender, Inbox { shared })
}

/// How often the inbox had to give something up. Without any contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InboxCounters {
    /// Events of a stream or session that is gone.
    pub stale: u64,
    /// Events that a newer one of the same kind made unnecessary.
    pub replaced: u64,
    /// Commands that found no room.
    pub refused: u64,
    /// Refused commands after which everything was released.
    pub released: u64,
}

struct Waiting {
    stream_epoch: u64,
    input_id: u64,
    envelope: Box<CommandEnvelope>,
}

#[derive(Default)]
struct Shared {
    /// Everything but the commands, in the order of arrival. At most [`MAX_WAITING`].
    events: Vec<Event>,
    commands: VecDeque<Waiting>,
    /// Size of the variable data of all commands.
    payload: usize,

    /// The session of the state.
    live: Option<u128>,
    /// The session whose start the actor took last.
    starting: Option<u128>,
    /// The session whose start was sent last.
    requested: Option<u128>,
    /// The session and the epoch of the receiver that the actor started last.
    stream: Option<(u128, u64)>,

    counters: InboxCounters,
    senders: usize,
    receiver_dropped: bool,
    waker: Option<Waker>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    // No critical section leaves the data half changed.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The end for the window, the receiver and the scheduler. Every clone sends to the same
/// actor.
///
/// Dropping the last one means `UserStop`: the actor ends the session and returns.
///
/// **Do not call it while you hold a lock of your own.** It wakes the actor, and a waker is
/// foreign code.
pub struct InboxSender {
    shared: Arc<Mutex<Shared>>,
}

impl InboxSender {
    /// Hands an event to the actor.
    ///
    /// # Errors
    ///
    /// - [`Refusal::QueueFull`] or [`Refusal::TooLarge`] for a command that finds no room.
    ///   **This is the only result of the command.** The actor never hears of it, and its
    ///   number must not be used again.
    /// - [`ErrorKind::UnsupportedOperation`] for an event that only the actor may create:
    ///   [`Event::Control`] and [`Event::Tick`].
    /// - [`ErrorKind::TransportLost`] if the actor is gone.
    pub fn send(&self, event: Event) -> Result<(), Refusal> {
        let (result, waker) = match event {
            Event::Command {
                stream_epoch,
                input_id,
                envelope,
            } => self.send_command(Waiting {
                stream_epoch,
                input_id,
                envelope,
            }),
            Event::Control { .. } | Event::Tick => {
                return Err(Refusal::Rejected(ErrorKind::UnsupportedOperation))
            }
            event => self.send_event(event),
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        result
    }

    /// The counters since the inbox exists.
    #[must_use]
    pub fn counters(&self) -> InboxCounters {
        lock(&self.shared).counters
    }

    fn send_event(&self, event: Event) -> (Result<(), Refusal>, Option<Waker>) {
        let mut shared = lock(&self.shared);
        if shared.receiver_dropped {
            return (Err(Refusal::Rejected(ErrorKind::TransportLost)), None);
        }
        if !shared.is_current(&event) {
            add(&mut shared.counters.stale);
            return (Ok(()), None);
        }
        shared.store(event);
        (Ok(()), shared.waker.take())
    }

    fn send_command(&self, mut waiting: Waiting) -> (Result<(), Refusal>, Option<Waker>) {
        let payload = waiting.envelope.payload();
        let is_too_large = payload > MAX_QUEUED_BYTES;
        if !is_too_large {
            // Before the mutex, because it can copy up to 64 KiB.
            discard_spare_memory(&mut waiting.envelope.command);
        }
        let mut shared = lock(&self.shared);
        if shared.receiver_dropped {
            return (Err(Refusal::Rejected(ErrorKind::TransportLost)), None);
        }
        let has_room =
            shared.commands.len() < MAX_QUEUED && shared.payload + payload <= MAX_QUEUED_BYTES;
        if has_room && !is_too_large {
            shared.payload += payload;
            shared.commands.push_back(waiting);
            return (Ok(()), shared.waker.take());
        }
        add(&mut shared.counters.refused);
        let envelope = &waiting.envelope;
        let is_part = envelope.ends().is_some() || envelope.moves() || is_modifier(envelope);
        let lost = Event::InputLost {
            session_id: envelope.session_id,
        };
        let waker = if is_part && shared.is_current(&lost) {
            add(&mut shared.counters.released);
            shared.store(lost);
            shared.waker.take()
        } else {
            None
        };
        drop(shared); // The text goes away without the mutex.
        let refusal = if is_too_large {
            Refusal::TooLarge
        } else {
            Refusal::QueueFull
        };
        (Err(refusal), waker)
    }
}

/// Without it, the next key means something else.
fn is_modifier(envelope: &CommandEnvelope) -> bool {
    envelope.modifier().is_some()
}

impl Clone for InboxSender {
    fn clone(&self) -> Self {
        lock(&self.shared).senders += 1;
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Drop for InboxSender {
    fn drop(&mut self) {
        let waker = {
            let mut shared = lock(&self.shared);
            shared.senders -= 1;
            if shared.senders == 0 {
                shared.waker.take()
            } else {
                None
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl fmt::Debug for InboxSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        lock(&self.shared).describe("InboxSender", f)
    }
}

/// The end for the actor. Give it to [`Actor::new`](crate::Actor::new).
pub struct Inbox {
    shared: Arc<Mutex<Shared>>,
}

/// What the inbox holds at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Readiness {
    /// Something other than a command.
    pub events: bool,
    pub commands: bool,
    /// Nobody can send any more.
    pub closed: bool,
}

impl Inbox {
    /// Registers the waker first and looks then, in one critical section. So an event is
    /// either seen here, or it wakes the actor.
    pub(crate) fn poll(&self, cx: &Context<'_>) -> Readiness {
        // Cloned before and dropped after the mutex, because a waker is foreign code.
        let waker = cx.waker().clone();
        let (replaced, readiness) = {
            let mut shared = lock(&self.shared);
            let replaced = shared.waker.replace(waker);
            let readiness = Readiness {
                events: !shared.events.is_empty(),
                commands: !shared.commands.is_empty(),
                closed: shared.senders == 0,
            };
            (replaced, readiness)
        };
        drop(replaced);
        readiness
    }

    /// Takes every event and the oldest command.
    pub(crate) fn take(&self, batch: &mut Vec<Event>) {
        let mut shared = lock(&self.shared);
        let start = shared.events.iter().find_map(|event| match event {
            Event::Start { session_id, .. } => Some(*session_id),
            _ => None,
        });
        shared.starting = start.or(shared.starting);
        batch.append(&mut shared.events);
        if let Some(waiting) = shared.commands.pop_front() {
            shared.payload -= waiting.envelope.payload();
            batch.push(Event::Command {
                stream_epoch: waiting.stream_epoch,
                input_id: waiting.input_id,
                envelope: waiting.envelope,
            });
        }
    }

    /// The session of the state after a turn.
    pub(crate) fn set_live(&self, session_id: Option<u128>) {
        lock(&self.shared).live = session_id;
    }

    /// The actor is about to start the receiver for this epoch. Whatever the receiver
    /// before it still says does not count any more.
    pub(crate) fn expect_stream(&self, session_id: u128, stream_epoch: u64) {
        let old: Vec<Event> = {
            let mut shared = lock(&self.shared);
            shared.stream = Some((session_id, stream_epoch));
            let is_old = |event: &mut Event| matches!(event, Event::Stream { .. });
            shared.events.extract_if(.., is_old).collect()
        };
        let count = u64::try_from(old.len()).unwrap_or(u64::MAX);
        let mut shared = lock(&self.shared);
        shared.counters.stale = shared.counters.stale.saturating_add(count);
    }

    #[cfg(test)]
    fn len(&self) -> (usize, usize, usize) {
        let shared = lock(&self.shared);
        (shared.events.len(), shared.commands.len(), shared.payload)
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        let (waker, events, commands) = {
            let mut shared = lock(&self.shared);
            shared.receiver_dropped = true;
            shared.payload = 0;
            (
                shared.waker.take(),
                std::mem::take(&mut shared.events),
                std::mem::take(&mut shared.commands),
            )
        };
        drop((waker, events, commands));
    }
}

impl fmt::Debug for Inbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        lock(&self.shared).describe("Inbox", f)
    }
}

/// Which events compete for the same places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Start,
    Stop,
    Select,
    Retry,
    Reauthorized,
    InputLost,
    Confirmed,
    Area,
    Dpi,
    Presented,
    ReconnectStream,
    ReconnectControl,
    Records,
    Versions,
    Sender,
    Revision,
    Pipeline,
    Report,
    Missing,
    Periodic,
    Frame,
    ProbeSent,
    ProbeAnswered,
    Closed,
    Fatal,
    Stopped,
}

/// What happens to a further event of a kind that has no free place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Full {
    /// The newest one counts.
    KeepNewest,
    /// The newest one counts, and the last one that was different.
    KeepChange,
    /// The first one counts. A further one says the same, or is a defect of its sender.
    KeepFirst,
    /// See [`Shared::drop_frame`].
    DropFrame,
}

impl Kind {
    /// `None` for an event that never waits here.
    fn of(event: &Event) -> Option<Self> {
        Some(match event {
            Event::Start { .. } => Self::Start,
            Event::User { event, .. } => match event {
                UserEvent::Stop => Self::Stop,
                UserEvent::SelectControl(_) => Self::Select,
                UserEvent::RetryControl => Self::Retry,
                UserEvent::Reauthorized => Self::Reauthorized,
            },
            Event::InputLost { .. } => Self::InputLost,
            Event::TargetConfirmed(_) => Self::Confirmed,
            Event::Ui { event, .. } => match event {
                UiEvent::AreaChanged(_) => Self::Area,
                UiEvent::DpiChanged(_) => Self::Dpi,
                UiEvent::GeometryPresented { .. } => Self::Presented,
            },
            Event::AttemptDue { subsystem, .. } => match subsystem {
                Subsystem::Stream => Self::ReconnectStream,
                Subsystem::Control => Self::ReconnectControl,
            },
            Event::RecordsChanged(_) => Self::Records,
            Event::VersionsChanged(_) => Self::Versions,
            Event::Stream { event, .. } => match event {
                StreamEvent::SenderConnected { .. } => Self::Sender,
                StreamEvent::GeometryRevised { .. } => Self::Revision,
                StreamEvent::PipelineChanged(_) => Self::Pipeline,
                StreamEvent::PipelineReported(_) => Self::Report,
                StreamEvent::FramesMissing => Self::Missing,
                StreamEvent::PeriodicMessage { .. } => Self::Periodic,
                StreamEvent::FramePresented(_) => Self::Frame,
                StreamEvent::ProbeSent { .. } => Self::ProbeSent,
                StreamEvent::ProbeAnswered { .. } => Self::ProbeAnswered,
                StreamEvent::TransportClosed => Self::Closed,
                StreamEvent::Fatal => Self::Fatal,
                StreamEvent::Stopped => Self::Stopped,
                // Says nothing, in any state (ADR-0002, point 2).
                StreamEvent::Other(_) => return None,
            },
            Event::Command { .. } | Event::Control { .. } | Event::Tick => return None,
        })
    }

    const fn rule(self) -> (usize, Full) {
        match self {
            Self::Start
            | Self::Select
            | Self::Retry
            | Self::Reauthorized
            | Self::Confirmed
            | Self::Presented
            | Self::ReconnectStream
            | Self::ReconnectControl
            | Self::Sender
            | Self::Revision
            | Self::Missing
            | Self::Periodic
            // The sender can come back by itself, so the last word counts.
            | Self::Closed => (1, Full::KeepNewest),
            Self::Area
            | Self::Dpi
            | Self::Records
            | Self::Versions
            | Self::Pipeline
            | Self::Report => (2, Full::KeepChange),
            Self::Stop
            | Self::InputLost
            | Self::Fatal
            | Self::Stopped => (1, Full::KeepFirst),
            // Not more than four probes are open (S1).
            Self::ProbeSent | Self::ProbeAnswered => (4, Full::KeepFirst),
            Self::Frame => (4, Full::DropFrame),
        }
    }
}

/// The session of an event. Records and versions belong to the process.
fn session_of(event: &Event) -> Option<u128> {
    match event {
        Event::Start { session_id, .. }
        | Event::User { session_id, .. }
        | Event::Ui { session_id, .. }
        | Event::Stream { session_id, .. }
        | Event::AttemptDue { session_id, .. }
        | Event::InputLost { session_id }
        | Event::Control { session_id, .. } => Some(*session_id),
        Event::TargetConfirmed(confirmation) => Some(confirmation.session_id),
        Event::Command { envelope, .. } => Some(envelope.session_id),
        Event::RecordsChanged(_) | Event::VersionsChanged(_) | Event::Tick => None,
    }
}

impl Shared {
    /// The event belongs to something that exists or is about to.
    fn is_current(&self, event: &Event) -> bool {
        match event {
            Event::Start { .. } => true,
            Event::Stream {
                session_id,
                stream_epoch,
                ..
            } => self.stream == Some((*session_id, *stream_epoch)),
            event => session_of(event).is_none_or(|session_id| {
                [self.live, self.starting, self.requested].contains(&Some(session_id))
            }),
        }
    }

    /// Every kind has a fixed number of places, so the memory has a limit.
    fn store(&mut self, event: Event) {
        if let Event::Start { session_id, .. } = event {
            self.requested = Some(session_id);
            // A start that nobody took is replaced, so its session never exists.
            let before = self.events.len();
            let mut events = std::mem::take(&mut self.events);
            events.retain(|event| !matches!(event, Event::Start { .. }) && self.is_current(event));
            self.events = events;
            self.count_replaced(before - self.events.len());
        }
        let Some(kind) = Kind::of(&event) else {
            return add(&mut self.counters.stale);
        };
        let (places, full) = kind.rule();
        let session = session_of(&event);
        let same = |other: &Event| Kind::of(other) == Some(kind) && session_of(other) == session;
        let own = self.events.iter().enumerate();
        let own = own.filter(|(_, other)| same(other)).map(|(index, _)| index);
        let own: Vec<usize> = own.collect();
        if own.len() < places {
            self.events.push(event);
            return;
        }
        self.count_replaced(1);
        match (full, &own[..]) {
            (Full::KeepNewest, [oldest, ..]) => {
                self.events.remove(*oldest);
            }
            (Full::KeepChange, [first, last]) => {
                // What the value was before it became the newest one.
                let (was, is) = (&self.events[*first], &self.events[*last]);
                let keeps_first = !is_fault(is) && (is_fault(was) || same_value(is, &event));
                self.events.remove(if keeps_first { *last } else { *first });
            }
            (Full::DropFrame, _) => self.drop_frame(),
            _ => return,
        }
        self.events.push(event);
        debug_assert!(self.events.len() <= MAX_WAITING);
    }

    /// Gives up the place of one frame. The newest frame decides what the user sees, and a
    /// frame between two others that show the same geometry says nothing. If each of them
    /// shows another geometry, the gap is reported, so that the picture counts as broken
    /// until a frame needs no other one.
    fn drop_frame(&mut self) {
        let frames = self.events.iter().enumerate().filter_map(|(index, event)| {
            let Event::Stream {
                event: StreamEvent::FramePresented(frame),
                ..
            } = event
            else {
                return None;
            };
            Some((index, *frame))
        });
        let frames: Vec<(usize, Frame)> = frames.collect();
        let geometry = |frame: &Frame| (frame.geometry_revision, frame.size, frame.crop);
        let needless = frames.windows(2).find(|pair| {
            geometry(&pair[0].1) == geometry(&pair[1].1)
                && (!pair[0].1.random_access || pair[1].1.random_access)
        });
        if let Some(pair) = needless {
            self.events.remove(pair[0].0);
            return;
        }
        let Some((index, _)) = frames.first().copied() else {
            return;
        };
        let Event::Stream {
            session_id,
            stream_epoch,
            ..
        } = self.events[index]
        else {
            return;
        };
        self.events[index] = Event::Stream {
            session_id,
            stream_epoch,
            event: StreamEvent::FramesMissing,
        };
        // One gap is enough, and the later one says more.
        let missing = |event: &Event| Kind::of(event) == Some(Kind::Missing);
        if let Some(earlier) = self.events[..index].iter().position(missing) {
            self.events.remove(earlier);
        } else {
            let later = self.events[index + 1..].iter().position(missing);
            if later.is_some() {
                self.events.remove(index);
            }
        }
    }

    fn count_replaced(&mut self, count: usize) {
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        self.counters.replaced = self.counters.replaced.saturating_add(count);
    }

    fn describe(&self, name: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(name)
            .field("events", &self.events.len())
            .field("commands", &self.commands.len())
            .field("counters", &self.counters)
            .finish_non_exhaustive()
    }
}

/// The event says that the picture cannot be trusted.
const fn is_fault(event: &Event) -> bool {
    let Event::Stream { event, .. } = event else {
        return false;
    };
    match event {
        StreamEvent::PipelineChanged(health) => !matches!(health, PipelineHealth::Healthy),
        StreamEvent::PipelineReported(report) => {
            matches!(report.decoder, PartState::Failed)
                || matches!(report.renderer, PartState::Failed)
                || report.queue_over_limit
        }
        _ => false,
    }
}

/// Both events of the same kind say the same.
fn same_value(a: &Event, b: &Event) -> bool {
    match (a, b) {
        // The times in a report differ, although nothing changed.
        (
            Event::Stream {
                event: StreamEvent::PipelineReported(_),
                ..
            },
            Event::Stream {
                event: StreamEvent::PipelineReported(_),
                ..
            },
        ) => is_fault(a) == is_fault(b),
        _ => a == b,
    }
}

fn add(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}
