//! The reducer. See the description of one transition in the crate documentation.

mod dispatch;
mod recovery;
mod repeat;

use mirrorbridge_contracts::{
    CommandEnvelope, ControlState, CoordinateMode, Counter, Delivery, DeviceMetrics, ErrorKind,
    HealthReport, RecoveryReason, SessionLifecycle, StreamState,
};
use mirrorbridge_control::{BackendPolicy, CommandValidator, EventSnapshot};

#[cfg(feature = "test-fixtures")]
use crate::admission::admit_to;
use crate::admission::Refusal;
use crate::cleanup::{Call, Cleanup, Returned};
use crate::control::{Control, EndReport, Link, RunningCommand, Validation};
use crate::effect::{Effect, PresentationRequest, Report, MAX_BATCH_EFFECTS, MAX_EFFECTS};
#[cfg(feature = "test-fixtures")]
use crate::event::Subsystem;
use crate::event::{
    ControlEvent, ControlTarget, Event, Failure, StateReading, StreamEvent, UiEvent, UserEvent,
    MAX_BATCH_EVENTS,
};
use crate::gate::{ClosingCause, ClosingCauses};
use crate::geometry::{
    Comparison, Geometry, GeometryReading, OrientationReading, Request, Surroundings,
};
use crate::heartbeat::CHECK_LIMIT_US;
use crate::liveness::{Frame, Liveness, RecoveryTarget};
use crate::queue::{CommandOutcome, CommandQueue, CommandResult, InputIdentity, Rules};
use crate::recovery::{self as past, Recovery};
use crate::repeat::Repeats;
use crate::retry::{PROOF_GAP_US, STALL_US};
use crate::state::{
    Core, EndedSession, EventCounters, Output, Session, State, Stream, StreamPhase, Teardown,
};

/// How long the teardown waits for a release. `[ASSUMPTION]`
pub const RELEASE_LIMIT_US: u64 = 1_000_000;
/// The session ends at most this long after the first `UserStop` (spec T20).
pub const STOP_LIMIT_US: u64 = 2_000_000;
/// How long a running command may go on after input closed for a reason that is known to be
/// harmless for it (ADR-0004, point 3). Every other reason ends it at once. `[ASSUMPTION]`
pub const GRACE_US: u64 = 500_000;
/// A receiver that waits for something specific gets it within this time: a sender after an
/// automatic start, and a picture after a sender (ADR-0006, ADR-0027). `[ASSUMPTION]`
const FIRST_FRAME_US: u64 = 5_000_000;

/// The result of one transition.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition<S, E> {
    /// The new state.
    pub next: S,
    /// What to do now, in this order.
    pub effects: Vec<E>,
}

/// How an event relates to the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// It is processed.
    Current,
    /// It belongs to another session, epoch or request.
    Stale,
    /// It belongs here, but has no meaning at this moment.
    Ignored,
}

impl Fit {
    fn when(current: bool, otherwise: Self) -> Self {
        if current {
            Self::Current
        } else {
            otherwise
        }
    }
}

/// Computes the next state. The same as [`reduce_batch`] with one event.
#[must_use]
pub fn reduce(state: &State, event: Event, now_us: u64) -> Transition<State, Effect> {
    let transition = transition(state, &mut [Some(event)], now_us);
    debug_assert!(
        transition.effects.len() <= MAX_EFFECTS,
        "{:?}",
        transition.effects
    );
    transition
}

/// Computes the next state for everything that is ready at the same moment (ADR-0004,
/// point 3). Without an event, only the time passes.
///
/// 1. If the running command ended, neither its time limit nor its grace time counts any
///    more, however late the caller is. A command that finished never becomes `Unknown`.
/// 2. Every deadline up to now is processed at its own time.
/// 3. The events follow, all of them at `now_us` and in a fixed order: the end of the
///    running command or a connection that was not made, `UserStop`, a new connection, what the
///    backend reported, everything else that can close input, and then what can open it.
///    Commands come last. So the order in which the caller found the events of different
///    sources cannot change the result. The events of one source keep the order in which it
///    sent them.
/// 4. After the last event, another backend may take the place of the old one, and at most
///    one command is dispatched. So everything in the batch is still about the old backend.
///
/// A confirmed target, a confirmed recovery, a retry and "authorized again" are answers of the
/// user to what the window showed. So they count only if they also fit the state before the batch.
///
/// If the next session starts in the batch, whatever ends the old one comes before the
/// start.
///
/// If every event belongs to something that is gone, nothing happens, and not even the time
/// passes (T21). A caller that also means the time adds [`Event::Tick`].
///
/// The caller limits the number of events to [`MAX_BATCH_EVENTS`]. The inbox and the channel
/// of the backend hold no more, so only a debug build checks it. A larger batch gives a
/// correct result, but no longer within [`MAX_BATCH_EFFECTS`].
#[must_use]
pub fn reduce_batch(
    state: &State,
    events: impl IntoIterator<Item = Event>,
    now_us: u64,
) -> Transition<State, Effect> {
    let mut events: Vec<Option<Event>> = events.into_iter().map(Some).collect();
    debug_assert!(events.len() <= MAX_BATCH_EVENTS, "{}", events.len());
    // The next session can start only after everything of the one that ends.
    let old = state.live_session();
    let starts = |event: &Event| matches!(event, Event::Start { .. });
    let old = old.filter(|_| events.iter().flatten().any(starts));
    let is_old = |event: &Event| old.is_some() && event.session() == old && !starts(event);
    // Stable, so that the events of one source keep their order.
    events.sort_by_key(|event| event.as_ref().map(|event| (!is_old(event), event.rank())));
    let transition = transition(state, &mut events, now_us);
    debug_assert!(
        transition.effects.len() <= MAX_BATCH_EFFECTS,
        "{:?}",
        transition.effects
    );
    transition
}

/// The only implementation of a transition. The events are in their final order.
fn transition(
    state: &State,
    events: &mut [Option<Event>],
    now_us: u64,
) -> Transition<State, Effect> {
    let mut next = State {
        core: state.core.clone(),
        counters: state.counters,
        output: Output::default(),
    };
    let mut effects = Vec::new();
    let is_stale = |event: &Option<Event>| {
        let event = event.as_ref();
        event.is_some_and(|event| fit(state, event) == Fit::Stale)
    };
    if !events.is_empty() && events.iter().all(is_stale) {
        for event in events.iter().flatten() {
            count_stale(&mut next, event);
        }
        return Transition { next, effects };
    }
    let now_us = now_us.max(next.core.now_us);
    let mut end = events.iter_mut().find(|event| ends_command(&next, event));
    while let Some(at_us) = due_deadline(&next, end.is_some(), now_us) {
        // The end of the session takes the command away, so its result comes before.
        let session = next.core.session.as_ref();
        let may_end = session.is_some_and(|session| session.teardown.is_some());
        let result = if may_end { end.take() } else { None };
        let result = result.and_then(Option::take);
        let moment = Moment {
            at_us,
            is_last: false,
            command_ended: end.is_some(),
        };
        advance(&mut next, moment, result, &mut effects);
    }
    let last = events.iter().rposition(Option::is_some);
    for (index, event) in events.iter_mut().enumerate() {
        let Some(event) = event.take() else { continue };
        let moment = Moment {
            at_us: now_us,
            is_last: Some(index) == last,
            command_ended: false,
        };
        let mut fits = fit(&next, &event);
        if fits == Fit::Current && event.answers_the_window() {
            fits = fit(state, &event);
        }
        let event = match fits {
            Fit::Current => Some(event),
            Fit::Stale => {
                count_stale(&mut next, &event);
                None
            }
            Fit::Ignored => {
                next.counters.ignored = next.counters.ignored.saturating_add(1);
                None
            }
        };
        if event.is_some() || moment.is_last {
            advance(&mut next, moment, event, &mut effects);
        }
    }
    if last.is_none() {
        let moment = Moment {
            at_us: now_us,
            is_last: true,
            command_ended: false,
        };
        advance(&mut next, moment, None, &mut effects);
    }
    effects.retain(|effect| is_of_use(&next.core, effect));
    Transition { next, effects }
}

/// The event says that the running command ended.
fn ends_command(state: &State, event: &Option<Event>) -> bool {
    event.as_ref().is_some_and(|event| {
        let is_end = matches!(
            event,
            Event::Control {
                event: ControlEvent::CommandFinished { .. },
                ..
            }
        );
        is_end && fit(state, event) == Fit::Current
    })
}

/// Counts an event of another session, epoch or request.
///
/// A new command of the last session gets its result, and its number is remembered. A
/// repeated one has its result already, and "not sent" could be wrong for it. Nothing is
/// known about a command of any other session, so it gets none.
fn count_stale(state: &mut State, event: &Event) {
    state.counters.stale = state.counters.stale.saturating_add(1);
    let Event::Command {
        input_id, envelope, ..
    } = event
    else {
        return;
    };
    let last = state.core.last.as_mut();
    let last = last.filter(|last| last.id == envelope.session_id);
    if let Some(last) = last.filter(|last| *input_id > last.last_input_id) {
        last.last_input_id = *input_id;
        let refusal = Refusal::Rejected(ErrorKind::StaleSession);
        state.output.results.push(CommandResult {
            input: InputIdentity {
                session_id: last.id,
                input_id: *input_id,
            },
            outcome: CommandOutcome::NotSent(refusal),
        });
    }
}

/// Whether an effect still has a purpose at the end of its transition. A deadline can ask
/// the receiver for something, and a later moment of the same transition ends the stream.
/// Its epoch stays the same then, so an executor could not tell.
///
/// This removes only work for a stream that is gone, and never something that stops,
/// releases or closes. A dispatch needs no check, because it comes after the event. The
/// requests of the geometry stay: they change nothing, and an old answer is stale.
fn is_of_use(core: &Core, effect: &Effect) -> bool {
    let (Effect::SendProbe { stream_epoch, .. }
    | Effect::RebuildDecoder { stream_epoch, .. }
    | Effect::RebuildRenderer { stream_epoch, .. }) = effect
    else {
        return true;
    };
    let running = core.session.as_ref().filter(|s| s.teardown.is_none());
    let stream = running.map(|session| &session.stream);
    let stream = stream.filter(|stream| stream.epoch == *stream_epoch);
    stream
        .and_then(Stream::liveness)
        .is_some_and(|liveness| match effect {
            Effect::SendProbe { probe_id, .. } => liveness.awaits_sending(*probe_id),
            _ => true,
        })
}

/// When the state changes next without an event, in monotonic microseconds.
///
/// Always later than the last event. `None` if only an event can change it.
#[must_use]
pub fn next_deadline(state: &State) -> Option<u64> {
    deadline(state, false)
}

/// The next deadline, if it is not later than now.
fn due_deadline(state: &State, command_ended: bool, now_us: u64) -> Option<u64> {
    deadline(state, command_ended).filter(|at_us| *at_us <= now_us)
}

/// Without the limit of the running command, if its end is already known.
fn deadline(state: &State, command_ended: bool) -> Option<u64> {
    let session = state.core.session.as_ref()?;
    let teardown = session.teardown.iter().flat_map(|teardown| {
        let release = (!teardown.disconnect_requested).then_some(teardown.release_until_us);
        release.into_iter().chain([teardown.deadline_us])
    });
    let stream = session
        .stream
        .liveness()
        .into_iter()
        .flat_map(Liveness::deadlines);
    let geometry = session.geometry.deadlines();
    let command = session.control.running.as_ref();
    let command = command.filter(|command| !command_ended && !command.is_dropped);
    let control = Some(&session.control).filter(|control| {
        session.teardown.is_none() && !control.is_checking() && !control.needs_user()
    });
    // No time for a check that waits for a read of the barrier: it runs already, and its end
    // brings the next transition.
    let heartbeat = control.and_then(|control| control.heartbeat.due_us());
    // A start that is due and has to wait for something else has no time. The end of what it
    // waits for brings the next transition.
    let running = Some(session).filter(|session| session.teardown.is_none());
    let retries = running.into_iter().flat_map(|session| {
        let stream = &session.stream;
        let first_frame = stream.show_until_us.into_iter();
        let own = stream.retry.deadlines().chain(first_frame);
        let control = &session.control;
        let repeat = control.repeats.due_us();
        own.chain(control.retry.deadlines()).chain(repeat)
    });
    teardown
        .chain(heartbeat)
        .chain(retries)
        .chain(command.map(RunningCommand::drop_at_us))
        .chain(past::deadlines(&state.core, session))
        .chain(stream)
        .chain(geometry)
        .chain(session.queue_deadlines())
        .filter(|at_us| *at_us > state.core.now_us)
        .min()
}

