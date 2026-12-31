//! Properties of the recovery on the reducer alone (step S6): 100,000 random cases each, with a
//! fixed seed.
//!
//! R1: nothing opens input before the whole path of every doubt and every pending release is
//! complete (UC-13, RO-05). R2: no command is ever sent twice, and none that was offered in
//! doubt is sent later. R3: whatever is wrong in one field changes nothing. R4: one release at a
//! time, one end for each doubt, one rebuild for each doubt with isolation and none without.
//! If nothing else happens, the user is asked as soon as the time has come. R5: from everywhere
//! there is a way back, as soon as everything works. R6: the user is asked only when ADR-0013
//! allows it. R7: a release or a check that fails after the answer of the user uses it up.
//!
//! `Sim` checks every transition of every case against its own books (`support/ledger.rs`). The
//! rules here are other ones, and they read only what went in and what came out.
//! `RETRY_CASES` and `RETRY_SEED` change the number of cases and the seed.

#[path = "support/runner.rs"]
mod runner;
mod support;

use std::collections::HashSet;

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, CommandIdentity, ControlCommand, ControlState, CoordinateMode,
    Delivery, ErrorKind, OperationIsolation, StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    AskedOperation, ClosingCause, CommandOutcome, ControlEvent, ControlTarget, DeviceHandle,
    Effect, Event, Failure, InputIdentity, Obstacle, Path, RecoveryConfirmation, RecoveryQuestion,
    Report, SameDeviceProof, StateReading, Statements, StreamEvent, Subsystem, UserEvent, Way,
    PATH_A_US,
};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use proptest::sample::select;
use runner::{check_in_parts, Counts};
use support::{
    button, empty_snapshot, key, other_target, second_target, target, Auto, Sim, MS, NO, YES,
};

const S: u64 = 1_000 * MS;

/// What a backend declares for a command.
const LIMITS: [Option<u64>; 6] = [
    Some(5 * S),
    Some(5 * S),
    Some(3 * S),
    Some(PATH_A_US),
    Some(0),
    None,
];

/// Something about the past that is wrong in one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrong {
    Sequence,
    Epoch,
    Session,
    /// The envelope is right, and the event in it comes from another connection.
    Inside,
    QuestionId,
    QuestionSession,
    QuestionStream,
    QuestionEpoch,
    QuestionCommand,
    QuestionBackend,
    /// The answer to a question that is gone.
    Old,
    Half,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The user presses something, and the phone does it.
    Press,
    /// The same, but nobody knows whether it happened. The flag says that the release after it
    /// fails.
    Lose(Option<u64>, bool),
    /// Somebody offers a command.
    Offer,
    /// The same with the end of the command, which the backend reports before the result is
    /// unknown.
    LoseKnown(Option<u64>),
    /// The backend reports the end of the last lost command.
    End(Read),
    /// The user answers what is asked: about the operation, about the release.
    Answer(bool, bool),
    /// The user waits for the question and answers it.
    Settle(bool, bool),
    Wrong(Wrong),
    /// The next releases and checks: they work, nobody answers, or the running one ends.
    Releases(Next),
    Checks(Next),
    /// An event of the backend was lost, so another check replaces the one that runs.
    LoseEvent,
    /// The first part of the running check comes alone.
    Report(Option<Odd>),
    LoseLink,
    Retry,
    Switch(u8),
    /// The same, and the old backend cannot release what is pressed.
    Leave(u8),
    /// The user stops, and starts again.
    Restart(u8),
    Lock(bool),
    /// The user looks at the phone and at a new picture.
    Look,
    NewStream,
    /// What the backend says about its next connections.
    Isolation(bool),
    Wait(u64),
    /// Until this moment of the doubt, and a microsecond more or less.
    UntilRebuild(i64),
    UntilLimit(i64),
}

/// How the state gets to read a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// So many microseconds after it was sent.
    After(u64),
    /// Another event was lost.
    AmongLosses,
}

fn read() -> impl Strategy<Value = Read> {
    prop_oneof![
                1 => Just(Read::After(S - 1)),
        2 => Just(Read::After(S)),
        1 => (S..60 * S).prop_map(Read::After),
        1 => Just(Read::AmongLosses),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Work,
    Hang,
    Good,
    Bad(ErrorKind),
    /// The backend answers, and the answer is no good one. A release fails.
    Odd(Odd),
}

/// What is wrong with a check that did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Odd {
    OldReport,
    LateReport,
    OldAbilities,
    /// Of a backend that cannot work without them.
    NoMetrics,
}

const ODD: [Odd; 4] = [
    Odd::OldReport,
    Odd::LateReport,
    Odd::OldAbilities,
    Odd::NoMetrics,
];

fn next() -> impl Strategy<Value = Next> {
    let kinds = vec![
        ErrorKind::Transient,
        ErrorKind::Timeout,
        ErrorKind::Internal,
    ];
    prop_oneof![
        3 => Just(Next::Work),
        2 => Just(Next::Hang),
        2 => Just(Next::Good),
        2 => select(kinds).prop_map(Next::Bad),
        1 => select(ODD.to_vec()).prop_map(Next::Odd),
    ]
}

