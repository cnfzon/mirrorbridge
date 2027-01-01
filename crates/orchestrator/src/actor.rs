//! The actor: the only owner of the state and of the backend.
//!
//! It is one future without a runtime, a thread or a lock of its own. Whoever drives it
//! provides a [`Clock`], a [`Timer`] and the [`Ports`].
//!
//! # One turn
//!
//! 1. The running call is polled. If it ended, its result belongs to this turn.
//! 2. The wakers are registered, and only then the actor looks for something to do. So
//!    whatever arrives later wakes it again.
//! 3. If there is something, everything is collected: all events of the inbox, one read of
//!    the backend's channel, and at most one new command. Then the call is polled again, so
//!    that a command that finished before one of these events is known to have finished.
//!    **This is the cutoff.** What arrives later belongs to the next turn.
//! 4. The clock is read, once and after the cutoff, so that no event is from the future.
//! 5. [`reduce_batch`] decides, once.
//! 6. The effects are performed. None of them blocks.
//!
//! # The backend
//!
//! At most one call runs. Its future borrows the backend within an inner scope of
//! [`Actor::run`]. Leaving that scope drops the future and keeps the backend, and the
//! compiler proves that no other call exists at that time.
//!
//! **Dropping a future is not a cancellation.** A command is recorded as `NotSent` only if
//! `execute` was never called, or if the backend says so. A command whose future was
//! dropped is `Unknown`, and nothing sends it again (KI-14).
//!
//! # What this does not guarantee
//!
//! A backend, a port or a driver that blocks the thread stops the actor. No future can
//! interrupt that. The desktop shell needs a watchdog for it (P5).
//!
//! The 2,000 ms of a stop count from the turn that takes the stop out of the inbox. The
//! inbox does not know the time.

use std::future::poll_fn;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use mirrorbridge_contracts::{
    Capabilities, Clock, CommandAck, CommandEnvelope, CommandIdentity, ControlError, Delivery,
    DeviceMetrics, ErrorKind, HealthReport, SessionLifecycle,
};
use mirrorbridge_control::{BackendEventReceiver, ControlBackend, EventSnapshot};

use crate::admission::Refusal;
use crate::effect::{Effect, Report};
use crate::event::{
    ControlEvent, ControlTarget, Event, Failure, StateReading, UserEvent, MAX_BATCH_EVENTS,
};
use crate::executor::{perform, Answer, Connection, Link, Places, Purpose, Running};
use crate::geometry::{GeometryReading, OrientationReading, ReadRefusal};
use crate::inbox::{Inbox, MAX_WAITING};
use crate::reducer::{next_deadline, reduce_batch, Transition};
use crate::state::State;

/// How often news may go before a command that the state has decided to send. So the actor
/// looks up to five times, and takes one more turn after each of the first four looks that
/// find something. If the fifth look finds something too, the command is `NotSent`, because
/// more turns could hold it back for ever.
///
/// Its deadline runs on all the time. Nothing sends the command again afterwards, neither
/// the actor nor the window. Only a new action of the user is a new command.
const MAX_LOOKS: u8 = 4;
/// Turns without a pause. After that, the actor wakes itself and lets others run.
const MAX_TURNS: u32 = 8;
/// Results that can wait for one turn. After a turn, a receiver was started late, a command in
/// its place can go back without a start, and the running call can be given up. If that closes the
/// link, the last report of its channel is a fourth one. Nothing new begins before the next turn
/// has taken all of them. Otherwise there are at most two: a call that ended, or one that nobody
/// can make any more, and that report.
const MAX_ANSWERS: usize = 4;
/// The most that one turn can collect: the inbox, one command, one read of the channel, the
/// results, the stop that follows the last sender, and the time. The rest up to the limit
/// of a batch is a reserve.
const MOST_EVENTS: usize = MAX_WAITING + 1 + 1 + MAX_ANSWERS + 1 + 1;
const _: () = assert!(MOST_EVENTS <= MAX_BATCH_EVENTS);

/// The one timer of the actor.
pub trait Timer {
    /// Wakes `waker` once the clock shows `at_us` or later, and at once if it already does.
    /// It replaces the time before. `None` means that no time matters. The actor calls it
    /// before every pause, also if the time is the same.
    ///
    /// A wakeup that comes too early or too often is harmless. One that never comes stops
    /// every time limit.
    fn set(&mut self, at_us: Option<u64>, waker: &Waker);
}

/// What the actor needs from the application. **No method may block**, and none may call
/// the actor back.
pub trait Ports {
    /// Creates the backend for a target. It is not connected yet.
    ///
    /// # Errors
    ///
    /// The reason why there is none. It counts as a failed connection attempt.
    fn backend(&mut self, target: &ControlTarget) -> Result<Box<dyn ControlBackend>, ErrorKind>;

    /// The device to connect to. Sensitive: it only reaches the backend.
    fn device_ref(&mut self, target: &ControlTarget) -> String;

    /// The orientations that are known at this moment. The backend has no method for them.
    fn orientations(&mut self) -> [Option<OrientationReading>; 2] {
        [None, None]
    }

    /// Performs an effect that needs no backend: the receiver, the window and the
    /// diagnostics. Its result comes back through the inbox.
    fn perform(&mut self, effect: Effect);

    /// The phone's clipboard, as the answer to a command. Sensitive.
    fn clipboard(&mut self, command: CommandIdentity, text: String) {
        drop((command, text));
    }

    /// The actor does not hand a dispatched command to the backend, because something changed
    /// in between. It is `NotSent`, and nothing sends it again: not the actor, and the window
    /// must not do it either.
    ///
    /// If the state takes a command back itself, with [`Effect::DropCommand`], it knows the
    /// cause, and nobody calls this.
    fn withheld(&mut self, command: CommandIdentity, refusal: Refusal) {
        let _ = (command, refusal);
    }

    /// The input of the next transition. The same inputs at the same times give the same
    /// transitions, so this is all that a replay needs. Sensitive: it contains commands.
    fn reducing(&mut self, events: &[Event], now_us: u64) {
        let _ = (events, now_us);
    }

    /// A turn is over. The state has the results of the commands and the snapshot for the
    /// window. The next turn replaces the results. Sensitive: the commands that wait
    /// contain text.
    fn transitioned(&mut self, state: &State, turn: &Turn) {
        let _ = (state, turn);
    }
}

/// Numbers about one turn, without any contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Turn {
    /// The time of the transition.
    pub now_us: u64,
    /// How long after the earliest deadline of the state the turn came. 0 if none was due.
    pub late_us: u64,
    /// Events that were ready together.
    pub events: usize,
    /// Effects of the transition.
    pub effects: usize,
}

/// Drives the state and one backend. Its documentation is [`run`](Self::run) and the record
/// of step S3.
pub struct Actor<C, T, P> {
    core: Core<C, T, P>,
}

