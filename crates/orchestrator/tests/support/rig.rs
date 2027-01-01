//! The real actor in virtual time, with the mock backend and simulated ports.
//!
//! Nothing here is evidence about a phone, a network or the scheduler of an operating
//! system. The rig writes down every call of the backend, every input of the reducer and
//! every effect, and checks what must hold in every run.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::{HashMap, VecDeque};
use std::future::{poll_fn, Future};
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use async_trait::async_trait;
use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, Capabilities, Clock, CommandAck, CommandEnvelope,
    CommandIdentity, ConnectContext, ControlCommand, ControlError, ControlState, CoordinateMode,
    Delivery, DeviceMetrics, ErrorKind, HealthReport, InputGate, OperationIsolation, Orientation,
    Phase, Reliability, SessionLifecycle,
};
use mirrorbridge_control::mock::{
    Fault, MockBackend, MockHandle, MockScript, Sleep, TraceStep, VirtualClock,
};
use mirrorbridge_control::{BackendEventReceiver, ControlBackend};
use mirrorbridge_orchestrator::{
    inbox, reduce_batch, Actor, ClosingCause, CommandOutcome, CommandResult, ControlEvent,
    ControlTarget, Crop, Effect, Event, EvidenceSupport, Frame, GeometrySnapshot, InboxSender,
    InputIdentity, OrientationReading, OrientationRecords, OrientationSource, PipelineHealth,
    Ports, RecoveryConfirmation, RecoveryQuestion, Refusal, Report, SenderAppearance, State,
    Statements, StreamEvent, Subsystem, TargetConfirmation, Timer, Transition, Turn, UiEvent,
    UserEvent,
};

#[path = "again.rs"]
pub mod again;
#[path = "past.rs"]
pub mod past;

use past::Fact;

use crate::support::{
    acknowledgement, area, capabilities, check_invariants, dpi, is_from_the_check, target,
    ALL_VERIFIED, E1_ON_REQUEST, MS, PORTRAIT_FRAME, SESSION, VERSIONS, YES,
};

/// A method of the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    Connect,
    Health,
    Metrics,
    Execute(CommandIdentity),
    Release,
    Disconnect,
}

/// What happened to a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// The method was called.
    Called,
    /// Its future returned.
    Returned,
    /// Its future was dropped before.
    Dropped,
}

/// Everything that happened, in one order. A judge needs nothing else.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Note {
    Call(Method, Mark),
    /// A command reached the backend. Its own time limit in microseconds, and whether the
    /// phone may hold something while it runs, by the word of the mock.
    Began(CommandIdentity, u64, bool),
    /// What the backend said about a command, and the kind of its error.
    Answer(CommandIdentity, Delivery, Option<ErrorKind>),
    /// The call that returns now has no result, only an error.
    Failed(Method),
    /// What a health check said about the lock.
    Locked(Option<bool>),
    /// Input opened or closed.
    Gate(bool),
    Ended(u128),
    /// What the reducer heard about the end of a command.
    Heard(CommandIdentity, Delivery, Option<ErrorKind>),
    /// The reducer heard that a command in doubt ended after all.
    OperationEnded,
    /// The reducer heard that input was lost.
    InputLost,
    /// The end of something was not sent, and not because input closed. Or a movement was not
    /// sent, and the end of its gesture waits behind it.
    LostEnd,
    /// A cleanup request and its attempt ended.
    Cleaned(u64, u32, bool),
    /// The one result of an input. `None`: it was not sent, or another
    /// command does its work.
    Result(InputIdentity, Option<CommandIdentity>),
    /// A test made something happen.
    Test(Deed),
}

/// What a judge of the heartbeat sees, in one order: the calls, what the backend answered,
/// and what the state showed after each turn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    Call(Method, Mark),
    /// The command that begins now has a position.
    Aimed,
    Report(HealthReport),
    /// What the backend answered to a question about the metrics.
    Measured(Option<DeviceMetrics>),
    Erred(Method, ErrorKind),
    /// The state changed.
    View(View),
    Test(Act),
}

/// The part of the state that others can see.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct View {
    pub epoch: Option<u64>,
    pub is_open: bool,
    pub is_ready: bool,
    pub is_locked: bool,
    pub failures: Option<u8>,
    pub attempt: Option<u64>,
    pub in_doubt: bool,
    pub revision: Option<u64>,
    pub metrics: Option<DeviceMetrics>,
}

impl View {
    fn of(state: &State) -> Self {
        Self {
            epoch: state.control_epoch(),
            is_open: is_open(state),
            is_ready: state
                .snapshot()
                .is_some_and(|view| view.control.state == ControlState::Ready),
            is_locked: state.is_closed_by(ClosingCause::DeviceLocked),
            failures: state.failed_checks(),
            attempt: state.needed_attempt(Subsystem::Control),
            in_doubt: state.doubt().is_some(),
            revision: state.capability_revision(),
            metrics: state.geometry().and_then(GeometrySnapshot::metrics),
        }
    }
}

/// What a test did, for the judge of the heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Lock,
    Unlock,
    /// Whatever was known about the connection has to be proven again.
    Unproven,
    /// The link is gone.
    Gone,
    /// The abilities are new, and only a check finds out.
    NewAbilities,
    Leave,
    Stop,
    /// The user holds something from now on, or lets go of it.
    Hold(bool),
    /// The process slept for so long, or every timer is so late from now on.
    Late(u64),
}

/// What a test did, for its judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deed {
    /// The inbox took a command.
    Submitted(InputIdentity),
    /// Something that closes input. `at_once`: a running command has no grace time.
    Closing { at_once: bool, in_the_gap: bool },
    /// The user stopped a live session.
    Stop(u128),
    /// The backend is done with the running command, and the actor is not polled right now.
    Ready,
    /// The link to the phone is gone.
    Gone,
    /// The user answered a question about the past.
    Answered,
}

/// What a backend does that ignores its own time limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stuck {
    pub connect: bool,
    pub health: bool,
    pub metrics: bool,
    pub execute: bool,
    pub release: bool,
    pub disconnect: bool,
}

/// A command reached the backend, or its error reached the reducer. The first two numbers
/// say how long the journal was and how many batches there were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub index: usize,
    pub batches: usize,
    pub at: u64,
    pub identity: CommandIdentity,
    /// D4 applies to it.
    pub is_new_effect: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub index: usize,
    /// How many events the batch had.
    pub events: usize,
    pub at: u64,
    pub identity: CommandIdentity,
    pub delivery: Delivery,
    pub kind: ErrorKind,
}

/// Submitted ends without a result, and how many of them each gesture has. The count is here
/// because looking through all of them after each transition took minutes in the long tests.
#[derive(Default)]
struct Ends {
    inputs: HashMap<InputIdentity, Option<u64>>,
    in_gesture: HashMap<u64, usize>,
}

impl Ends {
    fn insert(&mut self, input: InputIdentity, gesture: Option<u64>) {
        assert_eq!(
            self.inputs.insert(input, gesture),
            None,
            "an input ID is new"
        );
        if let Some(gesture) = gesture {
            *self.in_gesture.entry(gesture).or_default() += 1;
        }
    }

    fn remove(&mut self, input: &InputIdentity) {
        let Some(gesture) = self.inputs.remove(input).flatten() else {
            return;
        };
        let left = self.in_gesture.get_mut(&gesture).expect("it was counted");
        *left -= 1;
        if *left == 0 {
            self.in_gesture.remove(&gesture);
        }
    }

    fn has(&self, gesture: u64) -> bool {
        self.in_gesture.contains_key(&gesture)
    }
}

/// Everything that the test, the ports and the backend share.
#[derive(Default)]
pub struct Stage {
    pub journal: Vec<(u64, Note)>,
    pub starts: Vec<Start>,
    pub failures: Vec<Failure>,
    /// The number of batches up to the one that dispatched the command.
    pub dispatches: Vec<(usize, CommandIdentity)>,
    /// The same for the look that ended in a refusal.
    pub refusals: Vec<(usize, CommandIdentity, Refusal)>,
    pub calls: Vec<(u64, Method, Mark)>,
    /// What the judge of the past needs beside the journal.
    pub past: Vec<past::Entry>,
    /// The books about releases that are repeated on their own connection.
    pub again: again::Book,
    turn_count: usize,
    /// The rig began with a state that already had a past.
    pub is_resumed: bool,
    /// The user or the backend of this test says something that is not true.
    pub is_untrue: bool,
    /// How often the actor polled the future of a call.
    pub call_polls: usize,
    active: Option<Method>,
    pub overlaps: u32,
    /// The time of the last turn.
    turned_us: u64,
    /// The newest abilities that the connection has mentioned, on connecting or as news.
    revision: u64,
    /// When the last health check and the last release began: not before the last turn, and not
    /// after the mock was called. The test may move the clock in between.
    began_us: [(u64, u64); 2],
    /// When `connect` was called for the last time, and whether nothing could move the clock
    /// before the actor looked at it.
    connected_us: (u64, bool),