fn wrong() -> impl Strategy<Value = Wrong> {
    select(vec![
        Wrong::Sequence,
        Wrong::Epoch,
        Wrong::Session,
        Wrong::Inside,
        Wrong::QuestionId,
        Wrong::QuestionSession,
        Wrong::QuestionStream,
        Wrong::QuestionEpoch,
        Wrong::QuestionCommand,
        Wrong::QuestionBackend,
        Wrong::Old,
        Wrong::Half,
    ])
}

/// What belongs to one connection and its doubt.
fn quiet_turn() -> impl Strategy<Value = Turn> {
    let offsets = || select(vec![-1_i64, 0, 1]);
    prop_oneof![
        3 => Just(Turn::Press),
        8 => (select(LIMITS.to_vec()), any::<bool>()).prop_map(|(limit, fails)| Turn::Lose(limit, fails)),
                1 => select(LIMITS.to_vec()).prop_map(Turn::LoseKnown),
        3 => Just(Turn::Offer),
        4 => Just(Turn::End(Read::After(0))),
        3 => (any::<bool>(), any::<bool>()).prop_map(|(a, b)| Turn::Answer(a || !b, b)),
        4 => (any::<bool>(), any::<bool>()).prop_map(|(a, b)| Turn::Settle(a || !b, b)),
        3 => (0..3 * S).prop_map(Turn::Wait),
        4 => offsets().prop_map(Turn::UntilRebuild),
        6 => offsets().prop_map(Turn::UntilLimit),
    ]
}

fn turn() -> impl Strategy<Value = Turn> {
    prop_oneof![
        24 => quiet_turn(),
        5 => wrong().prop_map(Turn::Wrong),
        5 => next().prop_map(Turn::Releases),
        5 => next().prop_map(Turn::Checks),
                3 => read().prop_map(Turn::End),
        2 => Just(Turn::LoseLink),
        1 => Just(Turn::Retry),
        3 => (0..5_u8).prop_map(Turn::Switch),
        3 => (0..5_u8).prop_map(Turn::Leave),
        1 => (0..5_u8).prop_map(Turn::Restart),
        2 => any::<bool>().prop_map(Turn::Lock),
        6 => Just(Turn::Look),
        1 => Just(Turn::NewStream),
        2 => any::<bool>().prop_map(Turn::Isolation),
    ]
}

fn choice(number: u8) -> ControlTarget {
    let mock = |device: Option<u64>| ControlTarget {
        device: device.map(DeviceHandle::new),
        ..target()
    };
    match number {
        0 => target(),
        1 => other_target(),
        2 => second_target(),
        3 => mock(Some(2)),
        _ => mock(None),
    }
}

#[derive(Debug, Clone)]
struct Case {
    isolation: bool,
    turns: Vec<Turn>,
}

fn case(
    turn: impl Strategy<Value = Turn>,
    most: usize,
    leaves: bool,
) -> impl Strategy<Value = Case> {
    let turns = vec(turn, 3..most);
    (any::<bool>(), turns).prop_map(move |(isolation, mut turns)| {
        // Without a doubt there is nothing to see, so most cases begin with one.
        let count = turns.len();
        let limit = LIMITS[count % LIMITS.len()];
        match count % 5 {
            0 => {}
            1 if leaves => turns.insert(0, Turn::Leave(1 + (count % 4) as u8)),
            other => turns.insert(0, Turn::Lose(limit, other == 2)),
        }
        Case { isolation, turns }
    })
}

/// The user is asked about an operation, a release or both, and answers. After that, the steps of
/// the backend come one by one, and some of them fail.
fn answered() -> impl Strategy<Value = Case> {
    // Only the last one leaves the connection, if the check had to prove something.
    let kinds = || {
        select(vec![
            ErrorKind::Transient,
            ErrorKind::Timeout,
            ErrorKind::Internal,
            ErrorKind::CapabilityChanged,
        ])
    };
    let step = prop_oneof![
        3 => Just(Turn::Checks(Next::Good)),
        2 => kinds().prop_map(|kind| Turn::Checks(Next::Bad(kind))),
        2 => select(ODD.to_vec()).prop_map(|odd| Turn::Checks(Next::Odd(odd))),
        1 => option::weighted(0.6, select(ODD.to_vec())).prop_map(Turn::Report),
        4 => Just(Turn::LoseEvent),
        1 => Just(Turn::Releases(Next::Good)),
        1 => Just(Turn::Look),
        1 => (0..2 * S).prop_map(Turn::Wait),
    ];
    let release = prop_oneof![
        5 => Just(Next::Good),
        1 => kinds().prop_map(Next::Bad),
    ];
    let start = (select(LIMITS.to_vec()), any::<bool>(), 0..4_u8);
    let round = (release, vec(step, 1..7));
    (start, vec(round, 1..4)).prop_map(|((limit, fails, leaves), rounds)| {
        let mut turns = vec![Turn::Lose(limit, fails)];
        turns.extend((leaves < 3).then_some(Turn::Leave(leaves)));
        for (release, steps) in rounds {
            turns.extend([Turn::Releases(Next::Hang), Turn::Checks(Next::Hang)]);
            turns.push(Turn::Settle(true, true));
            turns.push(Turn::Releases(release));
            turns.extend(steps);
            turns.extend([Turn::Releases(Next::Work), Turn::Checks(Next::Work)]);
        }
        Case {
            isolation: false,
            turns,
        }
    })
}