impl<C: Clock, T: Timer, P: Ports> Actor<C, T, P> {
    /// An actor that goes on from `state`, with everything that the inbox receives.
    ///
    /// The numbers in a state belong to the process, so a second actor must begin with the
    /// state that the first one returned.
    pub fn new(state: State, inbox: Inbox, clock: C, timer: T, ports: P) -> Self {
        Self {
            core: Core {
                state,
                inbox,
                clock,
                timer,
                ports,
                events: None,
                seen_sequence: 0,
                places: Places::default(),
                current: None,
                check: None,
                link: None,
                may_hold_link: false,
                is_broken: false,
                answers: Vec::new(),
                batch: Vec::new(),
                turns: 0,
                looks: 0,
                longest: None,
                is_closed: false,
            },
        }
    }

    /// Runs until every [`InboxSender`](crate::InboxSender) is gone and the last session
    /// has ended. Returns the last state.
    ///
    /// Dropping this future drops the backend and the running call. A command that runs then
    /// is `Unknown`, and nobody records it. So end the session first.
    pub async fn run(self) -> State {
        let mut core = self.core;
        let mut backend: Option<(ControlTarget, Box<dyn ControlBackend>)> = None;
        loop {
            poll_fn(|cx| core.pause(cx)).await;
            let device = backend.as_ref().map(|(_, device)| device.as_ref());
            let Some(purpose) = core.next_call(device) else {
                if poll_fn(|cx| core.poll(cx, None)).await == Next::Over {
                    return core.state;
                }
                continue;
            };
            let mut device_ref = String::new();
            let mut look_us = None;
            if let Purpose::Connect { target, .. } = purpose {
                if backend.as_ref().is_none_or(|(old, _)| *old != target) {
                    // The old one is disconnected, so it goes before the new one comes.
                    drop(backend.take());
                    match core.ports.backend(&target) {
                        Ok(new) => backend = Some((target, new)),
                        Err(kind) => {
                            core.places.remove(purpose);
                            core.connect_failed(purpose, core.clock.now_us(), kind.into());
                            continue;
                        }
                    }
                }
                device_ref = core.ports.device_ref(&target);
                look_us = core.last_look(purpose);
                if look_us.is_none() {
                    continue;
                }
            }
            let Some((_, device)) = &mut backend else {
                core.answer_without_backend(purpose);
                continue;
            };
            let command = core.begin(purpose, look_us);
            {
                let call = pin!(perform(device.as_mut(), purpose, command, device_ref));
                let mut call: Running<'_> = call;
                poll_fn(|cx| core.poll(cx, Some(&mut call))).await;
            } // Here the future ends. The backend is free again.
            if core.end() {
                backend = None;
            }
        }
    }
}

/// Rounded up, because a limit must never become shorter. `None` if the number is too large, so
/// that nobody takes another one for it.
fn in_microseconds(longest: Duration) -> Option<u64> {
    u64::try_from(longest.as_nanos().div_ceil(1_000)).ok()
}

/// Why [`Core::poll`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Look for the next call.
    Call,
    /// Everything is over.
    Over,
}

/// The call that runs.
#[derive(Debug, Clone, Copy)]
struct Current {
    purpose: Purpose,
    /// The backend was called, or can have been.
    is_started: bool,
    /// When it began and when it has to end. Neither is known of a command. A connection began
    /// at this time at the latest, and every other call at the earliest.
    began_us: u64,
    until_us: u64,
    /// How long the command can still act after its result became unknown, if the backend
    /// declared it.
    longest_us: Option<u64>,
    /// The state gave up on the command.
    is_dropped: bool,
}

/// A health check that has ended, while its metrics are read.
struct Check {
    began_us: u64,
    /// Boxed, because the abilities are large.
    found: Box<(HealthReport, Capabilities)>,
}

struct Core<C, T, P> {
    state: State,
    inbox: Inbox,
    clock: C,
    timer: T,
    ports: P,

    /// The channel of the backend, with the connection that it belongs to.
    events: Option<(Link, BackendEventReceiver)>,
    seen_sequence: u64,

    places: Places,
    current: Option<Current>,
    /// The first part of a check whose metrics are still to come.
    check: Option<Check>,
    /// The connection that is open.
    link: Option<Link>,
    /// The backend was called to connect, and nobody has closed that since.
    may_hold_link: bool,
    /// The backend did not close its link: it returned an error, or nothing in time. Nobody knows
    /// what it still holds, so its object goes as soon as the call is gone, and the next
    /// connection gets a new one. That is no proof that the phone released anything (ADR-0030).
    is_broken: bool,

    /// Results of calls that the state does not know yet. They come before anything new
    /// starts.
    answers: Vec<Event>,
    /// Only to use its memory again.
    batch: Vec<Event>,
    turns: u32,
    /// How often the actor looked for news since it decided to send the command.
    looks: u8,
    /// The last command about which the backend was asked, and how long it can act.
    longest: Option<(CommandIdentity, Option<u64>)>,
    /// Nobody can send any more.
    is_closed: bool,
}

impl<C: Clock, T: Timer, P: Ports> Core<C, T, P> {
    // --- Turns --------------------------------------------------------------