    /// The input of every transition.
    pub batches: Vec<(u64, Vec<Event>)>,
    pub turns: Vec<Turn>,
    /// Only the effects that reached a port.
    pub performed: Vec<(u64, Effect)>,
    pub results: Vec<(u64, CommandResult)>,
    pub clipboard: Vec<String>,
    /// Dispatched commands that the actor did not hand over, with the reason.
    pub withheld: Vec<(u64, CommandIdentity, Refusal)>,
    pub state: State,
    /// When input opened and closed.
    pub gates: Vec<(u64, bool)>,
    was_open: bool,
    /// When a session ended. The snapshot of an ended session says `Stopped`.
    pub ends: Vec<(u64, u128)>,
    pub keeps_batches: bool,
    /// Filled only if a judge asked for it.
    pub looks: Option<Vec<(u64, Look)>>,
    /// Notes nothing about the turns, so that a benchmark times only the actor.
    pub is_quiet: bool,

    pub stuck: Stuck,
    /// How long a call of `disconnect` takes at least.
    pub disconnect_us: u64,
    /// What the phone reports in the moment in which the next `disconnect` ends. The call is over
    /// when the actor looks at the channel again.
    pub last_words: Option<Fault>,
    /// How long these calls take before the mock answers.
    pub health_us: u64,
    pub metrics_us: u64,
    /// The backend knows the lock only from its events.
    pub hides_lock: bool,
    /// The next reports of the backend are changed in this way, at the given time.
    pub reports: VecDeque<Change>,
    /// The time of a call passes after the mock has answered and not before. So the call ends by
    /// itself while nobody polls the actor.
    pub asks_first: bool,
    /// The next reports say that the phone was observed at these times. The mock knows only the
    /// moment at which somebody polls it.
    pub made_us: VecDeque<u64>,
    /// Every health check fails with this error.
    pub health_fails: Option<ErrorKind>,
    /// Every read of the metrics fails, or finds none.
    pub metrics_fail: Option<Result<(), ErrorKind>>,
    /// The metrics that every read finds instead of those of the mock, without any event.
    pub metrics_are: Option<DeviceMetrics>,
    /// The abilities that the backend has from now on by its own word, without any event. The
    /// mock counts the revision up with every change, so it cannot contradict itself (CR-57).
    pub abilities_are: Option<Capabilities>,
    /// What the backend declares from now on instead of the word of its script. One object can
    /// serve several connections.
    pub isolation_is: Option<OperationIsolation>,
    /// The same for the longest time of each command.
    pub limit_of: Option<fn(&ControlCommand) -> Option<Duration>>,
    /// Happens while the backend is asked for that time, also beside a `hook`.
    pub on_question: Option<Hook>,
    /// How often the actor asked for that time.
    pub questions: usize,
    /// How often the actor asked the backend or a port for anything else that has no `Point`.
    pub getters: usize,
    /// The last question that no call has followed: how many commands were dispatched until then,
    /// and what it was about.
    question: Option<(usize, ControlCommand)>,
    /// The receiver confirms its end.
    pub receiver_stops: bool,
    pub shows_geometry: bool,
    /// `None`: no probe is answered.
    pub probe_latency: Option<u64>,
    pub orientation: Option<Orientation>,
    pub scripts: VecDeque<MockScript>,
    /// One entry for each backend object, also if several belong to the same phone.
    pub phones: Vec<MockHandle>,
    /// The next backend objects belong to the phone that is there already. Otherwise each one
    /// has a phone of its own, and nothing is pressed on that.
    pub is_same_phone: bool,
    /// Submitted ends that have no result yet, with their gestures.
    ends_of: Ends,
    /// The gestures of the submitted movements.
    moves_of: HashMap<InputIdentity, u64>,
    /// The next backends cannot be created.
    pub no_backend: Option<ErrorKind>,
    /// Runs whenever the actor reaches a [`Point`], without any lock of the rig.
    pub hook: Option<Hook>,
    /// Commands end only after `finish` was set. Otherwise the mock decides.
    pub is_manual: bool,
    /// Movements end after 2 ms without the mock, which only remembers 65,536 commands.
    pub is_light: bool,
    /// The next acknowledgement names another command.
    pub wrong_ack: bool,
    /// The next calls of these methods end like this after `planned_us`, whatever the mock would
    /// say. `Ok` lets the mock answer. Each method has a row of its own.
    pub planned: Vec<(Method, Result<(), ControlError>)>,
    /// 1 ms if nobody changes it.
    pub planned_us: u64,
    /// The next commands fail with these errors. If one says `NotSent`, the phone never
    /// hears of its command.
    pub errors: VecDeque<ControlError>,
    /// The running command fails with this error when it ends.
    pub fails_with: Option<ControlError>,
    finish: bool,
    finish_waker: Option<Waker>,
    pub outbox: Option<InboxSender>,
}

pub type Shared = Arc<Mutex<Stage>>;

/// Changes a health report that was made at this time.
pub type Change = fn(u64, &mut HealthReport);

/// A place in the code of the actor at which something else can happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Point {
    /// The application prepares the call of `connect`. The last look at the clock follows.
    Preparing,
    /// The actor has looked at the clock and is about to call `connect`.
    Calling,
    /// The backend is asked how long a command can act. Its own code runs, and that takes time.
    Asked,
    /// A call of the backend is about to begin.
    Called(Method),
    /// The future of a command was polled and is still pending. No waker of the inbox or the
    /// channel is registered for this poll yet.
    Polled,
    /// The clock is read: after the cutoff, after the registration of the wakers, or right
    /// before a command starts.
    Clock,
    /// The timer is set. The actor looked at everything and is about to sleep.
    Timer,
    /// The cutoff is over, and the reducer is about to run.
    Reducing,
    /// The reducer decided, and nothing was performed yet.
    Transitioned,
    /// A port performs an effect.
    Performing,
}

pub type Hook = Box<dyn FnMut(Point, &Shared) + Send>;

impl Stage {
    pub fn look(&mut self, at_us: u64, look: Look) {
        if let Some(looks) = &mut self.looks {
            looks.push((at_us, look));
        }
    }

    /// When the last health check began.
    pub fn check_began_us(&self) -> u64 {
        self.began_us[0].1
    }

    /// Only one command waits at a time, so the question is about the newest one. Nobody asks
    /// twice about the same command.
    fn asked(&mut self, command: &ControlCommand) {
        if self.is_quiet {
            return;
        }
        self.questions += 1;
        let dispatched = self.dispatches.len();
        let last = self.question.replace((dispatched, command.clone()));
        let is_new = last.is_none_or(|(before, _)| before < dispatched);
        assert!(is_new, "asked twice about one command");
    }

    /// The backend was asked about the command that waits for its start.
    pub fn has_asked(&self) -> bool {
        let last = self.question.as_ref();
        last.is_some_and(|(dispatched, _)| *dispatched == self.dispatches.len())
    }

    /// The backend was asked about this command, and about no other one since.
    fn was_asked(&mut self, command: &ControlCommand) {
        if self.is_quiet {
            return;
        }
        let expected = (self.dispatches.len(), command);
        let last = self.question.take();
        let last = last
            .as_ref()
            .map(|(dispatched, about)| (*dispatched, about));
        assert!(last == Some(expected), "started without its own question");
    }
}

fn reach(shared: &Shared, point: Point) {
    let hook = enter(shared).hook.take();
    if let Some(mut hook) = hook {
        hook(point, shared); // Points within it do not count.
        enter(shared).hook.get_or_insert(hook);
    }
}