/// What a question is about: its number, the session, the epochs of stream and control, and the
/// operation.
type Asked = (u64, u128, (u64, u64), AskedOperation);

/// The phone, the backend and the user, and what a stranger would write down about them.
struct World {
    sim: Sim,
    counts: Vec<(&'static str, bool)>,
    /// How much of the log was read.
    read: usize,
    /// The last command whose result is unknown, when that began, and its limit.
    lost: Option<(CommandIdentity, u64, Option<u64>)>,
    /// The end of this command was reported, and how.
    reported: Option<(CommandIdentity, Read)>,
    ends: usize,
    losses: usize,
    questions: Vec<RecoveryQuestion>,
    withdrawn: HashSet<u64>,
    /// The releases without an answer that the test holds back.
    held: Option<(u64, u64, u32)>,
    asked: HashSet<(u64, u64, u32)>,
    checks: Option<(u64, u64, u64)>,
    /// The check that replaced it. The backend gets it as soon as the first one has ended.
    next_check: Option<(u64, u64)>,
    refused: Vec<InputIdentity>,
}

impl World {
    fn new(isolation: bool) -> Self {
        let sim = Sim::active_with(CoordinateMode::Relative, |sim| {
            sim.isolation = isolation_of(isolation);
            sim.backend_us = Some(0);
        });
        let mut world = Self {
            sim,
            counts: Vec::new(),
            read: 0,
            lost: None,
            reported: None,
            ends: 0,
            losses: 0,
            questions: Vec::new(),
            withdrawn: HashSet::new(),
            held: None,
            asked: HashSet::new(),
            checks: None,
            next_check: None,
            refused: Vec::new(),
        };
        world.read();
        world
    }

    fn met(&mut self, what: &'static str, met: bool) {
        self.counts.push((what, met));
    }

    fn is_lost(&self) -> bool {
        self.ends < self.losses
    }

    /// Reads what came out since the last turn.
    fn read(&mut self) {
        let (release, state) = (self.sim.auto.release, self.sim.auto.read_state);
        for (at_us, effect) in &self.sim.log[self.read..] {
            match *effect {
                Effect::Release {
                    control_epoch,
                    cleanup_id,
                    attempt,
                    ..
                } => {
                    let own = (control_epoch, cleanup_id, attempt);
                    assert!(self.asked.insert(own), "asked twice: {own:?}");
                    if !release {
                        // R4: the executor would wait, but the state must not even ask.
                        let old = self.held.replace(own);
                        let is_free = old.is_none_or(|(epoch, ..)| epoch < control_epoch);
                        assert!(is_free, "two releases of one connection: {old:?}, {own:?}");
                    }
                }
                Effect::ReadState {
                    control_epoch,
                    request_id,
                    ..
                } if !state => {
                    if self
                        .checks
                        .is_some_and(|(epoch, ..)| epoch == control_epoch)
                    {
                        self.next_check = Some((control_epoch, request_id));
                    } else {
                        self.checks = Some((control_epoch, request_id, *at_us));
                        self.next_check = None;
                    }
                }
                Effect::AskRecovery(question) => self.questions.push(question),
                Effect::WithdrawRecovery { request_id, .. } => {
                    assert!(self.withdrawn.insert(request_id), "taken back twice");
                }
                Effect::Report(Report::DoubtEnded(_)) => self.ends += 1,
                _ => {}
            }
        }
        self.read = self.sim.log.len();
        assert!(self.ends <= self.losses, "one end for each doubt");
    }

    /// A new command with a fresh proof of the picture, so nothing else delays it.
    fn submit(&mut self, gesture_id: Option<u64>, command: ControlCommand) -> u64 {
        self.sim.wait(1);
        if self.sim.is_open() {
            self.sim.prove(1);
        }
        let id = self.sim.submit(gesture_id, command);
        self.sim.wait(0);
        id
    }

    /// Time passes with a sender that answers, as seldom as it may.
    fn pass(&mut self, duration: u64) {
        let end = self.sim.now + duration;
        while self.sim.now < end {
            self.sim.wait((500 * MS).min(end - self.sim.now));
            if self.sim.state.stream_epoch().is_some() {
                self.sim.probe(0);
            }
        }
    }

    fn until(&mut self, at_us: u64) {
        self.pass(at_us.saturating_sub(self.sim.now));
    }

    /// The end of the last lost command.
    fn end(&mut self, read: Read) {
        if let Some((command, ..)) = self.lost {
            self.end_of(command, read);
        }
    }

    fn end_of(&mut self, command: CommandIdentity, read: Read) {
        let (session_id, control_epoch) = (command.session_id, command.control_epoch);
        let mut snapshot = self.sim.end_of(session_id, control_epoch, command.sequence);
        match read {
            Read::After(waited_us) => {
                let sent_us = self.sim.now.saturating_sub(waited_us);
                snapshot.operation.first_unread_us = Some(sent_us);
            }
            Read::AmongLosses => {
                self.sim.ends_reported += 1;
                snapshot.last_sequence += 1;
                snapshot.lost_events = 1;
            }
        }
        self.reported = Some((command, read));
        self.sim.send(Event::Control {
            session_id,
            control_epoch,
            event: ControlEvent::Observed(Box::new(snapshot)),
        });
    }