/// Compares the identity of an event with the state, and nothing else.
fn fit(state: &State, event: &Event) -> Fit {
    let core = &state.core;
    let id = match event {
        Event::Tick | Event::RecordsChanged(_) | Event::VersionsChanged(_) => return Fit::Current,
        Event::Start { session_id, .. } => {
            // An ID never comes back, or old results would count again.
            let reused = core.last.is_some_and(|last| last.id == *session_id);
            let refused = core.session.is_some() || core.exhausted || reused;
            return Fit::when(!refused, Fit::Ignored);
        }
        Event::User { session_id, .. }
        | Event::Ui { session_id, .. }
        | Event::Stream { session_id, .. }
        | Event::ReceiverStarted { session_id, .. }
        | Event::Control { session_id, .. }
        | Event::InputLost { session_id } => *session_id,
        #[cfg(feature = "test-fixtures")]
        Event::AttemptDue { session_id, .. } => *session_id,
        Event::TargetConfirmed(confirmation) => confirmation.session_id,
        Event::RecoveryConfirmed(confirmation) => confirmation.session_id(),
        Event::Command { envelope, .. } => envelope.session_id,
    };
    let Some(session) = core.session.as_ref().filter(|session| session.id == id) else {
        return Fit::Stale;
    };
    match event {
        Event::User { event, .. } => fit_user(session, event, core.exhausted),
        Event::Ui { event, .. } => fit_ui(session, event),
        Event::Stream {
            stream_epoch,
            event,
            ..
        } => {
            if *stream_epoch != session.stream.epoch {
                return Fit::Stale;
            }
            Fit::when(stream_accepts(session, event), Fit::Ignored)
        }
        Event::ReceiverStarted { stream_epoch, .. } => {
            Fit::when(*stream_epoch == session.stream.epoch, Fit::Stale)
        }
        Event::Control {
            control_epoch,
            event,
            ..
        } => {
            // Epoch 0 means that no connection was ever started.
            if *control_epoch != session.control.epoch || *control_epoch == 0 {
                return Fit::Stale;
            }
            fit_control(session, event)
        }
        #[cfg(feature = "test-fixtures")]
        Event::AttemptDue {
            subsystem,
            attempt_id,
            ..
        } => {
            let request = session.retry(*subsystem).automatic();
            let is_needed = request.is_some_and(|request| request.attempt_id == *attempt_id);
            Fit::when(is_needed && session.teardown.is_none(), Fit::Stale)
        }
        Event::TargetConfirmed(confirmation) => {
            let epochs = (confirmation.stream_epoch, confirmation.control_epoch);
            if epochs != (session.stream.epoch, session.control.epoch) {
                return Fit::Stale;
            }
            let both_present = session.control.connected && session.stream.liveness().is_some();
            // The user has chosen another target since, so this one is not meant any more.
            let is_leaving = session.control.is_leaving();
            Fit::when(both_present && !is_leaving, Fit::Ignored)
        }
        Event::RecoveryConfirmed(confirmation) => {
            // The question is gone as soon as anything that it depends on is different.
            if !confirmation.answers(session.recovery.question.as_ref()) {
                return Fit::Stale;
            }
            Fit::when(confirmation.parts() != (false, false), Fit::Ignored)
        }
        // A command with an old epoch is refused with a reason.
        Event::Command { .. }
        | Event::InputLost { .. }
        | Event::Tick
        | Event::Start { .. }
        | Event::RecordsChanged(_)
        | Event::VersionsChanged(_) => Fit::Current,
    }
}

fn fit_user(session: &Session, event: &UserEvent, exhausted: bool) -> Fit {
    let control = &session.control;
    let accepted = session.lifecycle() == SessionLifecycle::Running
        && match event {
            UserEvent::Stop => true,
            // Without new numbers, no connection can be told from an older one.
            _ if exhausted => false,
            UserEvent::SelectControl(target) => {
                control.replacement.or(control.target) != Some(*target)
            }
            UserEvent::RetryControl => {
                // One attempt at a time. The result of a running command comes first. A check
                // that waits for a failed release would wait for ever, so it counts for nothing.
                // Neither does a heartbeat, which comes back every second.
                let busy = control.connecting
                    || (control.connected && control.retry.trial_began_us().is_some())
                    || control.running.is_some()
                    || matches!(
                        control.validation,
                        Validation::Reading { is_proof: true, .. }
                    )
                    || control.is_leaving()
                    || (control.connected && session.cleanup.is_calling());
                // Never without authorization, and not without need. Nobody has to report that
                // the phone was unlocked, so the user can have it checked.
                let is_useful = match control.state {
                    ControlState::Unauthorized => false,
                    ControlState::Ready => control.locked,
                    _ => true,
                };
                control.epoch > 0 && !busy && is_useful
            }
            UserEvent::Reauthorized => control.state == ControlState::Unauthorized,
        };
    Fit::when(accepted, Fit::Ignored)
}

fn fit_ui(session: &Session, event: &UiEvent) -> Fit {
    let UiEvent::GeometryPresented {
        stream_epoch,
        control_epoch,
        geometry_epoch,
        geometry_revision,
        frame_id,
    } = event
    else {
        return Fit::Current;
    };
    let geometry = &session.geometry;
    let current = (
        session.stream.epoch,
        session.control.epoch,
        geometry.epoch(),
    );
    if (*stream_epoch, *control_epoch, *geometry_epoch) != current {
        return Fit::Stale;
    }
    Fit::when(
        geometry.awaits_presentation(*frame_id, *geometry_revision),
        Fit::Ignored,
    )
}

/// Whether the stream is in a state in which the event is possible.
fn stream_accepts(session: &Session, event: &StreamEvent) -> bool {
    let stream = &session.stream;
    match event {
        StreamEvent::SenderConnected { .. } => match stream.phase {
            // Before the receiver begins again, only the old one can report this.
            StreamPhase::Discovering => !stream.begins_again,
            // The same before the reconnect starts.
            StreamPhase::Recovering => stream.retry.request().is_none(),
            StreamPhase::Connected(_) | StreamPhase::Failed => false,
        },
        StreamEvent::Fatal => stream.phase != StreamPhase::Failed,
        StreamEvent::Stopped => session
            .teardown
            .is_some_and(|teardown| !teardown.stream_stopped),
        // Says nothing, in any state (ADR-0002, point 2).
        StreamEvent::Other(_) => false,
        StreamEvent::FramePresented(_)
        | StreamEvent::ProbeSent { .. }
        | StreamEvent::ProbeAnswered { .. }
        | StreamEvent::PeriodicMessage { .. }
        | StreamEvent::PipelineChanged(_)
        | StreamEvent::PipelineReported(_)
        | StreamEvent::FramesMissing
        | StreamEvent::GeometryRevised { .. }
        | StreamEvent::TransportClosed => stream.liveness().is_some(),
    }
}

/// The state after an error that only the user can remove (P-08). `None` for every other one.
const fn final_state(kind: ErrorKind) -> Option<ControlState> {
    match kind {
        ErrorKind::AuthExpired => Some(ControlState::Unauthorized),
        ErrorKind::PermissionDenied => Some(ControlState::Failed),
        ErrorKind::HardwareUnsupported
        | ErrorKind::ProtocolMismatch
        | ErrorKind::UnsupportedOperation => Some(ControlState::Unsupported),
        ErrorKind::DeviceLocked
        | ErrorKind::Timeout
        | ErrorKind::Transient
        | ErrorKind::TransportLost
        | ErrorKind::Cancelled
        | ErrorKind::Internal
        | ErrorKind::InvalidArgument
        | ErrorKind::InvalidSequence
        | ErrorKind::StaleSession
        | ErrorKind::StaleGeometry
        | ErrorKind::CapabilityChanged => None,
    }
}

/// Whether an answer that nobody waits for any more ends the connection.
///
/// If the connection has just ended by itself, only one thing is still news: that the next one
/// cannot work either until the user does something. A new connection has a new epoch, so this is
/// never about that one.
fn ends_connection(session: &Session, event: &ControlEvent) -> bool {
    session.teardown.is_none()
        && event.ends_link().is_some_and(|failure| {
            let needs_user = matches!(
                failure.kind,
                ErrorKind::AuthExpired
                    | ErrorKind::PermissionDenied
                    | ErrorKind::HardwareUnsupported
                    | ErrorKind::ProtocolMismatch
            );
            session.control.connected || needs_user
        })
}

fn fit_control(session: &Session, event: &ControlEvent) -> Fit {
    match fit_answer(session, event) {
        Fit::Current => Fit::Current,
        _ if only_brings_a_hint(session, event) => Fit::Current,
        other => other,
    }
}

/// The connection has ended, and a reconnect waits. A call that had not returned by then can
/// still say how long to wait (ADR-0026, point 6).
fn only_brings_a_hint(session: &Session, event: &ControlEvent) -> bool {
    let control = &session.control;
    let hint = event.failure().and_then(|failure| failure.retry_after_ms);
    let has_hint = hint.is_some_and(|ms| ms > 0);
    let is_unanswered = match event {
        ControlEvent::StateRead { request_id, .. } => control.is_unanswered(*request_id),
        ControlEvent::GeometryRead { request_id, .. } => session.geometry.was_read(*request_id),
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            ..
        } => session.cleanup.has_lost(Call {
            cleanup_id: *cleanup_id,
            attempt: *attempt,
        }),
        _ => false,
    };
    has_hint && is_unanswered && control.retry.automatic().is_some()
}

/// Whether the event is an answer that somebody waits for, or news.
fn fit_answer(session: &Session, event: &ControlEvent) -> Fit {
    let control = &session.control;
    match event {
        ControlEvent::Connected { .. }
        | ControlEvent::ConnectFailed { .. }
        | ControlEvent::ConnectWithheld => Fit::when(
            control.connecting && session.teardown.is_none(),
            Fit::Ignored,
        ),
        ControlEvent::Observed(_) => Fit::Current,
        #[cfg(feature = "test-fixtures")]
        ControlEvent::CommandDispatched(_) => Fit::Current,
        // An answer that nobody waits for any more can still show a lock, and only a proof ends
        // one (ADR-0003). A newer check may not be able to tell. An answer that ends the link is
        // final too, as long as there is one. And a call that failed says that the backend does
        // not work, whatever it was asked for. After the user has answered and the release has
        // worked, every check decides whether the answer still counts.
        ControlEvent::StateRead {
            request_id,
            began_us,
            ..
        }
        | ControlEvent::HealthChecked {
            request_id,
            began_us,
            ..
        } => {
            let is_live = control.connected && session.teardown.is_none();
            let has_failed = matches!(event, ControlEvent::StateRead { result: Err(_), .. });
            let is_news = (is_live && has_failed)
                || ends_connection(session, event)
                || session.recovery.tests_the_answer(*began_us);
            let counts = control.awaits_state(*request_id)
                || (is_news && control.is_unanswered(*request_id))
                || (event.shows_lock() && control.was_asked(*request_id));
            Fit::when(counts, Fit::Stale)
        }
        ControlEvent::GeometryRead { request_id, .. } => {
            let is_news = event.shows_lock() || ends_connection(session, event);
            let counts = session.geometry.awaits_read(*request_id)
                || (is_news && session.geometry.was_read(*request_id));
            Fit::when(counts, Fit::Stale)
        }
        ControlEvent::CleanupFinished {
            cleanup_id,
            attempt,
            ..
        } => {
            let call = Call {
                cleanup_id: *cleanup_id,
                attempt: *attempt,
            };
            // The end of the link does not make a final error less final either.
            let is_final = session.teardown.is_none()
                && event
                    .failure()
                    .is_some_and(|it| final_state(it.kind).is_some());
            let is_news = (event.shows_lock() || is_final) && session.cleanup.has_lost(call);
            Fit::when(session.cleanup.awaits(call) || is_news, Fit::Stale)
        }
        ControlEvent::CommandFinished { sequence, .. } => {
            let running = control.running.map(|running| running.identity.sequence);
            Fit::when(running == Some(*sequence), Fit::Stale)
        }
        ControlEvent::Disconnected => {
            let expected = session
                .teardown
                .is_some_and(|teardown| teardown.disconnect_requested && !teardown.disconnected);
            Fit::when(expected || control.link == Link::Closing, Fit::Ignored)
        }
    }
}