    /// Pending once after [`MAX_TURNS`] turns. The actor wakes itself, so it goes on as soon
    /// as the others had their time.
    ///
    /// [`Actor::run`] asks this before it looks for the next call too. So a call never begins
    /// without a turn left, and no pause lies between the last look at a command and the
    /// call of the backend.
    fn pause(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.turns < MAX_TURNS {
            return Poll::Ready(());
        }
        self.turns = 0;
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    /// Takes turns until the running call ends or has to end, or without a call after one
    /// turn. Pending only after every waker is registered, or for a [`pause`](Self::pause).
    fn poll(&mut self, cx: &mut Context<'_>, mut call: Option<&mut Running<'_>>) -> Poll<Next> {
        loop {
            if self.pause(cx).is_pending() {
                return Poll::Pending;
            }
            let mut has_ended = self.poll_call(cx, &mut call);
            if !self.is_ready(cx) {
                if call.is_none() && self.is_over() {
                    return Poll::Ready(Next::Over);
                }
                // An end without an answer still makes room for the next call. And a call
                // that has to make room began only now.
                if call.is_some() && (has_ended || self.gives_up()) {
                    return Poll::Ready(Next::Call);
                }
                self.turns = 0;
                return Poll::Pending;
            }
            let batch = self.collect();
            // The completion counts first (ADR-0004, point 3), so nothing that was
            // collected can be older than this look.
            has_ended |= self.poll_call(cx, &mut call);
            self.turn(batch);
            self.turns += 1;
            if call.is_none() || has_ended || self.gives_up() {
                return Poll::Ready(Next::Call);
            }
        }
    }

    /// Returns whether the call ended now. It is never polled after its end.
    fn poll_call(&mut self, cx: &mut Context<'_>, call: &mut Option<&mut Running<'_>>) -> bool {
        let (Some(call), Some(current)) = (call, &mut self.current) else {
            return false;
        };
        let is_first = !std::mem::replace(&mut current.is_started, true);
        let answer = call.as_mut().poll(cx);
        if is_first && matches!(current.purpose, Purpose::Connect { .. }) {
            // The state counts 30 s and 60 s from here. The backend was called before this look
            // at the clock, so neither is ever too short.
            current.began_us = self.clock.now_us();
        }
        let Poll::Ready(answer) = answer else {
            return false;
        };
        let current = *current;
        self.current = None;
        self.answered(&current, answer);
        true
    }

    /// Registers every waker and looks for something to do, in this order. Sets the timer if
    /// there is nothing.
    fn is_ready(&mut self, cx: &mut Context<'_>) -> bool {
        let inbox = self.inbox.poll(cx);
        self.is_closed = inbox.closed;
        let mut is_ready = inbox.events || inbox.commands || !self.answers.is_empty();
        is_ready |= self.must_stop();
        if let Some((_, events)) = &mut self.events {
            is_ready |= events.poll_changed(cx).is_ready();
        }
        let limit = self.current.map(|current| current.until_us);
        let next = next_deadline(&self.state).into_iter().chain(limit).min();
        let next = next.filter(|at_us| *at_us != u64::MAX);
        if is_ready || next.is_some_and(|at_us| at_us <= self.clock.now_us()) {
            return true;
        }
        self.timer.set(next, cx.waker());
        false
    }

    /// Nobody is left who could end the session.
    fn must_stop(&self) -> bool {
        let running = |view: &mirrorbridge_contracts::SessionSnapshot| {
            view.lifecycle == SessionLifecycle::Running
        };
        self.is_closed && self.state.snapshot().as_ref().is_some_and(running)
    }

    fn is_over(&self) -> bool {
        self.is_closed && self.state.live_session().is_none() && self.places.is_empty()
    }

    /// The cutoff: takes everything but the result of the call.
    fn collect(&mut self) -> Vec<Event> {
        let mut batch = std::mem::take(&mut self.batch);
        self.inbox.take(&mut batch);
        self.read_channel(&mut batch);
        batch
    }

    fn turn(&mut self, mut batch: Vec<Event>) {
        debug_assert!(self.answers.len() <= MAX_ANSWERS);
        batch.append(&mut self.answers);
        if self.must_stop() {
            batch.extend(self.state.live_session().map(|session_id| Event::User {
                session_id,
                event: UserEvent::Stop,
            }));
        }
        let now_us = self.clock.now_us();
        let due_us = next_deadline(&self.state);
        if due_us.is_some_and(|at_us| at_us <= now_us) && !batch.is_empty() {
            // Events of something that is gone do not even count as time. Without this, a
            // sender that never pauses could hold back every deadline with them.
            batch.push(Event::Tick);
        }
        let events = batch.len();
        debug_assert!(events <= MOST_EVENTS);
        self.ports.reducing(&batch, now_us);
        let old_session = self.state.live_session();
        let Transition { next, effects } = reduce_batch(&self.state, batch.drain(..), now_us);
        self.batch = batch;
        self.state = next;
        let session = self.state.live_session();
        if session != old_session {
            self.inbox.set_live(session);
        }
        // A lost link cannot release anything, so nobody is asked to.
        let (state, link) = (&self.state, &mut self.link);
        link.take_if(|(session_id, epoch)| !state.has_link(*session_id, *epoch));
        // Moved out before anybody else sees the state.
        let mut command = self.state.take_outgoing();
        let turn = Turn {
            now_us,
            late_us: due_us.map_or(0, |at_us| now_us.saturating_sub(at_us)),
            events,
            effects: effects.len(),
        };
        self.ports.transitioned(&self.state, &turn);
        for effect in effects {
            self.perform(effect, &mut command);
        }
        self.take_back(now_us);
        if command.is_some() {
            // Without its effect, nobody may send it.
            self.ports.perform(Effect::Report(Report::InternalDefect));
        }
    }

    /// Input closed before the command started. It must not wait for the release and then
    /// start into input that has opened again.
    fn take_back(&mut self, now_us: u64) {
        let Some(command) = self.places.command() else {
            return;
        };
        if let Err(refusal) = self.state.may_start(command, now_us) {
            self.withhold(command.identity(), refusal);
        }
    }

    /// Nobody called the backend for this command, and nobody will.
    fn withhold(&mut self, identity: CommandIdentity, refusal: Refusal) {
        self.places.take_command(identity);
        self.ports.withheld(identity, refusal);
        self.never_called(identity);
    }

    fn read_channel(&mut self, batch: &mut Vec<Event>) {
        let Some((link, events)) = &mut self.events else {
            return;
        };
        let snapshot = events.read();
        let is_news = snapshot.last_sequence != self.seen_sequence
            || snapshot.stale.new_events > 0
            || snapshot.closed;
        self.seen_sequence = snapshot.last_sequence;
        let is_closed = snapshot.closed;
        if is_news {
            batch.push(observed(*link, snapshot));
        }
        if is_closed {
            // It would be ready for ever.
            self.events = None;
        }
    }

    // --- Effects ------------------------------------------------------------

    fn perform(&mut self, effect: Effect, command: &mut Option<Box<CommandEnvelope>>) {
        match effect {
            Effect::DropCommand(identity) => self.drop_command(identity),
            Effect::Release {
                session_id,
                control_epoch,
                cleanup_id,
                attempt,
            } => self.places.put(Purpose::Release {
                link: (session_id, control_epoch),
                cleanup_id,
                attempt,
            }),
            Effect::Disconnect {
                session_id,
                control_epoch,
            } => self.places.put(Purpose::Disconnect {
                link: (session_id, control_epoch),
            }),
            Effect::Connect {
                session_id,
                control_epoch,
                target,
            } => self.places.put(Purpose::Connect {
                link: (session_id, control_epoch),
                target,
            }),
            Effect::ReadState {
                session_id,
                control_epoch,
                request_id,
            } => self.places.put(Purpose::ReadState {
                link: (session_id, control_epoch),
                request_id,
            }),
            Effect::ReadGeometry {
                session_id,
                control_epoch,
                request_id,
            } => self.places.put(Purpose::ReadGeometry {
                link: (session_id, control_epoch),
                request_id,
            }),
            Effect::Dispatch(identity) => {
                let is_busy = self
                    .current
                    .is_some_and(|current| matches!(current.purpose, Purpose::Execute(_)));
                match command.take_if(|envelope| envelope.identity() == identity) {
                    Some(envelope) if !is_busy && self.places.command().is_none() => {
                        self.looks = 0;
                        self.places.put_command(envelope);
                    }
                    _ => {
                        self.ports.perform(Effect::Report(Report::InternalDefect));
                        self.never_called(identity);
                    }
                }
            }
            Effect::StopReceiver { .. } => {
                self.places.stop();
                self.ports.perform(effect);
            }
            Effect::StartReceiver {
                session_id,
                stream_epoch,
            } => {
                // Before the receiver exists, or its first event would be refused.
                self.inbox.expect_stream(session_id, stream_epoch);
                self.ports.perform(effect);
                self.receiver_started(session_id, stream_epoch);
            }
            Effect::RebuildDecoder { .. }
            | Effect::RebuildRenderer { .. }
            | Effect::SendProbe { .. }
            | Effect::PresentGeometry(_)
            | Effect::WithdrawRecovery { .. }
            | Effect::AskRecovery(_)
            | Effect::Report(_) => self.ports.perform(effect),
        }
    }

    /// The thread may have slept since the state decided, and the limit of automatic starts is
    /// about this moment (CR-52). If no time has passed, the state knows it already.
    fn receiver_started(&mut self, session_id: u128, stream_epoch: u64) {
        let called_us = self.clock.now_us();
        if called_us <= self.state.now_us() {
            return;
        }
        // Only the newest receiver exists.
        let is_other = |event: &Event| !matches!(event, Event::ReceiverStarted { .. });
        self.answers.retain(is_other);
        self.answers.push(Event::ReceiverStarted {
            session_id,
            stream_epoch,
            called_us,
        });
    }

    fn drop_command(&mut self, identity: CommandIdentity) {
        if self.places.take_command(identity).is_some() {
            return self.never_called(identity);
        }
        match &mut self.current {
            Some(current) if current.purpose == Purpose::Execute(identity) => {
                current.is_dropped = true;
            }
            _ => self.ports.perform(Effect::Report(Report::InternalDefect)),
        }
    }

    // --- Calls --------------------------------------------------------------

    /// The call to make now. `None` if the state has to hear something first, or if there is
    /// nothing to do.
    fn next_call(&mut self, backend: Option<&dyn ControlBackend>) -> Option<Purpose> {
        if !self.answers.is_empty() {
            return None;
        }
        // A check that has not begun can only bring news that nobody waits for any more.
        if let Some(
            purpose @ (Purpose::ReadState { link, request_id }
            | Purpose::ReadMetrics { link, request_id }),
        ) = self.places.first()
        {
            if !self.state.awaits_check(link.0, link.1, request_id) {
                self.places.remove(purpose);
            }
        }
        // Neither does a read of the barrier once only the user can go on.
        if let Some(purpose @ Purpose::ReadGeometry { .. }) = self.places.first() {
            if self.state.control_needs_user() {
                self.places.remove(purpose);
            }
        }
        let purpose = self.places.first()?;
        match purpose {
            Purpose::Release { link, .. } if self.link != Some(link) => {
                // Never silent: the state decides what becomes of the obligation.
                self.places.remove(purpose);
                self.release_failed(purpose, ErrorKind::TransportLost);
                None
            }
            Purpose::ReadState { link, .. }
            | Purpose::ReadMetrics { link, .. }
            | Purpose::ReadGeometry { link, .. }
                if self.link != Some(link) =>
            {
                self.places.remove(purpose);
                self.read_failed(purpose, ErrorKind::TransportLost);
                None
            }
            // The backend was never called for this link: the user gave the connection up first,
            // or `Ports::backend` said that it ran out of time.
            Purpose::Disconnect { .. } if !self.may_hold_link => {
                self.places.remove(purpose);
                self.disconnected(purpose);
                None
            }
            Purpose::Execute(identity) => {
                // The backend is asked only about a command that can start right now. Nothing
                // else waits for its answer: no stop, no lock, and no release after a command
                // that came too late.
                if !self.has_asked(identity) {
                    if !self.may_start(identity) {
                        return None;
                    }
                    self.ask_limit(identity, backend);
                }
                self.may_start(identity).then_some(purpose)
            }
            _ => Some(purpose),
        }
    }

    /// Asks the backend how long the command can act after its result became unknown. The answer
    /// belongs to this command and this moment, so nobody asks twice, later or somebody else
    /// (ADR-0013).
    ///
    /// This runs code of the backend, and nobody knows how long that takes. So it comes before
    /// the last look, which then sees everything that happened in the meantime (CR-55). It is no
    /// call of `execute`: a command that goes no further is `NotSent`.
    fn ask_limit(&mut self, identity: CommandIdentity, backend: Option<&dyn ControlBackend>) {
        if let (Some(command), Some(backend)) = (self.places.command(), backend) {
            let longest = backend.longest_operation(&command.command);
            self.longest = Some((identity, longest.and_then(in_microseconds)));
        }
    }

    fn has_asked(&self, identity: CommandIdentity) -> bool {
        self.longest.is_some_and(|(asked, _)| asked == identity)
    }

    /// Looks whether the command may start at this moment, and takes it back if it may not. The
    /// last look before `execute` is the one that counts. After it, a command can no longer be
    /// `NotSent` without the word of the backend.
    fn may_start(&mut self, identity: CommandIdentity) -> bool {
        // A lock or a stop that is already here comes first.
        let has_news = self.has_news();
        if has_news && self.looks < MAX_LOOKS {
            self.looks += 1;
            return false;
        }
        // Between this look and the call, nothing reads the clock, and no code of a port or of
        // the backend runs. So this is also the last proof that the evidence is recent. What the
        // scheduler does in between is beyond any check of this process (KI-43).
        let now_us = self.clock.now_us();
        let lost = Refusal::Rejected(ErrorKind::TransportLost);
        let checked = match self.places.command() {
            _ if has_news => Err(Refusal::Unsettled),
            _ if self.link != Some((identity.session_id, identity.control_epoch)) => Err(lost),
            Some(command) => self.state.may_start(command, now_us),
            None => Err(lost),
        };
        if let Err(refusal) = checked {
            self.withhold(identity, refusal);
        }
        checked.is_ok()
    }

    /// Whether anything but another command waits. The real wakers are registered again
    /// before the actor sleeps.
    fn has_news(&mut self) -> bool {
        let mut cx = Context::from_waker(Waker::noop());
        let channel = self.events.as_mut();
        let channel = channel.is_some_and(|(_, events)| events.poll_changed(&mut cx).is_ready());
        let inbox = self.inbox.poll(&cx);
        self.is_closed = inbox.closed;
        inbox.events || channel || self.must_stop()
    }

    /// The last look at the clock before `connect`. Returns its time, or `None` if the state does
    /// not want the call any more: an automatic start must not begin at the end of the five
    /// minutes or later (ADR-0024, rule 5). Then the state hears that nobody made the call.
    ///
    /// It comes after everything that the application does for the call, and nothing reads the
    /// clock between the two. If the thread sleeps there, the call comes late, and no check of
    /// this process can prevent that (KI-40).
    fn last_look(&mut self, purpose: Purpose) -> Option<u64> {
        let now_us = self.clock.now_us();
        if self.state.may_connect(now_us) {
            return Some(now_us);
        }
        self.places.remove(purpose);
        if let Purpose::Connect { link, .. } = purpose {
            let event = ControlEvent::ConnectWithheld;
            self.answers.push(control(link, event));
        }
        None
    }

    /// The call begins. Returns its command. `look_us` is the time of the last look at the clock,
    /// if there was one for this call.
    fn begin(&mut self, purpose: Purpose, look_us: Option<u64>) -> Option<Box<CommandEnvelope>> {
        let command = match purpose {
            Purpose::Execute(identity) => self.places.take_command(identity),
            _ => {
                self.places.remove(purpose);
                None
            }
        };
        if !purpose.is_read() {
            self.places.restart_check();
        }
        match purpose {
            Purpose::Connect { .. } => {
                self.events = None; // ADR-0004, point 6.
                self.may_hold_link = true;
            }
            Purpose::Disconnect { .. } => self.link = None,
            _ => {}
        }
        // Both parts of a check share one limit, so the second one began with the first.
        let is_second = matches!(purpose, Purpose::ReadMetrics { .. });
        self.check.take_if(|_| !is_second);
        let (began_us, until_us) = match purpose.limit_us() {
            Some(limit_us) => {
                let check = self.check.as_ref();
                let known_us = check.map(|check| check.began_us).or(look_us);
                let began_us = known_us.unwrap_or_else(|| self.clock.now_us());
                (began_us, began_us.saturating_add(limit_us))
            }
            // The state limits a command. Nothing comes between the last look and its call, not
            // even another look at the clock.
            None => (0, u64::MAX),
        };
        let longest = self.longest;
        let longest = longest.filter(|(asked, _)| Purpose::Execute(*asked) == purpose);
        self.current = Some(Current {
            purpose,
            is_started: false,
            began_us,
            until_us,
            longest_us: longest.and_then(|(_, longest_us)| longest_us),
            is_dropped: false,
        });
        command
    }

    /// Whether the running call has to end now, and what the state hears about it.
    fn gives_up(&mut self) -> bool {
        let Some(current) = self.current else {
            return true;
        };
        let purpose = current.purpose;
        if let Purpose::Execute(identity) = purpose {
            if current.is_dropped {
                let delivery = if current.is_started {
                    Delivery::Unknown
                } else {
                    Delivery::NotSent
                };
                self.ended(identity, delivery, None, current.longest_us);
            }
            return current.is_dropped;
        }
        let is_over = self.clock.now_us() >= current.until_us;
        // On a link that is gone, a release or a read can do nothing any more.
        let is_useless = match purpose {
            Purpose::Release { link, .. }
            | Purpose::ReadState { link, .. }
            | Purpose::ReadGeometry { link, .. } => !self.state.has_link(link.0, link.1),
            Purpose::ReadMetrics { link, request_id } => {
                !self.state.awaits_check(link.0, link.1, request_id)
            }
            _ => false,
        };
        if !is_over && !is_useless && !self.places.preempts(purpose) {
            return false;
        }
        match purpose {
            Purpose::Release { .. } => {
                let kind = if is_over {
                    ErrorKind::Timeout
                } else {
                    ErrorKind::Cancelled
                };
                self.release_failed(purpose, kind);
            }
            Purpose::Disconnect { .. } => {
                self.disconnected(purpose);
                self.is_broken = true;
            }
            // The backend may hold half a link. The state closes it after a timeout, and whatever
            // else ends the attempt comes with a disconnect.
            Purpose::Connect { .. } => {
                if is_over {
                    self.connect_failed(purpose, current.began_us, ErrorKind::Timeout.into());
                }
            }
            // The health check was in time. Only the metrics are missing (ADR-0017).
            Purpose::ReadMetrics { link, request_id } if is_over => {
                self.checked(link, request_id, None, false);
            }
            Purpose::ReadState { .. } | Purpose::ReadGeometry { .. } if is_over => {
                self.read_failed(purpose, ErrorKind::Timeout);
            }
            // It changes nothing on the phone, so it can begin again.
            Purpose::ReadState { link, .. }
            | Purpose::ReadMetrics { link, .. }
            | Purpose::ReadGeometry { link, .. } => {
                if !is_useless && self.places.keeps(link) {
                    self.places.put_back(purpose);
                }
            }
            Purpose::Execute(_) => {}
        }
        true
    }

    /// The future of the call is gone. Returns whether the backend has to go too.
    fn end(&mut self) -> bool {
        self.current = None;
        std::mem::take(&mut self.is_broken)
    }

    /// The call returned by itself.
    fn answered(&mut self, call: &Current, answer: Answer) {
        let (purpose, began_us) = (call.purpose, call.began_us);
        match (purpose, answer) {
            (Purpose::Release { .. }, Answer::Released(result)) => {
                self.released(purpose, began_us, result);
            }
            (Purpose::Disconnect { .. }, Answer::Disconnected(result)) => {
                self.is_broken = result.is_err();
                self.disconnected(purpose);
            }
            (Purpose::Connect { link, .. }, Answer::Connected(Ok(connection))) => {
                let Connection {
                    capabilities,
                    events,
                    isolation,
                } = connection;
                self.link = Some(link);
                self.seen_sequence = 0;
                let reports_events = events.is_some();
                self.events = events.map(|events| (link, events));
                self.answers.push(control(
                    link,
                    ControlEvent::Connected {
                        capabilities,
                        reports_events,
                        isolation,
                        called_us: began_us,
                    },
                ));
            }
            (Purpose::Connect { .. }, Answer::Connected(Err(failure))) => {
                self.connect_failed(purpose, began_us, failure);
            }
            (Purpose::Execute(identity), Answer::Executed(result)) => {
                self.executed(identity, result, call.longest_us);
            }
            (Purpose::ReadState { link, request_id }, Answer::Health(Ok(found))) => {
                let (health, capability_revision) = (found.0, found.1.capability_revision);
                let needs_metrics = found.1.coordinate_mode.accepts_absolute();
                self.check = Some(Check { began_us, found });
                if !needs_metrics {
                    return self.checked(link, request_id, None, false);
                }
                self.places.go_on(link, request_id);
                let event = ControlEvent::HealthChecked {
                    request_id,
                    began_us,
                    health,
                    capability_revision,
                };
                self.answers.push(control(link, event));
            }
            (Purpose::ReadState { .. }, Answer::Health(Err(failure))) => {
                self.check_failed(purpose, began_us, failure);
            }
            (Purpose::ReadMetrics { link, request_id }, Answer::Metrics(result)) => match result {
                // The connection works, and the phone was locked after the health part.
                Err(Failure {
                    kind: ErrorKind::DeviceLocked,
                    ..
                }) => {
                    if let Some(check) = &mut self.check {
                        check.found.0.device_locked = Some(true);
                    }
                    self.checked(link, request_id, None, false);
                }
                Err(failure) if is_about_the_phone(failure.kind) => {
                    self.check_failed(purpose, began_us, failure);
                }
                // Everything else is about the metrics alone (ADR-0005, point 7).
                other => {
                    let is_late = self.clock.now_us() > call.until_us;
                    self.checked(link, request_id, other.ok().flatten(), is_late);
                }
            },
            (Purpose::ReadGeometry { link, request_id }, Answer::Metrics(metrics)) => {
                let refusal = metrics.err();
                let refusal = refusal.filter(|failure| is_about_the_phone(failure.kind));
                let refusal = refusal.map(|failure| ReadRefusal { failure, began_us });
                let reading = GeometryReading {
                    metrics: metrics.ok().flatten(),
                    orientations: self.ports.orientations(),
                    refusal,
                    is_late: self.clock.now_us() > call.until_us,
                };
                let event = ControlEvent::GeometryRead {
                    request_id,
                    reading,
                };
                self.answers.push(control(link, event));
            }
            // `perform` gives every purpose its own answer.
            _ => self.ports.perform(Effect::Report(Report::InternalDefect)),
        }
    }

    fn executed(
        &mut self,
        identity: CommandIdentity,
        result: Result<CommandAck, ControlError>,
        longest_us: Option<u64>,
    ) {
        let (delivery, error) = match result {
            Ok(ack)
                if (ack.control_epoch, ack.sequence)
                    == (identity.control_epoch, identity.sequence) =>
            {
                if let Some(text) = ack.clipboard_text {
                    self.ports.clipboard(identity, text);
                }
                (ack.delivery, None)
            }
            // Something ended, but nobody knows whether it was this command.
            Ok(_) => {
                self.ports.perform(Effect::Report(Report::InternalDefect));
                (Delivery::Unknown, None)
            }
            // The state decides what the kind means for the connection, in the same turn and
            // before the next command (CR-16).
            Err(error) => (error.delivery, Some(Failure::from(&error))),
        };
        self.ended(identity, delivery, error, longest_us);
    }

    fn answer_without_backend(&mut self, purpose: Purpose) {
        match purpose {
            Purpose::Release { .. } => {
                self.places.remove(purpose);
                self.release_failed(purpose, ErrorKind::TransportLost);
            }
            Purpose::Disconnect { .. } => {
                self.places.remove(purpose);
                self.disconnected(purpose);
            }
            Purpose::Connect { .. } => {
                self.places.remove(purpose);
                self.connect_failed(purpose, self.clock.now_us(), ErrorKind::Internal.into());
            }
            Purpose::Execute(identity) => {
                self.places.take_command(identity);
                self.never_called(identity);
            }
            Purpose::ReadState { .. }
            | Purpose::ReadMetrics { .. }
            | Purpose::ReadGeometry { .. } => {
                self.places.remove(purpose);
                self.read_failed(purpose, ErrorKind::TransportLost);
            }
        }
    }

    // --- What the state hears -----------------------------------------------

    /// Nobody has called the backend for this command.
    fn never_called(&mut self, identity: CommandIdentity) {
        self.ended(identity, Delivery::NotSent, None, None);
    }

    fn ended(
        &mut self,
        identity: CommandIdentity,
        delivery: Delivery,
        error: Option<Failure>,
        longest_us: Option<u64>,
    ) {
        let link = (identity.session_id, identity.control_epoch);
        let event = ControlEvent::CommandFinished {
            sequence: identity.sequence,
            delivery,
            error,
            longest_us,
        };
        self.answers.push(control(link, event));
    }

    /// When the running call began. Now, if the backend was not even called.
    fn began_us(&self) -> u64 {
        let current = self.current.as_ref();
        current.map_or_else(|| self.clock.now_us(), |current| current.began_us)
    }

    /// The backend gave no answer.
    fn release_failed(&mut self, purpose: Purpose, kind: ErrorKind) {
        self.released(purpose, self.began_us(), Err(kind.into()));
    }

    fn released(&mut self, purpose: Purpose, began_us: u64, result: Result<(), Failure>) {
        if let Purpose::Release {
            link,
            cleanup_id,
            attempt,
        } = purpose
        {
            let event = ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us,
                result,
            };
            self.answers.push(control(link, event));
        }
    }