    fn lose(&mut self, limit: Option<u64>, fails: bool, is_known: bool) {
        self.sim.longest_us = limit;
        self.sim.backend_us = None;
        let id = self.submit(None, key(true));
        if let Some(CommandOutcome::Dispatched(own)) = self.sim.outcome(id) {
            let since_us = self.sim.now;
            let release = self.sim.auto.release;
            self.sim.auto.release &= !fails;
            if is_known {
                self.end_of(own, Read::After(0));
            }
            self.lost = Some((own, since_us, limit));
            self.losses += 1;
            self.sim.finish(own.sequence, Delivery::Unknown);
            self.read();
            if let Some((epoch, id, attempt)) = self.held.take_if(|_| fails) {
                let error = Err(ErrorKind::Transient);
                self.sim.finish_cleanup(epoch, id, attempt, error);
                self.read();
            }
            self.sim.auto.release = release;
        }
        self.sim.answers_at = None;
        self.sim.backend_us = Some(0);
    }

    fn act(&mut self, turn: Turn) {
        match turn {
            Turn::Press if self.sim.is_open() => {
                let gesture = self.sim.input_id + 1_000;
                let command = if gesture.is_multiple_of(2) {
                    button(true)
                } else {
                    key(true)
                };
                self.submit(Some(gesture), command);
            }
            Turn::Lose(limit, fails) if self.sim.is_open() => self.lose(limit, fails, false),
            Turn::LoseKnown(limit) if self.sim.is_open() => self.lose(limit, false, true),
            Turn::Offer => {
                let was_open = self.sim.is_open();
                let is_lost = self.is_lost();
                let id = self.submit(None, key(true));
                let is_sent = self.sim.was_dispatched(id);
                assert!(was_open || !is_sent, "sent through a closed gate");
                if is_lost {
                    assert!(self.sim.refusal(id).is_some(), "refused at once");
                    self.refused.push(self.sim.input(id));
                }
                self.met("commands offered in doubt", is_lost);
                self.met("commands sent after a doubt", is_sent && self.ends > 0);
            }
            Turn::End(read) => self.end(read),
            Turn::Answer(operation, release) => {
                if let Some(question) = self.sim.question() {
                    let say = |yes| if yes { YES } else { NO };
                    self.sim
                        .answer_recovery(question, say(operation), say(release));
                    self.met("answers", true);
                }
            }
            Turn::Settle(operation, release) => {
                self.act(Turn::UntilLimit(0));
                if self.sim.question().is_none() {
                    self.look();
                }
                self.act(Turn::Answer(operation, release));
            }
            Turn::Wrong(wrong) => self.wrong(wrong),
            Turn::Releases(next) => {
                self.sim.auto.release = next == Next::Work;
                let result = match next {
                    Next::Hang => return,
                    Next::Bad(kind) => Err(kind),
                    Next::Odd(_) => Err(ErrorKind::Transient),
                    Next::Work | Next::Good => Ok(()),
                };
                if let Some((epoch, id, attempt)) = self.held.take() {
                    self.sim.finish_cleanup(epoch, id, attempt, result);
                }
            }
            Turn::Checks(next) => {
                self.sim.auto.read_state = next == Next::Work;
                let result = match next {
                    Next::Hang => return,
                    Next::Bad(kind) => Err(kind.into()),
                    Next::Odd(odd) => Ok(Box::new(self.reading(Some(odd)))),
                    Next::Work | Next::Good => Ok(Box::new(self.sim.state_reading())),
                };
                let is_odd = matches!(next, Next::Odd(_)) && self.next_check.is_some();
                self.met("replaced checks that are no good", is_odd);
                self.end_check(result);
                if next == Next::Work {
                    self.end_checks();
                }
            }
            Turn::LoseEvent => {
                self.sim.ends_reported += 1;
                let mut snapshot = empty_snapshot();
                snapshot.last_sequence = self.sim.ends_reported;
                snapshot.lost_events = 1;
                self.sim.observe(snapshot);
            }
            Turn::Report(odd) => {
                if let Some((epoch, request_id, began_us)) = self.checks {
                    let reading = self.reading(odd);
                    self.met("bad reports that came alone", odd.is_some());
                    let event = ControlEvent::HealthChecked {
                        request_id,
                        began_us,
                        health: reading.health,
                        capability_revision: reading.capabilities.capability_revision,
                    };
                    self.sim.send_control(epoch, event);
                }
            }
            Turn::LoseLink => {
                let mut snapshot = empty_snapshot();
                snapshot.closed = true;
                self.sim.observe(snapshot);
            }
            Turn::Retry => {
                self.sim.user(UserEvent::RetryControl);
            }
            Turn::Switch(number) => {
                self.sim.user(UserEvent::SelectControl(choice(number)));
            }
            Turn::Leave(number) => {
                let epoch = self.sim.control_epoch();
                let release = std::mem::replace(&mut self.sim.auto.release, false);
                self.sim.user(UserEvent::SelectControl(choice(number)));
                self.read();
                if let Some((own, id, attempt)) = self.held.filter(|(own, ..)| *own == epoch) {
                    self.held = None;
                    self.sim
                        .finish_cleanup(own, id, attempt, Err(ErrorKind::Timeout));
                    self.read();
                }
                self.sim.auto.release = release;
                if let Some((own, id, attempt)) = self.held.take_if(|_| release) {
                    self.sim.finish_cleanup(own, id, attempt, Ok(()));
                }
            }
            Turn::Restart(number) => {
                self.sim.user(UserEvent::Stop);
                self.sim.wait(3 * S);
                self.sim.session += 1;
                self.sim.start(Some(choice(number)));
                self.sim.go_live();
            }
            Turn::Lock(is_locked) => {
                self.sim.locked = Some(is_locked);
                if !is_locked {
                    self.unlock();
                }
            }
            Turn::Look => self.look(),
            Turn::NewStream => {
                self.sim.stream(StreamEvent::TransportClosed);
                self.sim.wait(2 * S);
                if let Some(epoch) = self.sim.state.stream_epoch() {
                    // Every second one proves that it is the same phone, so the gate keeps the
                    // old confirmation. The question does not (ADR-0013, condition 5).
                    let proof = (epoch % 2 == 0).then(SameDeviceProof::for_test);
                    self.sim.go_live_with(proof);
                }
            }
            Turn::Isolation(isolation) => self.sim.isolation = isolation_of(isolation),
            Turn::Wait(time) => self.pass(time),
            Turn::UntilRebuild(offset) => {
                if let Some((_, since_us, _)) = self.lost {
                    let at_us = (since_us + PATH_A_US).saturating_add_signed(offset);
                    self.until(at_us);
                }
            }
            Turn::UntilLimit(offset) => {
                if let Some((_, since_us, Some(limit))) = self.lost {
                    let at_us = since_us + limit.max(PATH_A_US);
                    self.until(at_us.saturating_add_signed(offset));
                }
            }
            Turn::Press | Turn::Lose(..) | Turn::LoseKnown(_) => {}
        }
    }