/// One moment of a transition.
#[derive(Debug, Clone, Copy)]
struct Moment {
    at_us: u64,
    /// Only the last moment can dispatch a command, because the caller lives in that one.
    /// Only this one replaces a connection, because the events before belong to the old one.
    is_last: bool,
    /// The result of the running command waits in the same transition, so its limit does
    /// not count any more.
    command_ended: bool,
}

/// One moment: an event or a deadline, and all its consequences.
fn advance(state: &mut State, moment: Moment, event: Option<Event>, effects: &mut Vec<Effect>) {
    // At the old time, because time alone can change what the user sees.
    let before = state.core.view();
    state.core.now_us = moment.at_us;
    let first = effects.len();
    let event = match event {
        Some(Event::Start {
            session_id,
            control,
            retry_seed,
        }) => {
            start(&mut state.core, session_id, control, retry_seed, effects);
            None
        }
        Some(Event::RecordsChanged(records)) => {
            let changed = std::mem::replace(&mut state.core.records, records) != records;
            changed.then_some(Event::RecordsChanged(records))
        }
        Some(Event::VersionsChanged(versions)) => {
            let changed = std::mem::replace(&mut state.core.versions, versions) != versions;
            changed.then_some(Event::VersionsChanged(versions))
        }
        other => other,
    };
    if let Some(session) = state.core.session.take() {
        let was_open = session.is_open();
        let mut step = Step {
            core: &mut state.core,
            counters: &mut state.counters,
            effects: &mut *effects,
            output: &mut state.output,
            needs_cleanup: false,
            is_urgent: false,
            s: session,
        };
        if let Some(event) = event {
            step.apply(event);
        }
        let ended = step.settle(was_open, moment);
        let session = step.s;
        if ended {
            state.core.last = Some(EndedSession {
                id: session.id,
                revision: session.revision.last(),
                last_input_id: session.queue.last_input_id,
            });
        } else {
            state.core.session = Some(session);
        }
    }
    effects[first..].sort_by_key(Effect::rank);
    if state.core.view() != before {
        count_change(&mut state.core);
    }
}

/// Increases the revision of the snapshot. At the maximum it stays there, and the
/// session ends its input like for every other counter.
fn count_change(core: &mut Core) {
    if let Some(session) = &mut core.session {
        core.exhausted |= session.revision.advance().is_none();
    } else if let Some(last) = &mut core.last {
        last.revision = last.revision.saturating_add(1);
    }
}

fn start(
    core: &mut Core,
    session_id: u128,
    control: Option<ControlTarget>,
    retry_seed: u64,
    effects: &mut Vec<Effect>,
) {
    let ids = &mut core.identifiers;
    // Without control, there is no choice that needs a number.
    let selection = control.map_or(Some(0), |_| ids.selection.advance());
    let (Some(stream_epoch), Some(geometry_epoch), Some(selection)) = (
        ids.stream_epoch.advance(),
        ids.geometry_epoch.advance(),
        selection,
    ) else {
        core.exhausted = true;
        return;
    };
    core.session = Some(Session {
        id: session_id,
        revision: Counter::new(),
        teardown: None,
        stream: Stream::new(stream_epoch, retry_seed),
        control: Control::new(control, selection, retry_seed),
        geometry: Geometry::new(geometry_epoch, core.now_us),
        cleanup: Cleanup::new(),
        recovery: Recovery::default(),
        causes: ClosingCauses::new(),
        opened_us: core.now_us,
        queue: CommandQueue::default(),
    });
    effects.push(Effect::StartReceiver {
        session_id,
        stream_epoch,
    });
}

/// The locked phone refused a call that began at this time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LockRefusal {
    called_us: u64,
    meanwhile: Meanwhile,
}

/// What else was heard while the refused call ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meanwhile {
    /// Nothing about the lock, so its end is still to come.
    Nothing,
    /// An unlock, and nobody knows which one was first. No other report of it follows.
    Unlock,
    /// Events were lost. If the unlock was one of them, no other report of it follows either
    /// (KI-36). But a loss is no unlock.
    Loss,
}

/// Which part of the control failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failed {
    Connect,
    Cleanup,
    Read,
    Command,
}

struct Step<'a> {
    /// Without the session, which is in `s`.
    core: &'a mut Core,
    counters: &'a mut EventCounters,
    effects: &'a mut Vec<Effect>,
    output: &'a mut Output,
    /// Something ended early while the gate was open (ADR-0003).
    needs_cleanup: bool,
    /// The running command must not delay what this event asks for: a release that the user
    /// can no longer do, or a check whether something worse happened (ADR-0015).
    is_urgent: bool,
    s: Session,
}