    fn disconnected(&mut self, purpose: Purpose) {
        self.link = None;
        self.may_hold_link = false;
        // Nobody has read what the backend reported in the last moment of the call. The next
        // connection sees the same phone, so a turn counts for it too.
        if let Some((link, mut events)) = self.events.take() {
            let snapshot = events.read();
            if snapshot.last_sequence != self.seen_sequence {
                self.answers.push(observed(link, snapshot));
            }
        }
        if let Purpose::Disconnect { link } = purpose {
            self.answers.push(control(link, ControlEvent::Disconnected));
        }
    }

    fn connect_failed(&mut self, purpose: Purpose, called_us: u64, failure: Failure) {
        if let Purpose::Connect { link, .. } = purpose {
            let event = ControlEvent::ConnectFailed { called_us, failure };
            self.answers.push(control(link, event));
        }
    }

    /// Both parts of a check have ended. The metrics are `None` if only they failed.
    fn checked(
        &mut self,
        link: Link,
        request_id: u64,
        metrics: Option<DeviceMetrics>,
        are_metrics_late: bool,
    ) {
        let Some(check) = self.check.take() else {
            return self.ports.perform(Effect::Report(Report::InternalDefect));
        };
        let (health, capabilities) = *check.found;
        let reading = StateReading {
            health,
            capabilities,
            metrics,
            are_metrics_late,
            orientations: self.ports.orientations(),
        };
        let event = ControlEvent::StateRead {
            request_id,
            began_us: check.began_us,
            result: Ok(Box::new(reading)),
        };
        self.answers.push(control(link, event));
    }