    fn unlock(&mut self) {
        let (sender, mut receiver) = backend_events(self.sim.session, self.sim.control_epoch());
        sender.send(BackendEventKind::DeviceUnlocked, self.sim.now);
        let mut snapshot = receiver.read();
        self.sim.ends_reported += 1;
        snapshot.lock.counter = self.sim.ends_reported;
        snapshot.last_sequence = self.sim.ends_reported;
        self.sim.observe(snapshot);
    }

    fn look(&mut self) {
        self.sim.confirm();
        self.sim.wait(MS);
        self.sim.frame();
        self.pass(300 * MS);
    }

    /// R3: the event is sent, and nothing of the past may change.
    fn wrong(&mut self, wrong: Wrong) {
        let end = |sim: &mut Sim, command: CommandIdentity, inside: CommandIdentity| {
            let snapshot = sim.end_of(inside.session_id, inside.control_epoch, inside.sequence);
            Event::Control {
                session_id: command.session_id,
                control_epoch: command.control_epoch,
                event: ControlEvent::Observed(Box::new(snapshot)),
            }
        };
        let current = CommandIdentity {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            sequence: self.lost.map_or(1, |(command, ..)| command.sequence),
        };
        let lost = self.lost.map_or(current, |(command, ..)| command);
        let answer = |question: RecoveryQuestion, operation: Statements, release: Statements| {
            let answer = RecoveryConfirmation::new(question, operation, release);
            Event::RecoveryConfirmed(Box::new(answer))
        };
        let question = self.sim.question();
        let build = |change: fn(&mut Asked)| {
            let question = question?;
            let mut parts = (
                question.request_id(),
                self.sim.session,
                (self.sim.stream_epoch(), self.sim.control_epoch()),
                question.operation()?,
            );
            change(&mut parts);
            let (id, session, epochs, operation) = parts;
            let release = question.release();
            let other = RecoveryQuestion::for_test(id, session, epochs, Some(operation), release);
            assert_ne!(other, question);
            Some(answer(other, YES, YES))
        };
        let event = match wrong {
            Wrong::Sequence => {
                let other = CommandIdentity {
                    sequence: lost.sequence + 1,
                    ..lost
                };
                Some(end(&mut self.sim, other, other))
            }
            Wrong::Epoch => {
                let other = CommandIdentity {
                    control_epoch: lost.control_epoch + 1,
                    ..lost
                };
                Some(end(&mut self.sim, other, other))
            }
            Wrong::Session => {
                let other = CommandIdentity {
                    session_id: lost.session_id - 1,
                    ..lost
                };
                Some(end(&mut self.sim, other, other))
            }
            Wrong::Inside => {
                let other = CommandIdentity {
                    control_epoch: current.control_epoch + 1,
                    ..current
                };
                Some(end(&mut self.sim, current, other))
            }
            Wrong::QuestionId => build(|parts| parts.0 += 1),
            Wrong::QuestionSession => build(|parts| parts.1 += 1),
            Wrong::QuestionStream => build(|parts| parts.2 .0 += 1),
            Wrong::QuestionEpoch => build(|parts| parts.2 .1 += 1),
            Wrong::QuestionCommand => build(|parts| parts.3.command.sequence += 1),
            Wrong::QuestionBackend => build(|parts| {
                parts.3.backend = match parts.3.backend {
                    BackendKind::Mock => BackendKind::Wda,
                    _ => BackendKind::Mock,
                };
            }),
            Wrong::Old => {
                let old = self.questions.iter().rev();
                let old = old.copied().find(|old| Some(*old) != question);
                old.map(|old| answer(old, YES, YES))
            }
            Wrong::Half => question.map(|question| {
                let phone = Statements {
                    is_affected_phone: true,
                    has_stopped: false,
                };
                let stopped = Statements {
                    is_affected_phone: false,
                    has_stopped: true,
                };
                answer(question, phone, stopped)
            }),
        };
        let Some(event) = event else { return };
        let is_open = self.sim.is_open();
        let before = self.sim.state.recovery();
        let effects = self.sim.send(event);
        assert_eq!(self.sim.state.recovery(), before, "{wrong:?}");
        assert_eq!(self.sim.is_open(), is_open, "{wrong:?}");
        assert_eq!(effects, [], "{wrong:?}");
        self.met("wrong events in doubt", self.is_lost());
        self.met(
            match wrong {
                Wrong::Sequence | Wrong::Epoch | Wrong::Session | Wrong::Inside => "wrong ends",
                Wrong::Old => "answers to old questions",
                Wrong::Half => "half answers",
                _ => "wrong answers",
            },
            true,
        );
    }

