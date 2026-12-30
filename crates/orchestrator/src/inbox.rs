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
//!   for it. The same holds for a pipeline that had a fault for a moment.
//! - **An end is final.** `UserStop`, a closed transport, a fatal error and a stopped
//!   receiver have places of their own. Only the same end again can take such a place.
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
#[cfg(feature = "test-fixtures")]
use crate::event::Subsystem;
use crate::event::{Event, StreamEvent, UiEvent, UserEvent};
use crate::liveness::{Frame, PartState, PipelineHealth};
use crate::queue::{discard_spare_memory, Rules, MAX_QUEUED, MAX_QUEUED_BYTES};

/// Sessions that can have events in the inbox at the same time: the one that runs, the one
/// that the reducer is about to start, and the one that waits to be started.
const SESSIONS: usize = 3;
/// Places for the events of one session, without its commands: `UserStop`, two chosen
/// targets, two other decisions of the user, the lost input, the confirmed target, the
/// confirmed recovery, the area and the scaling with one earlier value each, the picture that
/// was shown, and two reconnects.
const PER_SESSION: usize = 1 + 2 + 2 + 1 + 1 + 1 + 2 + 2 + 1 + 2;
/// Places for the events of the current stream, as in [`Kind::rule`]. Two senders, a
/// revision, two of each kind of pipeline report before and after each sender, one gap, one
/// periodic message, four frames, four probes, four answers and three kinds of end.
const PER_STREAM: usize = 2 + 1 + 3 * (2 + 2) + 1 + 1 + 4 + 4 + 4 + 3;
/// Largest number of events that wait, without the commands: also one start, and two
/// records and versions each.
pub(crate) const MAX_WAITING: usize = SESSIONS * PER_SESSION + PER_STREAM + 1 + 2 + 2;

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
    /// - [`ErrorKind::StaleSession`] for a command of a session that does not run. This is
    ///   its only result too.
    /// - [`ErrorKind::UnsupportedOperation`] for an event that only the actor may create:
    ///   [`Event::Control`], [`Event::ReceiverStarted`] and [`Event::Tick`].
    /// - [`ErrorKind::TransportLost`] if the actor is gone.
    ///
    /// An accepted command has its result later. The only exception: if its session and the
    /// one after it have both ended before the actor took it, nobody remembers its numbers,
    /// and it only counts as stale. It was never sent.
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
            Event::Control { .. } | Event::ReceiverStarted { .. } | Event::Tick => {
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
        // Before a session runs, its window knows no geometry and no epoch for a command.
        if shared.live != Some(waiting.envelope.session_id) {
            add(&mut shared.counters.stale);
            drop(shared);
            return (Err(Refusal::Rejected(ErrorKind::StaleSession)), None);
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
    Recovery,
    Area,
    Dpi,
    Presented,
    #[cfg(feature = "test-fixtures")]
    ReconnectStream,
    #[cfg(feature = "test-fixtures")]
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
    /// The newest one counts, and one that has the worst of all before it, back to the
    /// last connected sender.
    KeepWorst,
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
            Event::RecoveryConfirmed(_) => Self::Recovery,
            Event::Ui { event, .. } => match event {
                UiEvent::AreaChanged(_) => Self::Area,
                UiEvent::DpiChanged(_) => Self::Dpi,
                UiEvent::GeometryPresented { .. } => Self::Presented,
            },
            #[cfg(feature = "test-fixtures")]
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
            Event::Command { .. }
            | Event::Control { .. }
            | Event::ReceiverStarted { .. }
            | Event::Tick => return None,
        })
    }

    const fn rule(self) -> (usize, Full) {
        match self {
            Self::Start
            | Self::Retry
            | Self::Reauthorized
            | Self::Confirmed
            | Self::Recovery
            | Self::Presented
            | Self::Revision
            | Self::Missing
            | Self::Periodic
            // The end of the connection stays, at the time of the last report.
            | Self::Closed => (1, Full::KeepNewest),
            #[cfg(feature = "test-fixtures")]
            Self::ReconnectStream | Self::ReconnectControl => (1, Full::KeepNewest),
            Self::Select | Self::Area | Self::Dpi | Self::Records | Self::Versions => {
                (2, Full::KeepChange)
            }
            Self::Pipeline | Self::Report => (2, Full::KeepWorst),
            // The reducer takes the first sender. Another one counts only after the first
            // connection closed.
            Self::Sender => (2, Full::KeepFirst),
            Self::Stop
            | Self::InputLost
            | Self::Fatal
            | Self::Stopped => (1, Full::KeepFirst),
            // The reducer has not more than four probes open. A receiver with a schedule of
            // its own can have more after a stall. Then evidence is missing, which only
            // closes.
            Self::ProbeSent | Self::ProbeAnswered => (4, Full::KeepFirst),
            Self::Frame => (4, Full::DropFrame),
        }
    }
}