    fn check_failed(&mut self, purpose: Purpose, began_us: u64, failure: Failure) {
        if let Purpose::ReadState { link, request_id } | Purpose::ReadMetrics { link, request_id } =
            purpose
        {
            let event = ControlEvent::StateRead {
                request_id,
                began_us,
                result: Err(failure),
            };
            self.answers.push(control(link, event));
        }
    }

    fn read_failed(&mut self, purpose: Purpose, kind: ErrorKind) {
        let (link, event) = match purpose {
            Purpose::ReadState { .. } | Purpose::ReadMetrics { .. } => {
                return self.check_failed(purpose, self.began_us(), kind.into());
            }
            Purpose::ReadGeometry { link, request_id } => {
                let reading = GeometryReading::default();
                let event = ControlEvent::GeometryRead {
                    request_id,
                    reading,
                };
                (link, event)
            }
            _ => return,
        };
        self.answers.push(control(link, event));
    }
}

/// Whether an error of `device_metrics` says more than that there are no metrics (ADR-0019).
///
/// Every kind is listed, so that a new one needs a decision here.
const fn is_about_the_phone(kind: ErrorKind) -> bool {
    match kind {
        // The connection, the authorization, the lock or the abilities, whichever call finds out.
        ErrorKind::TransportLost
        | ErrorKind::StaleSession
        | ErrorKind::AuthExpired
        | ErrorKind::DeviceLocked
        | ErrorKind::CapabilityChanged
        // The backend cannot or may not work with this phone. Nothing in the contract says that
        // only the metrics are meant.
        | ErrorKind::HardwareUnsupported
        | ErrorKind::ProtocolMismatch
        | ErrorKind::PermissionDenied => true,
        // This one names the operation, and only that has no answer (ADR-0005, point 7).
        ErrorKind::UnsupportedOperation
        // The question failed, and the next check asks again.
        | ErrorKind::Transient
        | ErrorKind::Timeout
        | ErrorKind::Cancelled
        | ErrorKind::Internal
        // A question without arguments, order or position cannot cause these.
        | ErrorKind::InvalidArgument
        | ErrorKind::InvalidSequence
        | ErrorKind::StaleGeometry => false,
    }
}