    /// Everything works from now on.
    fn heal(&mut self) {
        self.sim.auto = Auto::ALL;
        self.sim.locked = Some(false);
        if let Some((epoch, id, attempt)) = self.held.take() {
            self.sim.finish_cleanup(epoch, id, attempt, Ok(()));
        }
        self.end_checks();
        self.unlock();
    }

    /// What the running check finds.
    fn reading(&self, odd: Option<Odd>) -> StateReading {
        let mut reading = self.sim.state_reading();
        let began_us = self.checks.map_or(self.sim.now, |(.., began_us)| began_us);
        match odd {
            None => {}
            Some(Odd::OldReport) => reading.health.observed_us = began_us - 1,
            Some(Odd::LateReport) => reading.health.observed_us = began_us + 1_500 * MS + 1,
            Some(Odd::OldAbilities) => reading.capabilities.capability_revision = 0,
            Some(Odd::NoMetrics) => {
                reading.capabilities.coordinate_mode = CoordinateMode::Absolute;
                reading.metrics = None;
            }
        }
        reading
    }

    /// The running check ends, and the one that has replaced it begins. An executor makes one
    /// call at a time.
    fn end_check(&mut self, result: Result<Box<StateReading>, Failure>) {
        if let Some((epoch, request_id, began_us)) = self.checks.take() {
            let next = self.next_check.take();
            self.checks = next.map(|(epoch, request_id)| (epoch, request_id, self.sim.now));
            let is_replaced = self.checks.is_some();
            self.met("replaced checks that fail", is_replaced && result.is_err());
            let event = ControlEvent::StateRead {
                request_id,
                began_us,
                result,
            };
            self.sim.send_control(epoch, event);
        }
    }

