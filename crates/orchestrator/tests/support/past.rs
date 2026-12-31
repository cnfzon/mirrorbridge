//! An independent judge of what is left of the past: the three paths of ADR-0004, point 5, and
//! the release ownership of ADR-0012.
//!
//! It sees only the calls of the backends, what they answered, what the user said, and what the
//! phones really did. It never reads the decisions of the state, except to compare.

use mirrorbridge_contracts::{BackendKind, CommandIdentity, OperationIsolation};
use mirrorbridge_control::mock::{MockHandle, TraceEntry, TraceStep, RECORD_CAPACITY};
use mirrorbridge_orchestrator::{
    ControlTarget, Path, RecoveryQuestion, ReleaseOwner, TargetConfirmation,
};

use super::{Mark, Method, Note, Stage};

/// What happened beside the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    /// The application made a new backend for this target.
    Backend(ControlTarget),
    /// `connect` is called for this epoch.
    Connecting(u64),
    /// A connection is open, and what it says about operations of an old one.
    Connected(OperationIsolation),
    /// Nobody knows whether this command ran.
    Unknown(CommandIdentity),
    /// The backend said that this command is over, perhaps before its result was known.
    Reported(CommandIdentity),
    /// A check answered, and the phone is locked.
    FoundLocked,
    /// A check that began then was a bad one: it failed, its report is not from its time, or the
    /// metrics are missing that the backend cannot work without. It does not matter whether
    /// anybody still waited for it.
    BadCheck(u64),
    /// The user confirmed the target for this session, this picture and this connection.
    Looked(TargetConfirmation),
    /// The window shows this question, or not any more. The first one comes with the only
    /// confirmation of the target that allows it (ADR-0013, condition 5).
    Asked(RecoveryQuestion),
    AskedFor(TargetConfirmation),
    Withdrawn(u64),
    /// The user answered. The flags tell which part has both statements.
    Answered {
        question: RecoveryQuestion,
        operation: bool,
        release: bool,
    },
    /// The state changed: a doubt about this command, something to release, or neither.
    Doubt(Option<CommandIdentity>),
    Owes(Option<ReleaseOwner>),
    /// The state said how the doubt ended, or that the user ended the other entry.
    Ended(Path),
    Confirmed,
}

/// A fact, how long the journal was, how many turns there were, and the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub index: usize,
    pub turn: usize,
    pub at: u64,
    pub fact: Fact,
}

/// Something that was left, and where in the journal it began and ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Left<T> {
    pub what: T,
    pub since: usize,
    pub until: Option<(usize, Path)>,
}

/// Which phone something was pressed on, as far as anybody can know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    /// The number of the backend.
    backend: usize,
    target: ControlTarget,
    epoch: u64,
}

impl Origin {
    fn is_same(&self, other: &Self) -> bool {
        let kinds: (BackendKind, BackendKind) = (self.target.backend, other.target.backend);
        let is_known = self.target.device.is_some() && self.target.device == other.target.device;
        self.backend == other.backend || (kinds.0 == kinds.1 && is_known)
    }
}

/// Everything that was left behind, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Past {
    pub doubts: Vec<Left<CommandIdentity>>,
    pub owed: Vec<Left<Origin>>,
}

impl Past {
    /// Nobody may send anything now.
    pub fn is_in_doubt(&self, index: usize) -> bool {
        self.doubts.iter().any(|doubt| {
            let is_over = doubt.until.is_some_and(|(until, _)| until <= index);
            doubt.since <= index && !is_over
        })
    }

    /// The doubt that is left at the end.
    pub fn doubt(&self) -> Option<CommandIdentity> {
        let last = self.doubts.last()?;
        last.until.is_none().then_some(last.what)
    }

    pub fn count(&self, path: Path) -> u64 {
        let ends = self.doubts.iter().filter_map(|doubt| doubt.until);
        ends.filter(|(_, own)| *own == path).count() as u64
    }
}

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(format!($($text)+));
        }
    };
}

