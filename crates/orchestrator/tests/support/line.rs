//! A phone and a receiver that behave as a script says, on a virtual clock, for the tests of
//! the retry budget. Every answer takes time, so everything can cross with everything else.
//!
//! The judges in `judge.rs` see the same facts and the effects, and nothing of the schedule.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::BTreeMap;

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, ControlCommand, ControlState, CoordinateMode, Delivery,
    ErrorKind, InputGate, StreamState,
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
    LoseEvents,
    AuthorizationLost,
    /// The user calls the waiting receiver from the iPhone.
    Call,
    /// The next command ends with this delivery.
    Tap(Delivery),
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

/// The time, what the reducer got at once, and what it answered.
pub type Taped = (u64, Vec<Event>, Vec<Effect>);

/// What one transition showed, for the properties. They do not use the judges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub at_us: u64,
    pub fact: Option<Fact>,
    pub stream_fact: Option<StreamFact>,
    pub connects: Option<u64>,
    pub connect_count: usize,
    pub receives: Option<u64>,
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
    /// How long `disconnect` takes.
    pub disconnect_us: u64,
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
    queue: BTreeMap<(u64, u64), Next>,
    number: u64,
    link: Option<Link>,
    channel: Option<(BackendEventSender, BackendEventReceiver)>,
    delivery: Delivery,
    is_stopped: bool,
    /// A check or `connect` runs until then.
    busy_until_us: u64,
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
            disconnect_us: 20 * MS,
            control: ControlJudge::new(seed),
            stream: StreamJudge::new(seed),
            seen: Vec::new(),
            steps: 0,
            tape: None,
            moments: None,
            trace: None,
            queue: BTreeMap::new(),
            number: 0,
            link: None,
            channel: None,
            delivery: Delivery::BackendAcknowledged,
            is_stopped: false,
            busy_until_us: 0,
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

    pub fn run(&mut self, duration: u64) -> Result<(), String> {
        self.run_until(self.now + duration)
    }

    fn happen(&mut self, next: Next) -> Result<(), String> {
        match next {
            Next::Act(act) => self.perform(act),
            Next::Event(event) => {
                let fact = self.fact(&event);
                let stream_fact = self.stream_fact(&event);
                self.turn(vec![*event], fact, stream_fact)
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

    /// One transition, the judges and the answers of the world.
    fn turn(
        &mut self,
        events: Vec<Event>,
        fact: Option<Fact>,
        stream_fact: Option<StreamFact>,
    ) -> Result<(), String> {
        self.steps += 1;
        let before = self.sim.state.clone();
        if let Some(tape) = &mut self.tape {
            tape.push((self.now, events.clone(), Vec::new()));
        }
        let transition = reduce_batch(&before, events, self.now);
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
        let ignored = after.counters().ignored > before.counters().ignored;
        let has_lock = |state: &State| {
            let causes = state.closing_causes();
            causes.is_some_and(|causes| causes.contains(ClosingCause::DeviceLocked))
        };
        let is_locked = has_lock(after);
        let fact = fact.filter(|fact| !(ignored && fact.is_of_user()));
        // The rules of the evidence are those of S1.
        let stream_fact = stream_fact.filter(|_| !ignored);
        // A newer request replaced this release, and it goes on.
        let is_repeated = effects.iter().any(|e| matches!(e, Effect::Release { .. }));
        let fact = fact.filter(|fact| !(is_repeated && matches!(fact, Fact::Released(_))));
        if std::env::var_os("LINE").is_some() {
            let names: Vec<_> = effects.iter().map(|e| format!("{e:?}")).collect();
            println!("{} {fact:?} {stream_fact:?} -> {names:?}", self.now);
        }
        self.control
            .hear(self.now, fact, is_locked, after.doubt().is_some());
        self.control.look(self.now, &effects)?;
        self.control
            .compare(self.now, after.retry_status(Subsystem::Control), after)?;
        let is_live = after.snapshot().map(|view| view.presentation.stream);
        self.stream.hear(self.now, stream_fact, is_live);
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
            connect_count: 0,
            receives: None,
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
            ControlEvent::Connected { .. } => Some(Fact::Connected),
            ControlEvent::ConnectFailed(failure) => {
                Some(Fact::ConnectFailed(failure.kind, failure.retry_after_ms))
            }
            ControlEvent::CleanupFinished { result, .. } => Some(Fact::Released(
                result.map_err(|failure| (failure.kind, failure.retry_after_ms)),
            )),
            ControlEvent::StateRead { result, .. } => Some(Fact::Checked(match result {
                Ok(reading) => Ok(reading.health.observed_us),
                Err(failure) => Err((failure.kind, failure.retry_after_ms)),
            })),
            ControlEvent::Disconnected => Some(Fact::LinkClosed),
            ControlEvent::CommandFinished { .. } => Some(Fact::CommandEnded),
            _ => None,
        }
    }

    fn stream_fact(&self, event: &Event) -> Option<StreamFact> {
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
            StreamEvent::FramePresented(_) => Some(StreamFact::Picture),
            StreamEvent::PeriodicMessage { .. } => Some(StreamFact::Evidence),
            StreamEvent::TransportClosed => Some(StreamFact::Closed),
            StreamEvent::Fatal => Some(StreamFact::Fatal),
            _ => None,
        }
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
                    Some(link) => link.release.take().unwrap_or(Ok(())),
                };
                let event = ControlEvent::CleanupFinished {
                    cleanup_id,
                    attempt,
                    began_us: self.now,
                    result: result.map_err(Into::into),
                };
                self.plan_control(CALL_US, control_epoch, event);
            }
            Effect::ReadState {
                control_epoch,
                request_id,
                ..
            } => {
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
                self.busy_until_us = self.now + CALL_US;
                self.plan_control(CALL_US, control_epoch, event);
            }
            Effect::Disconnect { control_epoch, .. } => {
                self.seen.push((self.now, Seen::Disconnect));
                self.link.take_if(|link| link.epoch == control_epoch);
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
                self.show(stream_epoch, look, CALL_US);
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
                };
                self.plan_control(5 * MS, command.control_epoch, event);
            }
            Effect::DropCommand(command) => {
                let event = ControlEvent::CommandFinished {
                    sequence: command.sequence,
                    delivery: Delivery::Unknown,
                    error: None,
                };
                self.plan_control(0, command.control_epoch, event);
            }
            _ => {}
        }
    }

    fn connect(&mut self, epoch: u64) {
        let next = self.tries.get(self.tried).copied().unwrap_or(Try::GOOD);
        self.tried += 1;
        self.link = None;
        match next {
            Try::Fails { error, after_us } => {
                self.plan_control(after_us, epoch, ControlEvent::ConnectFailed(error.into()));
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
                };
                self.plan_control(CALL_US, epoch, event);
                self.busy_until_us = self.now + CALL_US;
                let ends_us = self.now + 2 * CALL_US + lasts_us;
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
        let Some(link) = self.link.filter(|_| self.reports_events) else {
            return Ok(());
        };
        if self.sim.state.control_epoch() != Some(link.epoch) {
            return Ok(());
        }
        let Some((sender, receiver)) = &mut self.channel else {
            return Ok(());
        };
        match kind {
            Some(kind) => sender.send(kind, self.now),
            None => sender.report_lost(1),
        }
        let event = Event::Control {
            session_id: self.sim.session,
            control_epoch: link.epoch,
            event: ControlEvent::Observed(Box::new(receiver.read())),
        };
        let fact = match kind {
            None => Some(Fact::EventsLost),
            Some(BackendEventKind::Disconnected) => {
                self.link = None;
                Some(Fact::Gone)
            }
            Some(BackendEventKind::DeviceUnlocked) => Some(Fact::Unlocked),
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
                | Act::LoseEvents
                | Act::AuthorizationLost
                | Act::Tap(_)
                | Act::Sleep(_)
        );
        if crosses && self.now <= self.busy_until_us {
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
            Act::AuthorizationLost => self.report(Some(BackendEventKind::AuthorizationLost)),
            Act::LoseEvents => self.report(None),
            Act::Call => {
                if let Some(epoch) = self.sim.state.stream_epoch() {
                    let look = self.looks.get(self.looked).copied().unwrap_or(Look::GOOD);
                    self.looked += 1;
                    self.show(epoch, look, 0);
                }
                Ok(())
            }
            Act::Tap(delivery) => self.tap(delivery),
            Act::Sleep(us) => {
                self.now += us;
                Ok(())
            }
        }
    }

    fn tap(&mut self, delivery: Delivery) -> Result<(), String> {
        let state = &self.sim.state;
        let (Some(stream), Some(control)) = (state.stream_epoch(), state.control_epoch()) else {
            return Ok(());
        };
        let confirmation = TargetConfirmation::for_test(self.sim.session, stream, control);
        self.turn(vec![Event::TargetConfirmed(confirmation)], None, None)?;
        if !self.sim.is_open() {
            return Ok(());
        }
        // Something moved on the phone, so what the user aims at is fresh.
        let mut frame = self.sim.next_frame();
        frame.received_us = self.now;
        let event = Event::Stream {
            session_id: self.sim.session,
            stream_epoch: stream,
            event: StreamEvent::FramePresented(frame),
        };
        self.turn(vec![event], None, Some(StreamFact::Picture))?;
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
