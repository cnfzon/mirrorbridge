//! Short words for the scenarios of the schedule: what is planned, when it starts, and what one
//! batch of events does.
#![allow(dead_code)] // Each test binary uses only a part.

use mirrorbridge_contracts::{ControlState, ErrorKind, StreamState};
use mirrorbridge_orchestrator::{
    reduce_batch, ClosingCause, ControlEvent, Effect, Event, RetryStatus, State, StreamEvent,
    Subsystem, UserEvent,
};

use super::judge::factor;
use super::line::{Close, End, Error, Line, Look, Seen, Try};
use super::support::MS;

pub const S: u64 = 1_000 * MS;
pub const SEED: u64 = 0x4D42_0B35;
pub const BASES: [u64; 5] = [500, 1_000, 2_000, 4_000, 8_000];
pub const LOCKED: ErrorKind = ErrorKind::DeviceLocked;
pub const LOST: ErrorKind = ErrorKind::TransportLost;
/// The stream ends for good at the beginning, where it only costs time.
pub const NO_STREAM: Look = Look::Shows {
    after_us: MS,
    lasts_us: MS,
    close: Close::Fatal,
};

/// The delay of the automatic start with this number, as attempt `attempt` of its cycle.
pub fn delay(side: &[u8; 8], number: u64, attempt: usize) -> u64 {
    BASES[attempt - 1] * factor(SEED, side, number)
}

pub fn control_delay(number: u64, attempt: usize) -> u64 {
    delay(b"CONTROL1", number, attempt)
}

pub fn stream_delay(number: u64, attempt: usize) -> u64 {
    delay(b"STREAM_1", number, attempt)
}

pub fn fails_after(kind: ErrorKind, after_us: u64) -> Try {
    Try::Fails {
        error: kind.into(),
        after_us,
    }
}

pub fn hinted(kind: ErrorKind, hint_ms: u64) -> Error {
    Error {
        kind,
        hint_ms: Some(hint_ms),
    }
}

/// The first release is refused, and the backend reports events or not.
pub const REFUSED_RELEASE: Try = Try::Works {
    release: Err(Error {
        kind: ErrorKind::DeviceLocked,
        hint_ms: None,
    }),
    is_locked: true,
    lasts_us: 0,
    end: End::Never,
};

pub fn line(tries: Vec<Try>, looks: Vec<Look>) -> Line {
    let mut line = Line::new(SEED, tries, looks);
    line.start();
    line
}

pub fn quiet_line(tries: Vec<Try>) -> Line {
    line(tries, vec![NO_STREAM])
}

pub fn without_events(tries: Vec<Try>) -> Line {
    let mut line = Line::new(SEED, tries, vec![NO_STREAM]);
    line.reports_events = false;
    line.control.without_events();
    line.start();
    line
}

pub fn run(line: &mut Line, duration: u64) {
    line.run(duration).unwrap_or_else(|error| panic!("{error}"));
}

pub fn control(line: &Line) -> RetryStatus {
    let status = line.state().retry_status(Subsystem::Control);
    status.expect("a session")
}

pub fn stream(line: &Line) -> RetryStatus {
    let status = line.state().retry_status(Subsystem::Stream);
    status.expect("a session")
}

pub fn control_state(line: &Line) -> ControlState {
    line.sim.view().control.state
}

pub fn stream_state(line: &Line) -> StreamState {
    line.sim.view().presentation.stream
}

pub fn has(line: &Line, cause: ClosingCause) -> bool {
    let causes = line.state().closing_causes();
    causes.is_some_and(|causes| causes.contains(cause))
}

/// Every start of control but the first one of the session.
pub fn connects(line: &Line) -> Vec<u64> {
    line.times(Seen::Connect).split_off(1)
}

pub fn receivers(line: &Line) -> Vec<u64> {
    line.times(Seen::Receiver).split_off(1)
}

/// Runs until control has asked for a connection this many times, the first one included.
pub fn run_until_connect(line: &mut Line, count: usize) -> u64 {
    let start = line.now;
    while line.times(Seen::Connect).len() < count {
        assert!(
            line.now < start + 2_000 * S,
            "connection {count} never came"
        );
        run(line, MS);
    }
    line.times(Seen::Connect)[count - 1]
}

/// What the reducer does with these events in one transition, now or a little later. The line
/// itself does not change.
pub fn batch(line: &Line, events: Vec<Event>, at_us: u64) -> (State, Vec<Effect>) {
    let next = reduce_batch(line.state(), events, at_us);
    (next.next, next.effects)
}

pub fn user(line: &Line, event: UserEvent) -> Event {
    Event::User {
        session_id: line.sim.session,
        event,
    }
}

pub fn of_stream(line: &Line, event: StreamEvent) -> Event {
    Event::Stream {
        session_id: line.sim.session,
        stream_epoch: line.state().stream_epoch().expect("a session"),
        event,
    }
}

pub fn of_control(line: &Line, event: ControlEvent) -> Event {
    Event::Control {
        session_id: line.sim.session,
        control_epoch: line.state().control_epoch().expect("a session"),
        event,
    }
}

pub fn starts(effects: &[Effect]) -> usize {
    let is_start = |effect: &&Effect| {
        matches!(
            effect,
            Effect::Connect { .. } | Effect::StartReceiver { .. }
        )
    };
    effects.iter().filter(is_start).count()
}