/// When the phone was done with a command, or `None` if nobody can tell from its record.
fn over_us(phones: &[MockHandle], command: CommandIdentity) -> Option<Option<u64>> {
    for phone in phones {
        let trace = phone.trace();
        let own = |entry: &&TraceEntry| {
            let id = (entry.session_id, entry.control_epoch, entry.sequence);
            id == (
                command.session_id,
                command.control_epoch,
                Some(command.sequence),
            )
        };
        if !trace.iter().any(|entry| own(&entry)) {
            continue;
        }
        let is_begin = |entry: &TraceEntry| entry.step == TraceStep::Dispatched;
        if !trace.iter().filter(own).any(is_begin) {
            return Some(Some(0)); // The phone never heard of it.
        }
        let is_end = |step| {
            matches!(
                step,
                TraceStep::RemoteExecuted | TraceStep::RemoteRefused(_) | TraceStep::RemoteAborted
            )
        };
        let end = trace.iter().filter(own).rfind(|entry| is_end(entry.step));
        let is_full = trace.len() >= RECORD_CAPACITY;
        return match end {
            None if is_full => None,
            // The phone dropped it together with the connection. The mock only notices when the
            // operation would have gone on.
            Some(entry) if entry.step == TraceStep::RemoteAborted => {
                let connection = (command.session_id, command.control_epoch);
                let mut ends = trace.iter().filter(|entry| {
                    let own = (entry.session_id, entry.control_epoch) == connection;
                    own && entry.step == TraceStep::Disconnected
                });
                Some(Some(ends.next().map_or(0, |entry| entry.at_us)))
            }
            end => Some(end.map(|entry| entry.at_us)),
        };
    }
    None
}

struct Judge<'a> {
    stage: &'a Stage,
}

