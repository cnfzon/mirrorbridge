//! A phone and a receiver that behave as a script says, on a virtual clock, for the tests of
//! the retry budget. Every answer takes time, so everything can cross with everything else.
//!
//! The judges in `judge.rs` see the same facts and the effects, and nothing of the schedule.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::{BTreeMap, BTreeSet};

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, ControlCommand, ControlState, CoordinateMode, Delivery,
    ErrorKind, InputGate, OperationIsolation, StreamState,
};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    next_deadline, reduce_batch, ClosingCause, ControlEvent, Effect, Event, Failure,
    PipelineHealth, RetryStatus, SenderAppearance, State, StreamEvent, Subsystem,
    TargetConfirmation, UiEvent, UserEvent,
};

use super::judge::{ControlJudge, Fact, StreamFact, StreamJudge};
use super::support::{
    acknowledgement, area, check_invariants, check_transition, dpi, other_target, second_target,
    target, Sim, ALL_VERIFIED, E2, MS,
};

/// How long the backend needs for a short call.
const CALL_US: u64 = MS;
/// Between two pieces of evidence of the stream.
const EVIDENCE_US: u64 = 400 * MS;

/// What an answer says that is no success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub hint_ms: Option<u64>,
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Self {
            kind,
            hint_ms: None,
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            kind: error.kind,
            retry_after_ms: error.hint_ms,
        }
    }
}

/// How a connection that worked ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It does not.
    Never,
    /// The backend reports it.
    Reported,
    /// The next check says so.
    Check(Error),
    /// Every check fails with this, so the third one ends it.
    Checks(ErrorKind),
}

/// What happens to one `connect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Try {
    Fails {
        error: Error,
        after_us: u64,
    },
    Works {
        /// The answer to the first release.
        release: Result<(), Error>,
        /// What the checks say about the phone.
        is_locked: bool,
        lasts_us: u64,
        end: End,
    },
}

impl Try {
    pub const GOOD: Self = Self::Works {
        release: Ok(()),
        is_locked: false,
        lasts_us: 0,
        end: End::Never,
    };

    pub fn fails(kind: ErrorKind) -> Self {
        Self::Fails {
            error: kind.into(),
            after_us: CALL_US,
        }
    }

    pub const fn lasts(lasts_us: u64) -> Self {
        Self::Works {
            release: Ok(()),
            is_locked: false,
            lasts_us,
            end: End::Reported,
        }
    }
}

/// How a stream that was shown ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Close {
    Never,
    Reported,
    Silent,
    Fatal,
}

/// What happens after one start of the receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// No iPhone connects, until [`Act::Call`].
    Nobody,
    /// An iPhone connects and sends no picture. It closes after this time, if ever.
    NoPicture { closes_us: Option<u64> },
    Shows {
        after_us: u64,
        lasts_us: u64,
        close: Close,
    },
}

impl Look {
    pub const GOOD: Self = Self::Shows {
        after_us: CALL_US,
        lasts_us: 0,
        close: Close::Never,
    };

    pub const fn lasts(lasts_us: u64) -> Self {
        Self::Shows {
            after_us: CALL_US,
            lasts_us,
            close: Close::Reported,
        }
    }
}

/// Whatever does not follow from an effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Retry,
    Authorize,
    Select(u8),
    Stop,
    /// The backend reports it, if it has a connection.
    Lock,
    Unlock,
    /// It reports an unlock that is this old.
    LateUnlock(u64),
    /// The user unlocks the phone and retries in the moment in which the next check answers, so
    /// both come at once. The backend does not report the unlock.
    RetryWithAnswer,
    LoseEvents,
    AuthorizationLost,
    /// The user calls the waiting receiver from the iPhone.
    Call,
    /// The next command ends with this delivery.
    Tap(Delivery),
    /// Input is lost while it is open, so what may be pressed is released.
    Release,
    /// The backend reports that the link is gone, whatever the script says.
    Break,
    /// The picture stands still for this long.
    Blur(u64),
    /// No evidence of the phone comes for this long.
    Silence(u64),
    /// The computer sleeps. Whatever became due comes afterwards, all at once.
    Sleep(u64),
}

/// What waits for its time.
#[derive(Debug, Clone)]
enum Next {
    Event(Box<Event>),
    Act(Act),
    /// Evidence of the stream, again and again.
    Evidence {
        epoch: u64,
        close: Option<(u64, Close)>,
    },
    LinkEnds {
        epoch: u64,
    },
}

/// One thing that was seen, for the tests that count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Connect,
    Disconnect,
    Receiver,
    Dispatch(u64),
    Release,
}

/// The connection that the backend has.
#[derive(Debug, Clone, Copy)]
struct Link {
    epoch: u64,
    is_locked: bool,
    release: Option<Result<(), Error>>,
    end: End,
    ends_us: u64,
    /// It works no more, and nobody said so.
    is_dead: bool,
}

/// An event, and what the judges have to know about it.
type News = (Event, Option<Fact>, Option<StreamFact>);

/// The place of an event in a batch, from the text of `reduce_batch`.
fn place(event: &Event, fact: Option<Fact>) -> u8 {
    match event {
        Event::Control { event, .. } => match event {
            ControlEvent::CommandFinished { .. } | ControlEvent::ConnectWithheld => 0,
            ControlEvent::Connected { .. } => 2,
            ControlEvent::ConnectFailed { failure, .. }
                if failure.kind == ErrorKind::DeviceLocked =>
            {
                2
            }
            ControlEvent::Observed(_) => 3,
            _ => match fact {
                // What the backend says about the lock or the end of the link closes input.
                Some(Fact::Released(Err((ErrorKind::DeviceLocked, _)))) => 4,
                Some(Fact::Checked(Err((kind, _)))) if closes(kind) => 4,
                _ => 8,
            },
        },
        Event::User {
            event: UserEvent::Stop,
            ..
        } => 1,
        Event::Ui { .. } => 5,
        // The user answers what the window showed before.
        Event::User { .. } => 6,
        Event::Stream { .. } => 7,
        _ => 9,
    }
}

/// The checks that begin with these effects.
fn checks(effects: &[Effect]) -> Vec<u64> {
    let ids = effects.iter().filter_map(|effect| match effect {
        Effect::ReadState { request_id, .. } => Some(*request_id),
        _ => None,
    });
    ids.collect()
}