impl Shared {
    /// The session runs, or is about to.
    fn knows(&self, session_id: u128) -> bool {
        [self.live, self.starting, self.requested].contains(&Some(session_id))
    }

    /// The event belongs to something that exists or is about to.
    fn is_current(&self, event: &Event) -> bool {
        match event {
            Event::Start { .. } => true,
            Event::Stream {
                session_id,
                stream_epoch,
                ..
            } => self.stream == Some((*session_id, *stream_epoch)),
            event => event.session().is_none_or(|id| self.knows(id)),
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
        let session = event.session();
        let same = |other: &Event| Kind::of(other) == Some(kind) && other.session() == session;
        // The reducer ignores the pipeline until a sender is connected. So a fault that comes
        // later must not be added to a report from before.
        let begins = if full == Full::KeepWorst {
            let is_sender = |event: &Event| Kind::of(event) == Some(Kind::Sender);
            self.events.iter().rposition(is_sender).unwrap_or(0)
        } else {
            0
        };
        let own = self.events.iter().enumerate().skip(begins);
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
                let keeps_first = self.events[*last] == event;
                self.events.remove(if keeps_first { *last } else { *first });
            }
            (Full::KeepWorst, [first, last]) => {
                let last = self.events.remove(*last);
                add_faults(&mut self.events[*first], &last);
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

/// Whatever was wrong in `new` is wrong in `old` too. The reducer sees every fault that
/// was passed on the way, whatever its place is.
fn add_faults(old: &mut Event, new: &Event) {
    let (Event::Stream { event: old, .. }, Event::Stream { event: new, .. }) = (old, new) else {
        return;
    };
    match (old, new) {
        (StreamEvent::PipelineChanged(old), StreamEvent::PipelineChanged(new)) => {
            *old = match (*old, *new) {
                (PipelineHealth::Impaired, _) | (_, PipelineHealth::Impaired) => {
                    PipelineHealth::Impaired
                }
                (PipelineHealth::Unknown, _) | (_, PipelineHealth::Unknown) => {
                    PipelineHealth::Unknown
                }
                (PipelineHealth::Healthy, PipelineHealth::Healthy) => PipelineHealth::Healthy,
            };
        }
        (StreamEvent::PipelineReported(old), StreamEvent::PipelineReported(new)) => {
            old.decoder = worse_part(old.decoder, new.decoder);
            old.renderer = worse_part(old.renderer, new.renderer);
            old.queue_over_limit |= new.queue_over_limit;
            let earlier = |a: Option<u64>, b: Option<u64>| a.into_iter().chain(b).min();
            old.partial_since_us = earlier(old.partial_since_us, new.partial_since_us);
            old.undecoded_since_us = earlier(old.undecoded_since_us, new.undecoded_since_us);
            old.unpresented_since_us = earlier(old.unpresented_since_us, new.unpresented_since_us);
        }
        _ => {}
    }
}

const fn worse_part(a: PartState, b: PartState) -> PartState {
    match (a, b) {
        (PartState::Failed, _) | (_, PartState::Failed) => PartState::Failed,
        (PartState::Unknown, _) | (_, PartState::Unknown) => PartState::Unknown,
        (PartState::Working, PartState::Working) => PartState::Working,
    }
}

fn add(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::task::Wake;

    use mirrorbridge_contracts::{BackendKind, ControlCommand, ErrorKind};
    use mirrorbridge_coord::{Dpi, PhysicalRect, PixelSize};

    use super::*;
    use crate::liveness::{EvidenceSupport, PipelineReport};
    use crate::{
        ControlEvent, ControlTarget, Crop, RecoveryConfirmation, RecoveryQuestion,
        SenderAppearance, Statements, TargetConfirmation, Versions,
    };

    const SESSION: u128 = 7;
    const EPOCH: u64 = 3;

    #[derive(Default)]
    struct Count(AtomicU64);

    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn live() -> (InboxSender, Inbox) {
        let (sender, inbox) = inbox();
        inbox.set_live(Some(SESSION));
        inbox.expect_stream(SESSION, EPOCH);
        (sender, inbox)
    }

    fn take(inbox: &Inbox) -> Vec<Event> {
        let mut batch = Vec::new();
        inbox.take(&mut batch);
        batch
    }

    fn command(input_id: u64, command: ControlCommand) -> Event {
        Event::Command {
            stream_epoch: EPOCH,
            input_id,
            envelope: Box::new(CommandEnvelope {
                session_id: SESSION,
                control_epoch: 1,
                geometry_epoch: 1,
                capability_revision: 1,
                sequence: 0,
                gesture_id: None,
                created_us: 0,
                deadline_us: 1,
                command,
            }),
        }
    }

    fn text(length: usize) -> ControlCommand {
        ControlCommand::Text {
            text: "x".repeat(length),
        }
    }

    fn stream(event: StreamEvent) -> Event {
        Event::Stream {
            session_id: SESSION,
            stream_epoch: EPOCH,
            event,
        }
    }

    fn dpi(value: u32) -> Event {
        Event::Ui {
            session_id: SESSION,
            event: UiEvent::DpiChanged(Dpi::new(value).expect("a valid scaling")),
        }
    }

    fn health(health: PipelineHealth) -> Event {
        stream(StreamEvent::PipelineChanged(health))
    }

    fn frame(frame_id: u64, geometry_revision: u64, random_access: bool) -> Frame {
        let size = PixelSize {
            width_px: 10,
            height_px: 20,
        };
        Frame {
            frame_id,
            received_us: frame_id,
            geometry_revision,
            size,
            crop: Crop {
                left_px: 0,
                top_px: 0,
                size,
            },
            random_access,
        }
    }

    fn confirmed(session_id: u128, request_id: u64) -> Event {
        let question = RecoveryQuestion::for_test(request_id, session_id, (EPOCH, 1), None, None);
        let nothing = Statements::default();
        let answer = RecoveryConfirmation::new(question, nothing, nothing);
        Event::RecoveryConfirmed(Box::new(answer))
    }

    /// Every event that has a place, with a value that differs in every round.
    fn everything(session_id: u128, round: u64) -> Vec<Event> {
        let user = |event| Event::User { session_id, event };
        let ui = |event| Event::Ui { session_id, event };
        let due = |subsystem| Event::AttemptDue {
            session_id,
            subsystem,
            attempt_id: round,
        };
        let content = PhysicalRect::new(0.0, 0.0, 10.0 + round as f64, 10.0).expect("valid");
        let health = [PipelineHealth::Healthy, PipelineHealth::Impaired][round as usize % 2];
        let mut all = vec![
            user(UserEvent::Stop),
            user(UserEvent::SelectControl(ControlTarget {
                backend: BackendKind::Mock,
                device: None,
                allow_experimental: round.is_multiple_of(2),
            })),
            user(UserEvent::RetryControl),
            user(UserEvent::Reauthorized),
            Event::InputLost { session_id },
            Event::TargetConfirmed(TargetConfirmation {
                session_id,
                stream_epoch: EPOCH,
                control_epoch: round,
            }),
            confirmed(session_id, round),
            ui(UiEvent::AreaChanged(Some(content))),
            ui(UiEvent::DpiChanged(
                Dpi::new(96 + round as u32).expect("valid"),
            )),
            ui(UiEvent::GeometryPresented {
                stream_epoch: EPOCH,
                control_epoch: 1,
                geometry_epoch: round,
                geometry_revision: 1,
                frame_id: round,
            }),
            due(Subsystem::Stream),
            due(Subsystem::Control),
            Event::RecordsChanged(None),
            Event::VersionsChanged((round.is_multiple_of(2)).then_some(Versions {
                receiver: 1,
                backend: 1,
                ios_major: 1,
                model_class: 1,
            })),
        ];
        all.extend(
            [
                StreamEvent::SenderConnected {
                    support: EvidenceSupport::default(),
                    same_device: None,
                    appearance: SenderAppearance::default(),
                },
                StreamEvent::GeometryRevised { revision: round },
                StreamEvent::PipelineChanged(health),
                StreamEvent::PipelineReported(PipelineReport {
                    queue_over_limit: round.is_multiple_of(2),
                    ..PipelineReport::default()
                }),
                StreamEvent::FramesMissing,
                StreamEvent::PeriodicMessage { received_us: round },
                StreamEvent::FramePresented(frame(round, round, false)),
                StreamEvent::ProbeSent {
                    probe_id: round,
                    sent_us: round,
                },
                StreamEvent::ProbeAnswered { probe_id: round },
                StreamEvent::TransportClosed,
                StreamEvent::Fatal,
                StreamEvent::Stopped,
            ]
            .map(stream),
        );
        all
    }

    /// The largest number of waiting events. Session 1 runs, session 2 starts, and the last
    /// one waits for its start.
    pub(crate) fn crowded() -> (InboxSender, Inbox) {
        let (sender, inbox) = inbox();
        let start = |session_id| Event::Start {
            session_id,
            control: None,
            retry_seed: 0x4D42_0B35,
        };
        sender.send(start(2)).expect("room");
        assert_eq!(take(&inbox).len(), 1); // Session 2 is the one that starts.
        inbox.set_live(Some(1));
        sender.send(start(SESSION)).expect("room");
        inbox.expect_stream(SESSION, EPOCH);
        for round in 0..200 {
            for session in [1, 2, SESSION] {
                for event in everything(session, round) {
                    // Reports wait before, between and after the two senders.
                    let is_sender = Kind::of(&event) == Some(Kind::Sender);
                    if is_sender && (session != 1 || round < 2 || round % 2 == 1) {
                        continue;
                    }
                    sender.send(event).expect("room");
                }
            }
        }
        (sender, inbox)
    }

    /// The limit is reached and not only calculated.
    #[test]
    fn the_events_have_a_fixed_number_of_places() {
        let (sender, inbox) = crowded();
        let (events, commands, payload) = inbox.len();
        assert_eq!((commands, payload), (0, 0));
        assert_eq!(events, MAX_WAITING);
        assert_eq!(sender.counters().stale, 0);
        assert_eq!(take(&inbox).len(), events, "one batch takes all of it");
        assert_eq!(inbox.len(), (0, 0, 0));
    }

    #[test]
    fn commands_are_limited_in_number_and_size() {
        let (sender, inbox) = live();
        for id in 1..=64 {
            sender.send(command(id, text(1))).expect("room");
        }
        let refused = sender.send(command(65, text(1)));
        assert_eq!(refused, Err(Refusal::QueueFull));
        assert_eq!(inbox.len(), (0, 64, 64));
        for id in 1..=64 {
            let batch = take(&inbox);
            assert!(
                matches!(batch[..], [Event::Command { input_id, .. }] if input_id == id),
                "one command at a time, in order"
            );
        }
        for id in 101..=102 {
            sender.send(command(id, text(32 * 1024))).expect("room");
        }
        let refused = sender.send(command(103, text(1)));
        assert_eq!(refused, Err(Refusal::QueueFull), "64 KiB of text wait");
        take(&inbox);
        take(&inbox);
        let refused = sender.send(command(104, text(64 * 1024 + 1)));
        assert_eq!(refused, Err(Refusal::TooLarge));
        assert_eq!(sender.counters().refused, 3);
        assert_eq!(sender.counters().released, 0, "a text presses nothing");
    }

    /// Whatever pushes, an end stays.
    #[test]
    fn no_event_pushes_out_an_end() {
        let (sender, inbox) = live();
        for event in [StreamEvent::Fatal, StreamEvent::Stopped] {
            sender.send(stream(event)).expect("room");
        }
        let stop = Event::User {
            session_id: SESSION,
            event: UserEvent::Stop,
        };
        sender.send(stop.clone()).expect("room");
        for round in 0..100 {
            for event in everything(SESSION, round) {
                sender.send(event).expect("room");
            }
        }
        let batch = take(&inbox);
        for end in [
            stop,
            stream(StreamEvent::Fatal),
            stream(StreamEvent::Stopped),
        ] {
            assert_eq!(batch.iter().filter(|event| **event == end).count(), 1);
        }
    }

    #[test]
    fn a_value_that_came_back_still_shows_its_change() {
        let (sender, inbox) = live();
        for value in [120, 96, 144, 96, 96, 96] {
            sender.send(dpi(value)).expect("room");
        }
        assert_eq!(take(&inbox), [dpi(144), dpi(96)]);
        let states = [
            PipelineHealth::Healthy,
            PipelineHealth::Impaired,
            PipelineHealth::Healthy,
            PipelineHealth::Healthy,
        ];
        for state in states {
            sender.send(health(state)).expect("room");
        }
        let expected = [
            health(PipelineHealth::Impaired),
            health(PipelineHealth::Healthy),
        ];
        assert_eq!(take(&inbox), expected);
    }

    #[test]
    fn a_dropped_frame_with_another_geometry_leaves_a_gap() {
        let (sender, inbox) = live();
        let send = |frame| {
            sender
                .send(stream(StreamEvent::FramePresented(frame)))
                .expect("room");
        };
        (1..=20).for_each(|id| send(frame(id, 1, false)));
        let batch = take(&inbox);
        assert_eq!(batch.len(), 4);
        assert!(!batch.contains(&stream(StreamEvent::FramesMissing)));
        assert_eq!(
            batch.last(),
            Some(&stream(StreamEvent::FramePresented(frame(20, 1, false))))
        );
        // Now every frame shows another geometry, so each lost one matters.
        (1..=20).for_each(|id| send(frame(id, id, false)));
        let batch = take(&inbox);
        assert_eq!(batch[0], stream(StreamEvent::FramesMissing));
        assert_eq!(batch.len(), 5);
    }

    #[test]
    fn events_of_an_old_stream_or_session_do_not_wait() {
        let (sender, inbox) = live();
        sender.send(health(PipelineHealth::Healthy)).expect("room");
        inbox.expect_stream(SESSION, EPOCH + 1);
        assert_eq!(take(&inbox), [], "the old receiver does not count any more");
        sender.send(stream(StreamEvent::Fatal)).expect("ignored");
        let stop = Event::User {
            session_id: SESSION + 1,
            event: UserEvent::Stop,
        };
        sender.send(stop).expect("ignored");
        assert_eq!(take(&inbox), []);
        assert_eq!(sender.counters().stale, 3);
    }

    #[test]
    fn only_the_actor_creates_some_events() {
        let (sender, inbox) = live();
        let refused = Err(Refusal::Rejected(ErrorKind::UnsupportedOperation));
        assert_eq!(sender.send(Event::Tick), refused);
        let started = Event::ReceiverStarted {
            session_id: SESSION,
            stream_epoch: EPOCH,
            called_us: 1,
        };
        assert_eq!(sender.send(started), refused);
        for event in [
            ControlEvent::ConnectFailed {
                called_us: 1,
                failure: ErrorKind::DeviceLocked.into(),
            },
            ControlEvent::ConnectWithheld,
            ControlEvent::Disconnected,
        ] {
            let answer = Event::Control {
                session_id: SESSION,
                control_epoch: EPOCH,
                event,
            };
            assert_eq!(sender.send(answer), refused);
        }
        let other = StreamEvent::Other(crate::OtherTraffic::Audio);
        sender.send(stream(other)).expect("ignored");
        assert_eq!(take(&inbox), []);
        drop(inbox);
        let gone = Err(Refusal::Rejected(ErrorKind::TransportLost));
        assert_eq!(sender.send(dpi(96)), gone);
        assert_eq!(sender.send(command(1, text(1))), gone);
    }

    /// Four threads send while one receives. Whoever sees nothing sleeps, and a lost wakeup
    /// would let it sleep for ever. One schedule of an operating system is no proof, so the
    /// argument is the critical section in [`Inbox::poll`].
    #[test]
    fn no_wakeup_is_lost_between_threads() {
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        const EACH: u64 = 20_000;
        let (sender, inbox) = live();
        let refused = AtomicU64::new(0);
        let received = std::thread::scope(|scope| {
            for thread in 0..4 {
                let (sender, refused) = (sender.clone(), &refused);
                scope.spawn(move || {
                    for id in 0..EACH {
                        let result = match thread {
                            0 => sender.send(dpi(96 + u32::from(id % 2 == 0))),
                            _ => sender.send(command(id, text(1))),
                        };
                        if result == Err(Refusal::QueueFull) {
                            refused.fetch_add(1, Ordering::SeqCst);
                            std::thread::yield_now();
                        }
                    }
                });
            }
            drop(sender);
            let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
            let cx = Context::from_waker(&waker);
            let mut received = 0;
            loop {
                let readiness = inbox.poll(&cx);
                if readiness.events || readiness.commands {
                    let batch = take(&inbox);
                    assert!(batch.len() <= 3, "two values and one command");
                    let commands = batch.iter();
                    let commands = commands.filter(|e| matches!(e, Event::Command { .. }));
                    received += commands.count() as u64;
                } else if readiness.closed {
                    return received;
                } else {
                    std::thread::park();
                }
            }
        });
        assert_eq!(received + refused.load(Ordering::SeqCst), 3 * EACH);
    }

    /// Each event waits until the one before was taken, so every single wakeup counts.
    #[test]
    fn a_single_event_always_wakes_the_actor() {
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        const EVENTS: u32 = 20_000;
        let (sender, inbox) = live();
        let taken = AtomicU64::new(0);
        std::thread::scope(|scope| {
            let progress = &taken;
            scope.spawn(move || {
                for id in 0..EVENTS {
                    sender.send(dpi(96 + id % 2)).expect("room");
                    while progress.load(Ordering::SeqCst) <= u64::from(id) {
                        std::thread::yield_now();
                    }
                }
            });
            let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
            let cx = Context::from_waker(&waker);
            let mut lost = 0;
            loop {
                let readiness = inbox.poll(&cx);
                if readiness.events {
                    taken.fetch_add(take(&inbox).len() as u64, Ordering::SeqCst);
                } else if readiness.closed {
                    break;
                } else {
                    let start = std::time::Instant::now();
                    let limit = std::time::Duration::from_secs(2);
                    std::thread::park_timeout(limit);
                    // Nobody called, although something waits.
                    let slept = start.elapsed() >= limit;
                    lost += u32::from(slept && inbox.poll(&cx).events);
                    if lost > 0 {
                        // Lets the other thread end, so that the test can fail.
                        taken.store(u64::MAX / 2, Ordering::SeqCst);
                    }
                }
            }
            assert_eq!(lost, 0, "a wakeup is lost");
        });
    }

    /// The actor can take an event together with the one that used up its waker. Then nothing
    /// waits and no waker is registered, so the next look must register one before it looks.
    #[test]
    fn a_look_without_a_waker_loses_no_event() {
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        const ROUNDS: u64 = 20_000;
        let (sender, inbox) = live();
        let own = sender.clone();
        let done = AtomicU64::new(0);
        let is_lost = std::thread::scope(|scope| {
            let progress = &done;
            scope.spawn(move || {
                for round in 0..ROUNDS {
                    sender.send(dpi(96)).expect("room");
                    while progress.load(Ordering::SeqCst) <= round {
                        std::hint::spin_loop();
                    }
                }
            });
            let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
            let cx = Context::from_waker(&waker);
            for round in 0..ROUNDS {
                while !inbox.poll(&cx).events {
                    let start = std::time::Instant::now();
                    let limit = std::time::Duration::from_secs(2);
                    std::thread::park_timeout(limit);
                    // Nobody called, although something waits.
                    if start.elapsed() >= limit && inbox.poll(&cx).events {
                        // Lets the other thread end, so that the test can fail.
                        done.store(u64::MAX, Ordering::SeqCst);
                        return true;
                    }
                }
                own.send(dpi(97)).expect("room");
                std::thread::park_timeout(std::time::Duration::from_secs(2)); // That wakeup is used up too.
                take(&inbox);
                done.store(round + 1, Ordering::SeqCst);
            }
            false
        });
        assert!(!is_lost, "a wakeup is lost");
    }

    /// A waker may do anything, for example send again. It never runs under the mutex.
    #[test]
    fn a_waker_can_use_the_inbox() {
        struct Again(InboxSender);
        impl Wake for Again {
            fn wake(self: Arc<Self>) {
                self.0.send(dpi(200)).expect("room");
            }
        }
        let (sender, inbox) = live();
        let waker = Waker::from(Arc::new(Again(sender.clone())));
        let readiness = inbox.poll(&Context::from_waker(&waker));
        assert!(!readiness.events && !readiness.commands && !readiness.closed);
        drop(waker);
        sender.send(dpi(100)).expect("room");
        assert_eq!(take(&inbox), [dpi(100), dpi(200)]);
    }

    #[test]
    fn the_end_of_the_last_sender_wakes_the_actor() {
        let (sender, inbox) = live();
        let count = Arc::new(Count::default());
        let waker = Waker::from(Arc::clone(&count));
        let cx = Context::from_waker(&waker);
        let second = sender.clone();
        assert!(!inbox.poll(&cx).closed);
        drop(sender);
        assert_eq!(count.0.load(Ordering::SeqCst), 0, "one is left");
        assert!(!inbox.poll(&cx).closed);
        drop(second);
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert!(inbox.poll(&cx).closed);
    }

    #[test]
    fn the_description_has_no_contents() {
        let (sender, inbox) = live();
        let secret = ControlCommand::Text {
            text: "synthetic secret".into(),
        };
        sender.send(command(1, secret)).expect("room");
        let text = format!("{sender:?} {inbox:?}");
        assert!(text.contains("commands: 1"), "{text}");
        assert!(!text.contains("synthetic"), "{text}");
    }
}