impl Judge<'_> {
    fn note(&self, index: usize) -> Option<&(u64, Note)> {
        self.stage.journal.get(index)
    }

    fn is_call(&self, index: usize, method: Method, mark: Mark) -> bool {
        matches!(self.note(index), Some((_, Note::Call(own, how))) if (*own, *how) == (method, mark))
    }

    /// The last release that began at `from` or later and has worked before `until`: when it was
    /// called, and where the state heard its result.
    fn release(&self, from: usize, until: usize) -> Option<(u64, usize)> {
        let begins = (from..until).rev();
        let mut begins = begins.filter(|index| self.is_call(*index, Method::Release, Mark::Called));
        begins.find_map(|index| {
            let mut later = index + 1..until;
            let end = later.find(|index| {
                matches!(self.note(*index), Some((_, Note::Cleaned(..))))
                    || self.is_call(*index, Method::Release, Mark::Called)
            })?;
            let (called_us, _) = self.note(index)?;
            matches!(self.note(end), Some((_, Note::Cleaned(_, _, true))))
                .then_some((*called_us, end))
        })
    }

    /// A check of the connection that began after `from` was good before `until`.
    fn is_checked(&self, from: usize, until: usize) -> bool {
        let begins = (from..until).filter(|i| self.is_call(*i, Method::Health, Mark::Called));
        let is_good = |begin: usize| {
            let mut later = begin + 1..until;
            let end = later.find(|i| {
                matches!(self.note(*i), Some((_, Note::Failed(Method::Health))))
                    || self.is_call(*i, Method::Health, Mark::Returned)
                    || self.is_call(*i, Method::Health, Mark::Dropped)
            });
            // Its answer comes after the call and before the next one.
            let next = |end: usize| {
                let mut calls = end + 1..until;
                let next = calls.find(|i| self.is_call(*i, Method::Health, Mark::Called));
                next.unwrap_or(until)
            };
            let is_locked = |end: usize| {
                let mut past = self.stage.past.iter();
                past.any(|e| e.fact == Fact::FoundLocked && end < e.index && e.index <= next(end))
            };
            end.is_some_and(|end| {
                self.is_call(end, Method::Health, Mark::Returned) && !is_locked(end)
            })
        };
        begins.into_iter().any(is_good)
    }

    /// Any failure after the answer of the user uses it up: of a release before the one that
    /// counts, and of a check after that (ADR-0013, point 4).
    fn is_still_good(&self, answer: usize, heard: usize, until: usize) -> Result<(), String> {
        let is_bad_release =
            |index| matches!(self.note(index), Some((_, Note::Cleaned(_, _, false))));
        let is_bad_check = |index| {
            matches!(self.note(index), Some((_, Note::Failed(Method::Health))))
                || self.is_call(index, Method::Health, Mark::Dropped)
        };
        rule!(
            !(answer..heard).any(is_bad_release),
            "the answer was used up by a release"
        );
        let released_us = self.note(heard).map_or(0, |(at_us, _)| *at_us);
        let mut past = self.stage.past.iter();
        let is_bad_answer = past.any(|entry| {
            let is_later = heard < entry.index && entry.index <= until;
            is_later && matches!(entry.fact, Fact::BadCheck(began_us) if began_us >= released_us)
        });
        rule!(
            !is_bad_answer && !(heard..until).any(is_bad_check),
            "the answer was used up by a check"
        );
        Ok(())
    }

    /// The last time before `until` at which `connect` was called.
    fn connect(&self, from: usize, until: usize) -> Option<usize> {
        let mut calls = (from..until).rev();
        calls.find(|index| self.is_call(*index, Method::Connect, Mark::Called))
    }

    /// The question that the user answered and that nobody had taken back or answered before.
    fn answer(
        &self,
        entry: usize,
        is_about: impl Fn(&RecoveryQuestion, bool, bool) -> bool,
    ) -> Option<usize> {
        let past = &self.stage.past;
        let Fact::Answered {
            question,
            operation,
            release,
        } = past[entry].fact
        else {
            return None;
        };
        let id = question.request_id();
        // The inbox keeps only the newest answer.
        let is_newest = |entry: usize| {
            let turn = past[entry].turn;
            let mut later = past[entry + 1..].iter().take_while(|e| e.turn == turn);
            !later.any(|e| matches!(e.fact, Fact::Answered { .. }))
        };
        if !is_newest(entry) {
            return None;
        }
        let before = &past[..entry];
        let was_shown = before.iter().any(|e| e.fact == Fact::Asked(question));
        let is_gone = before.iter().enumerate().any(|(entry, e)| match e.fact {
            Fact::Withdrawn(own) => own == id,
            // An answer that confirms nothing leaves the question open.
            Fact::Answered {
                question,
                operation,
                release,
            } => {
                let is_about_operation = operation && question.operation().is_some();
                let is_about_release = release && question.release().is_some();
                let is_used = is_newest(entry) && (is_about_operation || is_about_release);
                question.request_id() == id && is_used
            }
            _ => false,
        });
        let counts = was_shown && !is_gone && is_about(&question, operation, release);
        counts.then_some(past[entry].index)
    }

    /// Checks the end of a doubt.
    fn end_of_doubt(
        &self,
        (command, began): (CommandIdentity, Entry),
        origin: Option<(Origin, Option<OperationIsolation>)>,
        now: Option<(Origin, Option<OperationIsolation>)>,
        (end, path): (Entry, Path),
    ) -> Result<(), String> {
        let past = &self.stage.past;
        let within = |entry: &Entry| entry.turn >= began.turn && entry.turn <= end.turn;
        let reconnect = self.connect(began.index, end.index);
        let from = match path {
            Path::ReportedEnd => {
                rule!(reconnect.is_none(), "A: not the original connection");
                let is_sent = |(_, note): &(u64, Note)| matches!(note, Note::Call(Method::Execute(own), Mark::Called) if *own == command);
                let sent = self.stage.journal.iter().position(is_sent);
                let sent = sent.ok_or_else(|| format!("A: nobody sent it: {command:?}"))?;
                // What the backend said before it had the command is about another one.
                let mut entries = past.iter();
                let reported = entries.find(|entry| {
                    let is_in_time = sent < entry.index && entry.turn <= end.turn;
                    is_in_time && entry.fact == Fact::Reported(command)
                });
                let reported = reported.ok_or_else(|| format!("A: nobody said it: {command:?}"))?;
                reported.index.max(began.index)
            }
            Path::Isolation => {
                let reconnect = reconnect.ok_or("B: no new connection")?;
                let (Some((origin, old)), Some((target, new))) = (origin, now) else {
                    return Err("B: no connection".into());
                };
                let verified = Some(OperationIsolation::Verified);
                rule!(old == verified, "B: the old connection proves nothing");
                rule!(new == verified, "B: the new connection proves nothing");
                rule!(origin.is_same(&target), "B: perhaps another phone");
                reconnect
            }
            Path::User => {
                let answers = (0..past.len()).rev();
                let is_about = |question: &RecoveryQuestion, operation: bool, _| {
                    operation && question.operation().map(|asked| asked.command) == Some(command)
                };
                let answer = answers
                    .filter(|entry| within(&past[*entry]))
                    .find_map(|entry| self.answer(entry, is_about))
                    .ok_or("C: nobody confirmed it")?;
                let is_same = self.connect(answer, end.index).is_none();
                rule!(is_same, "C: the connection is another one");
                answer
            }
            Path::Release => return Err("a release ends no doubt".into()),
        };
        let release = self.release(from, end.index);
        let (called_us, heard) = release.ok_or(format!("{path:?}: no release after it"))?;
        rule!(
            self.is_checked(heard, end.index),
            "{path:?}: no good check after the release"
        );
        if path == Path::User {
            self.is_still_good(from, heard, end.index)?;
        }
        // The truth. A careful user looks at the phone.
        if let Some(over_us) = over_us(&self.stage.phones, command) {
            let is_over = over_us.is_some_and(|over_us| over_us <= called_us);
            rule!(
                is_over || self.stage.is_untrue,
                "{path:?}: the phone was done at {over_us:?}, the release began at {called_us}"
            );
        }
        Ok(())
    }

    fn end_of_release(
        &self,
        (origin, began): (Origin, usize),
        now: Option<Origin>,
        end: Entry,
        is_users: bool,
    ) -> Result<Path, String> {
        if is_users {
            let past = &self.stage.past;
            let is_about = |question: &RecoveryQuestion, _, release: bool| {
                let owner = question.release().map(|asked| asked.owner);
                release && owner.map(|owner| owner.control_epoch) == Some(origin.epoch)
            };
            let answer = (0..past.len())
                .rev()
                .filter(|entry| past[*entry].turn <= end.turn && past[*entry].index >= began)
                .find_map(|entry| self.answer(entry, is_about))
                .ok_or("release: nobody confirmed it")?;
            let release = self.release(answer, end.index);
            let (_, heard) = release.ok_or("release: none after the answer")?;
            self.is_still_good(answer, heard, end.index)?;
            rule!(
                self.is_checked(heard, end.index),
                "release: no good check after the answer"
            );
            return Ok(Path::User);
        }
        let now = now.ok_or("release: nobody is connected")?;
        rule!(
            origin.is_same(&now),
            "release: {now:?} ends what {origin:?} owes"
        );
        // The backend that pressed it was called after input had closed, on the connection of now.
        let from = self
            .connect(began, end.index)
            .map_or(began, |at| at.max(began));
        let release = self.release(from, end.index);
        rule!(release.is_some(), "release: none has worked");
        Ok(Path::Release)
    }
}