/// When the backend was called, if this is the answer of `connect`.
const fn was_called(event: &Event) -> Option<u64> {
    match event {
        Event::Control {
            event:
                ControlEvent::Connected { called_us, .. }
                | ControlEvent::ConnectFailed { called_us, .. },
            ..
        } => Some(*called_us),
        _ => None,
    }
}

/// When a check began, and what it said about the lock.
fn saw(event: &Event) -> Option<(u64, Option<bool>)> {
    let Event::Control {
        event: ControlEvent::StateRead {
            began_us, result, ..
        },
        ..
    } = event
    else {
        return None;
    };
    let is_locked = match result {
        Ok(reading) => reading.health.device_locked,
        Err(failure) => (failure.kind == ErrorKind::DeviceLocked).then_some(true),
    };
    Some((*began_us, is_locked))
}

const fn is_of_user(event: &Event) -> bool {
    matches!(event, Event::User { .. })
}

/// Whether the state could do nothing with what the user did. Other events of the batch can be
/// ignored too, so the same batch is looked at up to the user, with it and without it.
fn is_user_ignored(before: &State, news: &[News], now_us: u64) -> bool {
    let Some((user, ..)) = news.iter().find(|(event, ..)| is_of_user(event)) else {
        return false;
    };
    let place_of = |(event, fact, _): &News| place(event, *fact);
    let own = place_of(&(user.clone(), None, None));
    let earlier = news
        .iter()
        .filter(|news| place_of(news) < own)
        .map(|(event, ..)| event.clone());
    let earlier: Vec<_> = earlier.collect();
    let mut with = earlier.clone();
    with.push(user.clone());
    let count = |events| reduce_batch(before, events, now_us).next.counters().ignored;
    count(with) > count(earlier)
}

const fn is_answer(event: &Event) -> bool {
    matches!(
        event,
        Event::Control {
            event: ControlEvent::StateRead { .. },
            ..
        }
    )
}

const fn closes(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::DeviceLocked
            | ErrorKind::TransportLost
            | ErrorKind::StaleSession
            | ErrorKind::AuthExpired
            | ErrorKind::PermissionDenied
            | ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
    )
}

/// The time, what the reducer got at once, and what it answered.
pub type Taped = (u64, Vec<Event>, Vec<Effect>);

/// What one transition showed, for the properties. They do not use the judges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub at_us: u64,
    pub fact: Option<Fact>,
    pub stream_fact: Option<StreamFact>,
    pub connects: Option<u64>,
    /// When the backend was called for this connection, if it was.
    pub called_us: Option<u64>,
    pub connect_count: usize,
    pub receives: Option<u64>,
    /// When the application was told to start this receiver.
    pub received_us: Option<u64>,
    pub receive_count: usize,
    pub disconnects: Option<u64>,
    /// When the user made the command that goes out. No two are made at one time.
    pub dispatches: Option<u64>,
    pub control: Option<RetryStatus>,
    pub stream: Option<RetryStatus>,
    pub control_state: Option<ControlState>,
    pub stream_state: Option<StreamState>,
    pub in_doubt: bool,
    /// Something may still be pressed.
    pub owes_release: bool,
    pub is_open: bool,
    pub is_locked: bool,
    pub deadline_us: Option<u64>,
}

pub struct Line {
    pub sim: Sim,
    pub now: u64,
    pub tries: Vec<Try>,
    pub looks: Vec<Look>,
    /// Which one comes next. After the last one, everything works.
    pub tried: usize,
    pub looked: usize,
    pub reports_events: bool,
    /// The thread is late between the decision and the call of `connect`, or the start of a
    /// receiver, by at most this.
    pub call_us: u64,
    /// The last receiver started then.
    receiver_us: u64,
    /// How long `disconnect` takes.
    pub disconnect_us: u64,
    /// How long `release_all` takes.
    pub release_us: u64,
    /// The answers to every later release of a connection. After the last one, all of them work.
    pub later: Vec<Result<(), Error>>,
    /// What happens in the middle of the next releases that fail, and while links close.
    pub crossing: Vec<Act>,
    /// The actor wakes up late, by less than this. Whatever became ready comes in one batch.
    pub late_us: u64,
    pub control: ControlJudge,
    pub stream: StreamJudge,
    pub seen: Vec<(u64, Seen)>,
    pub steps: u64,
    /// Everything that the reducer got, if somebody replays it.
    pub tape: Option<Vec<Taped>>,
    /// What every transition showed, if somebody looks at it.
    pub moments: Option<Vec<Moment>>,
    /// A hash over the time and the effects of every transition, if somebody wants it.
    pub trace: Option<u64>,
    /// The most that happened while the computer slept, and the most clicks that a late actor
    /// found at once. Each click has a transition of its own.
    pub crowd: usize,
    /// What happened at least once, so that a property can prove that it does not miss it.
    pub met: BTreeSet<&'static str>,
    queue: BTreeMap<(u64, u64), Next>,
    number: u64,
    link: Option<Link>,
    /// The connection whose `disconnect` runs. Its channel is still read.
    closing: Option<u64>,
    /// The next answer of a check comes together with the click of the user.
    clicks: bool,
    channel: Option<(BackendEventSender, BackendEventReceiver)>,
    delivery: Delivery,
    is_stopped: bool,
    /// `connect` runs until then, and nobody has heard its answer yet.
    busy_until_us: u64,
    is_connecting: bool,
    /// A check runs, and the epoch and the number of the one that waits. Like the actor, the
    /// world makes one after the other, and a newer one takes the place of one that waits.
    is_reading: bool,
    next_read: Option<(u64, u64)>,
    /// The channel said in this batch that events were lost or that the phone was locked.
    brings_doubt: bool,
    /// The check that was due before such news in the same batch. It proves nothing.
    void_check: Option<u64>,
    /// The epoch and the number of the newest frame.
    newest_frame: (u64, u64),
    /// Collects one batch.
    held: Option<Vec<News>>,
    silent_until_us: u64,
}