    fn end_checks(&mut self) {
        while self.checks.is_some() {
            let reading = self.sim.state_reading();
            self.end_check(Ok(Box::new(reading)));
        }
    }
}

const fn isolation_of(is_verified: bool) -> OperationIsolation {
    if is_verified {
        OperationIsolation::Verified
    } else {
        OperationIsolation::NotGuaranteed
    }
}

fn run(
    case: &Case,
    counts: &Counts,
    judge: impl Fn(&mut World, Option<Turn>) -> Result<(), TestCaseError>,
) -> Result<(), TestCaseError> {
    let mut world = World::new(case.isolation);
    for turn in &case.turns {
        world.act(*turn);
        world.read();
        judge(&mut world, Some(*turn))?;
    }
    judge(&mut world, None)?;
    for (what, met) in world.counts {
        counts.count(what, met);
    }
    for (what, count) in [
        (
            "doubts that ended by themselves (A)",
            world.sim.ledger.ends[0],
        ),
        (
            "doubts that ended with a new link (B)",
            world.sim.ledger.ends[1],
        ),
        ("doubts that the user ended (C)", world.sim.ledger.ends[2]),
        ("releases by their origin", world.sim.ledger.releases[0]),
        (
            "releases that the user confirmed",
            world.sim.ledger.releases[1],
        ),
    ] {
        (0..count).for_each(|_| counts.count(what, true));
    }
    Ok(())
}

fn r1_nothing_opens_before_the_path_is_complete(world: &mut World) -> Result<(), TestCaseError> {
    let is_left = world.is_lost() || world.sim.state.release_owner().is_some();
    prop_assert!(!(is_left && world.sim.is_open()));
    prop_assert_eq!(world.is_lost(), world.sim.state.doubt().is_some());
    let is_ready = world.sim.view().control.state == ControlState::Ready;
    prop_assert!(!(world.is_lost() && is_ready), "ready in doubt");
    world.met("turns with something left", is_left);
    world.met("turns with input", world.sim.is_open());
    Ok(())
}

fn r2_no_command_is_sent_again(world: &mut World) -> Result<(), TestCaseError> {
    let sent = &world.sim.sent;
    let identities = sent
        .iter()
        .map(|(_, e)| (e.session_id, e.control_epoch, e.sequence));
    let identities: HashSet<_> = identities.collect();
    prop_assert_eq!(identities.len(), sent.len(), "one identity for each");
    // Every command was made at its own time, so a second one would show.
    let created: HashSet<_> = sent.iter().map(|(_, e)| e.created_us).collect();
    prop_assert_eq!(created.len(), sent.len(), "sent again");
    let results = &world.sim.results;
    let is_sent = |outcome| matches!(outcome, CommandOutcome::Dispatched(_));
    let dispatched = results.iter().filter(|(_, result)| is_sent(result.outcome));
    prop_assert_eq!(dispatched.count(), sent.len());
    for id in std::mem::take(&mut world.refused) {
        let own = world.sim.results.iter().filter(|(_, r)| r.input == id);
        let own: Vec<_> = own.map(|(_, result)| result.outcome).collect();
        prop_assert!(matches!(own[..], [CommandOutcome::NotSent(_)]), "{:?}", own);
    }
    Ok(())
}

fn r6_the_user_is_asked_only_when_it_is_allowed(world: &mut World) -> Result<(), TestCaseError> {
    let sim = &world.sim;
    let question = sim.question();
    if let Some(question) = question {
        prop_assert_eq!(world.questions.last(), Some(&question), "nobody was asked");
        prop_assert!(!world.withdrawn.contains(&question.request_id()));
        prop_assert!(sim.state.control_epoch().is_some());
        prop_assert!(sim.state.stream_epoch().is_some());
        prop_assert!(!sim.has(ClosingCause::DeviceLocked));
        prop_assert!(!sim.has(ClosingCause::TargetUnconfirmed));
        if let Some(asked) = question.operation() {
            let (command, since_us, limit) = world.lost.expect("a doubt");
            prop_assert_eq!(asked.command, command);
            let limit = limit.expect("a declared limit");
            prop_assert!(sim.now >= since_us + limit, "too early");
            let is_original =
                (sim.session, sim.control_epoch()) == (command.session_id, command.control_epoch);
            prop_assert!(!is_original || sim.now >= since_us + PATH_A_US);
        }
        if let Some(asked) = question.release() {
            prop_assert_eq!(Some(asked.owner), sim.state.release_owner());
        }
    }
    let mut numbers = world.questions.windows(2);
    prop_assert!(numbers.all(|two| two[0].request_id() < two[1].request_id()));
    let is_about = question.map(|it| (it.operation().is_some(), it.release().is_some()));
    world.met(
        "questions about an operation",
        is_about == Some((true, false)),
    );
    world.met("questions about a release", is_about == Some((false, true)));
    world.met("questions about both", is_about == Some((true, true)));
    Ok(())
}

/// The three properties look at the same cases, after every turn.
#[test]
fn r1_r2_r6_in_every_turn_of_the_same_cases() {
    check_in_parts(
        file!(),
        "R1, R2 and R6",
        0,
        || case(turn(), 24, true),
        |case, counts| {
            run(&case, counts, |world, turn| {
                r1_nothing_opens_before_the_path_is_complete(world)?;
                r6_the_user_is_asked_only_when_it_is_allowed(world)?;
                if turn.is_none() {
                    r2_no_command_is_sent_again(world)?;
                }
                Ok(())
            })
        },
        &[
            ("turns with something left", 800_000),
            ("turns with input", 100_000),
            ("doubts that ended by themselves (A)", 5_000),
            ("doubts that ended with a new link (B)", 7_000),
            ("doubts that the user ended (C)", 4_000),
            ("releases by their origin", 50_000),
            ("releases that the user confirmed", 2_000),
            ("commands offered in doubt", 14_000),
            ("commands sent after a doubt", 1_500),
            ("questions about an operation", 30_000),
            ("questions about a release", 40_000),
            ("questions about both", 3_000),
        ],
    );
}

#[test]
fn r3_a_wrong_identity_changes_nothing() {
    check_in_parts(
        file!(),
        "R3",
        0,
        || {
            let turn = prop_oneof![3 => turn(), 2 => wrong().prop_map(Turn::Wrong)];
            case(turn, 24, true)
        },
        |case, counts| run(&case, counts, |_, _| Ok(())),
        &[
            ("wrong events in doubt", 50_000),
            ("wrong ends", 50_000),
            ("wrong answers", 5_000),
            ("answers to old questions", 2_500),
            ("half answers", 2_000),
        ],
    );
}

/// Only the doubt itself happens here, so nothing else can start a connection.
#[test]
fn r4_every_doubt_is_settled_once() {
    check_in_parts(
        file!(),
        "R4",
        0,
        || case(quiet_turn(), 20, false),
        |case, counts| {
            let limit = if case.isolation { 1 } else { 0 };
            run(&case, counts, |world, turn| {
                let by = |path| {
                    let own = Effect::Report(Report::DoubtEnded(path));
                    world.sim.log.iter().filter(|(_, e)| *e == own).count()
                };
                let (isolated, by_user) = (by(Path::Isolation), by(Path::User));
                // The first connection is the one with which the case began.
                let rebuilds = world.sim.connects() - 1;
                prop_assert!(rebuilds <= world.losses * limit);
                prop_assert!(rebuilds >= isolated && rebuilds <= isolated + 1);
                let status = world.sim.state.retry_status(Subsystem::Control);
                let starts = status.expect("control").automatic_starts;
                prop_assert_eq!(starts, rebuilds as u64, "one charge for each");
                // Nothing else happens here, so the time alone decides about the question.
                let asked_us = world.lost.filter(|_| world.is_lost() && !case.isolation);
                let asked_us = asked_us.and_then(|(_, since_us, limit)| {
                    limit.map(|limit| since_us + limit.max(PATH_A_US))
                });
                let is_time = asked_us.is_some_and(|at_us| world.sim.now >= at_us);
                prop_assert_eq!(world.sim.question().is_some(), is_time);
                world.met("questions at their time", is_time);
                if case.isolation {
                    prop_assert_eq!(by_user, 0, "nobody is asked for nothing");
                }
                if turn.is_none() {
                    world.met("rebuilds", rebuilds > 0);
                    world.met(
                        "cases that never rebuild",
                        !case.isolation && world.losses > 0,
                    );
                    world.met("several doubts in one case", world.ends > 1);
                }
                Ok(())
            })
        },
        &[
            ("rebuilds", 20_000),
            ("cases that never rebuild", 30_000),
            ("several doubts in one case", 10_000),
            ("doubts that ended by themselves (A)", 10_000),
            ("doubts that the user ended (C)", 10_000),
        ],
    );
}

/// The books follow the answer: any failure of a release or a check after it uses it up, also of a
/// check that another one has replaced (ADR-0013, point 4).
#[test]
fn r7_a_failure_after_the_answer_uses_it_up() {
    check_in_parts(
        file!(),
        "R7",
        0,
        answered,
        |case, counts| {
            run(&case, counts, |world, _| {
                r1_nothing_opens_before_the_path_is_complete(world)?;
                r6_the_user_is_asked_only_when_it_is_allowed(world)
            })
        },
        &[
            ("answers", 50_000),
            ("replaced checks that fail", 10_000),
            ("replaced checks that are no good", 10_000),
            ("bad reports that came alone", 10_000),
            ("doubts that the user ended (C)", 20_000),
            ("releases that the user confirmed", 6_000),
        ],
    );
}

#[test]
fn r5_there_is_a_way_back_from_everywhere() {
    check_in_parts(
        file!(),
        "R5",
        0,
        || case(turn(), 20, true),
        |case, counts| {
            run(&case, counts, |world, turn| {
                if turn.is_some() {
                    return Ok(());
                }
                let was_lost = world.is_lost();
                let limit = world.lost.and_then(|(.., limit)| limit);
                let had_owner = world.sim.state.release_owner().is_some();
                world.heal();
                world.pass(S);
                world.read();
                // Whoever says that the end can still come must be right about it.
                let status = world.sim.state.recovery();
                let hears_end = world.is_lost() && status.is_some_and(|status| status.hears_end);
                let mut rounds = 0;
                // The budget can be used up, and then only the user can start a connection.
                while !world.sim.is_open() && rounds < 4 {
                    rounds += 1;
                    if world.sim.view().presentation.stream != StreamState::Live {
                        world.sim.wait(5 * S);
                        world.sim.go_live();
                    }
                    // One operation ends once.
                    let command = world.lost.map(|(command, ..)| command);
                    if world.reported.map(|(own, _)| own) != command {
                        world.end(Read::After(0));
                    }
                    if world
                        .sim
                        .state
                        .recovery()
                        .is_none_or(|status| !status.hears_end)
                    {
                        world.sim.user(UserEvent::RetryControl);
                    }
                    world.pass(S);
                    world.look();
                    world.pass(6 * S);
                    if world.sim.question().is_some() {
                        world.sim.confirm_recovery();
                        world.pass(S);
                    }
                }
                world.read();
                let is_possible = !world.is_lost() || limit.is_some();
                prop_assert!(is_possible || !hears_end, "the end never came");
                prop_assert!(
                    world.sim.is_open() == is_possible,
                    "{:?} {:?} {:?}",
                    world.sim.causes(),
                    world.sim.state.recovery(),
                    world.sim.view()
                );
                if !is_possible {
                    let way = world.sim.ways().0;
                    let why = Way::Unavailable(Obstacle::LimitUnknown);
                    prop_assert_eq!(way, Some(why), "and the state says why");
                }
                world.met("ways out through the reported end", hears_end);
                world.met("ways out of a doubt", was_lost && is_possible);
                world.met("ways out of a pending release", had_owner && is_possible);
                world.met("no way out, and a reason", !is_possible);
                Ok(())
            })
        },
        &[
            ("ways out of a doubt", 30_000),
            ("ways out through the reported end", 4_000),
            ("ways out of a pending release", 5_000),
            ("no way out, and a reason", 1_000),
        ],
    );
}