impl Stage {
    pub fn fact(&mut self, at: u64, fact: Fact) {
        self.past.push(Entry {
            index: self.journal.len(),
            turn: self.turn_count,
            at,
            fact,
        });
    }

    /// The rules of S6 over everything that happened: how each doubt and each obligation ended.
    pub fn judge_past(&self) -> Result<Past, String> {
        let judge = Judge { stage: self };
        let mut result = Past::default();
        let mut backends = 0;
        // The backend, and what its connection says about old operations.
        let mut now: Option<(Origin, Option<OperationIsolation>)> = None;
        let mut target = None;
        let mut doubt: Option<(CommandIdentity, Entry, _)> = None;
        // Input was open until here, so the backend of that time has to release.
        let mut owes: Option<(Origin, usize)> = None;
        let mut entries = self.past.iter().enumerate().peekable();
        for index in 0..=self.journal.len() {
            while let Some((_, entry)) = entries.next_if(|(_, entry)| entry.index == index) {
                match entry.fact {
                    Fact::Backend(new) => {
                        backends += 1;
                        target = Some(new);
                    }
                    Fact::Connecting(epoch) => {
                        let origin = Origin {
                            backend: backends,
                            target: target.ok_or("no backend")?,
                            epoch,
                        };
                        now = Some((origin, None));
                    }
                    Fact::Connected(isolation) => {
                        if let Some((_, own)) = &mut now {
                            *own = Some(isolation);
                        }
                    }
                    Fact::AskedFor(needed) => {
                        let mut before = self.past.iter().take_while(|own| *own != entry);
                        rule!(
                            before.any(|own| own.fact == Fact::Looked(needed)),
                            "the user is asked without a look at the phone: {needed:?}"
                        );
                    }
                    Fact::Unknown(command) if doubt.is_none() => {
                        doubt = Some((command, *entry, now));
                        result.doubts.push(Left {
                            what: command,
                            since: index,
                            until: None,
                        });
                    }
                    Fact::Doubt(None) => {
                        let Some((command, began, origin)) = doubt.take() else {
                            return Err("a doubt ended that nobody had".into());
                        };
                        let path = self.past.iter().find_map(|later| match later.fact {
                            Fact::Ended(path) if later.turn == entry.turn => Some(path),
                            _ => None,
                        });
                        let path = path.ok_or("nobody says how the doubt ended")?;
                        judge.end_of_doubt((command, began), origin, now, (*entry, path))?;
                        let last = result.doubts.last_mut().ok_or("no doubt")?;
                        last.until = Some((index, path));
                    }
                    Fact::Doubt(Some(command)) => {
                        // The state can know it before the call has ended: the target changed.
                        let own = doubt.map(|(own, ..)| own);
                        rule!(
                            own.is_none_or(|own| own == command),
                            "the doubt is about {command:?} and not {own:?}"
                        );
                        if own.is_none() {
                            doubt = Some((command, *entry, now));
                            result.doubts.push(Left {
                                what: command,
                                since: index,
                                until: None,
                            });
                        }
                    }
                    Fact::Owes(None) => {
                        let Some(owed) = owes.take() else {
                            return Err("a release ended that nobody owed".into());
                        };
                        let is_users = self
                            .past
                            .iter()
                            .any(|later| later.fact == Fact::Confirmed && later.turn == entry.turn);
                        let origin = now.map(|(origin, _)| origin);
                        let path = judge.end_of_release(owed, origin, *entry, is_users)?;
                        let last = result.owed.last_mut().ok_or("no release")?;
                        last.until = Some((index, path));
                    }
                    Fact::Owes(Some(owner)) => {
                        let (origin, _) = owes.ok_or("nobody pressed anything")?;
                        rule!(
                            owner.control_epoch == origin.epoch,
                            "{owner:?} owes what {origin:?} pressed"
                        );
                    }
                    _ => {}
                }
            }
            match self.journal.get(index).map(|(_, note)| *note) {
                Some(Note::Call(Method::Execute(command), Mark::Called)) => {
                    rule!(doubt.is_none(), "{command:?} is sent in doubt");
                    rule!(owes.is_none(), "{command:?} is sent before a release");
                }
                Some(Note::Gate(true)) => {
                    rule!(doubt.is_none(), "input opens in doubt: {doubt:?}");
                    rule!(owes.is_none(), "input opens before a release: {owes:?}");
                }
                Some(Note::Gate(false)) => {
                    let (origin, _) = now.ok_or("nobody was connected")?;
                    owes = Some((origin, index));
                    result.owed.push(Left {
                        what: origin,
                        since: index,
                        until: None,
                    });
                }
                _ => {}
            }
        }
        // What the state says at the end.
        let command = doubt.map(|(command, ..)| command);
        rule!(
            self.state.doubt().map(|doubt| doubt.command()) == command,
            "the state forgot a doubt: {command:?}"
        );
        let owner = self.state.release_owner().map(|owner| owner.control_epoch);
        rule!(
            owner == owes.map(|(origin, _)| origin.epoch),
            "the state says that {owner:?} owes a release, and not {owes:?}"
        );
        Ok(result)
    }
}