impl Line {
    /// A session that has shown a picture and connects control for the first time.
    pub fn new(seed: u64, tries: Vec<Try>, looks: Vec<Look>) -> Self {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.support = E2;
        sim.verify(ALL_VERIFIED);
        let now = sim.now;
        Self {
            sim,
            now,
            tries,
            looks,
            tried: 0,
            looked: 0,
            reports_events: true,
            call_us: 0,
            receiver_us: 0,
            disconnect_us: 20 * MS,
            release_us: CALL_US,
            later: Vec::new(),
            crossing: Vec::new(),
            late_us: 0,
            held: None,
            silent_until_us: 0,
            control: ControlJudge::new(seed),
            stream: StreamJudge::new(seed),
            seen: Vec::new(),
            steps: 0,
            tape: None,
            moments: None,
            trace: None,
            crowd: 0,
            met: BTreeSet::new(),
            queue: BTreeMap::new(),
            number: 0,
            link: None,
            closing: None,
            clicks: false,
            channel: None,
            delivery: Delivery::BackendAcknowledged,
            is_stopped: false,
            busy_until_us: 0,
            is_connecting: false,
            is_reading: false,
            next_read: None,
            brings_doubt: false,
            void_check: None,
            newest_frame: (0, 0),
        }
    }

    pub fn start(&mut self) {
        let seed = self.control.seed();
        let start = Event::Start {
            session_id: self.sim.session,
            control: Some(target()),
            retry_seed: seed,
        };
        self.turn(vec![start], None, None).expect("a session");
        let session_id = self.sim.session;
        for event in [
            UiEvent::AreaChanged(Some(area(800.0, 1_200.0))),
            UiEvent::DpiChanged(dpi(96)),
        ] {
            self.turn(vec![Event::Ui { session_id, event }], None, None)
                .expect("a window");
        }
    }

    /// A new session after the end of the last one. The phone and the script go on.
    pub fn start_again(&mut self) {
        assert!(self.is_stopped, "the user has to stop first");
        self.is_stopped = false;
        self.sim.session += 1;
        self.queue.clear();
        (self.link, self.channel, self.closing) = (None, None, None);
        self.clicks = false;
        (self.is_reading, self.next_read) = (false, None);
        self.is_connecting = false;
        self.newest_frame = (0, 0);
        self.control = ControlJudge::new(self.control.seed());
        self.stream = StreamJudge::new(self.control.seed());
        self.start();
    }

    pub fn state(&self) -> &State {
        &self.sim.state
    }

    pub fn act(&mut self, after_us: u64, act: Act) {
        self.plan(self.now + after_us, Next::Act(act));
    }

    fn plan(&mut self, at_us: u64, next: Next) {
        self.number += 1;
        self.queue.insert((at_us, self.number), next);
    }

    fn plan_control(&mut self, after_us: u64, epoch: u64, event: ControlEvent) {
        let event = Event::Control {
            session_id: self.sim.session,
            control_epoch: epoch,
            event,
        };
        self.plan(self.now + after_us, Next::Event(Box::new(event)));
    }

    /// How often this was seen, and when.
    pub fn times(&self, what: Seen) -> Vec<u64> {
        let seen = self.seen.iter().filter(|(_, seen)| *seen == what);
        seen.map(|(at_us, _)| *at_us).collect()
    }

    /// Everything until then happens. Every step is judged.
    pub fn run_until(&mut self, end_us: u64) -> Result<(), String> {
        loop {
            let news = self.queue.keys().next().map(|(at_us, _)| *at_us);
            let deadline = next_deadline(self.state());
            let Some(at_us) = news.into_iter().chain(deadline).min() else {
                break;
            };
            if at_us > end_us {
                break;
            }
            if self.late_us > 0 {
                self.wake_late(at_us)?;
                continue;
            }
            self.now = self.now.max(at_us);
            // Whatever is due comes before the news of the same moment.
            if deadline.is_some_and(|at_us| at_us <= self.now) {
                self.turn(vec![Event::Tick], None, None)?;
            } else if let Some((_, next)) = self.queue.pop_first() {
                self.happen(next)?;
            }
            if self.steps > 3_000_000 {
                return Err("no end".into());
            }
        }
        self.now = self.now.max(end_us);
        self.turn(vec![Event::Tick], None, None)
    }

    /// The actor should wake up now, and it does so a little later. Everything that became ready
    /// until then comes in one batch, in any order.
    fn wake_late(&mut self, at_us: u64) -> Result<(), String> {
        let dice = super::judge::factor(self.control.seed(), b"LATENESS", self.steps) - 800;
        // Often it is on time.
        let late_us = if dice < 200 {
            0
        } else {
            self.late_us * (dice - 200) / 201
        };
        self.now = self.now.max(at_us + late_us);
        let missed = self.queue.range(..=(self.now, u64::MAX));
        let clicks = missed.filter(|(_, next)| matches!(next, Next::Act(Act::Tap(_))));
        self.crowd = self.crowd.max(clicks.count());
        self.held = Some(Vec::new());
        while let Some(entry) = self.queue.first_entry() {
            // The user does one thing at a time.
            let held = self.held.iter().flatten();
            let has_user = held.clone().any(|(event, ..)| is_of_user(event));
            let is_alone = match entry.get() {
                Next::Act(Act::Tap(_) | Act::Sleep(_)) => true,
                Next::Act(Act::Retry | Act::Authorize | Act::Select(_)) => has_user,
                Next::Event(event) => has_user && self.clicks && is_answer(event),
                _ => false,
            };
            let is_full = held.count() >= 8;
            if entry.key().0 > self.now || is_alone || is_full {
                break;
            }
            let next = entry.remove();
            self.happen(next)?;
        }
        let mut news = self.held.take().unwrap_or_default();
        if news.is_empty() {
            self.turn(vec![Event::Tick], None, None)?;
            if let Some(entry) = self.queue.first_entry() {
                if entry.key().0 <= self.now {
                    let next = entry.remove();
                    self.happen(next)?;
                }
            }
            return Ok(());
        }
        news.push((Event::Tick, None, None));
        self.batch(news)
    }

    pub fn run(&mut self, duration: u64) -> Result<(), String> {
        self.run_until(self.now + duration)
    }