impl Step<'_> {
    fn apply(&mut self, event: Event) {
        match event {
            Event::Tick | Event::Start { .. } => {}
            Event::InputLost { .. } => self.input_lost(),
            Event::User { event, .. } => self.apply_user(event),
            Event::TargetConfirmed(_) => self.target_confirmed(),
            Event::RecoveryConfirmed(confirmation) => self.recovery_confirmed(&confirmation),
            Event::Ui { event, .. } => self.apply_ui(event),
            Event::Command {
                stream_epoch,
                input_id,
                envelope,
            } => self.submit(input_id, stream_epoch, *envelope),
            Event::Stream { event, .. } => self.apply_stream(event),
            Event::ReceiverStarted { called_us, .. } => {
                let called_us = called_us.min(self.core.now_us);
                self.s.stream.retry.called(called_us);
            }
            Event::Control { event, .. } => self.apply_control(event),
            #[cfg(feature = "test-fixtures")]
            Event::AttemptDue { subsystem, .. } => match subsystem {
                Subsystem::Stream => self.s.stream.retry.force(),
                Subsystem::Control => self.s.control.retry.force(),
            },
            Event::RecordsChanged(_) | Event::VersionsChanged(_) => {
                self.s.geometry.require_new_frame(self.core.now_us);
                self.restart_geometry();
            }
        }
    }

    // --- Shared steps -------------------------------------------------------

    fn is_running(&self) -> bool {
        self.s.teardown.is_none()
    }

    fn ignore(&mut self) {
        self.counters.ignored = self.counters.ignored.saturating_add(1);
    }

    fn report(&mut self, report: Report) {
        self.effects.push(Effect::Report(report));
    }

    fn next_request_id(&mut self) -> Option<u64> {
        let id = self.core.identifiers.request_id.advance();
        self.core.exhausted |= id.is_none();
        id
    }

    /// The only place that takes a new geometry epoch after the start.
    fn restart_geometry(&mut self) {
        if let Some(epoch) = self.core.identifiers.geometry_epoch.advance() {
            self.s.geometry.restart(epoch, self.core.now_us);
        } else {
            self.core.exhausted = true;
            self.s.geometry.stop();
        }
    }

    // --- User and window ----------------------------------------------------

    fn apply_user(&mut self, event: UserEvent) {
        match event {
            UserEvent::Stop => self.stop(),
            UserEvent::SelectControl(target) => self.select_control(target),
            UserEvent::RetryControl | UserEvent::Reauthorized => {
                // It starts at the end of the transition, or when the old link is closed.
                let now_us = self.core.now_us;
                if let Some(attempt_id) = self.next_request_id() {
                    let control = &mut self.s.control;
                    control.retry.plan_for_user(attempt_id, now_us);
                    // A check of the old connection says nothing about the next one.
                    control.validation = Validation::NotNeeded;
                    control.set(ControlState::Pairing, None);
                }
            }
        }
    }

    fn stop(&mut self) {
        let now_us = self.core.now_us;
        self.s.teardown = Some(Teardown {
            release_until_us: now_us.saturating_add(RELEASE_LIMIT_US),
            deadline_us: now_us.saturating_add(STOP_LIMIT_US),
            disconnect_requested: false,
            disconnected: false,
            stream_stopped: false,
        });
        self.s.stream.retry.cancel();
        self.s.stream.show_until_us = None;
        self.s.stream.begins_again = false;
        if let StreamPhase::Connected(liveness) = &mut self.s.stream.phase {
            liveness.stop_probes();
        }
        self.s.control.retry.cancel();
        self.s.control.replacement = None;
        self.s.control.validation = Validation::NotNeeded;
        self.effects.push(Effect::StopReceiver {
            session_id: self.s.id,
            stream_epoch: self.s.stream.epoch,
        });
    }

    /// The old backend cleans up first. [`advance_control`](Self::advance_control)
    /// replaces it after that.
    fn select_control(&mut self, target: ControlTarget) {
        let control = &mut self.s.control;
        control.target_confirmed = None;
        control.retry.renew();
        control.validation = Validation::NotNeeded;
        if control.epoch == 0 {
            let Some(selection) = self.core.identifiers.selection.advance() else {
                self.core.exhausted = true;
                return;
            };
            // Nothing was connected yet. The first picture starts the connection,
            // and the first connection may use the current frame (D3).
            control.target = Some(target);
            control.selection = selection;
            control.set(ControlState::Offline, None);
            return;
        }
        control.replacement = Some(target);
        control.set(ControlState::Pairing, None);
        self.s.geometry.forget_phone();
        self.s.geometry.require_new_frame(self.core.now_us);
        self.restart_geometry();
    }

    /// Something that the phone must hear is lost, and the event does not say what
    /// (ADR-0003, G3). A cleanup releases whatever is pressed. If something can be pressed,
    /// this may have been the only way to let go of it, so the cleanup does not wait.
    fn input_lost(&mut self) {
        self.needs_cleanup = true;
        let running = self.s.control.running.as_ref();
        self.is_urgent |= running.is_some_and(|command| command.may_hold);
    }

    fn apply_ui(&mut self, event: UiEvent) {
        let changed = match event {
            UiEvent::AreaChanged(area) => self.s.geometry.set_area(area),
            UiEvent::DpiChanged(dpi) => self.s.geometry.set_dpi(dpi),
            UiEvent::GeometryPresented { frame_id, .. } => {
                self.s.geometry.presented(frame_id);
                false
            }
        };
        if changed {
            self.restart_geometry();
        }
    }

    // --- Stream -------------------------------------------------------------

    fn apply_stream(&mut self, event: StreamEvent) {
        let now_us = self.core.now_us;
        match event {
            StreamEvent::SenderConnected {
                support,
                same_device,
                appearance: _, // Never a proof (D2).
            } => {
                self.s.stream.phase = StreamPhase::Connected(Liveness::new(support, now_us));
                self.s.stream.show_until_us = Some(now_us.saturating_add(FIRST_FRAME_US));
                self.s.stream.retry.end_span();
                if same_device.is_none() {
                    self.s.control.target_confirmed = None;
                }
                return;
            }
            StreamEvent::Fatal => {
                self.stream_gives_up();
                return;
            }
            StreamEvent::Stopped => {
                if let Some(teardown) = &mut self.s.teardown {
                    teardown.stream_stopped = true;
                }
                return;
            }
            StreamEvent::FramePresented(frame) => return self.frame_presented(frame),
            StreamEvent::GeometryRevised { revision } => {
                if self.s.geometry.revise(revision) {
                    self.restart_geometry();
                } else {
                    self.ignore();
                }
                return;
            }
            _ => {}
        }
        let StreamPhase::Connected(liveness) = &mut self.s.stream.phase else {
            return;
        };
        let used = match event {
            StreamEvent::ProbeSent { probe_id, sent_us } => {
                liveness.probe_sent(probe_id, sent_us, now_us)
            }
            StreamEvent::ProbeAnswered { probe_id } => liveness.probe_answered(probe_id, now_us),
            StreamEvent::PeriodicMessage { received_us } => {
                liveness.periodic_message(received_us, now_us)
            }
            StreamEvent::PipelineChanged(health) => {
                liveness.pipeline_changed(health);
                true
            }
            StreamEvent::PipelineReported(report) => {
                liveness.pipeline_reported(report, now_us);
                true
            }
            StreamEvent::FramesMissing => {
                liveness.frames_missing();
                true
            }
            StreamEvent::TransportClosed => {
                liveness.close_transport();
                true
            }
            _ => false,
        };
        if !used {
            self.ignore();
        }
    }

    fn frame_presented(&mut self, frame: Frame) {
        let StreamPhase::Connected(liveness) = &mut self.s.stream.phase else {
            return;
        };
        // A frame from the future would hide a loss of the connection.
        if frame.received_us > self.core.now_us || !liveness.frame_presented(frame) {
            return self.ignore();
        }
        self.s.stream.shown = true;
        if liveness.conditions(self.core.now_us).frame_valid == Some(true) {
            // The sender works. That is the end of the attempt, and it used one of the budget.
            self.s.stream.show_until_us = None;
            self.s.stream.retry.charge();
        }
        if self.s.geometry.frame_changes_geometry(&frame) {
            self.restart_geometry();
        }
        let around = surroundings(self.core, &self.s.stream, &self.s.control);
        self.s.geometry.count_frame(&frame, &around);
    }

    /// Only the user can go on with the stream, with a new session.
    fn stream_gives_up(&mut self) {
        let stream = &mut self.s.stream;
        stream.phase = StreamPhase::Failed;
        stream.retry.cancel();
        stream.show_until_us = None;
        stream.begins_again = false;
    }

    /// Starts an automatic reconnect of the stream.
    fn restart_stream(&mut self) {
        let now_us = self.core.now_us;
        if !self.s.stream.retry.start(now_us) {
            self.core.exhausted = true;
            return self.stream_gives_up();
        }
        // A broken picture is rebuilt while the old connection still exists.
        self.s.stream.phase = StreamPhase::Recovering;
        self.s.stream.show_until_us = Some(now_us.saturating_add(FIRST_FRAME_US));
        self.start_receiver();
    }

    /// A new receiver, whose events cannot be mistaken for those of the old one. This alone is
    /// no automatic reconnect: it can also wait for the user.
    fn start_receiver(&mut self) {
        let Some(epoch) = self.core.identifiers.stream_epoch.advance() else {
            self.core.exhausted = true;
            return self.stream_gives_up();
        };
        self.s.stream.epoch = epoch;
        self.effects.push(Effect::StartReceiver {
            session_id: self.s.id,
            stream_epoch: epoch,
        });
        self.s.geometry.forget_stream();
        self.restart_geometry();
    }

    // --- Control ------------------------------------------------------------

    fn apply_control(&mut self, event: ControlEvent) {
        if only_brings_a_hint(&self.s, &event) {
            self.hear_hint(event.failure());
            if fit_answer(&self.s, &event) != Fit::Current {
                return;
            }
        }
        self.listen_to_the_phone(&event);
        match event {
            ControlEvent::Connected {
                capabilities,
                reports_events,
                isolation,
                called_us,
            } => {
                let (id, control) = (self.s.id, &mut self.s.control);
                control.retry.called(called_us.min(self.core.now_us));
                let mut validator = CommandValidator::new(BackendPolicy {
                    reports_events,
                    allow_experimental: control.target.is_some_and(|t| t.allow_experimental),
                });
                validator.connected(id, control.epoch);
                control.connecting = false;
                control.connected = true;
                control.capabilities = Some(*capabilities);
                control.reports_events = reports_events;
                control.isolation = isolation;
                control.validator = Some(validator);
                control.heartbeat.begin(self.core.now_us);
                // Without authorization, only the user can go on.
                if !control.needs_user() {
                    control.validation = Validation::Needed;
                }
                // Something may still be pressed from before.
                self.begin_cleanup();
                self.restart_geometry();
            }
            ControlEvent::ConnectFailed { called_us, failure } => {
                let control = &mut self.s.control;
                control.retry.called(called_us.min(self.core.now_us));
                // After a timeout nobody knows what the backend holds. So the link closes like any
                // other one that failed, and the next start waits for that (KI-39).
                if failure.kind != ErrorKind::Timeout {
                    control.link = Link::Closed;
                }
                let is_locked = failure.kind == ErrorKind::DeviceLocked;
                let refusal = is_locked.then(|| {
                    self.device_locked(None);
                    let control = &self.s.control;
                    let began_us = control.retry.trial_began_us();
                    let called_us = began_us.unwrap_or(self.core.now_us);
                    LockRefusal {
                        called_us,
                        meanwhile: if control.was_unlocked_since(called_us) {
                            Meanwhile::Unlock
                        } else {
                            Meanwhile::Nothing // Nobody waits for a report without a connection.
                        },
                    }
                });
                self.control_failed(failure, Failed::Connect, refusal);
            }
            ControlEvent::ConnectWithheld => {
                let control = &mut self.s.control;
                control.retry.take_back();
                control.connecting = false;
                // An automatic start waits until the old link is closed, so there is none.
                control.link = Link::Closed;
                // The schedule decides again, and now it finds the end of the five minutes.
                self.need_attempt(self.core.now_us);
            }
            ControlEvent::Observed(snapshot) => self.observe(&snapshot),
            ControlEvent::HealthChecked {
                request_id,
                began_us,
                health,
                capability_revision,
            } => {
                let is_awaited = self.s.control.awaits_state(request_id);
                let event = ControlEvent::HealthChecked {
                    request_id,
                    began_us,
                    health,
                    capability_revision,
                };
                if !self.is_good_report(&health, capability_revision, began_us) {
                    self.check_was_bad(began_us);
                }
                if is_awaited {
                    self.health_checked(&event, &health, capability_revision, began_us);
                } else {
                    self.late_news(&event, began_us);
                }
            }
            ControlEvent::StateRead { request_id, .. }
                if !self.s.control.awaits_state(request_id) =>
            {
                self.s.control.check_ended(request_id);
                if let ControlEvent::StateRead {
                    began_us,
                    ref result,
                    ..
                } = event
                {
                    let is_good = result
                        .as_ref()
                        .is_ok_and(|reading| self.is_good_reading(reading, began_us));
                    if !is_good {
                        self.check_was_bad(began_us);
                    }
                    self.late_news(&event, began_us);
                }
            }
            ControlEvent::StateRead {
                request_id,
                began_us,
                result,
            } => {
                self.check_answered(request_id, began_us, result);
                self.answer_was_used();
            }
            ControlEvent::GeometryRead {
                request_id,
                reading,
            } => {
                if self.s.geometry.awaits_read(request_id) {
                    self.barrier_read(reading);
                }
                // The same answer can be about more than the metrics, also if a newer barrier
                // does not need them any more.
                if let Some(refusal) = reading.refusal {
                    self.late_news(&event, refusal.began_us);
                }
            }
            ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                began_us,
                result,
            } => {
                let call = Call {
                    cleanup_id,
                    attempt,
                };
                self.cleanup_finished(call, began_us, result);
            }
            #[cfg(feature = "test-fixtures")]
            ControlEvent::CommandDispatched(envelope) => {
                if admit_to(&self.s, &envelope, self.core.now_us).is_ok() {
                    self.dispatched(&envelope);
                } else {
                    self.ignore();
                    self.report(Report::InternalDefect);
                }
            }
            ControlEvent::CommandFinished {
                delivery,
                error,
                longest_us,
                ..
            } => {
                if let Some(command) = self.s.control.running.take() {
                    match delivery {
                        Delivery::Unknown => self.enter_doubt(command, longest_us),
                        Delivery::NotSent => self.not_sent(command),
                        // It was handed over and failed. Nobody knows which part of it the
                        // phone did, so everything is released.
                        Delivery::Submitted | Delivery::BackendAcknowledged => {
                            self.needs_cleanup |= error.is_some();
                        }
                    }
                    if let Some(failure) = error {
                        self.command_failed(failure);
                    }
                }
            }
            // Whatever used the link has ended before, unless the session was stopped.
            ControlEvent::Disconnected
                if !self.s.control.connected && !self.s.control.connecting =>
            {
                self.s.control.link = Link::Closed;
                if let Some(teardown) = &mut self.s.teardown {
                    teardown.disconnected = true;
                }
            }
            ControlEvent::Disconnected => {
                self.s.control.link = Link::Closed;
                self.connection_ended();
            }
        }
    }

    /// The answer to the check that the state waits for.
    fn check_answered(
        &mut self,
        request_id: u64,
        began_us: u64,
        result: Result<Box<StateReading>, Failure>,
    ) {
        let control = &mut self.s.control;
        control.check_ended(request_id);
        let is_proof = matches!(
            control.validation,
            Validation::Reading { is_proof: true, .. }
        );
        // Without absolute positions, a check has one part, so this answer brings its own
        // report. What an interrupted run said before does not matter.
        let has_parts = result
            .as_ref()
            .is_ok_and(|reading| reading.capabilities.coordinate_mode.accepts_absolute());
        let is_useless = has_parts && control.is_useless();
        let saw_unlock = control.saw_unlock();
        control.validation = Validation::NotNeeded;
        control.heartbeat.finished(began_us, self.core.now_us);
        match result {
            Ok(reading) => {
                let is_good = !is_useless && self.is_fresh(&reading.health, began_us);
                // Whatever else is wrong with the connection, the phone is locked.
                if reading.health.device_locked == Some(true) {
                    let is_certain = self.is_fresh(&reading.health, began_us);
                    self.locked_by_answer(began_us, saw_unlock, is_certain);
                }
                self.state_read(*reading, began_us, is_proof, is_good);
            }
            Err(failure) => {
                if failure.kind == ErrorKind::DeviceLocked {
                    // The connection works, and the next check finds out.
                    let control = &mut self.s.control;
                    control.owes_proof = is_proof;
                    control.retry.charge();
                    if control.since_loss(began_us).is_some() {
                        control.repeats.check_answered();
                    }
                    self.locked_by_answer(began_us, saw_unlock, true);
                    return;
                }
                if is_proof && failure.kind == ErrorKind::CapabilityChanged {
                    return self.not_proven_yet(failure);
                }
                self.check_failed(failure, is_proof);
            }
        }
    }

    /// What the error of a command says about its connection (spec section 2.5, CR-16).
    ///
    /// The result of the command is settled before, and nothing here changes it. Whatever
    /// forbids the next command closes input in this same moment. Nobody waits for an event
    /// or a health check that says the same again: a backend without events sends none.
    fn command_failed(&mut self, failure: Failure) {
        let is_leaving = self.s.control.is_leaving();
        match failure.kind {
            // Nobody knows when its call began, so it is no better than any report before.
            ErrorKind::DeviceLocked => self.device_locked(self.s.control.since_loss(0)),
            ErrorKind::AuthExpired => self.authorization_lost(),
            ErrorKind::TransportLost => {
                self.hear_hint(Some(failure));
                self.connection_failed();
            }
            // The backend works with another connection than the state.
            ErrorKind::StaleSession => {
                self.report(Report::InternalDefect);
                self.hear_hint(Some(failure));
                self.connection_failed();
            }
            // The link still works, so what is pressed can be released.
            ErrorKind::PermissionDenied if !is_leaving => self.needs_user(ControlState::Failed),
            ErrorKind::HardwareUnsupported | ErrorKind::ProtocolMismatch if !is_leaving => {
                self.needs_user(ControlState::Unsupported);
            }
            // Nobody knows when it changed, so the picture may be older than that, even if
            // the next reading looks the same.
            ErrorKind::StaleGeometry => self.phone_changed(None),
            // The abilities are not the ones that the command was made for.
            ErrorKind::CapabilityChanged | ErrorKind::UnsupportedOperation => self.check_again(),
            ErrorKind::Internal => {
                self.report(Report::InternalDefect);
                self.check_again();
            }
            // The backend disagrees about what is pressed.
            ErrorKind::InvalidSequence => {
                self.report(Report::InternalDefect);
                self.needs_cleanup = true;
            }
            ErrorKind::InvalidArgument => self.report(Report::InternalDefect),
            // These say nothing about the next command.
            ErrorKind::Transient | ErrorKind::Timeout | ErrorKind::Cancelled => {}
            // Another backend follows anyway.
            ErrorKind::PermissionDenied
            | ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch => {}
        }
    }

    /// The backend calls its own connection dead. Until the next one, nobody else can let go
    /// of what is pressed, and the link may still work. So one release is tried first (spec
    /// section 3.5, case A). [`advance_control`](Self::advance_control) ends the connection
    /// after that, whatever the release says.
    fn connection_failed(&mut self) {
        self.needs_cleanup = true;
        self.s.control.is_dying = true;
        let is_leaving = self.s.control.is_leaving();
        if !is_leaving && !self.s.control.needs_user() {
            let reason = self.recovery_reason();
            self.s.control.set(ControlState::Recovering, Some(reason));
        }
    }

    fn dispatched(&mut self, envelope: &CommandEnvelope) {
        let control = &mut self.s.control;
        control.last_sequence = envelope.sequence;
        if let Some(validator) = &mut control.validator {
            validator.record_dispatch(envelope);
        }
        control.keys.record(&envelope.command);
        let limit_us = u64::from(envelope.command.timeout_ms()).saturating_mul(1_000);
        let limit_us = self.core.now_us.saturating_add(limit_us);
        let is_pressed =
            control.validator.as_ref().is_none_or(|v| !v.is_idle()) || !control.keys.is_empty();
        let duration_ms = envelope.command.duration_ms();
        if let Some(origin) = control.origin() {
            control.running = Some(RunningCommand {
                identity: envelope.identity(),
                duration_ms: duration_ms.unwrap_or(0),
                origin,
                isolation: control.isolation,
                holds: envelope.holds(),
                may_hold: is_pressed || envelope.holds() || duration_ms.is_some(),
                gesture_move: envelope.gesture_move(),
                free_move: envelope.moves() && envelope.gesture_id.is_none(),
                limit_us,
                grace_until_us: None,
                is_dropped: false,
                end: EndReport::None,
            });
        }
    }

    fn recovery_reason(&self) -> RecoveryReason {
        if self.core.doubt.is_some() {
            RecoveryReason::UnknownOperation
        } else {
            RecoveryReason::Reconnecting
        }
    }

    /// Replaces the connection, if there is one, by a new one to the target.
    fn connect(&mut self) {
        let Some(target) = self.s.control.target else {
            return;
        };
        let Some(epoch) = self.core.identifiers.control_epoch.advance() else {
            self.core.exhausted = true;
            return;
        };
        self.abandon_command();
        if self.s.control.link == Link::Open {
            self.effects.push(Effect::Disconnect {
                session_id: self.s.id,
                control_epoch: self.s.control.epoch,
            });
        }
        self.s.cleanup.connection_lost();
        self.s.control.begin_connection(epoch);
        self.s.geometry.forget_report();
        self.restart_geometry();
        self.effects.push(Effect::Connect {
            session_id: self.s.id,
            control_epoch: epoch,
            target,
        });
    }

    /// The connection of a running command goes away, so its result can never
    /// arrive.
    fn abandon_command(&mut self) {
        if let Some(command) = self.s.control.running.take() {
            if !command.is_dropped {
                self.effects.push(Effect::DropCommand(command.identity));
            }
            // Nobody can ask the backend any more what it had declared.
            self.enter_doubt(command, None);
        }
    }

    /// Records that one automatic reconnect is needed, or that none is left. A repeated failure
    /// does not ask for a second one.
    fn need_attempt(&mut self, failed_us: u64) {
        let now_us = self.core.now_us;
        let control = &mut self.s.control;
        let has_one = control.connecting || control.is_leaving();
        if has_one || control.retry.request().is_some() || self.s.teardown.is_some() {
            return;
        }
        if !control.retry.may_go_on(failed_us, now_us) {
            return self.needs_user(ControlState::Failed);
        }
        // Without a number, the whole session ends its input.
        if let Some(attempt_id) = self.next_request_id() {
            let retry = &mut self.s.control.retry;
            retry.plan(attempt_id, failed_us, now_us, false);
        }
    }

    /// The error ends the attempt or the connection, so its hint counts for the next one
    /// (ADR-0026).
    fn hear_hint(&mut self, failure: Option<Failure>) {
        let hint = failure.and_then(|failure| failure.retry_after_ms);
        self.s.control.retry.hint(self.core.now_us, hint);
    }

    /// A check of this connection had a good report.
    fn control_proven(&mut self, observed_us: u64) {
        let control = &mut self.s.control;
        // Whatever follows, the attempt has its result.
        control.retry.charge();
        if control.has_released {
            let _ = control.retry.proven(observed_us, Some(PROOF_GAP_US));
            self.renew_if_healthy();
        }
    }

    /// After 30 s of proven health, the budget is full again (ADR-0025). While the phone is
    /// known to be locked, it is not, or a connection that keeps dropping would be called all
    /// night (ADR-0024).
    fn renew_if_healthy(&mut self) {
        let control = &mut self.s.control;
        if control.retry.is_healthy() {
            control.retry.forget_refusals();
            if !control.locked {
                control.retry.renew_budget();
            }
        }
    }

    /// The table of P-08, also used for the other calls of a connection. The caller remembers
    /// a lock, because only it knows since when.
    ///
    /// `refusal` is present if the locked phone refused, which is not always visible in the kind.
    fn control_failed(&mut self, failure: Failure, failed: Failed, refusal: Option<LockRefusal>) {
        let kind = failure.kind;
        if matches!(
            kind,
            ErrorKind::InvalidArgument
                | ErrorKind::InvalidSequence
                | ErrorKind::StaleSession
                | ErrorKind::StaleGeometry
                | ErrorKind::CapabilityChanged
        ) {
            self.report(Report::InternalDefect);
        }
        let end = final_state(kind);
        if failed == Failed::Cleanup && self.keeps_failed_release() {
            let control = &self.s.control;
            match end {
                None => {
                    if control.is_dying {
                        // This was its last release, so the connection ends now.
                        self.hear_hint(Some(failure));
                    }
                    return;
                }
                // The end of the operation can still be reported on a link that works.
                Some(end) if !control.is_dying && !control.is_leaving() => {
                    return self.needs_user(end);
                }
                Some(_) => {}
            }
        }
        if self.s.control.repeats.is_owed() {
            self.s.control.retry.restart_lock_clock(self.core.now_us);
        }
        self.s.control.end_connection();
        self.s.cleanup.connection_lost();
        if self.s.control.is_leaving() {
            return; // Another connection follows anyway.
        }
        if let Some(end) = end {
            return self.needs_user(end);
        }
        if self.s.control.needs_user() {
            return;
        }
        self.hear_hint(Some(failure));
        let now_us = self.core.now_us;
        let control = &mut self.s.control;
        let is_first = control.retry.trial_began_us().is_some();
        match refusal {
            Some(refusal) => {
                let saw_unlock = refusal.meanwhile == Meanwhile::Unlock;
                let retry = &mut control.retry;
                retry.refused(now_us, refusal.called_us, saw_unlock);
            }
            None => control.retry.charge(),
        }
        if control.retry.is_over(now_us) {
            return self.needs_user(ControlState::Failed);
        }
        // Without events nobody would ever hear of the unlock. A new connection asks.
        let can_hear = control.link == Link::Open && control.reports_events;
        let refusal = refusal.filter(|_| kind == ErrorKind::DeviceLocked && can_hear);
        if let Some(refusal) = refusal.filter(|_| !is_first) {
            control.retry.pace_from(now_us, refusal.called_us);
        }
        if refusal.is_some_and(|refusal| refusal.meanwhile != Meanwhile::Loss) {
            if !control.retry.has_next() {
                // No unlock could help any more.
                return self.needs_user(ControlState::Failed);
            }
            control.retry.stop_lock_clock();
            control.refused_us = now_us;
            let reason = RecoveryReason::WaitingForUnlock;
            control.set(ControlState::Recovering, Some(reason));
        } else {
            let reason = self.recovery_reason();
            self.s.control.set(ControlState::Recovering, Some(reason));
            self.need_attempt(now_us);
        }
    }

    /// Only the user can go on. A lost authorization is never hidden by another
    /// state, because only the user can remove it.
    fn needs_user(&mut self, state: ControlState) {
        let control = &mut self.s.control;
        control.retry.cancel();
        control.repeats.withdraw();
        control.validation = Validation::NotNeeded;
        if control.state != ControlState::Unauthorized {
            control.set(state, None);
        }
    }

    /// An answer says now that the phone is locked. It is not exact about its time, so an unlock
    /// from the same moment may be older.
    fn device_locked(&mut self, seen_us: Option<u64>) {
        self.locked_since(self.core.now_us.saturating_add(1), seen_us);
    }

    /// The phone was locked at `at_us` or later. An unlock that was seen then or later ends it.
    /// `seen_us` is the earliest time at which somebody can have seen the lock. `None` if events
    /// may have been lost after that.
    fn locked_since(&mut self, at_us: u64, seen_us: Option<u64>) {
        if !self.s.control.locked {
            self.report(Report::DeviceLocked);
        }
        let control = &mut self.s.control;
        control.locked = true;
        control.awaits_unlock = true;
        control.unlock_from_us = control.unlock_from_us.max(Some(at_us));
        if control.connected {
            // A time from the future comes from another clock, so it is no better than now.
            let seen_us = seen_us.map(|seen_us| seen_us.min(self.core.now_us));
            control.lock_seen_us = control.lock_seen_us.max(seen_us);
        }
        // A check that already runs may have seen the time before the lock.
        control.void_check();
        self.lock_holds_release();
    }

    /// The connection is over. Its link is gone too, or [`Link::Open`] says that it may still
    /// live. Then it is closed like the link of any other connection that failed (ADR-0030).
    fn connection_ended(&mut self) {
        self.s.control.end_connection();
        self.s.cleanup.connection_lost();
        let is_gone = self.s.control.link == Link::Closed;
        if let Some(teardown) = self.s.teardown.as_mut().filter(|_| is_gone) {
            teardown.disconnect_requested = true;
            teardown.disconnected = true;
        }
        if !self.s.control.needs_user() && !self.s.control.is_leaving() {
            let now_us = self.core.now_us;
            self.s.control.retry.charge();
            self.s.control.retry.restart_lock_clock(now_us);
            let reason = self.recovery_reason();
            self.s.control.set(ControlState::Recovering, Some(reason));
            self.need_attempt(now_us);
        }
    }

    /// Everything that one read of the event channel newly shows, in the priority
    /// of ADR-0004, point 3.
    fn observe(&mut self, snapshot: &EventSnapshot) {
        let command = self.heard_command().map(|command| command.identity);
        let now_us = self.core.now_us;
        let news = self.s.control.observe(snapshot, self.s.id, command, now_us);
        let counters = &mut *self.counters;
        counters.stale = counters.stale.saturating_add(news.stale);
        counters.lost = counters.lost.saturating_add(news.lost_events);
        counters.dropped_notices = counters
            .dropped_notices
            .saturating_add(news.dropped_notices);

        // Nobody knows what is missing. It may have been a lock or a disconnect.
        self.is_urgent |= news.lost_events > 0;

        self.end_reported(news.end);
        // The channel keeps the order, so an unlock after a lock can have the same time.
        if let Some(at_us) = news.locked_us {
            self.locked_since(at_us, Some(at_us));
        }
        if news.events_lost {
            self.s.control.events_lost(now_us);
        }
        if let Some(at_us) = news.unlocked_us {
            self.device_unlocked(at_us);
        }
        if news.authorization_lost {
            self.authorization_lost();
        }
        // The next connection sees the same phone, so this counts also if the link ended.
        if news.geometry || news.events_lost {
            self.phone_changed(news.geometry_us);
        }
        if news.ended {
            // A repeated read of the same end changes nothing.
            if self.s.control.link == Link::Open {
                if !news.is_silent {
                    self.s.control.link = Link::Closed;
                }
                self.connection_ended();
            }
            return;
        }
        // The unlock may be among the lost events, and then no other report of it follows.
        if news.events_lost
            && self.is_running()
            && !self.s.control.connected
            && self.s.control.recovery == Some(RecoveryReason::WaitingForUnlock)
        {
            self.end_unlock_wait();
        }
        if news.events_lost && self.is_running() {
            self.losses_end_wait();
        }
        if !self.s.control.connected || !self.is_running() {
            return;
        }
        if let Some(revision) = news.capabilities {
            let min_revision = &mut self.s.control.min_revision;
            *min_revision = revision.max(*min_revision);
        }
        if news.events_lost || news.capabilities.is_some() {
            self.check_again();
        }
    }

    /// The size or the orientation of the phone is not the known one any more. That is a fact
    /// about the phone, so it does not end with the connection that reported it. `seen_us` is when
    /// the backend saw it, if it said so.
    fn phone_changed(&mut self, seen_us: Option<u64>) {
        if self.is_running() {
            self.s.geometry.phone_changed(self.core.now_us, seen_us);
            self.restart_geometry();
        }
    }

    /// Only the user can authorize again, and nothing tries it before. The next backend has
    /// an authorization of its own.
    fn authorization_lost(&mut self) {
        if self.s.control.is_leaving() {
            return;
        }
        self.needs_user(ControlState::Unauthorized);
        // Also from another state in which only the user can go on.
        self.s.control.set(ControlState::Unauthorized, None);
    }

    fn device_unlocked(&mut self, observed_us: u64) {
        let running = self.is_running();
        let control = &mut self.s.control;
        let old = (control.awaits_unlock, control.unlock_from_us);
        control.end_older_lock(observed_us, self.core.now_us);
        // Also if a loss has ended the wait and the old link still closes.
        control.retry.unlocked(observed_us.min(self.core.now_us));
        control.awaits_unlock = false;
        // A check that already runs may still answer with the lock from before. But it goes on if
        // no lock is known, and a proof also if this unlock was known. Otherwise a backend that
        // repeats its report could hold it back for ever. Should it say "locked", its time
        // decides.
        let is_known = old == (control.awaits_unlock, control.unlock_from_us);
        let is_locked = control.locked;
        match &mut control.validation {
            Validation::Reading {
                is_proof,
                saw_unlock,
                ..
            } if !is_locked || (*is_proof && is_known) => *saw_unlock = true,
            _ => control.void_check(),
        }
        if !running {
            return;
        }
        // A repeated report ends no lock, so it is no new evidence.
        if control.connected && old.1.is_some() && control.unlock_from_us.is_none() {
            self.unlock_allows_release(observed_us);
        }
        let control = &mut self.s.control;
        if !control.connected && control.recovery == Some(RecoveryReason::WaitingForUnlock) {
            self.end_unlock_wait();
        } else if control.locked
            && control.connected
            && !control.needs_user()
            && !control.is_checking()
        {
            control.need_proof();
        }
    }

    /// Control does not wait for a reported unlock any more. That proves nothing: the lock stays
    /// until a check of the next connection has passed (ADR-0018). The failure is the refusal, so
    /// a long wait has used up the delay.
    fn end_unlock_wait(&mut self) {
        let reason = self.recovery_reason();
        self.s.control.set(ControlState::Recovering, Some(reason));
        self.s.control.retry.restart_lock_clock(self.core.now_us);
        self.need_attempt(self.s.control.refused_us);
    }

    /// The connection works, but nobody knows its state any more.
    fn check_again(&mut self) {
        let is_useless = !self.s.control.connected || !self.is_running();
        let control = &mut self.s.control;
        if is_useless || control.needs_user() || control.is_leaving() {
            return;
        }
        control.need_proof();
        if control.is_ready() {
            control.set(ControlState::Recovering, None);
        }
    }

    /// The abilities changed while a check should prove them. The connection works, so it stays,
    /// and the next heartbeat proves them. Nobody asks again at once, because that could go on for
    /// ever. If not even the health part can end, the connection is over after three failures.
    fn not_proven_yet(&mut self, failure: Failure) {
        self.s.control.owes_proof = true;
        self.s.control.retry.end_span();
        if self.s.control.is_ready() {
            self.s.control.set(ControlState::Recovering, None);
        }
        self.heartbeat_failed(failure);
    }

    /// Whatever else happens to this answer, what it says about the phone is remembered. A second
    /// turn would end a barrier with positions that relies on the picture of the first one (ADR-0034).
    /// None does since ADR-0035.
    fn listen_to_the_phone(&mut self, event: &ControlEvent) {
        let (metrics, orientations, asked_us) = match event {
            ControlEvent::StateRead {
                began_us,
                result: Ok(reading),
                ..
            } => {
                let metrics = reading.metrics.filter(|_| !reading.are_metrics_late);
                (metrics, &reading.orientations, Some(*began_us))
            }
            ControlEvent::GeometryRead { reading, .. } => {
                let metrics = reading.metrics.filter(|_| !reading.is_late);
                (metrics, &reading.orientations, None)
            }
            _ => return,
        };
        let geometry = &mut self.s.geometry;
        let ends_barrier = geometry.listen(metrics, orientations, asked_us, self.core.now_us);
        let mode = self.s.control.mode();
        if ends_barrier && mode.is_some_and(CoordinateMode::accepts_absolute) {
            self.geometry_compared(Comparison::Changed);
        }
    }

    /// The answer to a read of the barrier. If it came after its limit, it can only show that the
    /// phone is not the known one any more. Otherwise it counts like missing metrics.
    fn barrier_read(&mut self, mut reading: GeometryReading) {
        let around = surroundings(self.core, &self.s.stream, &self.s.control);
        let geometry = &mut self.s.geometry;
        let mut is_changed = false;
        if reading.is_late {
            is_changed = geometry.read_too_late(reading.metrics.take(), &around, self.core.now_us);
        }
        if is_changed || !geometry.read_finished(&reading, &around, self.core.now_us) {
            self.geometry_compared(Comparison::Changed);
        }
    }

    /// The health part of the check that the state waits for. Whatever closes input counts at
    /// once, and the metrics may still take a second (CR-18). What can open input waits for the
    /// whole answer.
    fn health_checked(
        &mut self,
        event: &ControlEvent,
        health: &HealthReport,
        capability_revision: u64,
        began_us: u64,
    ) {
        let is_proof = matches!(
            self.s.control.validation,
            Validation::Reading { is_proof: true, .. }
        );
        if health.device_locked == Some(true) {
            // The check itself is not older than this lock.
            let validation = self.s.control.validation;
            let saw_unlock = self.s.control.saw_unlock();
            let is_certain = self.is_fresh(health, began_us);
            if !self.locked_by_answer(began_us, saw_unlock, is_certain) {
                self.s.control.validation = validation;
            }
        }
        if let Some(failure) = event.ends_link() {
            self.s.control.validation = Validation::NotNeeded;
            self.check_failed(failure, is_proof);
        } else {
            // A report from the future does not become good while the metrics are read.
            let known = self.s.control.known_revision();
            let is_good = self.is_good_report(health, capability_revision, began_us);
            self.s.control.report_came(is_good);
            if is_good {
                self.s.control.heartbeat.succeeded();
                self.control_proven(health.observed_us);
            }
            if capability_revision > known && self.s.control.is_ready() {
                self.abilities_changed(capability_revision);
            }
        }
    }

    /// The health part of a check is from its time, and the abilities are not older than the ones
    /// that are known now.
    fn is_good_report(&self, health: &HealthReport, revision: u64, began_us: u64) -> bool {
        revision >= self.s.control.known_revision() && self.is_fresh(health, began_us)
    }

    /// The same for a whole check, which also needs the metrics if the backend cannot work without
    /// them. A lock and the end of the link are found elsewhere.
    fn is_good_reading(&self, reading: &StateReading, began_us: u64) -> bool {
        let capabilities = &reading.capabilities;
        let mode = capabilities.coordinate_mode;
        let metrics = reading.metrics.filter(|_| !reading.are_metrics_late);
        let is_known = metrics.is_some_and(|metrics| metrics.validate().is_ok());
        let is_complete = is_known || !mode.accepts_absolute() || mode.accepts_relative();
        let revision = capabilities.capability_revision;
        is_complete && self.is_good_report(&reading.health, revision, began_us)
    }

    /// The backend made the report for this check and within its limit, by the clock of the
    /// application. If nobody polled the actor in between, it can hear one that was made later.
    /// That is no answer in time, so it proves nothing (ADR-0021).
    fn is_fresh(&self, health: &HealthReport, began_us: u64) -> bool {
        let until_us = began_us.saturating_add(CHECK_LIMIT_US);
        (began_us..=until_us.min(self.core.now_us)).contains(&health.observed_us)
    }

    /// An answer to a call that began at this time says that the phone is locked. Returns
    /// whether an unlock that was reported during the call may be the newer one. No other one has
    /// to follow then, so nobody waits for it, and a new check finds out.
    ///
    /// `is_certain` is for the answer to the check that the state waits for, from the time of that
    /// check. It began after the last loss of events, because a loss asks for another check.
    fn locked_by_answer(&mut self, began_us: u64, saw_unlock: bool, is_certain: bool) -> bool {
        self.device_locked(is_certain.then_some(began_us));
        let control = &mut self.s.control;
        let is_unclear = saw_unlock && control.was_unlocked_since(began_us);
        if is_unclear {
            control.awaits_unlock = false;
            if !control.needs_user() {
                control.need_proof();
            }
        }
        is_unclear
    }

    /// A check knows newer abilities than the state. The same as the event
    /// `CapabilitiesChanged`: what is pressed belongs to the old ones. The next check adopts the
    /// new ones.
    fn abilities_changed(&mut self, revision: u64) {
        self.s.control.min_revision = revision;
        self.check_again();
    }

    /// Bad news about the lock or the link count, whoever asked and whatever else is awaited.
    fn late_news(&mut self, event: &ControlEvent, began_us: u64) {
        if event.shows_lock() {
            self.locked_by_answer(began_us, true, false);
        }
        if !self.is_running() {
            return;
        }
        if let Some(failure) = event.ends_link() {
            self.command_failed(failure);
        } else if let ControlEvent::StateRead {
            result: Err(failure),
            ..
        } = event
        {
            if failure.kind != ErrorKind::DeviceLocked {
                self.s.control.retry.end_span();
                // Otherwise news that keep replacing the check would hide a backend that hangs.
                self.heartbeat_failed(*failure);
            }
        }
    }

    /// A check gave no usable answer.
    ///
    /// If it had to prove something, one failure is enough. Only the check that completes path A
    /// may fail like a heartbeat, because no other connection could complete it (ADR-0032). A
    /// heartbeat may fail twice in a row, unless the error itself says what is wrong: then it
    /// means the same as the error of a command.
    fn check_failed(&mut self, failure: Failure, is_proof: bool) {
        self.s.control.retry.end_span();
        if is_proof {
            if repeat::is_passing(failure.kind) && self.s.recovery.completes_path_a() {
                self.s.control.owes_proof = true;
                return self.heartbeat_failed(failure);
            }
            return self.control_failed(failure, Failed::Read, None);
        }
        match failure.kind {
            ErrorKind::Transient
            | ErrorKind::Timeout
            | ErrorKind::Cancelled
            | ErrorKind::Internal => {}
            // A health check has no arguments, no order and no position.
            ErrorKind::InvalidArgument | ErrorKind::InvalidSequence | ErrorKind::StaleGeometry => {
                self.report(Report::InternalDefect)
            }
            ErrorKind::DeviceLocked
            | ErrorKind::AuthExpired
            | ErrorKind::TransportLost
            | ErrorKind::StaleSession
            | ErrorKind::PermissionDenied
            | ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
            | ErrorKind::CapabilityChanged
            | ErrorKind::UnsupportedOperation => return self.command_failed(failure),
        }
        self.heartbeat_failed(failure);
    }

    /// One more check in a row without an answer. Only the last one ends the connection, so only
    /// its hint counts. A release that waits needs new evidence, because the older one does not hold
    /// any more.
    fn heartbeat_failed(&mut self, failure: Failure) {
        self.s.control.repeats.hold();
        if self.s.control.heartbeat.failed() {
            self.hear_hint(Some(failure));
            self.connection_failed();
        }
    }

    fn state_read(&mut self, reading: StateReading, began_us: u64, is_proof: bool, is_good: bool) {
        let health = reading.health;
        if !health.connected {
            return self.check_failed(ErrorKind::TransportLost.into(), is_proof);
        }
        if !health.authenticated {
            return self.check_failed(ErrorKind::AuthExpired.into(), is_proof);
        }
        let capabilities = reading.capabilities;
        let known = self.s.control.known_revision();
        let old_mode = self.s.control.mode();
        let mode = capabilities.coordinate_mode;
        let mut metrics = reading.metrics.and_then(|metrics| metrics.validate().ok());
        if reading.are_metrics_late {
            // While a barrier runs, it finds out by itself, like with metrics in time.
            let late = metrics.take();
            let around = surroundings(self.core, &self.s.stream, &self.s.control);
            let geometry = &mut self.s.geometry;
            let is_used = mode.accepts_absolute() && geometry.snapshot().is_some();
            if is_used && geometry.read_too_late(late, &around, self.core.now_us) {
                self.geometry_compared(Comparison::Changed);
            }
        }
        if !is_good || capabilities.capability_revision < known {
            // The report is not from this check, or the abilities are old. The metrics are
            // another answer, and if they are gone or different, the old ones must not be used
            // until the next check. Reading again at once could go on for ever.
            let old_mode = old_mode.unwrap_or(mode);
            self.geometry_checked(
                old_mode,
                metrics,
                &reading.orientations,
                began_us,
                Some(old_mode),
            );
            self.check_failed(ErrorKind::Transient.into(), is_proof);
            // Nothing is sent with the old abilities, however late the news of the new ones are.
            if capabilities.capability_revision > known && self.s.control.is_ready() {
                self.abilities_changed(capabilities.capability_revision);
            }
            return;
        }
        self.s.control.heartbeat.succeeded();
        self.control_proven(health.observed_us);
        if capabilities.capability_revision > known && self.s.control.is_ready() {
            return self.abilities_changed(capabilities.capability_revision);
        }
        self.s.control.capabilities = Some(capabilities);
        self.geometry_checked(mode, metrics, &reading.orientations, began_us, old_mode);

        match health.device_locked {
            Some(true) => {} // Known already.
            // Its own report of the unlock is still to come, or it is lost, and then a proof
            // follows. A heartbeat alone does not replace it (ADR-0003, ADR-0018).
            Some(false)
                if !is_proof
                    && self.s.control.locked
                    && self.s.control.awaits_unlock
                    && self.s.control.reports_events => {}
            Some(false) => {
                self.s.control.locked = false;
                self.s.control.awaits_unlock = false;
                self.s.control.unlock_from_us = None;
                self.s.control.unlocked_at(began_us);
            }
            // It cannot tell. Only a reported unlock counts then.
            None => {
                let control = &mut self.s.control;
                control.locked &= control.awaits_unlock || control.unlock_from_us.is_some();
            }
        }
        if !self.s.control.locked {
            self.s.control.retry.forget_refusals();
        }
        self.renew_if_healthy();

        if self.check_allows_release(began_us, health.device_locked == Some(false)) {
            return;
        }
        let metrics_needed = mode.accepts_absolute() && !mode.accepts_relative();
        if !metrics_needed || metrics.is_some() {
            self.nothing_is_left(began_us);
        }
        let control = &mut self.s.control;
        if self.core.doubt.is_some() {
            let reason = RecoveryReason::UnknownOperation;
            control.set(ControlState::Recovering, Some(reason));
        } else if !metrics_needed || metrics.is_some() {
            control.set(ControlState::Ready, None);
        } else if control.is_ready() {
            // Without metrics, this mode is not `Ready` (ADR-0005, point 8). The next heartbeat
            // reads them again.
            control.set(ControlState::Recovering, None);
        }
    }

    /// Compares what the check read with the geometry that is in use (ADR-0005, points 7 and
    /// 8). The metrics have no effect on a backend that only knows distances.
    fn geometry_checked(
        &mut self,
        mode: CoordinateMode,
        metrics: Option<DeviceMetrics>,
        orientations: &[Option<OrientationReading>; 2],
        began_us: u64,
        old_mode: Option<CoordinateMode>,
    ) {
        let now_us = self.core.now_us;
        let has_positions = mode.accepts_absolute();
        let geometry = &mut self.s.geometry;
        let comparison = geometry.compare(has_positions, metrics, orientations, began_us, now_us);
        if comparison == Comparison::Same && old_mode != Some(mode) {
            return self.restart_geometry();
        }
        self.geometry_compared(comparison);
    }

    /// A reading of the phone was compared with the known geometry.
    fn geometry_compared(&mut self, comparison: Comparison) {
        match comparison {
            Comparison::Same => {}
            Comparison::Changed => {
                // The picture may be older than the change.
                self.s.geometry.reading_changed(self.core.now_us);
                self.restart_geometry();
            }
            Comparison::Lost | Comparison::Returned => self.restart_geometry(),
        }
    }

    // --- Cleanup ------------------------------------------------------------

    /// Input was open and closes now. Every way on which that happens comes here, exactly once.
    ///
    /// Whoever pressed something is written down first, and only then anything can change about
    /// the connection or the target. Otherwise the release of another phone could pay the debt of
    /// this one (ADR-0012, CR-57).
    fn end_input(&mut self) {
        self.owe_release();
        self.begin_cleanup();
    }

    /// Starts a request, because the gate closed or a new connection opened.
    fn begin_cleanup(&mut self) {
        let control = &mut self.s.control;
        if let Some(validator) = &mut control.validator {
            validator.released();
        }
        control.keys.clear();
        control.repeats.withdraw();
        // The release interrupts a check that has waited for too long already. So input opens
        // again only after that check. Otherwise, closing and opening again and again could hold
        // it back for ever (ADR-0016).
        if control.is_ready() && control.is_overdue(self.core.now_us) {
            control.set(ControlState::Recovering, None);
        }
        if control.target.is_none() {
            return;
        }
        let id = if control.connected {
            let id = self.core.identifiers.cleanup_id.advance();
            self.core.exhausted |= id.is_none();
            id
        } else {
            None
        };
        if let Some(call) = self.s.cleanup.begin(id) {
            self.release(call);
        }
    }

    fn release(&mut self, call: Call) {
        self.effects.push(Effect::Release {
            session_id: self.s.id,
            control_epoch: self.s.control.epoch,
            cleanup_id: call.cleanup_id,
            attempt: call.attempt,
        });
    }

    fn cleanup_finished(&mut self, call: Call, began_us: u64, result: Result<(), Failure>) {
        let mut result = result;
        let mut refusal = None;
        if let Err(Failure {
            kind: kind @ ErrorKind::DeviceLocked,
            ..
        }) = &mut result
        {
            // Also if only the next attempt counts, or if the link has ended.
            self.device_locked(self.s.control.since_loss(began_us));
            // Perhaps an unlock was the newer one, and no other one follows. A dead link reports
            // none either. So nobody waits for it, and the next connection finds out.
            let control = &self.s.control;
            let is_unclear = control.was_unlocked_since(began_us);
            if control.is_dying || is_unclear {
                *kind = ErrorKind::Transient;
            }
            // For the budget, it stays a refusal, unless the link failed before (ADR-0024).
            refusal = (!control.is_dying).then_some(LockRefusal {
                called_us: began_us,
                meanwhile: if is_unclear {
                    Meanwhile::Unlock
                } else if control.lost_us.is_some_and(|at_us| at_us >= began_us) {
                    Meanwhile::Loss
                } else {
                    Meanwhile::Nothing
                },
            });
        }
        if !self.s.cleanup.awaits(call) {
            self.s.cleanup.forget_lost();
            let end = result.err().and_then(|failure| final_state(failure.kind));
            if let Some(end) = end.filter(|_| self.is_running() && !self.s.control.is_leaving()) {
                self.needs_user(end);
            }
            return;
        }
        match self.s.cleanup.returned(result.is_ok()) {
            Returned::Released => {
                self.s.control.has_released = true;
                self.s.control.repeats = Repeats::NONE;
                self.released();
            }
            Returned::Failed => {
                self.s.control.has_released = false;
                self.s.control.retry.end_span();
                self.release_was_refused();
                let failure = result.err().unwrap_or(ErrorKind::Internal.into());
                self.owes_path_a(failure, began_us);
                if refusal.is_some() || !self.waits_for_unlock(failure, began_us) {
                    self.control_failed(failure, Failed::Cleanup, refusal);
                }
            }
            Returned::Superseded(call) => {
                let late = self
                    .s
                    .teardown
                    .is_some_and(|teardown| teardown.disconnect_requested);
                if late {
                    self.s.cleanup.connection_lost();
                } else {
                    self.release(call);
                }
            }
        }
    }

    // --- Consequences -------------------------------------------------------

    /// Brings all parts in line with each other. Returns whether the session
    /// ended.
    fn settle(&mut self, was_open: bool, moment: Moment) -> bool {
        self.advance_stream(moment);
        if self.is_running() {
            self.advance_geometry();
        }
        self.stop_if_exhausted();
        self.assign_causes();
        self.expire_commands();
        self.limit_command(moment);
        let has_ended = was_open && (!self.s.is_open() || self.needs_cleanup);
        if has_ended {
            self.end_input();
        }
        self.end_was_known();
        if self.is_running() {
            self.advance_control(moment);
        }
        self.advance_recovery(moment);
        self.stop_if_exhausted();
        self.assign_causes();
        if was_open && !has_ended && !self.s.is_open() {
            // The last number of a counter was used up only now.
            self.end_input();
            self.assign_causes();
        }
        if !was_open && self.s.is_open() {
            self.s.opened_us = self.core.now_us;
        }
        self.limit_command(moment); // Input could have closed after the first time.
        if !self.s.is_open() {
            self.empty_queue();
        } else if moment.is_last {
            self.dispatch();
        }
        self.advance_teardown()
    }

    /// Decides until when the running command may go on, and gives up on it at that time
    /// (ADR-0004, points 1, 3 and 4). A later reason only ever makes the time shorter.
    fn limit_command(&mut self, moment: Moment) {
        let now_us = self.core.now_us;
        let is_open = self.s.is_open();
        let grace_us = self.grace_us();
        let Some(running) = &mut self.s.control.running else {
            return;
        };
        if let Some(grace_us) = grace_us {
            running.shorten(now_us.saturating_add(grace_us));
        }
        if running.is_dropped || moment.command_ended || now_us < running.drop_at_us() {
            return;
        }
        running.is_dropped = true;
        self.effects.push(Effect::DropCommand(running.identity));
        // Its own time limit passed, so input closes now and not only with the result.
        self.needs_cleanup |= is_open;
    }

    /// How long the running command may go on. `None` while input is open and nothing is
    /// urgent. The shortest time of everything that is present counts.
    fn grace_us(&self) -> Option<u64> {
        let control = &self.s.control;
        let is_over = self.s.teardown.is_some()
            || !control.connected
            || control.needs_user()
            || control.is_leaving();
        if is_over || self.is_urgent {
            return Some(0);
        }
        let causes = self.s.causes.iter();
        causes.map(ClosingCause::grace_us).min()
    }

    /// The stream and its receiver. Everything that starts a receiver waits for the last moment,
    /// because an event of the same batch can still make it useless, above all `UserStop`.
    fn advance_stream(&mut self, moment: Moment) {
        self.advance_liveness();
        if !self.is_running() {
            return;
        }
        self.limit_first_frame();
        if !moment.is_last {
            return;
        }
        if self.s.stream.retry.is_due(self.core.now_us) {
            self.restart_stream();
        } else if std::mem::take(&mut self.s.stream.begins_again) {
            self.s.stream.retry.starts_other();
            self.start_receiver();
        }
    }

    /// Nobody waits for ever for a sender or for its first picture (ADR-0027). An iPhone cannot
    /// be called back, so the receiver waits for the user again. That is no automatic start, but
    /// one that led here keeps its charge, and after the last one the stream has failed.
    fn limit_first_frame(&mut self) {
        let stream = &mut self.s.stream;
        if stream.retry.request().is_some() {
            // The reconnect is planned already, and it brings a limit of its own.
            stream.show_until_us = None;
        }
        let now_us = self.core.now_us;
        if stream
            .show_until_us
            .is_none_or(|until_us| now_us < until_us)
        {
            return;
        }
        stream.show_until_us = None;
        stream.retry.charge();
        if !stream.retry.may_go_on(now_us, now_us) {
            return self.stream_gives_up();
        }
        // Only a sender that connected can still show something, and too late.
        stream.begins_again = matches!(stream.phase, StreamPhase::Connected(_));
        stream.phase = StreamPhase::Discovering;
    }

    /// How long the stream has been `Live` (ADR-0025). A short `Stalled` adds nothing and takes
    /// nothing away.
    fn measure_stream_health(&mut self) {
        let now_us = self.core.now_us;
        let state = self.s.stream.assess(now_us).state;
        let stream = &mut self.s.stream;
        let StreamPhase::Connected(liveness) = &stream.phase else {
            return;
        };
        let evidence_us = liveness.evidence_us();
        let stalled_us = stream.stalled_since_us;
        // `Dead` looks like `Stalled` from outside.
        if liveness.is_dead(now_us)
            || stalled_us.is_some_and(|since_us| now_us >= since_us.saturating_add(STALL_US))
        {
            stream.retry.end_span();
        }
        if state != StreamState::Live {
            stream.stalled_since_us.get_or_insert(now_us);
            return;
        }
        stream.stalled_since_us = None;
        let at_us = if stream.retry.has_span() {
            evidence_us
        } else {
            now_us
        };
        if stream.retry.proven(at_us, None) {
            stream.retry.renew_budget();
        }
    }

    fn advance_liveness(&mut self) {
        let now_us = self.core.now_us;
        let running = self.is_running();
        let StreamPhase::Connected(liveness) = &mut self.s.stream.phase else {
            return;
        };
        liveness.evaluate(now_us);
        if liveness.needs_reconnect(now_us) {
            let failed_us = liveness.dead_since_us(now_us);
            let is_reported = liveness.is_closed();
            self.s.stream.phase = StreamPhase::Recovering;
            if running {
                self.need_stream_attempt(failed_us, is_reported);
            }
            return;
        }
        if !running {
            return;
        }
        if !liveness.is_broken() {
            // The picture recovered before the reconnect started.
            self.s.stream.retry.withdraw();
        }
        let probe_is_due = liveness.probe_is_due(now_us);
        let recovery = if self.s.stream.retry.request().is_none() {
            liveness.take_recovery(now_us)
        } else {
            None // The whole stream is about to be rebuilt.
        };
        if probe_is_due {
            self.request_probe();
        }
        let (session_id, stream_epoch) = (self.s.id, self.s.stream.epoch);
        match recovery {
            Some((RecoveryTarget::Decoder, _)) => self.effects.push(Effect::RebuildDecoder {
                session_id,
                stream_epoch,
            }),
            Some((RecoveryTarget::Renderer, _)) => self.effects.push(Effect::RebuildRenderer {
                session_id,
                stream_epoch,
            }),
            Some((RecoveryTarget::Stream, failed_us)) => self.need_stream_attempt(failed_us, false),
            None => {}
        }
        self.measure_stream_health();
    }

    /// Records that one reconnect of the stream is needed. A second reason does not
    /// ask for a second one.
    fn need_stream_attempt(&mut self, failed_us: u64, is_reported: bool) {
        let now_us = self.core.now_us;
        let stream = &mut self.s.stream;
        stream.retry.end_span();
        stream.stalled_since_us = None;
        if stream.retry.request().is_some() {
            if is_reported {
                stream.retry.close_reported();
            }
            return;
        }
        stream.retry.charge();
        if !stream.retry.may_go_on(failed_us, now_us) {
            return self.stream_gives_up();
        }
        match self.next_request_id() {
            Some(attempt_id) => {
                let retry = &mut self.s.stream.retry;
                retry.plan(attempt_id, failed_us, now_us, is_reported);
            }
            None => self.stream_gives_up(),
        }
    }

    fn request_probe(&mut self) {
        let Some(probe_id) = self.core.identifiers.probe_id.advance() else {
            self.core.exhausted = true;
            return;
        };
        if let StreamPhase::Connected(liveness) = &mut self.s.stream.phase {
            liveness.probe_requested(probe_id, self.core.now_us);
        }
        self.effects.push(Effect::SendProbe {
            session_id: self.s.id,
            stream_epoch: self.s.stream.epoch,
            probe_id,
        });
    }

    fn advance_geometry(&mut self) {
        let now_us = self.core.now_us;
        let around = surroundings(self.core, &self.s.stream, &self.s.control);
        if self.s.geometry.must_begin_again(&around) {
            self.restart_geometry();
        }
        let around = surroundings(self.core, &self.s.stream, &self.s.control);
        let request = self.s.geometry.advance(&around, now_us);
        let mismatch = self.s.geometry.commit(&around) == Some(true);
        let delayed = self.s.geometry.report_delay(&around, now_us);
        match request {
            // Only the user can go on, so nobody asks the phone. The next connection begins again.
            Some(Request::Read) if self.s.control.needs_user() => {}
            Some(Request::Read) => {
                if let Some(request_id) = self.next_request_id() {
                    self.s.geometry.read_started(request_id, now_us);
                    self.effects.push(Effect::ReadGeometry {
                        session_id: self.s.id,
                        control_epoch: self.s.control.epoch,
                        request_id,
                    });
                }
            }
            Some(Request::Present {
                frame_id,
                geometry_revision,
                content,
                dpi,
            }) => self
                .effects
                .push(Effect::PresentGeometry(PresentationRequest {
                    session_id: self.s.id,
                    stream_epoch: self.s.stream.epoch,
                    control_epoch: self.s.control.epoch,
                    geometry_epoch: self.s.geometry.epoch(),
                    geometry_revision,
                    frame_id,
                    content,
                    dpi,
                })),
            None => {}
        }
        if mismatch {
            self.report(Report::GeometryMismatch);
        }
        if delayed {
            self.report(Report::GeometryDelayed);
        }
    }

    fn advance_control(&mut self, moment: Moment) {
        self.use_control(moment);
        if moment.is_last {
            self.close_old_link();
        }
    }

    /// Nothing can be done with a link that failed, and the next connection may be minutes away
    /// or never come. So it is closed at once and not with the next one (KI-34). Only a link on
    /// which an unlock can still be reported stays.
    ///
    /// The same holds for a link that works, if only the user can go on, because that needs
    /// another one. It stays for its last release, and while the end of an operation in doubt
    /// can still be reported on it.
    fn close_old_link(&mut self) {
        let is_busy = self.s.cleanup.is_calling() || self.s.control.running.is_some();
        let control = &mut self.s.control;
        let may_hear = self.core.doubt.is_some_and(|doubt| {
            let is_own = doubt.command().control_epoch == control.epoch;
            is_own && control.reports_events && doubt.awaits_end()
        });
        if control.connected && control.needs_user() && !is_busy && !may_hear {
            control.end_connection();
            self.s.cleanup.connection_lost();
        }
        let is_useless = !control.connected
            && !control.connecting
            && control.recovery != Some(RecoveryReason::WaitingForUnlock);
        if control.link == Link::Open && is_useless {
            control.link = Link::Closing;
            self.effects.push(Effect::Disconnect {
                session_id: self.s.id,
                control_epoch: self.s.control.epoch,
            });
        }
    }

    /// Connects, replaces the backend or checks the connection, if it is time.
    fn use_control(&mut self, moment: Moment) {
        if self.core.exhausted {
            return;
        }
        // The result of a running command belongs to this connection, and the actor always
        // reports one. A new connection would turn it into a doubt that may be wrong.
        let is_busy = self.s.cleanup.is_calling() || self.s.control.running.is_some();
        // Whatever starts a connection waits for the last moment, because an event of the same
        // batch can still forbid it. The old link has to be closed by then.
        let may_connect = !is_busy && moment.is_last && self.s.control.link != Link::Closing;
        let now_us = self.core.now_us;
        let control = &mut self.s.control;
        if let Some(next) = control.replacement {
            // Whatever else is in the batch is about the old connection, and it can still show
            // something that the next one has to know: a locked phone, or one that turned.
            if may_connect {
                let Some(selection) = self.core.identifiers.selection.advance() else {
                    self.core.exhausted = true;
                    return;
                };
                control.change_target(next, selection, now_us);
                control.retry.begin_first(now_us);
                self.connect();
            }
            return;
        }
        if control.is_dying {
            if is_busy {
                return;
            }
            // A start can be due already, if the link had ended before.
            self.control_failed(ErrorKind::TransportLost.into(), Failed::Command, None);
        }
        let control = &mut self.s.control;
        if control.state == ControlState::Offline {
            if self.s.stream.shown && may_connect {
                control.set(ControlState::Pairing, None);
                control.retry.begin_first(now_us);
                self.connect();
            }
            return;
        }
        if control.retry.is_hopeless(now_us) {
            return self.needs_user(ControlState::Failed);
        }
        if let Some(request) = control.retry.request() {
            let by_user = request.by_user;
            // The user need not wait: the actor closes the old link first. An automatic start
            // counts from its connection on, so it begins only then.
            let may_connect = may_connect && (by_user || control.link == Link::Closed);
            if may_connect && control.retry.is_due(now_us) {
                self.core.exhausted |= !control.retry.start(now_us);
                if !by_user {
                    let reason = self.recovery_reason();
                    self.s.control.set(ControlState::Recovering, Some(reason));
                }
                self.connect();
            }
            return;
        }
        if may_connect && self.rebuild_for_isolation() {
            return;
        }
        if !is_busy && moment.is_last && self.repeat_release() {
            return;
        }
        let control = &mut self.s.control;
        let is_useful = !(control.is_ready() && control.awaits_unlock);
        let is_needed = control.validation == Validation::Needed && is_useful;
        // A heartbeat also goes on while a release is missing, and only the call has priority:
        // in doubt, the connection stays (ADR-0004, point 5), and it can still end.
        // The barrier reads the phone in between. Otherwise a backend that needs a second or
        // more for one check would never have time for it.
        let is_waiting = self.s.geometry.is_reading() && !control.is_overdue(now_us);
        let is_due =
            control.heartbeat.is_due(now_us) && !is_busy && !is_waiting && !control.is_checking();
        if control.connected
            && !control.needs_user()
            && (is_due || (is_needed && !self.s.cleanup.is_pending()))
        {
            if let Some(request_id) = self.next_request_id() {
                self.s.control.check(request_id, is_needed);
                self.effects.push(Effect::ReadState {
                    session_id: self.s.id,
                    control_epoch: self.s.control.epoch,
                    request_id,
                });
            }
        }
    }

    /// Every owner decides about its own causes and no other.
    fn assign_causes(&mut self) {
        let s = &mut self.s;
        let control = &s.control;
        let has_control = control.target.is_some();
        // What this connection has to release, or what another one still owes.
        let is_owed = has_control && self.core.obligation.is_some();
        // ValidationActive belongs to P4B.
        for (cause, present) in [
            (
                ClosingCause::ReleasePending,
                s.cleanup.is_pending() || is_owed,
            ),
            (ClosingCause::DeviceLocked, control.locked),
            (
                ClosingCause::AuthorizationRequired,
                control.state == ControlState::Unauthorized,
            ),
            (ClosingCause::StreamStale, s.stream.is_stale()),
            (
                ClosingCause::GeometryPending,
                has_control && s.geometry.is_pending(control.mode()),
            ),
            (ClosingCause::ControlUnavailable, !control.is_ready()),
            (
                ClosingCause::TargetUnconfirmed,
                control.target_confirmed.is_none(),
            ),
        ] {
            s.causes.assign(cause, present);
        }
    }

    /// A counter ended. Its numbers must not come back, so control ends for good.
    fn stop_if_exhausted(&mut self) {
        if !self.core.exhausted {
            return;
        }
        self.s.geometry.stop();
        self.s.control.replacement = None;
        self.s.control.retry.cancel();
        if self.s.control.target.is_some() && !self.s.control.needs_user() {
            self.needs_user(ControlState::Failed);
        }
    }

    /// Ends the parts of a stopped session. Returns whether it is over.
    fn advance_teardown(&mut self) -> bool {
        let now_us = self.core.now_us;
        let Some(mut teardown) = self.s.teardown else {
            return false;
        };
        let may_wait = now_us < teardown.release_until_us;
        if !teardown.disconnect_requested && !(may_wait && self.s.cleanup.is_calling()) {
            teardown.disconnect_requested = true;
            match self.s.control.link {
                Link::Open => {
                    // Only the end of the call counts from now on, and not what the backend says
                    // about the link while it closes it.
                    self.s.control.link = Link::Closing;
                    self.effects.push(Effect::Disconnect {
                        session_id: self.s.id,
                        control_epoch: self.s.control.epoch,
                    });
                }
                // The answer to the request that was made before ends this one too.
                Link::Closing => {}
                Link::Closed => teardown.disconnected = true,
            }
        }
        self.s.teardown = Some(teardown);
        // The actor always reports how a command ended that it gave up on.
        let is_running = self.s.control.running.is_some();
        let over = teardown.disconnected && teardown.stream_stopped && !is_running;
        if !over && now_us < teardown.deadline_us {
            return false;
        }
        self.abandon_command();
        let is_owed = self.s.control.target.is_some() && self.core.obligation.is_some();
        if self.s.cleanup.is_pending() || is_owed {
            self.report(Report::ReleaseUnconfirmed);
        }
        true
    }
}

/// What the geometry barrier needs to know about the rest. A free function, so that
/// the geometry itself stays free to change.
fn surroundings<'a>(core: &'a Core, stream: &'a Stream, control: &'a Control) -> Surroundings<'a> {
    Surroundings {
        mode: control.mode(),
        eligibility: stream.assess(core.now_us).eligibility,
        frame: stream.liveness().and_then(Liveness::frame),
        stream_epoch: stream.epoch,
        control_epoch: control.epoch,
        records: core.records.as_ref(),
        versions: core.versions,
    }
}