const fn control(link: Link, event: ControlEvent) -> Event {
    Event::Control {
        session_id: link.0,
        control_epoch: link.1,
        event,
    }
}

fn observed(link: Link, snapshot: EventSnapshot) -> Event {
    control(link, ControlEvent::Observed(Box::new(snapshot)))
}

/// What the reducer never does, so that only a defect could lead there.
#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use mirrorbridge_contracts::{BackendEventKind, BackendKind, ControlCommand};

    use super::*;
    use crate::event::{SenderAppearance, StreamEvent};
    use crate::inbox::{inbox, InboxSender};
    use crate::liveness::EvidenceSupport;

    struct Still;

    impl Clock for Still {
        fn now_us(&self) -> u64 {
            1_000_000
        }
    }

    /// A clock that the test moves.
    #[derive(Clone, Default)]
    struct Moved(Rc<Cell<u64>>);

    impl Clock for Moved {
        fn now_us(&self) -> u64 {
            self.0.get()
        }
    }

    impl Timer for Still {
        fn set(&mut self, _: Option<u64>, _: &Waker) {}
    }

    /// The effects, and the size of each batch.
    #[derive(Default)]
    struct Heard(Vec<Effect>, Vec<usize>);

    impl Ports for Heard {
        fn backend(&mut self, _: &ControlTarget) -> Result<Box<dyn ControlBackend>, ErrorKind> {
            Err(ErrorKind::HardwareUnsupported)
        }

        fn device_ref(&mut self, _: &ControlTarget) -> String {
            String::new()
        }

        fn perform(&mut self, effect: Effect) {
            self.0.push(effect);
        }

        fn reducing(&mut self, events: &[Event], _: u64) {
            self.1.push(events.len());
        }
    }

    fn core() -> (InboxSender, Core<Still, Still, Heard>) {
        let (sender, inbox) = inbox();
        let actor = Actor::new(State::new(), inbox, Still, Still, Heard::default());
        (sender, actor.core)
    }

    fn command(sequence: u64) -> Box<CommandEnvelope> {
        Box::new(CommandEnvelope {
            session_id: 7,
            control_epoch: 3,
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

    fn not_sent(sequence: u64) -> Event {
        control(
            (7, 3),
            ControlEvent::CommandFinished {
                sequence,
                delivery: Delivery::NotSent,
                error: None,
                longest_us: None,
            },
        )
    }

    /// Every call that no backend can take leaves its place, or the actor would spin.
    #[test]
    fn a_call_without_a_backend_ends() {
        let (_sender, mut core) = core();
        core.may_hold_link = true;
        core.places.put(Purpose::Disconnect { link: (7, 3) });
        let purpose = core.next_call(None).expect("the disconnect");
        core.answer_without_backend(purpose);
        assert_eq!(core.answers, [control((7, 3), ControlEvent::Disconnected)]);
        assert!(core.places.is_empty(), "nobody answers it twice");
    }

    /// The state hears of the end, and the backend hears nothing.
    #[test]
    fn a_link_that_never_was_is_not_closed() {
        let (_sender, mut core) = core();
        core.places.put(Purpose::Disconnect { link: (7, 3) });
        assert!(core.next_call(None).is_none());
        assert_eq!(core.answers, [control((7, 3), ControlEvent::Disconnected)]);
        assert!(core.places.is_empty());
    }

    /// The state hears what the backend reported in the last moment of a link, and once (CR-70). It
    /// does not matter whether `disconnect()` has answered or nobody waits for it any more.
    #[test]
    fn a_link_that_is_closed_has_a_last_word() {
        for (was_read, hangs) in [(false, false), (false, true), (true, false), (true, true)] {
            let (_sender, mut core) = core();
            let (events, receiver) = mirrorbridge_control::backend_events(7, 3);
            core.events = Some(((7, 3), receiver));
            events.send(BackendEventKind::GeometryChanged, 5);
            if was_read {
                core.read_channel(&mut Vec::new());
            }
            let purpose = Purpose::Disconnect { link: (7, 3) };
            if hangs {
                core.may_hold_link = true;
                core.begin(purpose, None);
                core.current.as_mut().expect("it runs").until_us = 0;
                assert!(core.gives_up());
            } else {
                core.disconnected(purpose);
            }
            let closed = control((7, 3), ControlEvent::Disconnected);
            assert_eq!(core.answers.last(), Some(&closed));
            let news = core.answers.iter().filter_map(|answer| match answer {
                Event::Control {
                    event: ControlEvent::Observed(snapshot),
                    ..
                } => Some(snapshot.geometry.new_events),
                _ => None,
            });
            assert_eq!(
                news.collect::<Vec<_>>(),
                if was_read { vec![] } else { vec![1] }
            );
            assert!(core.events.is_none());
        }
    }

    /// Before a new connection begins, the link of the old one is closed, and its last report was
    /// read. Whatever comes after that has no number that still counts (ADR-0004, point 6).
    #[test]
    fn a_new_connection_gives_up_the_old_channel() {
        let (_sender, mut core) = core();
        let (_events, receiver) = mirrorbridge_control::backend_events(7, 2);
        core.events = Some(((7, 2), receiver));
        core.perform(attempt(), &mut None);
        let purpose = core.next_call(None).expect("the attempt");
        core.begin(purpose, None);
        assert!(core.events.is_none());
    }

    /// A receiver that reports a sender while it is being started.
    struct Eager(InboxSender);

    impl Ports for Eager {
        fn backend(&mut self, _: &ControlTarget) -> Result<Box<dyn ControlBackend>, ErrorKind> {
            Err(ErrorKind::HardwareUnsupported)
        }

        fn device_ref(&mut self, _: &ControlTarget) -> String {
            String::new()
        }

        fn perform(&mut self, _: Effect) {
            let sent = self.0.send(Event::Stream {
                session_id: 7,
                stream_epoch: 2,
                event: StreamEvent::FramesMissing,
            });
            assert!(sent.is_ok());
        }
    }

    #[test]
    fn the_first_event_of_a_new_receiver_counts() {
        let (sender, inbox) = inbox();
        let ports = Eager(sender.clone());
        let mut core = Actor::new(State::new(), inbox, Still, Still, ports).core;
        let start = Effect::StartReceiver {
            session_id: 7,
            stream_epoch: 2,
        };
        core.perform(start, &mut None);
        assert_eq!(sender.counters().stale, 0);
    }

    fn receiver_started(called_us: u64) -> Event {
        Event::ReceiverStarted {
            session_id: 7,
            stream_epoch: 2,
            called_us,
        }
    }

    /// The state hears of the time only if it does not know it, and only of the newest receiver.
    #[test]
    fn a_receiver_that_started_late_is_reported_once() {
        let (_sender, inbox) = inbox();
        let clock = Moved::default();
        let ports = Heard::default();
        let mut core = Actor::new(State::new(), inbox, clock.clone(), Still, ports).core;
        let start = |stream_epoch| Effect::StartReceiver {
            session_id: 7,
            stream_epoch,
        };
        core.perform(start(2), &mut None);
        assert_eq!(core.answers, [], "no time has passed");
        for epoch in [1, 2] {
            clock.0.set(clock.0.get() + 1);
            core.perform(start(epoch), &mut None);
        }
        assert_eq!(core.answers, [receiver_started(2)]);
    }

    fn attempt() -> Effect {
        Effect::Connect {
            session_id: 7,
            control_epoch: 3,
            target: ControlTarget {
                backend: BackendKind::Mock,
                device: None,
                allow_experimental: false,
            },
        }
    }

    /// The disconnect that follows would replace the call too. This is the first guard.
    #[test]
    fn a_stop_forgets_every_call_that_opens_or_reads() {
        let (_sender, mut core) = core();
        core.perform(attempt(), &mut None);
        let read = Effect::ReadState {
            session_id: 7,
            control_epoch: 3,
            request_id: 1,
        };
        core.perform(read, &mut None);
        assert!(!core.places.is_empty());
        let stop = Effect::StopReceiver {
            session_id: 7,
            stream_epoch: 1,
        };
        core.perform(stop, &mut None);
        assert!(core.places.is_empty());
    }

    const DEFECT: Effect = Effect::Report(Report::InternalDefect);

    /// Only the envelope with the name of the effect is sent. The other one stays where the
    /// turn reports it.
    #[test]
    fn a_dispatch_without_its_own_command_sends_nothing() {
        for mut taken in [None, Some(command(5))] {
            let (_sender, mut core) = core();
            let before = taken.clone();
            core.perform(Effect::Dispatch(command(4).identity()), &mut taken);
            assert!(core.places.is_empty() && core.places.command().is_none());
            assert_eq!(core.ports.0, [DEFECT]);
            assert_eq!(core.answers, [not_sent(4)]);
            assert_eq!(taken, before);
        }
    }

    /// The same command is not taken twice, and a second one does not replace the first.
    #[test]
    fn a_second_dispatch_sends_nothing() {
        let (_sender, mut core) = core();
        core.perform(
            Effect::Dispatch(command(4).identity()),
            &mut Some(command(4)),
        );
        assert!(core.ports.0.is_empty() && core.answers.is_empty());
        let mut taken = Some(command(5));
        core.perform(Effect::Dispatch(command(5).identity()), &mut taken);
        assert_eq!(
            core.places.command().map(CommandEnvelope::identity),
            Some(command(4).identity())
        );
        assert_eq!(core.ports.0, [DEFECT]);
        assert_eq!(core.answers, [not_sent(5)]);
    }

    /// Not even while the first one runs.
    #[test]
    fn a_dispatch_during_a_command_sends_nothing() {
        let (_sender, mut core) = core();
        core.perform(
            Effect::Dispatch(command(4).identity()),
            &mut Some(command(4)),
        );
        let begun = core.begin(Purpose::Execute(command(4).identity()), None);
        assert_eq!(begun, Some(command(4)));
        core.perform(
            Effect::Dispatch(command(5).identity()),
            &mut Some(command(5)),
        );
        assert!(core.places.is_empty());
        assert_eq!(core.answers, [not_sent(5)]);
    }

    /// The largest batch, built and not only calculated: the full inbox, one command, one read
    /// of the channel, four results, the stop after the last sender, and a deadline that passed.
    #[test]
    fn the_largest_batch_is_smaller_than_the_limit() {
        let (sender, inbox) = crate::inbox::tests::crowded();
        let start = Event::Start {
            session_id: 1,
            control: None,
            retry_seed: 0x4D42_0B35,
        };
        let connected = Event::Stream {
            session_id: 1,
            stream_epoch: 1,
            event: StreamEvent::SenderConnected {
                support: EvidenceSupport {
                    probe_answers: true,
                    ..EvidenceSupport::default()
                },
                same_device: None,
                appearance: SenderAppearance::default(),
            },
        };
        let state = reduce_batch(&State::new(), [start, connected], 0).next;
        assert!(next_deadline(&state).is_some());
        let mut core = Actor::new(state, inbox, Still, Still, Heard::default()).core;
        let mut envelope = command(0);
        envelope.session_id = 1;
        let waiting = Event::Command {
            stream_epoch: 1,
            input_id: 1,
            envelope,
        };
        sender.send(waiting).expect("room");
        let (events, receiver) = mirrorbridge_control::backend_events(1, 1);
        events.report_lost(1);
        core.events = Some(((1, 1), receiver));
        core.answers
            .extend([receiver_started(1), not_sent(1), not_sent(2), not_sent(3)]);
        drop(sender);
        assert!(core.is_ready(&mut Context::from_waker(Waker::noop())));
        let batch = core.collect();
        core.turn(batch);
        assert_eq!(core.ports.1, [MOST_EVENTS]);
        assert_eq!(MOST_EVENTS, 90);
        assert!(core.state.live_session().is_some(), "the new one waits");
    }

    /// `execute` was not polled yet, so `NotSent` is proven. After the first poll it is not
    /// (KI-14).
    #[test]
    fn only_a_command_that_never_started_is_proven_not_sent() {
        for (is_started, delivery) in [(false, Delivery::NotSent), (true, Delivery::Unknown)] {
            let (_sender, mut core) = core();
            let identity = command(4).identity();
            core.perform(Effect::Dispatch(identity), &mut Some(command(4)));
            core.begin(Purpose::Execute(identity), None);
            core.current.as_mut().expect("it began").is_started = is_started;
            assert!(!core.gives_up());
            core.perform(Effect::DropCommand(identity), &mut None);
            assert!(core.gives_up());
            let sequence = identity.sequence;
            let expected = ControlEvent::CommandFinished {
                sequence,
                delivery,
                error: None,
                longest_us: None,
            };
            assert_eq!(core.answers, [control((7, 3), expected)]);
        }
    }

    /// Nobody guesses which command that was.
    #[test]
    fn dropping_an_unknown_command_is_a_defect() {
        let (_sender, mut core) = core();
        core.perform(Effect::DropCommand(command(4).identity()), &mut None);
        assert_eq!(core.ports.0, [DEFECT]);
        assert!(core.answers.is_empty());
    }

    /// UC-03: a limit that the state could not hold is none, and not the largest number.
    #[test]
    fn a_limit_is_rounded_up_and_never_cut() {
        let largest = Duration::from_micros(u64::MAX);
        let nanosecond = Duration::from_nanos(1);
        assert_eq!(in_microseconds(Duration::ZERO), Some(0));
        assert_eq!(in_microseconds(nanosecond), Some(1));
        assert_eq!(in_microseconds(Duration::from_micros(7)), Some(7));
        assert_eq!(in_microseconds(largest), Some(u64::MAX));
        assert_eq!(in_microseconds(largest + nanosecond), None);
        assert_eq!(in_microseconds(Duration::MAX), None);
    }
}