    fn happen(&mut self, next: Next) -> Result<(), String> {
        match next {
            Next::Act(act) => self.perform(act),
            Next::Event(event) => {
                let clicks = is_answer(&event) && std::mem::take(&mut self.clicks);
                if is_answer(&event) {
                    self.is_reading = false;
                }
                let fact = self.fact(&event);
                let stream_fact = self.stream_fact(&event);
                if !clicks {
                    return self.turn(vec![*event], fact, stream_fact);
                }
                let session_id = self.sim.session;
                let click = Event::User {
                    session_id,
                    event: UserEvent::RetryControl,
                };
                let news = vec![
                    (*event, fact, stream_fact),
                    (click, Some(Fact::Retry), None),
                ];
                if let Some(held) = &mut self.held {
                    held.extend(news);
                    return Ok(());
                }
                self.batch(news)
            }
            Next::Evidence { epoch, close } => self.evidence(epoch, close),
            Next::LinkEnds { epoch } => {
                let Some(link) = self.link.as_mut().filter(|link| link.epoch == epoch) else {
                    return Ok(());
                };
                link.is_dead = true;
                if link.end == End::Reported {
                    return self.report(Some(BackendEventKind::Disconnected));
                }
                Ok(())
            }
        }
    }

    fn turn(
        &mut self,
        events: Vec<Event>,
        fact: Option<Fact>,
        stream_fact: Option<StreamFact>,
    ) -> Result<(), String> {
        let mut facts = Some((fact, stream_fact));
        let news = events.into_iter().map(|event| {
            let (fact, stream_fact) = facts.take().unwrap_or_default();
            (event, fact, stream_fact)
        });
        if let Some(held) = &mut self.held {
            held.extend(news);
            return Ok(());
        }
        let news = news.collect();
        self.batch(news)
    }