/// Lets the running command end.
pub fn finish(shared: &Shared) {
    let waker = {
        let mut stage = enter(shared);
        stage.finish = true;
        stage.finish_waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// Pending until [`finish`].
async fn finished(shared: &Shared) {
    poll_fn(|cx| {
        {
            let mut stage = enter(shared);
            if std::mem::take(&mut stage.finish) {
                return Poll::Ready(());
            }
            stage.finish_waker = Some(cx.waker().clone());
        }
        reach(shared, Point::Polled);
        Poll::Pending
    })
    .await;
}

/// The clock of the actor.
pub struct Watch {
    clock: VirtualClock,
    shared: Shared,
}

impl Clock for Watch {
    fn now_us(&self) -> u64 {
        reach(&self.shared, Point::Clock);
        self.clock.now_us()
    }
}

fn enter(shared: &Shared) -> MutexGuard<'_, Stage> {
    // After a failed assertion, the calls still end.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

// --- The backend --------------------------------------------------------------------

/// Watches every call of the mock from outside.
struct Watched {
    inner: MockBackend,
    clock: VirtualClock,
    shared: Shared,
}

/// Notes the end of a call, also if its future is dropped.
struct Visit {
    clock: VirtualClock,
    shared: Shared,
    method: Method,
    returned: bool,
}

impl Visit {
    fn begin(watched: &Watched, method: Method) -> Self {
        {
            let mut stage = enter(&watched.shared);
            let now = watched.clock.now_us();
            stage.calls.push((now, method, Mark::Called));
            stage.journal.push((now, Note::Call(method, Mark::Called)));
            stage.look(now, Look::Call(method, Mark::Called));
            stage.overlaps += u32::from(stage.active.replace(method).is_some());
            let began_us = (stage.turned_us, now);
            match method {
                Method::Health => stage.began_us[0] = began_us,
                Method::Release => {
                    stage.began_us[1] = began_us;
                    stage.again.releasing(now);
                }
                Method::Connect => {
                    stage.connected_us = (now, stage.hook.is_none());
                    stage.again.connecting();
                }
                _ => {}
            }
        }
        reach(&watched.shared, Point::Called(method));
        Self {
            clock: watched.clock.clone(),
            shared: Arc::clone(&watched.shared),
            method,
            returned: false,
        }
    }

    fn end<T>(mut self, result: Result<T, ControlError>) -> Result<T, ControlError> {
        self.returned = true;
        if let Err(error) = &result {
            let now = self.clock.now_us();
            let note = Note::Failed(self.method);
            let mut stage = enter(&self.shared);
            stage.journal.push((now, note));
            stage.look(now, Look::Erred(self.method, error.kind));
        }
        result
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        let mark = if self.returned {
            Mark::Returned
        } else {
            Mark::Dropped
        };
        let mut stage = enter(&self.shared);
        let now = self.clock.now_us();
        stage.calls.push((now, self.method, mark));
        stage.journal.push((now, Note::Call(self.method, mark)));
        stage.look(now, Look::Call(self.method, mark));
        stage.active = None;
    }
}

impl Watched {
    fn is_stuck(&self, which: fn(&Stuck) -> bool) -> bool {
        which(&enter(&self.shared).stuck)
    }

    async fn wait(&self, duration: fn(&Stage) -> u64) {
        let duration = duration(&enter(&self.shared));
        if duration > 0 {
            self.clock.sleep(duration).await;
        }
    }

    fn planned(&self, method: Method) -> Result<(), ControlError> {
        let mut stage = enter(&self.shared);
        let found = stage.planned.iter().position(|(own, _)| *own == method);
        found.map_or(Ok(()), |index| stage.planned.remove(index).1)
    }

    fn note(&self, note: Note) {
        let now = self.clock.now_us();
        enter(&self.shared).journal.push((now, note));
    }
}

/// Counts how often the actor polls a call.
async fn counted<F: Future>(shared: Shared, call: F) -> F::Output {
    let mut call = pin!(call);
    poll_fn(|cx| {
        enter(&shared).call_polls += 1;
        call.as_mut().poll(cx)
    })
    .await
}

/// Runs a call of the mock. A stuck one does nothing at all and never returns.
macro_rules! visit {
    ($self:ident, $method:expr, $stuck:expr, $call:expr) => {{
        counted(Arc::clone(&$self.shared), async {
            let visit = Visit::begin($self, $method);
            let is_stuck = $self.is_stuck($stuck);
            if is_stuck {
                std::future::pending::<()>().await;
            }
            if let Err(error) = $self.planned($method) {
                let planned_us = enter(&$self.shared).planned_us;
                $self.clock.sleep(planned_us).await;
                return visit.end(Err(error));
            }
            let result = $call.await;
            visit.end(result)
        })
        .await
    }};
}

#[async_trait]
impl ControlBackend for Watched {
    fn kind(&self) -> BackendKind {
        enter(&self.shared).getters += 1;
        self.inner.kind()
    }

    fn capabilities(&self) -> Capabilities {
        let mut stage = enter(&self.shared);
        stage.getters += 1;
        let other = stage.abilities_are.clone();
        drop(stage);
        other.unwrap_or_else(|| self.inner.capabilities())
    }

    async fn connect(&mut self, context: ConnectContext) -> Result<Capabilities, ControlError> {
        reach(&self.shared, Point::Calling);
        let called = Fact::Connecting(context.control_epoch);
        enter(&self.shared).fact(self.clock.now_us(), called);
        let result = visit!(
            self,
            Method::Connect,
            |s| s.connect,
            self.inner.connect(context)
        );
        if result.is_ok() {
            let isolation = self.operation_isolation();
            let now = self.clock.now_us();
            enter(&self.shared).fact(now, Fact::Connected(isolation));
        }
        result
    }

    async fn health_check(&mut self) -> Result<HealthReport, ControlError> {
        visit!(self, Method::Health, |s| s.health, async {
            let hides_lock = enter(&self.shared).hides_lock;
            let asks_first = enter(&self.shared).asks_first;
            self.wait(|stage| if stage.asks_first { 0 } else { stage.health_us })
                .await;
            let mut report = self.inner.health_check().await?;
            if asks_first {
                self.wait(|stage| stage.health_us).await;
            }
            if let Some(kind) = enter(&self.shared).health_fails {
                return Err(ControlError::not_sent(kind));
            }
            report.device_locked = report.device_locked.filter(|_| !hides_lock);
            let change = enter(&self.shared).reports.pop_front();
            if let Some(change) = change {
                change(self.clock.now_us(), &mut report);
            }
            if let Some(at_us) = enter(&self.shared).made_us.pop_front() {
                report.observed_us = at_us;
            }
            self.note(Note::Locked(report.device_locked));
            let now = self.clock.now_us();
            enter(&self.shared).look(now, Look::Report(report));
            Ok(report)
        })
    }

    async fn device_metrics(&mut self) -> Result<Option<DeviceMetrics>, ControlError> {
        visit!(self, Method::Metrics, |s| s.metrics, async {
            let asks_first = enter(&self.shared).asks_first;
            self.wait(|stage| {
                if stage.asks_first {
                    0
                } else {
                    stage.metrics_us
                }
            })
            .await;
            let metrics = self.inner.device_metrics().await?;
            if asks_first {
                self.wait(|stage| stage.metrics_us).await;
            }
            let (fails, other) = {
                let stage = enter(&self.shared);
                (stage.metrics_fail, stage.metrics_are)
            };
            let found = match fails {
                None => other.or(metrics),
                Some(Ok(())) => None,
                Some(Err(kind)) => return Err(ControlError::not_sent(kind)),
            };
            let now = self.clock.now_us();
            enter(&self.shared).look(now, Look::Measured(found));
            Ok(found)
        })
    }

    async fn execute(&mut self, command: CommandEnvelope) -> Result<CommandAck, ControlError> {
        counted(Arc::clone(&self.shared), self.carry_out(command)).await
    }

    async fn release_all(&mut self) -> Result<(), ControlError> {
        visit!(
            self,
            Method::Release,
            |s| s.release,
            self.inner.release_all()
        )
    }

    async fn disconnect(&mut self) -> Result<(), ControlError> {
        visit!(self, Method::Disconnect, |s| s.disconnect, async {
            let duration = enter(&self.shared).disconnect_us;
            self.clock.sleep(duration).await;
            let (shared, mut closing) = (&self.shared, self.inner.disconnect());
            // The mock answers after its latency, so this poll is the last one.
            let (clock, latency_us) = (&self.clock, MockScript::default().latency_us);
            let ends_us = clock.now_us().saturating_add(latency_us);
            poll_fn(|cx| {
                if clock.now_us() >= ends_us {
                    last_words(shared);
                }
                closing.as_mut().poll(cx)
            })
            .await
        })
    }

    fn take_events(&mut self) -> Option<BackendEventReceiver> {
        self.inner.take_events()
    }

    fn operation_isolation(&self) -> OperationIsolation {
        let mut stage = enter(&self.shared);
        stage.getters += 1;
        let other = stage.isolation_is;
        drop(stage);
        other.unwrap_or_else(|| self.inner.operation_isolation())
    }

    fn longest_operation(&self, command: &ControlCommand) -> Option<Duration> {
        let (other, on_question) = {
            let mut stage = enter(&self.shared);
            stage.asked(command);
            (stage.limit_of, stage.on_question.take())
        };
        reach(&self.shared, Point::Asked);
        if let Some(mut on_question) = on_question {
            on_question(Point::Asked, &self.shared);
            enter(&self.shared).on_question.get_or_insert(on_question);
        }
        other.map_or_else(
            || self.inner.longest_operation(command),
            |limit_of| limit_of(command),
        )
    }
}

fn last_words(shared: &Shared) {
    let (words, phone) = {
        let mut stage = enter(shared);
        (stage.last_words.take(), stage.phones.last().cloned())
    };
    if let Some((fault, phone)) = words.zip(phone) {
        phone.inject(fault);
    }
}

/// Whether the phone holds something during the command, or its end is all about that.
fn touches(command: &ControlCommand) -> bool {
    match command {
        ControlCommand::Tap { .. }
        | ControlCommand::Scroll { .. }
        | ControlCommand::MoveRelative { .. }
        | ControlCommand::Text { .. }
        | ControlCommand::ClipboardRead
        | ControlCommand::ClipboardWrite { .. } => false,
        ControlCommand::Swipe { .. }
        | ControlCommand::LongPress { .. }
        | ControlCommand::MultiTouch { .. }
        | ControlCommand::Touch { .. }
        | ControlCommand::PointerButton { .. }
        | ControlCommand::Key { .. }
        | ControlCommand::CancelGesture { .. }
        | ControlCommand::ReleaseAll => true,
    }
}

/// The commands to which D4 applies (ADR-0002, point 6).
fn is_new_effect(command: &ControlCommand) -> bool {
    match command {
        ControlCommand::Tap { .. }
        | ControlCommand::Text { .. }
        | ControlCommand::Swipe { .. }
        | ControlCommand::LongPress { .. }
        | ControlCommand::MultiTouch { .. }
        | ControlCommand::Scroll { .. }
        | ControlCommand::ClipboardRead
        | ControlCommand::ClipboardWrite { .. } => true,
        ControlCommand::PointerButton { pressed, .. } | ControlCommand::Key { pressed, .. } => {
            *pressed
        }
        ControlCommand::Touch { contact, .. } => contact.phase == Phase::Down,
        ControlCommand::MoveRelative { .. }
        | ControlCommand::CancelGesture { .. }
        | ControlCommand::ReleaseAll => false,
    }
}

/// The command names a place on the phone.
fn is_aimed(command: &ControlCommand) -> bool {
    match command {
        ControlCommand::Tap { .. }
        | ControlCommand::Swipe { .. }
        | ControlCommand::LongPress { .. }
        | ControlCommand::MultiTouch { .. }
        | ControlCommand::Touch { .. }
        | ControlCommand::Scroll { at: Some(_), .. } => true,
        ControlCommand::Scroll { at: None, .. }
        | ControlCommand::MoveRelative { .. }
        | ControlCommand::PointerButton { .. }
        | ControlCommand::Key { .. }
        | ControlCommand::Text { .. }
        | ControlCommand::CancelGesture { .. }
        | ControlCommand::ClipboardRead
        | ControlCommand::ClipboardWrite { .. }
        | ControlCommand::ReleaseAll => false,
    }
}

fn is_movement(command: &ControlCommand) -> bool {
    match command {
        ControlCommand::MoveRelative { .. } => true,
        ControlCommand::Touch { contact, .. } => contact.phase == Phase::Move,
        _ => false,
    }
}

/// Whether the phone keeps something that is wrong if it never hears of the command.
fn matters_when_lost(command: &ControlCommand) -> bool {
    match command {
        ControlCommand::PointerButton { pressed, .. } | ControlCommand::Key { pressed, .. } => {
            !pressed
        }
        ControlCommand::Touch { contact, .. } => {
            matches!(contact.phase, Phase::Up | Phase::Cancel)
        }
        ControlCommand::CancelGesture { .. } => true,
        _ => false,
    }
}

impl Watched {
    async fn carry_out(&mut self, command: CommandEnvelope) -> Result<CommandAck, ControlError> {
        let identity = command.identity();
        {
            let mut stage = enter(&self.shared);
            let start = Start {
                index: stage.journal.len(),
                batches: stage.batches.len(),
                at: self.clock.now_us(),
                identity,
                is_new_effect: is_new_effect(&command.command),
            };
            stage.starts.push(start);
            stage.finish_waker = None;
            stage.was_asked(&command.command);
        }
        let visit = Visit::begin(self, Method::Execute(identity));
        if is_aimed(&command.command) {
            enter(&self.shared).look(self.clock.now_us(), Look::Aimed);
        }
        let own_us = u64::from(command.command.timeout_ms()) * MS;
        let pressed = enter(&self.shared).phones.last().map(MockHandle::pressed);
        let may_hold = pressed.is_some_and(|count| count > 0) || touches(&command.command);
        self.note(Note::Began(identity, own_us, may_hold));
        let (is_stuck, is_manual, error) = {
            let mut stage = enter(&self.shared);
            (
                stage.stuck.execute,
                stage.is_manual,
                stage.errors.pop_front(),
            )
        };
        let is_light = enter(&self.shared).is_light;
        let mut result = match error {
            None if is_light && matches!(command.command, ControlCommand::MoveRelative { .. }) => {
                self.clock.sleep(2 * MS).await;
                Ok(CommandAck {
                    control_epoch: identity.control_epoch,
                    sequence: identity.sequence,
                    delivery: Delivery::BackendAcknowledged,
                    completed_us: self.clock.now_us(),
                    clipboard_text: None,
                })
            }
            Some(error) if error.delivery == Delivery::NotSent => {
                self.clock.sleep(MS).await;
                Err(error)
            }
            Some(error) => self.inner.execute(command).await.and(Err(error)),
            None => self.inner.execute(command).await,
        };
        if let (true, Ok(ack)) = (enter(&self.shared).wrong_ack, &mut result) {
            ack.sequence += 1;
        }
        if is_stuck {
            std::future::pending::<()>().await;
        }
        if is_manual {
            finished(&self.shared).await;
        }
        if let Some(error) = enter(&self.shared).fails_with.take() {
            result = Err(error);
        }
        let (delivery, kind) = match &result {
            Ok(ack) => (ack.delivery, None),
            Err(error) => (error.delivery, Some(error.kind)),
        };
        self.note(Note::Answer(identity, delivery, kind));
        visit.end(result)
    }
}

// --- The ports ----------------------------------------------------------------------

pub struct Alarm {
    clock: VirtualClock,
    sleep: Option<Sleep>,
    shared: Shared,
    /// The timer fires this much too late.
    pub late_us: Arc<Mutex<u64>>,
}

impl Timer for Alarm {
    fn set(&mut self, at_us: Option<u64>, waker: &Waker) {
        let late = *self.late_us.lock().expect("no panic");
        self.sleep = at_us.map(|at| self.clock.sleep_until(at.saturating_add(late)));
        if let Some(sleep) = &mut self.sleep {
            let mut cx = Context::from_waker(waker);
            if Pin::new(sleep).poll(&mut cx).is_ready() {
                waker.wake_by_ref();
            }
        }
        reach(&self.shared, Point::Timer);
    }
}

pub struct Desk {
    clock: VirtualClock,
    shared: Shared,
    mode: CoordinateMode,
}

impl Desk {
    fn send(&self, event: Event) {
        send(&self.shared, event);
    }
}

/// Sends without holding the lock of the rig, because the inbox wakes the actor.
fn send(shared: &Shared, event: Event) {
    let outbox = enter(shared).outbox.clone();
    if let Some(outbox) = outbox {
        let _ = outbox.send(event);
    }
}

impl Ports for Desk {
    fn backend(&mut self, target: &ControlTarget) -> Result<Box<dyn ControlBackend>, ErrorKind> {
        let mut stage = enter(&self.shared);
        if let Some(kind) = stage.no_backend {
            return Err(kind);
        }
        stage.fact(self.clock.now_us(), Fact::Backend(*target));
        if let Some(phone) = stage.phones.last().filter(|_| stage.is_same_phone).cloned() {
            stage.phones.push(phone.clone());
            drop(stage);
            return Ok(Box::new(Watched {
                inner: phone.another_backend(),
                clock: self.clock.clone(),
                shared: Arc::clone(&self.shared),
            }));
        }
        let script = stage.scripts.pop_front().unwrap_or(MockScript {
            capabilities: capabilities(self.mode),
            ..MockScript::default()
        });
        let (inner, phone) = MockBackend::new(script, &self.clock);
        stage.phones.push(phone);
        drop(stage);
        Ok(Box::new(Watched {
            inner,
            clock: self.clock.clone(),
            shared: Arc::clone(&self.shared),
        }))
    }

    fn device_ref(&mut self, _: &ControlTarget) -> String {
        reach(&self.shared, Point::Preparing);
        "synthetic-device".into()
    }

    fn orientations(&mut self) -> [Option<OrientationReading>; 2] {
        let mut stage = enter(&self.shared);
        stage.getters += 1;
        let orientation = stage.orientation;
        drop(stage);
        let observed_us = self.clock.now_us();
        let reading = orientation.map(|orientation| OrientationReading {
            source: OrientationSource::Interface,
            orientation,
            reliability: Reliability::Reported,
            observed_us,
        });
        [None, reading]
    }

    fn perform(&mut self, effect: Effect) {
        reach(&self.shared, Point::Performing);
        let now = self.clock.now_us();
        let (stops, shows, latency) = {
            let mut stage = enter(&self.shared);
            stage.performed.push((now, effect));
            let fact = match effect {
                Effect::AskRecovery(question) => Some(Fact::Asked(question)),
                Effect::WithdrawRecovery { request_id, .. } => Some(Fact::Withdrawn(request_id)),
                Effect::Report(Report::DoubtEnded(path)) => Some(Fact::Ended(path)),
                Effect::Report(Report::ReleaseConfirmed) => Some(Fact::Confirmed),
                _ => None,
            };
            if let Some(fact) = fact {
                stage.fact(now, fact);
            }
            if let Effect::AskRecovery(_) = effect {
                let session = stage.state.snapshot().map(|view| view.session_id);
                let epochs = (stage.state.stream_epoch(), stage.state.control_epoch());
                let (session, stream) = session.zip(epochs.0).expect("a session");
                let control = epochs.1.expect("a connection");
                let needed = TargetConfirmation::for_test(session, stream, control);
                stage.fact(now, Fact::AskedFor(needed));
            }
            (
                stage.receiver_stops,
                stage.shows_geometry,
                stage.probe_latency,
            )
        };
        match effect {
            Effect::StopReceiver {
                session_id,
                stream_epoch,
            } if stops => self.send(Event::Stream {
                session_id,
                stream_epoch,
                event: StreamEvent::Stopped,
            }),
            Effect::PresentGeometry(request) if shows => self.send(acknowledgement(&request)),
            Effect::SendProbe {
                session_id,
                stream_epoch,
                probe_id,
            } => {
                let event = |event| Event::Stream {
                    session_id,
                    stream_epoch,
                    event,
                };
                self.send(event(StreamEvent::ProbeSent {
                    probe_id,
                    sent_us: now,
                }));
                if let Some(latency) = latency {
                    let shared = Arc::clone(&self.shared);
                    let answer = event(StreamEvent::ProbeAnswered { probe_id });
                    self.clock
                        .schedule(now + latency, move |_| send(&shared, answer));
                }
            }
            _ => {}
        }
    }

    fn clipboard(&mut self, _: CommandIdentity, text: String) {
        enter(&self.shared).clipboard.push(text);
    }

    fn withheld(&mut self, command: CommandIdentity, refusal: Refusal) {
        let now = self.clock.now_us();
        let mut stage = enter(&self.shared);
        let batches = stage.batches.len();
        stage.refusals.push((batches, command, refusal));
        stage.withheld.push((now, command, refusal));
    }

    fn reducing(&mut self, events: &[Event], now_us: u64) {
        {
            let mut stage = enter(&self.shared);
            if stage.is_quiet {
                return;
            }
            stage.turned_us = now_us;
            for event in events {
                stage.again.hear(event, now_us);
                if let Some((call, began_us)) = answers_a_call(event) {
                    let (first, last) = stage.began_us[call];
                    let is_right = first <= began_us && began_us <= last;
                    assert!(is_right, "{event:?} began in {first}..={last}");
                }
                if let Some(called_us) = answers_connect(event) {
                    // Never before the call, or a limit could be too short (CR-52). It is later
                    // only if something moved the clock during the first poll.
                    let (called, is_alone) = stage.connected_us;
                    let is_exact = is_alone && stage.no_backend.is_none();
                    let is_right = called <= called_us && called_us <= now_us;
                    assert!(is_right, "{event:?} was called at {called}");
                    assert!(!is_exact || called == called_us, "{event:?}, not {called}");
                }
                if let Event::ReceiverStarted { called_us, .. } = event {
                    // Only if the state does not know it, and never before the call.
                    let is_start =
                        |(_, e): &&(u64, Effect)| matches!(e, Effect::StartReceiver { .. });
                    let last = stage.performed.iter().rev().find(is_start);
                    let (called, _) = last.expect("a receiver");
                    let is_right = called <= called_us && *called_us <= now_us;
                    assert!(is_right, "{event:?} was called at {called}");
                }
                if let Some(failure) = failure(&stage, events.len(), event, now_us) {
                    stage.failures.push(failure);
                }
                if let Event::TargetConfirmed(confirmation) = event {
                    stage.fact(now_us, Fact::Looked(*confirmation));
                }
                if let Some(revision) = mentioned(event) {
                    let is_new = matches!(
                        event,
                        Event::Control {
                            event: ControlEvent::Connected { .. },
                            ..
                        }
                    );
                    stage.revision = if is_new {
                        revision
                    } else {
                        stage.revision.max(revision)
                    };
                }
                if let Some(fact) = learned(event, now_us, stage.revision) {
                    let has = |stage: &Stage, own| stage.past.iter().any(|e| e.fact == own);
                    if let Fact::Reported(command) = fact {
                        // Path A begins, so the connection has to prove itself again.
                        if has(&stage, Fact::Unknown(command)) && !has(&stage, fact) {
                            stage.look(now_us, Look::Test(Act::Unproven));
                        }
                    }
                    stage.fact(now_us, fact);
                }
                stage
                    .journal
                    .extend(heard(event).map(|note| (now_us, note)));
            }
            if stage.keeps_batches {
                stage.batches.push((now_us, events.to_vec()));
            }
        }
        reach(&self.shared, Point::Reducing);
    }

    fn transitioned(&mut self, state: &State, turn: &Turn) {
        if enter(&self.shared).is_quiet {
            return;
        }
        if let Err(broken) = check_invariants(state) {
            panic!("{broken}: {state:#?}");
        }
        let mut stage = enter(&self.shared);
        stage.turns.push(*turn);
        stage.turn_count += 1;
        // What ends comes before the next command, and what begins comes after it closes.
        let command = |state: &State| state.doubt().map(|doubt| doubt.command());
        let doubts = (command(&stage.state), command(state));
        let owners = (stage.state.release_owner(), state.release_owner());
        if doubts.0.is_some() && doubts.0 != doubts.1 {
            stage.fact(turn.now_us, Fact::Doubt(None));
        }
        if owners.0.is_some() && owners.0 != owners.1 {
            stage.fact(turn.now_us, Fact::Owes(None));
        }
        let results = state.results().iter().map(|result| (turn.now_us, *result));
        stage.results.extend(results);
        for result in state.results() {
            let sent = match result.outcome {
                CommandOutcome::Dispatched(identity) => Some(identity),
                CommandOutcome::NotSent(_) | CommandOutcome::MergedInto(_) => None,
            };
            let batches = stage.batches.len();
            stage.dispatches.extend(sent.map(|sent| (batches, sent)));
            let note = Note::Result(result.input, sent);
            stage.journal.push((turn.now_us, note));
            let is_loss = match result.outcome {
                CommandOutcome::NotSent(refusal) => !matches!(refusal, Refusal::GateClosed(_)),
                _ => false,
            };
            let is_end = stage.ends_of.inputs.contains_key(&result.input);
            let gesture = stage.moves_of.remove(&result.input);
            let has_end = gesture.is_some_and(|gesture| stage.ends_of.has(gesture));
            if is_loss && (is_end || has_end) {
                stage.journal.push((turn.now_us, Note::LostEnd));
            }
        }
        for result in state.results() {
            stage.ends_of.remove(&result.input);
        }
        let open = is_open(state);
        if std::mem::replace(&mut stage.was_open, open) != open {
            stage.gates.push((turn.now_us, open));
            if open {
                stage.again.opened();
            }
            stage.journal.push((turn.now_us, Note::Gate(open)));
        }
        if doubts.1.is_some() && doubts.0 != doubts.1 {
            stage.fact(turn.now_us, Fact::Doubt(doubts.1));
        }
        if owners.1.is_some() && owners.0 != owners.1 {
            stage.fact(turn.now_us, Fact::Owes(owners.1));
        }
        let ended = |state: &State| {
            let view = state.snapshot()?;
            (view.lifecycle == SessionLifecycle::Stopped).then_some(view.session_id)
        };
        if let Some(session) = ended(state).filter(|_| ended(&stage.state) != ended(state)) {
            stage.ends.push((turn.now_us, session));
            stage.journal.push((turn.now_us, Note::Ended(session)));
        }
        if stage.looks.is_some() && View::of(state) != View::of(&stage.state) {
            stage.look(turn.now_us, Look::View(View::of(state)));
        }
        stage.state = state.clone();
        drop(stage);
        reach(&self.shared, Point::Transitioned);
    }
}

/// The abilities that a new connection has, or that its backend reports as news.
fn mentioned(event: &Event) -> Option<u64> {
    let Event::Control { event, .. } = event else {
        return None;
    };
    match event {
        ControlEvent::Connected { capabilities, .. } => Some(capabilities.capability_revision),
        ControlEvent::Observed(snapshot) => match snapshot.capabilities.latest.as_ref()?.kind {
            BackendEventKind::CapabilitiesChanged {
                capability_revision,
            } => Some(capability_revision),
            _ => None,
        },
        _ => None,
    }
}

/// What an event says about a command in doubt or about a check.
fn learned(event: &Event, now_us: u64, revision: u64) -> Option<Fact> {
    let Event::Control {
        session_id,
        control_epoch,
        event,
    } = event
    else {
        return None;
    };
    let identity = |sequence| CommandIdentity {
        session_id: *session_id,
        control_epoch: *control_epoch,
        sequence,
    };
    match event {
        ControlEvent::CommandFinished {
            sequence,
            delivery: Delivery::Unknown,
            ..
        } => Some(Fact::Unknown(identity(*sequence))),
        ControlEvent::StateRead {
            result: Ok(reading),
            ..
        } if reading.health.device_locked == Some(true) => Some(Fact::FoundLocked),
        ControlEvent::StateRead {
            began_us, result, ..
        } => {
            let is_good = result.as_ref().is_ok_and(|reading| {
                let mode = reading.capabilities.coordinate_mode;
                let metrics = reading.metrics.filter(|_| !reading.are_metrics_late);
                let is_known = metrics.is_some_and(|metrics| metrics.validate().is_ok());
                let is_complete = !mode.accepts_absolute() || mode.accepts_relative() || is_known;
                let is_new = reading.capabilities.capability_revision >= revision;
                is_complete && is_new && is_from_the_check(&reading.health, *began_us, now_us)
            });
            (!is_good).then_some(Fact::BadCheck(*began_us))
        }
        ControlEvent::HealthChecked {
            began_us,
            health,
            capability_revision,
            ..
        } => {
            let is_new = *capability_revision >= revision;
            let is_good = is_new && is_from_the_check(health, *began_us, now_us);
            (!is_good).then_some(Fact::BadCheck(*began_us))
        }
        // Among lost events, the report is no proof.
        ControlEvent::Observed(snapshot)
            if snapshot.operation.new_events > 0 && snapshot.lost_events == 0 =>
        {
            match snapshot.operation.latest?.kind {
                BackendEventKind::OperationEnded { command_sequence } => {
                    Some(Fact::Reported(identity(command_sequence)))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn heard(event: &Event) -> Option<Note> {
    if let Event::InputLost { .. } = event {
        return Some(Note::InputLost);
    }
    let Event::Control {
        session_id,
        control_epoch,
        event,
    } = event
    else {
        return None;
    };
    match event {
        ControlEvent::CommandFinished {
            sequence,
            delivery,
            error,
            ..
        } => {
            let identity = CommandIdentity {
                session_id: *session_id,
                control_epoch: *control_epoch,
                sequence: *sequence,
            };
            Some(Note::Heard(
                identity,
                *delivery,
                error.map(|error| error.kind),
            ))
        }
        ControlEvent::Observed(snapshot) if snapshot.operation.new_events > 0 => {
            Some(Note::OperationEnded)
        }
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            result,
            ..
        } => Some(Note::Cleaned(*cleanup_id, *attempt, result.is_ok())),
        _ => None,
    }
}

fn failure(stage: &Stage, events: usize, event: &Event, at: u64) -> Option<Failure> {
    let Event::Control {
        session_id,
        control_epoch,
        event:
            ControlEvent::CommandFinished {
                sequence,
                delivery,
                error,
                ..
            },
    } = event
    else {
        return None;
    };
    Some(Failure {
        index: stage.journal.len(),
        events,
        at,
        identity: CommandIdentity {
            session_id: *session_id,
            control_epoch: *control_epoch,
            sequence: *sequence,
        },
        delivery: *delivery,
        kind: (*error)?.kind,
    })
}

fn is_open(state: &State) -> bool {
    let view = state.snapshot();
    view.is_some_and(|view| view.control.gate == InputGate::Open)
}

// --- The rig ------------------------------------------------------------------------

#[derive(Default)]
struct Wakes(AtomicU32);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

pub struct Rig {
    pub clock: VirtualClock,
    pub shared: Shared,
    pub outbox: InboxSender,
    pub late_us: Arc<Mutex<u64>>,
    actor: Pin<Box<dyn Future<Output = State> + Send>>,
    /// Size of the future of the actor in bytes. The calls of the mock have their own.
    pub future_size: usize,
    wakes: Arc<Wakes>,
    pub polls: u64,
    /// The most turns in one poll.
    pub most_turns: usize,
    /// Looks for lost wakeups whenever the actor sleeps.
    pub is_strict: bool,
    pub ended: Option<State>,
    pub session: u128,
    pub input_id: u64,
    pub frame_id: u64,
    pub support: EvidenceSupport,
    pub orientation: Option<Orientation>,
}

/// The backend itself answered a health check (0) or a release (1), which began then. The
/// actor speaks for a backend that does not answer, but it never says "locked".
fn answers_a_call(event: &Event) -> Option<(usize, u64)> {
    let Event::Control { event, .. } = event else {
        return None;
    };
    match event {
        ControlEvent::StateRead {
            began_us,
            result:
                Ok(_)
                | Err(mirrorbridge_orchestrator::Failure {
                    kind: ErrorKind::DeviceLocked,
                    ..
                }),
            ..
        }
        | ControlEvent::HealthChecked { began_us, .. } => Some((0, *began_us)),
        ControlEvent::CleanupFinished {
            began_us,
            result:
                Ok(())
                | Err(mirrorbridge_orchestrator::Failure {
                    kind: ErrorKind::DeviceLocked,
                    ..
                }),
            ..
        } => Some((1, *began_us)),
        _ => None,
    }
}

/// When the backend was called, as the answer of `connect` says.
const fn answers_connect(event: &Event) -> Option<u64> {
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

impl Rig {
    pub fn new(mode: CoordinateMode, change: impl FnOnce(&mut MockScript)) -> Self {
        Self::resume(State::new(), 1_000_000, mode, change)
    }

    pub fn resume(
        state: State,
        start_us: u64,
        mode: CoordinateMode,
        change: impl FnOnce(&mut MockScript),
    ) -> Self {
        let mut script = MockScript {
            capabilities: capabilities(mode),
            ..MockScript::default()
        };
        change(&mut script);
        let clock = VirtualClock::new();
        clock.advance_to(start_us);
        let is_resumed = state != State::new();
        let (outbox, inbox) = inbox();
        let shared: Shared = Arc::new(Mutex::new(Stage {
            hides_lock: false,
            receiver_stops: true,
            shows_geometry: true,
            keeps_batches: true,
            planned_us: MS,
            probe_latency: Some(20 * MS),
            orientation: Some(Orientation::Portrait),
            scripts: VecDeque::from([script]),
            outbox: Some(outbox.clone()),
            is_resumed,
            ..Stage::default()
        }));
        let late_us = Arc::new(Mutex::new(0));
        let timer = Alarm {
            clock: clock.clone(),
            shared: Arc::clone(&shared),
            sleep: None,
            late_us: Arc::clone(&late_us),
        };
        let ports = Desk {
            clock: clock.clone(),
            shared: Arc::clone(&shared),
            mode,
        };
        let watch = Watch {
            clock: clock.clone(),
            shared: Arc::clone(&shared),
        };
        let actor = Actor::new(state, inbox, watch, timer, ports).run();
        Self {
            clock,
            shared,
            outbox,
            late_us,
            future_size: size_of_val(&actor),
            actor: Box::pin(actor),
            wakes: Arc::default(),
            polls: 0,
            most_turns: 0,
            is_strict: false,
            ended: None,
            session: SESSION,
            input_id: 0,
            frame_id: 0,
            support: E1_ON_REQUEST,
            orientation: Some(Orientation::Portrait),
        }
    }

    /// A session in which everything works and input is open.
    pub fn active(mode: CoordinateMode, change: impl FnOnce(&mut MockScript)) -> Self {
        let mut rig = Self::new(mode, change);
        rig.open();
        rig
    }

    pub fn open(&mut self) {
        self.send(Event::VersionsChanged(Some(VERSIONS)));
        let records = OrientationRecords::for_test(VERSIONS, ALL_VERIFIED);
        self.send(Event::RecordsChanged(Some(records)));
        self.start();
        self.go_live();
        self.run(1_000 * MS);
        self.confirm();
        self.run(MS);
        assert!(
            self.is_open(),
            "{:?}\n{}",
            self.state().closing_causes(),
            self.story()
        );
    }

    /// The last inputs and effects, for a failure. It contains only synthetic data.
    pub fn story(&self) -> String {
        let stage = self.stage();
        let skipped = stage.batches.len().saturating_sub(12);
        let batches = stage.batches.iter().skip(skipped);
        let batches = batches.map(|(at, events)| format!("{at}: {events:?}\n"));
        let skipped = stage.calls.len().saturating_sub(12);
        let calls = stage.calls.iter().skip(skipped);
        let calls = calls.map(|(at, method, mark)| format!("{at}: {method:?} {mark:?}\n"));
        let skipped = stage.performed.len().saturating_sub(12);
        let effects = stage.performed.iter().skip(skipped);
        let effects = effects.map(|(at, effect)| format!("{at}: {effect:?}\n"));
        batches.chain(calls).chain(effects).collect()
    }

    pub fn start(&mut self) {
        let session_id = self.session;
        self.send(Event::Start {
            session_id,
            control: Some(target()),
            retry_seed: 0x4D42_0B35,
        });
        self.ui(UiEvent::AreaChanged(Some(area(800.0, 1200.0))));
        self.ui(UiEvent::DpiChanged(dpi(96)));
        self.settle();
    }

    pub fn go_live(&mut self) {
        self.run(MS); // The picture is younger than every change before.
        self.stream(StreamEvent::SenderConnected {
            support: self.support,
            same_device: None,
            appearance: SenderAppearance::default(),
        });
        self.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
        self.frame();
        self.settle();
    }

    pub fn next_frame(&mut self) -> Frame {
        self.frame_id += 1;
        Frame {
            frame_id: self.frame_id,
            received_us: self.now(),
            geometry_revision: 1,
            size: PORTRAIT_FRAME,
            crop: Crop {
                left_px: 0,
                top_px: 0,
                size: PORTRAIT_FRAME,
            },
            random_access: true,
        }
    }

    pub fn frame(&mut self) {
        let frame = self.next_frame();
        self.stream(StreamEvent::FramePresented(frame));
    }

    // --- Time ---------------------------------------------------------------

    pub fn now(&self) -> u64 {
        self.clock.now_us()
    }

    /// One poll, whether or not somebody woke the actor.
    pub fn poll_once(&mut self) {
        if self.ended.is_some() {
            return;
        }
        self.polls += 1;
        let turns = self.stage().turns.len();
        let waker = Waker::from(Arc::clone(&self.wakes));
        let mut cx = Context::from_waker(&waker);
        if let Poll::Ready(state) = self.actor.as_mut().poll(&mut cx) {
            self.ended = Some(state);
        }
        let turns = self.stage().turns.len() - turns;
        self.most_turns = self.most_turns.max(turns);
    }

    /// How often the actor was woken since the last call.
    pub fn take_wakes(&self) -> u32 {
        self.wakes.0.swap(0, Ordering::SeqCst)
    }

    /// Polls as long as somebody wakes the actor. The time stays.
    pub fn settle(&mut self) {
        if self.polls == 0 {
            self.poll_once();
        }
        let mut rounds = 0;
        while self.take_wakes() > 0 {
            self.poll_once();
            rounds += 1;
            assert!(rounds < 10_000, "the actor runs hot");
        }
        let late_us = *self.late_us.lock().expect("no panic");
        if self.is_strict && late_us == 0 {
            // Whoever finds something to do without a wakeup has lost one.
            let hook = self.stage().hook.take();
            let turns = self.stage().turns.len();
            self.poll_once();
            self.stage().hook = hook;
            let found = self.stage().turns.len() - turns;
            assert_eq!(found, 0, "a lost wakeup\n{}", self.story());
            assert_eq!(self.take_wakes(), 0, "an idle actor wakes itself");
        }
    }

    /// Lets the time pass. The actor is polled only when somebody wakes it.
    pub fn run(&mut self, duration: u64) {
        let end = self.now() + duration;
        self.run_until(end);
    }

    pub fn run_until(&mut self, end: u64) {
        self.settle();
        while let Some(at) = self.next_timer(end) {
            self.clock.advance_to(at);
            self.settle();
        }
        self.clock.advance_to(end);
        self.settle();
    }

    /// The time of the next timer of anybody, found without running it.
    fn next_timer(&self, end: u64) -> Option<u64> {
        self.clock.next_timer_us().filter(|at| *at <= end)
    }

    /// The process sleeps. The world goes on, and nobody polls the actor.
    pub fn stall(&mut self, duration: u64) {
        self.clock.advance_by(duration);
        self.settle();
    }

    /// The world goes on, and the actor hears nothing of it yet. So it hears everything until the
    /// next [`settle`](Self::settle) in one turn of its loop.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn sleep(&mut self, duration: u64) {
        self.clock.advance_by(duration);
    }

    // --- Events -------------------------------------------------------------

    pub fn send(&self, event: Event) {
        self.outbox.send(event).expect("the inbox takes it");
    }

    /// Makes sure that the reconnect has started, whatever its schedule says.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn attempt(&mut self, subsystem: Subsystem) {
        self.settle();
        let state = self.state();
        if let Some(attempt_id) = state.needed_attempt(subsystem) {
            self.send(Event::AttemptDue {
                session_id: SESSION,
                subsystem,
                attempt_id,
            });
        } else {
            assert!(
                super::support::reconnects(&state, subsystem),
                "a reconnect is needed"
            );
        }
    }

    pub fn user(&self, event: UserEvent) {
        self.send(Event::User {
            session_id: self.session,
            event,
        });
    }

    pub fn ui(&self, event: UiEvent) {
        self.send(Event::Ui {
            session_id: self.session,
            event,
        });
    }

    pub fn stream(&self, event: StreamEvent) {
        self.send(Event::Stream {
            session_id: self.session,
            stream_epoch: self.state().stream_epoch().unwrap_or(1),
            event,
        });
    }

    pub fn confirm(&self) {
        let state = self.state();
        self.send(Event::TargetConfirmed(TargetConfirmation::for_test(
            self.session,
            state.stream_epoch().expect("a stream"),
            state.control_epoch().expect("a connection"),
        )));
    }

    /// The user confirms the target, if there is something to look at.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn confirm_if_connected(&self) {
        let state = self.state();
        if state.stream_epoch().is_some() && state.control_epoch().is_some() {
            self.confirm();
        }
    }

    /// What the user is asked now.
    pub fn question(&self) -> Option<RecoveryQuestion> {
        self.state().recovery()?.question
    }

    /// The user answers a question.
    pub fn answer_recovery(
        &self,
        question: RecoveryQuestion,
        operation: Statements,
        release: Statements,
    ) {
        let answer = RecoveryConfirmation::new(question, operation, release);
        let is_complete = |own: Statements| own.is_affected_phone && own.has_stopped;
        let now = self.now();
        self.stage().fact(
            now,
            Fact::Answered {
                question,
                operation: question.operation().is_some() && is_complete(operation),
                release: question.release().is_some() && is_complete(release),
            },
        );
        self.note(Deed::Answered);
        self.send(Event::RecoveryConfirmed(Box::new(answer)));
    }

    /// The user looks at the phone and confirms everything that is asked.
    pub fn confirm_recovery(&self) {
        let question = self.question().expect("a question");
        self.answer_recovery(question, YES, YES);
    }

    pub fn fault(&self, fault: Fault) {
        self.phone().inject(fault);
    }

    // --- Commands -----------------------------------------------------------

    pub fn envelope(&self, gesture_id: Option<u64>, command: ControlCommand) -> CommandEnvelope {
        let created_us = self.now();
        let stage = self.stage(); // A copy of the state for each command costs too much.
        let state = &stage.state;
        CommandEnvelope {
            session_id: self.session,
            control_epoch: state.control_epoch().unwrap_or(1),
            geometry_epoch: state.geometry_epoch().unwrap_or(1),
            capability_revision: state.capability_revision().unwrap_or(1),
            sequence: 0,
            gesture_id,
            created_us,
            deadline_us: u64::MAX,
            command,
        }
    }

    /// The window submits a command that it just created. The actor is not polled.
    pub fn submit(
        &mut self,
        gesture_id: Option<u64>,
        command: ControlCommand,
    ) -> Result<u64, Refusal> {
        self.input_id += 1;
        let input = InputIdentity {
            session_id: self.session,
            input_id: self.input_id,
        };
        if matters_when_lost(&command) {
            self.stage().ends_of.insert(input, gesture_id);
        } else if let Some(gesture) = gesture_id.filter(|_| is_movement(&command)) {
            self.stage().moves_of.insert(input, gesture);
        }
        let envelope = Box::new(self.envelope(gesture_id, command));
        let event = Event::Command {
            stream_epoch: self.stage().state.stream_epoch().unwrap_or(1),
            input_id: self.input_id,
            envelope,
        };
        self.outbox.send(event).map(|()| self.input_id)
    }

    /// Submits a command and lets the actor take it.
    pub fn give(&mut self, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
        self.run(1); // Not in the moment in which input opened.
        let id = self.submit(gesture_id, command).expect("there is room");
        self.settle();
        id
    }

    /// Submits a command and waits until it runs. It may need a fresh picture first.
    pub fn begin(&mut self, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
        let id = self.give(gesture_id, command);
        for _ in 0..60 {
            if self.outcome(id).is_some() {
                break;
            }
            self.run(MS);
        }
        assert!(self.identity(id).is_some(), "{:?}", self.outcome(id));
        id
    }

    // --- Results ------------------------------------------------------------

    pub fn stage(&self) -> MutexGuard<'_, Stage> {
        enter(&self.shared)
    }

    pub fn state(&self) -> State {
        self.stage().state.clone()
    }

    /// The phone behind the newest backend.
    pub fn phone(&self) -> MockHandle {
        self.stage().phones.last().expect("a backend").clone()
    }

    pub fn is_open(&self) -> bool {
        is_open(&self.stage().state)
    }

    pub fn is_live(&self) -> bool {
        let view = self.stage().state.snapshot();
        view.is_some_and(|view| view.lifecycle != SessionLifecycle::Stopped)
    }

    pub fn has(&self, cause: ClosingCause) -> bool {
        self.stage().state.is_closed_by(cause)
    }

    pub fn outcome(&self, input_id: u64) -> Option<CommandOutcome> {
        let input = InputIdentity {
            session_id: self.session,
            input_id,
        };
        let stage = self.stage();
        let mut own = stage.results.iter().filter(|(_, r)| r.input == input);
        let outcome = own.next().map(|(_, result)| result.outcome);
        assert!(own.next().is_none(), "one result for each command");
        outcome
    }

    /// Why the actor did not hand over a command that was dispatched.
    pub fn withheld(&self, input_id: u64) -> Option<Refusal> {
        let identity = self.identity(input_id)?;
        let stage = self.stage();
        let mut own = stage.withheld.iter().filter(|(_, id, _)| *id == identity);
        let refusal = own.next().map(|(.., refusal)| *refusal);
        assert!(own.next().is_none(), "one reason for each command");
        refusal
    }

    pub fn refusal(&self, input_id: u64) -> Option<Refusal> {
        match self.outcome(input_id) {
            Some(CommandOutcome::NotSent(refusal)) => Some(refusal),
            _ => None,
        }
    }

    pub fn identity(&self, input_id: u64) -> Option<CommandIdentity> {
        match self.outcome(input_id) {
            Some(CommandOutcome::Dispatched(identity)) => Some(identity),
            _ => None,
        }
    }

    /// What the reducer heard about the end of a dispatched command.
    pub fn delivery(&self, input_id: u64) -> Option<Delivery> {
        let identity = self.identity(input_id)?;
        let mut all = self.stage().deliveries().remove(&identity)?;
        assert_eq!(all.len(), 1, "one end for each command");
        all.pop()
    }

    /// The times of the calls of a method, after `clear`.
    pub fn times(&self, matches: impl Fn(Method) -> bool, mark: Mark) -> Vec<u64> {
        let stage = self.stage();
        let calls = stage.calls.iter();
        let own = calls.filter(|(_, method, m)| matches(*method) && *m == mark);
        own.map(|(at, ..)| *at).collect()
    }

    pub fn calls(&self, method: Method) -> usize {
        self.times(|m| m == method, Mark::Called).len()
    }

    /// The cleanup IDs and attempts whose end the reducer heard of since `start`.
    pub fn cleanups(&self, start: u64) -> Vec<(u64, u32)> {
        let stage = self.stage();
        let batches = stage.batches.iter().filter(|(at, _)| *at >= start);
        let events = batches.flat_map(|(_, events)| events);
        let ends = events.filter_map(|event| match event {
            Event::Control {
                event:
                    ControlEvent::CleanupFinished {
                        cleanup_id,
                        attempt,
                        ..
                    },
                ..
            } => Some((*cleanup_id, *attempt)),
            _ => None,
        });
        ends.collect()
    }

    pub fn executions(&self) -> usize {
        self.times(|m| matches!(m, Method::Execute(_)), Mark::Called)
            .len()
    }

    pub fn reports(&self, report: Report) -> usize {
        let stage = self.stage();
        let own = stage.performed.iter();
        own.filter(|(_, e)| *e == Effect::Report(report)).count()
    }

    pub fn steps(&self) -> Vec<TraceStep> {
        let trace = self.phone().trace();
        trace.iter().map(|entry| entry.step).collect()
    }

    /// Forgets the calls and effects so far, but not the input of the reducer.
    pub fn clear(&self) {
        let mut stage = self.stage();
        stage.calls.clear();
        stage.performed.clear();
        stage.gates.clear();
        stage.turns.clear();
    }

    /// Tells the judge of the heartbeat what the test does now.
    pub fn act(&self, act: Act) {
        let now = self.now();
        self.stage().look(now, Look::Test(act));
    }

    pub fn note(&self, deed: Deed) {
        let now = self.now();
        self.stage().journal.push((now, Note::Test(deed)));
    }

    /// What must hold at the end of every run.
    pub fn check(&self) {
        let stage = self.stage();
        assert_eq!(stage.overlaps, 0, "two calls at the same time");
        for phone in &stage.phones {
            let counters = phone.counters();
            assert_eq!(counters.duplicate_dispatches, 0);
            assert_eq!(counters.expired_dispatches, 0);
        }
        let mut executed = HashMap::new();
        for (_, method, mark) in &stage.calls {
            if let (Method::Execute(identity), Mark::Called) = (method, mark) {
                let count = executed.entry(*identity).or_insert(0);
                *count += 1;
                assert_eq!(*count, 1, "sent twice");
            }
        }
        let deliveries = stage.deliveries();
        for deliveries in deliveries.values() {
            assert_eq!(deliveries.len(), 1, "one end for each command");
        }
        for (_, identity, refusal) in &stage.withheld {
            assert!(!executed.contains_key(identity), "withheld: {refusal:?}");
            let delivery = deliveries.get(identity);
            assert!(delivery.is_some_and(|d| d[..] == [Delivery::NotSent]));
        }
        for turn in &stage.turns {
            assert!(turn.events <= mirrorbridge_orchestrator::MAX_BATCH_EVENTS);
            assert!(turn.effects <= mirrorbridge_orchestrator::MAX_BATCH_EFFECTS);
        }
        if !stage.is_resumed && !stage.is_quiet {
            stage
                .judge_past()
                .unwrap_or_else(|broken| panic!("{broken}"));
        }
    }

    /// The same inputs at the same times give the same state, without the actor.
    pub fn check_replay(&self) {
        let stage = self.stage();
        let mut state = State::new();
        for (now_us, events) in &stage.batches {
            let Transition { next, effects } = reduce_batch(&state, events.clone(), *now_us);
            let dispatches = effects.iter().filter(|e| matches!(e, Effect::Dispatch(_)));
            assert!(dispatches.count() <= 1);
            state = next;
        }
        let _ = state.take_outgoing();
        assert!(state.same_core(&stage.state), "the replay ends elsewhere");
        assert_eq!(state.results(), stage.state.results());
    }
}

impl Stage {
    /// The journal begins here. Nothing is left from before.
    pub fn forget_journal(&mut self) {
        self.journal.clear();
        self.past.retain(|entry| {
            use Fact::{Backend, Connected, Connecting, Looked};
            matches!(
                entry.fact,
                Backend(_) | Connecting(_) | Connected(_) | Looked(_)
            )
        });
        for entry in &mut self.past {
            entry.index = 0;
        }
    }

    pub fn is_calling(&self) -> bool {
        self.active.is_some()
    }

    /// The running command waits only for [`finish`].
    pub fn awaits_finish(&self) -> bool {
        matches!(self.active, Some(Method::Execute(_))) && self.finish_waker.is_some()
    }

    pub fn deliveries(&self) -> HashMap<CommandIdentity, Vec<Delivery>> {
        let mut all: HashMap<CommandIdentity, Vec<Delivery>> = HashMap::new();
        for event in self.batches.iter().flat_map(|(_, events)| events) {
            if let Event::Control {
                session_id,
                control_epoch,
                event:
                    ControlEvent::CommandFinished {
                        sequence, delivery, ..
                    },
            } = event
            {
                let identity = CommandIdentity {
                    session_id: *session_id,
                    control_epoch: *control_epoch,
                    sequence: *sequence,
                };
                all.entry(identity).or_default().push(*delivery);
            }
        }
        all
    }
}