    /// One transition, the judges and the answers of the world.
    fn batch(&mut self, mut news: Vec<News>) -> Result<(), String> {
        let facts = news.iter().filter(|(_, a, b)| a.is_some() || b.is_some());
        if facts.count() > 1 {
            self.met.insert("a batch: several facts");
        }
        let is_single = news.iter().filter(|(e, ..)| *e != Event::Tick).count() <= 1;
        self.steps += 1;
        let before = self.sim.state.clone();
        let events: Vec<_> = news.iter().map(|(event, ..)| event.clone()).collect();
        if let Some(tape) = &mut self.tape {
            tape.push((self.now, events.clone(), Vec::new()));
        }
        let transition = reduce_batch(&before, events.clone(), self.now);
        if std::mem::take(&mut self.brings_doubt) {
            // Without the news, time alone asks the same.
            let was_due = checks(&reduce_batch(&before, [], self.now).effects);
            let asked = checks(&transition.effects);
            if let ([_], [only]) = (&*was_due, &*asked) {
                self.void_check = Some(*only);
                self.met.insert("a check: void from the start");
            }
        }
        self.sim.now = self.now;
        self.sim.state = transition.next;
        let effects = transition.effects;
        if let Some(turn) = self.tape.as_mut().and_then(|tape| tape.last_mut()) {
            turn.2.clone_from(&effects);
        }
        if let Some(trace) = &mut self.trace {
            for byte in format!("{} {effects:?}", self.now).bytes() {
                *trace = (*trace ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
            }
        }
        let after = &self.sim.state;
        check_invariants(after)?;
        check_transition(&before, after, &effects)?;
        let books = &mut self.sim.ledger;
        books.step((&before, after), &events, &effects, self.now)?;
        if self.steps.is_multiple_of(8) {
            // Nothing that could be done now is left for later.
            let again = reduce_batch(after, [], after.now_us());
            if !again.effects.is_empty() || !again.next.same_core(after) {
                return Err(format!("{}: a second look, {:?}", self.now, again.effects));
            }
        }
        let ignored = after.counters().ignored > before.counters().ignored;
        let user_ignored = is_user_ignored(&before, &news, self.now);
        let has_lock = |state: &State| {
            let causes = state.closing_causes();
            causes.is_some_and(|causes| causes.contains(ClosingCause::DeviceLocked))
        };
        let is_locked = has_lock(after);
        let user_fact = news.iter().find_map(|(_, fact, _)| *fact);
        if let Some(fact) = user_fact.filter(|fact| is_single && fact.is_of_user()) {
            let state = before.snapshot().map(|view| view.control.state);
            let is_checking = self.is_busy();
            let must = state.and_then(|state| self.control.accepts(fact, state, is_checking));
            if must.is_some_and(|must| must == user_ignored) {
                return Err(format!("{}: {fact:?} ignored: {user_ignored}", self.now));
            }
        }
        // A newer request replaced this release, and it goes on.
        let is_repeated = |event: &Event| {
            let Event::Control {
                event: ControlEvent::CleanupFinished { cleanup_id: id, .. },
                ..
            } = event
            else {
                return false;
            };
            effects
                .iter()
                .any(|e| matches!(e, Effect::Release { cleanup_id, .. } if cleanup_id == id))
        };
        for (event, fact, _) in &mut news {
            fact.take_if(|fact| match fact {
                // Whatever comes after the end is ignored too.
                Fact::Stopped => false,
                fact if fact.is_of_user() => user_ignored,
                _ => is_repeated(event),
            });
        }
        let has =
            |what: fn(&Fact) -> bool| news.iter().any(|(_, f, _)| f.is_some_and(|f| what(&f)));
        if has(|fact| matches!(fact, Fact::Retry | Fact::Authorized)) {
            if has(|fact| matches!(fact, Fact::Checked(Ok(_)))) {
                self.met.insert("a click: with the answer of a check");
            }
            if has(|fact| matches!(fact, Fact::Released(_) | Fact::CommandEnded | Fact::Gone)) {
                self.met.insert("a click: with something else");
            }
        }
        news.sort_by_key(|(event, fact, _)| place(event, *fact));
        if std::env::var_os("LINE").is_some() {
            let names: Vec<_> = effects.iter().map(|e| format!("{e:?}")).collect();
            let facts: Vec<_> = news.iter().map(|(_, a, b)| (a, b)).collect();
            println!("{} {facts:?} -> {names:?}", self.now);
        }
        let in_doubt = after.doubt().is_some();
        for (event, ..) in &news {
            if let Event::ReceiverStarted { called_us, .. } = event {
                self.stream.was_called(*called_us);
            }
        }
        for (event, fact, _) in &news {
            if let Some(called_us) = was_called(event).filter(|_| fact.is_some()) {
                self.control.was_called(called_us);
            }
            self.control.hear(self.now, *fact, is_locked, in_doubt);
            let Some((began_us, is_locked)) = saw(event).filter(|_| fact.is_some()) else {
                continue;
            };
            if is_locked == Some(true) {
                self.control.phone_was_locked(self.now, began_us);
            }
            if matches!(fact, Some(Fact::Checked(Ok(_)))) {
                if is_locked == Some(false) {
                    self.control.phone_was_unlocked(began_us);
                }
                self.control.was_checked(self.now, began_us);
            }
        }
        self.control.look(self.now, &effects)?;
        self.control
            .compare(self.now, after.retry_status(Subsystem::Control), after)?;
        let shown = |state: &State| state.snapshot().map(|view| view.presentation.stream);
        let is_live = shown(after);
        // The judge decides by itself whether a fact still counts. A close takes back no proof
        // that came before it in the same batch.
        let last = news.iter().rposition(|(.., fact)| fact.is_some());
        let has_closed = last.is_some_and(|at| news[at].2 == Some(StreamFact::Closed));
        for (index, (_, _, fact)) in news.iter().enumerate() {
            let is_early = fact.is_some() && Some(index) != last;
            let events = || news[..=index].iter().map(|(event, ..)| event.clone());
            let then = is_early.then(|| reduce_batch(&before, events(), self.now).next);
            if is_early && *fact == Some(StreamFact::Evidence) && has_closed {
                self.met
                    .insert("a batch: a proof of the stream and its close");
            }
            let is_live = then.as_ref().map_or(is_live, shown);
            self.stream.hear(self.now, *fact, is_live);
        }
        // What the user does ends whatever the others of the batch began.
        let facts = || news.iter().filter_map(|(_, fact, _)| *fact);
        let fact = facts().find(Fact::is_of_user).or_else(|| facts().next());
        let stream_fact = news.iter().find_map(|(.., fact)| *fact);
        let stream_fact = stream_fact.filter(|_| !ignored);
        self.stream.look(self.now, &effects)?;
        self.stream
            .compare(after.retry_status(Subsystem::Stream), is_live)?;
        if self.moments.is_some() {
            let moment = self.moment(fact, stream_fact, &effects);
            self.moments.iter_mut().for_each(|all| all.push(moment));
        }
        for effect in &effects {
            self.answer(effect);
        }
        self.read_next();
        Ok(())
    }

    fn moment(
        &self,
        fact: Option<Fact>,
        stream_fact: Option<StreamFact>,
        effects: &[Effect],
    ) -> Moment {
        let state = &self.sim.state;
        let view = state.snapshot();
        let has = |cause| {
            let causes = state.closing_causes();
            causes.is_some_and(|causes| causes.contains(cause))
        };
        let mut moment = Moment {
            at_us: self.now,
            fact,
            stream_fact,
            connects: None,
            called_us: None,
            connect_count: 0,
            receives: None,
            received_us: None,
            receive_count: 0,
            disconnects: None,
            dispatches: None,
            control: state.retry_status(Subsystem::Control),
            stream: state.retry_status(Subsystem::Stream),
            control_state: view.map(|view| view.control.state),
            stream_state: view.map(|view| view.presentation.stream),
            in_doubt: state.doubt().is_some(),
            owes_release: has(ClosingCause::ReleasePending),
            is_open: view.is_some_and(|view| view.control.gate == InputGate::Open),
            is_locked: has(ClosingCause::DeviceLocked),
            deadline_us: next_deadline(state),
        };
        for effect in effects {
            match effect {
                Effect::Connect { control_epoch, .. } => {
                    moment.connects = Some(*control_epoch);
                    moment.connect_count += 1;
                }
                Effect::StartReceiver { stream_epoch, .. } => {
                    moment.receives = Some(*stream_epoch);
                    moment.receive_count += 1;
                }
                Effect::Disconnect { control_epoch, .. } => {
                    moment.disconnects = Some(*control_epoch);
                }
                Effect::Dispatch(_) => {
                    moment.dispatches = state.outgoing().map(|command| command.created_us);
                }
                _ => {}
            }
        }
        moment
    }

    /// What the control judge has to know about an event of the backend.
    fn fact(&mut self, event: &Event) -> Option<Fact> {
        let Event::Control {
            control_epoch,
            event,
            ..
        } = event
        else {
            return None;
        };
        if self.sim.state.control_epoch() != Some(*control_epoch) {
            // Of an older connection. Only its end matters.
            return None;
        }
        match event {
            // The user gave this attempt up, and its link closes. Nobody waits for the result.
            ControlEvent::Connected { .. }
            | ControlEvent::ConnectFailed { .. }
            | ControlEvent::ConnectWithheld
                if self.closing == Some(*control_epoch) =>
            {
                None
            }
            ControlEvent::Connected { .. } => {
                self.is_connecting = false;
                Some(Fact::Connected)
            }
            ControlEvent::ConnectFailed { failure, .. } => {
                Some(Fact::ConnectFailed(failure.kind, failure.retry_after_ms))
            }
            ControlEvent::ConnectWithheld => Some(Fact::Withheld),
            ControlEvent::CleanupFinished { result, .. } => Some(Fact::Released(
                result.map_err(|failure| (failure.kind, failure.retry_after_ms)),
            )),
            // Nobody believes good news of a check that may have seen the time before a loss or
            // a lock (ADR-0018). Bad news still count.
            ControlEvent::StateRead {
                request_id,
                result: Ok(_),
                ..
            } if self.void_check == Some(*request_id) => None,
            ControlEvent::StateRead { result, .. } => Some(Fact::Checked(match result {
                Ok(reading) => Ok(reading.health.observed_us),
                Err(failure) => Err((failure.kind, failure.retry_after_ms)),
            })),
            ControlEvent::Disconnected => {
                self.closing = None;
                Some(Fact::LinkClosed)
            }
            ControlEvent::CommandFinished { .. } => Some(Fact::CommandEnded),
            _ => None,
        }
    }

    fn stream_fact(&mut self, event: &Event) -> Option<StreamFact> {
        let Event::Stream {
            stream_epoch,
            event,
            ..
        } = event
        else {
            return None;
        };
        if self.sim.state.stream_epoch() != Some(*stream_epoch) {
            return None;
        }
        match event {
            StreamEvent::SenderConnected { .. } => Some(StreamFact::Sender),
            StreamEvent::FramePresented(frame) => {
                // Two calls can overlap, and an older frame shows nothing new.
                let shown = (*stream_epoch, frame.frame_id);
                let is_newer = shown > self.newest_frame;
                self.newest_frame = self.newest_frame.max(shown);
                is_newer.then_some(StreamFact::Picture(frame.received_us))
            }
            StreamEvent::PeriodicMessage { .. } => Some(StreamFact::Evidence),
            StreamEvent::TransportClosed => Some(StreamFact::Closed),
            StreamEvent::Fatal => Some(StreamFact::Fatal),
            _ => None,
        }
    }

    /// Something would come while a check or `connect` runs, or in one batch with its answer.
    fn is_busy(&self) -> bool {
        let held = self.held.iter().flatten();
        self.is_reading
            || self.is_connecting
            || self.next_read.is_some()
            || self.now <= self.busy_until_us
            || held.clone().any(|(event, ..)| is_answer(event))
    }

    /// The next check begins when the one before has ended.
    fn read_next(&mut self) {
        if self.is_reading {
            return;
        }
        let Some((control_epoch, request_id)) = self.next_read.take() else {
            return;
        };
        self.is_reading = true;
        let link = self.link.filter(|link| link.epoch == control_epoch);
        let error: Option<Error> = match link {
            None => Some(ErrorKind::TransportLost.into()),
            Some(link) if link.is_dead => match link.end {
                End::Check(error) => Some(error),
                End::Checks(kind) => Some(kind.into()),
                End::Never | End::Reported => Some(ErrorKind::TransportLost.into()),
            },
            Some(link) => {
                self.sim.locked = Some(link.is_locked);
                None
            }
        };
        let mut reading = self.sim.state_reading();
        reading.health.observed_us = self.now + CALL_US / 2;
        let result = error.map_or(Ok(Box::new(reading)), |error| Err(error.into()));
        let event = ControlEvent::StateRead {
            request_id,
            began_us: self.now,
            result,
        };
        self.plan_control(CALL_US, control_epoch, event);
    }

    fn answer(&mut self, effect: &Effect) {
        match *effect {
            Effect::Connect { control_epoch, .. } => {
                self.seen.push((self.now, Seen::Connect));
                self.connect(control_epoch);
            }
            Effect::Release {
                control_epoch,
                cleanup_id,
                attempt,
                ..
            } => {
                self.seen.push((self.now, Seen::Release));
                let link = self
                    .link
                    .as_mut()
                    .filter(|link| link.epoch == control_epoch);
                let result = match link {
                    None => Err(ErrorKind::TransportLost.into()),
                    Some(link) if link.is_dead => Err(ErrorKind::TransportLost.into()),
                    Some(link) => link.release.take().unwrap_or_else(|| {
                        // The first release of a connection does not come here.
                        let result = self.later.pop().unwrap_or(Ok(()));
                        if result.is_err_and(|error| error.kind == ErrorKind::DeviceLocked) {
                            self.met.insert("a later release: refused");
                        }
                        result
                    }),
                };
                if result.is_err() {
                    if let Some(act) = self.crossing.pop() {
                        self.met.insert(match act {
                            Act::Unlock | Act::LateUnlock(_) => "a release that fails: an unlock",
                            Act::LoseEvents => "a release that fails: a loss",
                            Act::Break => "a release that fails: the link ends",
                            _ => "a release that fails: something else",
                        });
                        self.act(self.release_us / 2, act);
                    }
                }
                let event = ControlEvent::CleanupFinished {
                    cleanup_id,
                    attempt,
                    began_us: self.now,
                    result: result.map_err(Into::into),
                };
                self.plan_control(self.release_us, control_epoch, event);
            }
            Effect::ReadState {
                control_epoch,
                request_id,
                ..
            } => self.next_read = Some((control_epoch, request_id)),
            Effect::Disconnect { control_epoch, .. } => {
                self.seen.push((self.now, Seen::Disconnect));
                self.link.take_if(|link| link.epoch == control_epoch);
                self.closing = Some(control_epoch);
                if let Some(act) = self.crossing.pop().filter(|_| self.disconnect_us > 0) {
                    self.act(self.disconnect_us / 2, act);
                }
                self.plan_control(
                    self.disconnect_us,
                    control_epoch,
                    ControlEvent::Disconnected,
                );
            }
            Effect::PresentGeometry(request) => {
                let event = Box::new(acknowledgement(&request));
                self.plan(self.now + CALL_US, Next::Event(event));
            }
            Effect::StartReceiver { stream_epoch, .. } => {
                self.seen.push((self.now, Seen::Receiver));
                let look = self.looks.get(self.looked).copied().unwrap_or(Look::GOOD);
                self.looked += 1;
                let late_us = self.lateness(b"RECEIVER", self.looked as u64);
                let called_us = self.now + late_us;
                self.receiver_us = called_us;
                if late_us > 0 {
                    let event = Event::ReceiverStarted {
                        session_id: self.sim.session,
                        stream_epoch,
                        called_us,
                    };
                    self.plan(called_us, Next::Event(Box::new(event)));
                }
                if let Some(moment) = self.moments.as_mut().and_then(|all| all.last_mut()) {
                    moment.received_us = Some(called_us);
                }
                self.show(stream_epoch, look, late_us + CALL_US);
            }
            Effect::StopReceiver { stream_epoch, .. } => {
                self.is_stopped = true;
                self.plan_stream(CALL_US, stream_epoch, StreamEvent::Stopped);
            }
            Effect::Dispatch(command) => {
                self.seen.push((self.now, Seen::Dispatch(command.sequence)));
                let error = (self.delivery != Delivery::BackendAcknowledged)
                    .then(|| ErrorKind::Transient.into());
                let event = ControlEvent::CommandFinished {
                    sequence: command.sequence,
                    delivery: self.delivery,
                    error,
                    longest_us: None,
                };
                self.plan_control(5 * MS, command.control_epoch, event);
            }
            Effect::DropCommand(command) => {
                let event = ControlEvent::CommandFinished {
                    sequence: command.sequence,
                    delivery: Delivery::Unknown,
                    error: None,
                    longest_us: None,
                };
                self.plan_control(0, command.control_epoch, event);
            }
            _ => {}
        }
    }

    /// How late the thread is with the call of this number.
    fn lateness(&self, side: &[u8; 8], number: u64) -> u64 {
        let dice = super::judge::factor(self.control.seed(), side, number) - 800;
        self.call_us * dice / 400
    }

    fn connect(&mut self, epoch: u64) {
        let next = self.tries.get(self.tried).copied().unwrap_or(Try::GOOD);
        self.tried += 1;
        // Nobody hears of a connection that never came, not even while it closes.
        (self.link, self.channel) = (None, None);
        self.is_connecting = false;
        let late_us = self.lateness(b"THE_CALL", self.tried as u64);
        let called_us = self.now + late_us;
        if self.control.is_too_late(called_us) {
            // The actor looks at the clock before the call (CR-54).
            self.tried -= 1;
            self.met.insert("a start: withheld");
            return self.plan_control(late_us, epoch, ControlEvent::ConnectWithheld);
        }
        if let Some(moment) = self.moments.as_mut().and_then(|all| all.last_mut()) {
            moment.called_us = Some(called_us);
        }
        match next {
            Try::Fails { error, after_us } => {
                self.plan_control(
                    late_us + after_us,
                    epoch,
                    ControlEvent::ConnectFailed {
                        called_us,
                        failure: error.into(),
                    },
                );
            }
            Try::Works {
                release,
                is_locked,
                lasts_us,
                end,
            } => {
                let event = ControlEvent::Connected {
                    capabilities: Box::new(self.sim.capabilities.clone()),
                    reports_events: self.reports_events,
                    called_us,
                    isolation: OperationIsolation::NotGuaranteed,
                };
                self.plan_control(late_us + CALL_US, epoch, event);
                self.busy_until_us = called_us + CALL_US;
                self.is_connecting = true;
                let ends_us = called_us + 2 * CALL_US + lasts_us;
                self.channel = Some(backend_events(self.sim.session, epoch));
                self.link = Some(Link {
                    epoch,
                    is_locked,
                    release: Some(release),
                    end,
                    ends_us,
                    is_dead: false,
                });
                if end != End::Never {
                    self.plan(ends_us, Next::LinkEnds { epoch });
                }
            }
        }
    }

    fn plan_stream(&mut self, after_us: u64, stream_epoch: u64, event: StreamEvent) {
        let event = Event::Stream {
            session_id: self.sim.session,
            stream_epoch,
            event,
        };
        self.plan(self.now + after_us, Next::Event(Box::new(event)));
    }

    /// The iPhone does what the script says, first after this time.
    fn show(&mut self, epoch: u64, look: Look, after_us: u64) {
        let sender = StreamEvent::SenderConnected {
            support: E2,
            same_device: Some(mirrorbridge_orchestrator::SameDeviceProof::for_test()),
            appearance: SenderAppearance::default(),
        };
        let evidence = |close| Next::Evidence { epoch, close };
        let begins_us = self.now + after_us + EVIDENCE_US;
        match look {
            Look::Nobody => {}
            Look::NoPicture { closes_us } => {
                self.plan_stream(after_us, epoch, sender);
                let close = closes_us.map(|us| (self.now + after_us + us, Close::Reported));
                self.plan(begins_us, evidence(close));
            }
            Look::Shows {
                after_us: picture_us,
                lasts_us,
                close,
            } => {
                self.plan_stream(after_us, epoch, sender);
                let healthy = StreamEvent::PipelineChanged(PipelineHealth::Healthy);
                self.plan_stream(after_us, epoch, healthy);
                let shown_us = after_us + picture_us;
                let mut frame = self.sim.next_frame();
                frame.received_us = self.now + shown_us;
                self.plan_stream(shown_us, epoch, StreamEvent::FramePresented(frame));
                let close =
                    (close != Close::Never).then_some((self.now + shown_us + lasts_us, close));
                self.plan(begins_us, evidence(close));
            }
        }
    }

    fn evidence(&mut self, epoch: u64, close: Option<(u64, Close)>) -> Result<(), String> {
        if self.is_stopped || self.sim.state.stream_epoch() != Some(epoch) {
            return Ok(());
        }
        let event = |event| Event::Stream {
            session_id: self.sim.session,
            stream_epoch: epoch,
            event,
        };
        if let Some((at_us, close)) = close {
            if at_us <= self.now {
                let (event, fact) = match close {
                    Close::Fatal => (event(StreamEvent::Fatal), StreamFact::Fatal),
                    Close::Reported => (event(StreamEvent::TransportClosed), StreamFact::Closed),
                    Close::Silent | Close::Never => return Ok(()),
                };
                return self.turn(vec![event], None, Some(fact));
            }
        }
        if self.now < self.silent_until_us {
            self.plan(self.silent_until_us, Next::Evidence { epoch, close });
            return Ok(());
        }
        let message = event(StreamEvent::PeriodicMessage {
            received_us: self.now,
        });
        let next = Next::Evidence { epoch, close };
        let at_us = self.now + EVIDENCE_US;
        let at_us = close.map_or(at_us, |(close_us, _)| at_us.min(close_us.max(self.now + 1)));
        self.plan(at_us, next);
        self.turn(vec![message], None, Some(StreamFact::Evidence))
    }

    /// The backend writes something to its channel, and the actor reads it.
    fn report(&mut self, kind: Option<BackendEventKind>) -> Result<(), String> {
        self.report_from(self.now, kind)
    }

    /// The same, but the report says that it happened then.
    fn report_from(&mut self, at_us: u64, kind: Option<BackendEventKind>) -> Result<(), String> {
        let epoch = self.link.map(|link| link.epoch).or(self.closing);
        let Some(epoch) = epoch.filter(|_| self.reports_events) else {
            return Ok(());
        };
        if self.sim.state.control_epoch() != Some(epoch) {
            return Ok(());
        }
        if self.link.is_none() {
            if kind == Some(BackendEventKind::Disconnected) {
                return Ok(()); // `disconnect` says so.
            }
            self.met.insert("news of a link that closes");
        }
        let Some((sender, receiver)) = &mut self.channel else {
            return Ok(());
        };
        // A report that nobody read for a second means that others may be missing.
        let is_old = at_us + 1_000 * MS <= self.now;
        self.brings_doubt |= is_old || matches!(kind, None | Some(BackendEventKind::DeviceLocked));
        match kind {
            Some(kind) => sender.send(kind, at_us),
            None => sender.report_lost(1),
        }
        let event = Event::Control {
            session_id: self.sim.session,
            control_epoch: epoch,
            event: ControlEvent::Observed(Box::new(receiver.read())),
        };
        let fact = match kind {
            None => Some(Fact::EventsLost),
            Some(BackendEventKind::Disconnected) => {
                self.link = None;
                Some(Fact::Gone)
            }
            Some(BackendEventKind::DeviceLocked) => Some(Fact::Locked(at_us)),
            Some(BackendEventKind::DeviceUnlocked) => Some(Fact::Unlocked(at_us)),
            Some(BackendEventKind::AuthorizationLost) => Some(Fact::AuthorizationLost),
            Some(_) => None,
        };
        self.turn(vec![event], fact, None)
    }

    pub fn perform(&mut self, act: Act) -> Result<(), String> {
        if self.is_stopped {
            return Ok(());
        }
        // What an event means for a check that runs is a rule of S4, and the judge does not know
        // it. So the event comes after the check. The channel is read from the connection on.
        let crosses = matches!(
            act,
            Act::Lock
                | Act::Unlock
                | Act::LateUnlock(_)
                | Act::LoseEvents
                | Act::AuthorizationLost
                | Act::Tap(_)
                | Act::Release
                | Act::Break
                | Act::Sleep(_)
        );
        if crosses && self.is_busy() {
            self.act(2 * MS, act);
            return Ok(());
        }
        let session_id = self.sim.session;
        let user = |event| vec![Event::User { session_id, event }];
        match act {
            Act::Retry => self.turn(user(UserEvent::RetryControl), Some(Fact::Retry), None),
            Act::Authorize => {
                self.turn(user(UserEvent::Reauthorized), Some(Fact::Authorized), None)
            }
            Act::Select(which) => {
                let target = match which % 3 {
                    0 => target(),
                    1 => other_target(),
                    _ => second_target(),
                };
                let event = user(UserEvent::SelectControl(target));
                self.turn(event, Some(Fact::Selected), None)
            }
            Act::Stop => {
                let fact = Some(StreamFact::Stopped);
                self.turn(user(UserEvent::Stop), Some(Fact::Stopped), fact)
            }
            Act::Lock | Act::Unlock => {
                let is_locked = act == Act::Lock;
                if let Some(link) = &mut self.link {
                    link.is_locked = is_locked;
                }
                self.report(Some(if is_locked {
                    BackendEventKind::DeviceLocked
                } else {
                    BackendEventKind::DeviceUnlocked
                }))
            }
            Act::LateUnlock(us) => {
                if let Some(link) = &mut self.link {
                    link.is_locked = false;
                }
                let at_us = self.now.saturating_sub(us);
                self.report_from(at_us, Some(BackendEventKind::DeviceUnlocked))
            }
            Act::RetryWithAnswer => {
                self.clicks = true;
                if let Some(link) = &mut self.link {
                    link.is_locked = false;
                }
                Ok(())
            }
            Act::AuthorizationLost => self.report(Some(BackendEventKind::AuthorizationLost)),
            Act::LoseEvents => self.report(None),
            // Nobody can call a receiver that has not started.
            Act::Call => {
                let is_there = self.receiver_us <= self.now;
                if let Some(epoch) = self.sim.state.stream_epoch().filter(|_| is_there) {
                    let look = self.looks.get(self.looked).copied().unwrap_or(Look::GOOD);
                    self.looked += 1;
                    self.show(epoch, look, 0);
                }
                Ok(())
            }
            Act::Tap(delivery) => self.tap(delivery),
            Act::Release => {
                if self.confirm()? {
                    let event = Event::InputLost { session_id };
                    self.turn(vec![event], None, None)?;
                }
                Ok(())
            }
            Act::Break => {
                if let Some(link) = &mut self.link {
                    link.is_dead = true;
                }
                self.report(Some(BackendEventKind::Disconnected))
            }
            // For a late actor it could last for 2 s, which is a failure of its own (ADR-0002),
            // and the judge does not know when it began within a batch.
            Act::Blur(us) if self.late_us == 0 => {
                if let Some(epoch) = self.sim.state.stream_epoch() {
                    let healthy = StreamEvent::PipelineChanged(PipelineHealth::Healthy);
                    self.plan_stream(us, epoch, healthy);
                    let impaired = StreamEvent::PipelineChanged(PipelineHealth::Impaired);
                    self.plan_stream(0, epoch, impaired);
                }
                Ok(())
            }
            Act::Blur(_) => Ok(()),
            Act::Silence(us) => {
                self.silent_until_us = self.now + us;
                Ok(())
            }
            Act::Sleep(us) => {
                self.now += us;
                let missed = self
                    .queue
                    .keys()
                    .take_while(|(at_us, _)| *at_us <= self.now);
                self.crowd = self.crowd.max(missed.count());
                Ok(())
            }
        }
    }

    /// Returns whether input is open then.
    fn confirm(&mut self) -> Result<bool, String> {
        let state = &self.sim.state;
        let (Some(stream), Some(control)) = (state.stream_epoch(), state.control_epoch()) else {
            return Ok(false);
        };
        let confirmation = TargetConfirmation::for_test(self.sim.session, stream, control);
        self.turn(vec![Event::TargetConfirmed(confirmation)], None, None)?;
        Ok(self.sim.is_open())
    }

    fn tap(&mut self, delivery: Delivery) -> Result<(), String> {
        if !self.confirm()? {
            return Ok(());
        }
        let Some(stream) = self.sim.state.stream_epoch() else {
            return Ok(());
        };
        // Something moved on the phone, so what the user aims at is fresh.
        let mut frame = self.sim.next_frame();
        frame.received_us = self.now;
        let event = Event::Stream {
            session_id: self.sim.session,
            stream_epoch: stream,
            event: StreamEvent::FramePresented(frame),
        };
        self.turn(vec![event], None, Some(StreamFact::Picture(self.now)))?;
        // Input was open before the user began.
        self.now += 1;
        self.sim.now = self.now;
        self.delivery = delivery;
        let command: ControlCommand = super::support::motion();
        self.sim.input_id += 1;
        let envelope = CommandEnvelope {
            sequence: 0,
            deadline_us: u64::MAX,
            ..self.sim.envelope(None, command)
        };
        let event = Event::Command {
            stream_epoch: stream,
            input_id: self.sim.input_id,
            envelope: Box::new(envelope),
        };
        self.turn(vec![event], None, None)
    }
}
