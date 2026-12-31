//! An independent model of what is left of the past, for the tests of the reducer alone
//! (ADR-0004, point 5, ADR-0012, ADR-0013 and ADR-0028).
//!
//! It keeps its own books from the events and the effects. It reads from the state only what
//! the state claims: a doubt, a pending release, and the open question.

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, CommandIdentity, Delivery, DeviceMetrics, ErrorKind,
    OperationIsolation,
};
use mirrorbridge_orchestrator::{
    ControlEvent, ControlTarget, Effect, Event, Path, ReleaseOwner, Report, State, StateReading,
    Statements, TargetConfirmation, UserEvent,
};

/// Which target something was pressed on. The number grows with every choice of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Origin {
    target: ControlTarget,
    choice: u64,
}

impl Origin {
    fn is_same(&self, other: &Self) -> bool {
        let (own, other_target) = (self.target, other.target);
        let is_known = own.device.is_some() && own.device == other_target.device;
        self.choice == other.choice || (own.backend == other_target.backend && is_known)
    }
}

/// A connection, and whether it proves that an old operation cannot reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Link {
    session: u128,
    epoch: u64,
    origin: Origin,
    is_isolated: bool,
}

/// Something that allows an end, and how far the release and the check have come since then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Evidence {
    path: Path,
    /// The connection on which it counts.
    epoch: u64,
    /// The release that began after it.
    release: Option<(u64, u32)>,
    released_us: Option<u64>,
    /// The checks that began after that release: all without a sign of a lock, and those that
    /// must have been good enough.
    checks: u32,
    good_checks: u32,
}

impl Evidence {
    const fn new(path: Path, epoch: u64) -> Self {
        Self {
            path,
            epoch,
            release: None,
            released_us: None,
            checks: 0,
            good_checks: 0,
        }
    }

    fn is_end_on(&self, epoch: u64) -> bool {
        self.path == Path::ReportedEnd && self.epoch == epoch
    }

    const fn is_complete(&self) -> bool {
        self.released_us.is_some() && self.checks > 0
    }
}

/// The confirmation of the target that belongs to this moment.
fn look_at(state: &State) -> Option<TargetConfirmation> {
    let session = state.snapshot()?.session_id;
    let (stream, control) = state.stream_epoch().zip(state.control_epoch())?;
    Some(TargetConfirmation::for_test(session, stream, control))
}

/// After so many good checks, a complete path must have ended the doubt.
const MANY_CHECKS: u32 = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    choice: u64,
    target: Option<ControlTarget>,
    link: Option<Link>,
    /// The connection from before this step.
    old_link: Option<Link>,
    /// The command that was sent last, and whether its end was reported while it ran.
    sent: Option<(CommandIdentity, bool)>,
    /// The last release that was asked for and has not answered.
    release: Option<(u64, u64, u32)>,
    /// A release that begins after this step, because it waited for the command that has just
    /// ended.
    waited: Option<(u64, u32)>,
    /// The doubt, the connection it began on, and everything that could end it.
    doubt: Option<(CommandIdentity, Option<Link>)>,
    proofs: Vec<Evidence>,
    /// What has to be released, and by whom.
    owed: Option<(Origin, u64)>,
    /// The user said that nothing is pressed any more.
    words: Vec<Evidence>,
    /// Releases that were asked for after input had closed.
    asked: Vec<(u64, u64, u32)>,
    /// What the state said last. If a test replaced the state, the books begin again.
    seen: Seen,
    is_lost: bool,
    /// Something said that the phone was locked, and no command was sent since. The books do not
    /// follow how a lock ends, so they do not claim that a check is good enough then.
    was_locked: bool,
    /// The newest abilities that this connection has mentioned, on connecting or as news.
    revision: u64,
    /// The last check that was asked for, and the last one that has ended. A check ends once.
    check: (u64, u64),
    /// Every confirmation of the target that the user gave, once.
    looks: Vec<TargetConfirmation>,
    /// How often each path ended a doubt, and how often each way ended an obligation.
    pub ends: [u64; 3],
    pub releases: [u64; 2],
}

/// The entries of the past that the state shows.
type Seen = (Option<CommandIdentity>, Option<ReleaseOwner>);

fn seen(state: &State) -> Seen {
    let doubt = state.doubt().map(|doubt| doubt.command());
    (doubt, state.release_owner())
}

/// Absolute positions need the metrics, so a check without them is not complete.
fn has_metrics(reading: &StateReading) -> bool {
    let needs_them = reading.capabilities.coordinate_mode.accepts_absolute();
    let are_good = |metrics: DeviceMetrics| metrics.validate().is_ok();
    !needs_them || (reading.metrics.is_some_and(are_good) && !reading.are_metrics_late)
}

/// The same, but only if nothing else than an absolute position can be sent.
fn lacks_metrics(reading: &StateReading) -> bool {
    !reading.capabilities.coordinate_mode.accepts_relative() && !has_metrics(reading)
}

/// A test can send a command without the queue.
fn sent_by(event: &Event) -> Option<CommandIdentity> {
    match event {
        Event::Control {
            session_id,
            control_epoch,
            event: ControlEvent::CommandDispatched(envelope),
        } => Some(CommandIdentity {
            session_id: *session_id,
            control_epoch: *control_epoch,
            sequence: envelope.sequence,
        }),
        _ => None,
    }
}

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(format!($($text)+));
        }
    };
}

impl Ledger {
    /// One transition: everything that came in, and everything that came out.
    pub fn step(
        &mut self,
        (before, after): (&State, &State),
        events: &[Event],
        effects: &[Effect],
        now: u64,
    ) -> Result<(), String> {
        if seen(before) != self.seen {
            self.is_lost = seen(before) != (None, None);
            (self.doubt, self.owed) = (None, None);
        }
        self.seen = seen(after);
        if self.is_lost && self.seen == (None, None) {
            self.is_lost = false;
        }
        self.old_link = self.link;
        self.waited = None;
        let is_refused = effects.contains(&Effect::Report(Report::InternalDefect));
        for event in events {
            if let (Some(command), false) = (sent_by(event), is_refused) {
                self.sent = Some((command, false));
            }
            self.hear(event, before, now);
        }
        for effect in effects {
            self.see(effect);
        }
        if self.is_lost {
            return Ok(());
        }
        if effects.iter().any(|e| matches!(e, Effect::AskRecovery(_))) {
            let needed = look_at(after);
            // Condition 5 of ADR-0013.
            rule!(
                needed.is_some_and(|needed| self.looks.contains(&needed)),
                "asked without a look at the phone: {needed:?}"
            );
        }
        self.ends(seen(before), effects)?;
        self.begins(effects)
    }

    fn hear(&mut self, event: &Event, before: &State, now: u64) {
        match event {
            Event::Start { control, .. } if before.session_inputs().is_none() => {
                self.choice += 1;
                self.target = *control;
            }
            Event::User {
                event: UserEvent::SelectControl(target),
                ..
            } if self.target != Some(*target) => {
                self.choice += 1;
                self.target = Some(*target);
            }
            // Only what the window showed when this step began.
            Event::TargetConfirmed(look) if look_at(before) == Some(*look) => {
                self.looks.push(*look);
            }
            Event::RecoveryConfirmed(answer) => {
                let question = before.recovery().and_then(|status| status.question);
                let epoch = before.control_epoch();
                let (Some(question), Some(epoch)) = (question, epoch) else {
                    return;
                };
                if *answer.question() != question {
                    return;
                }
                let is_complete = |own: Statements| own.is_affected_phone && own.has_stopped;
                let (operation, release) = answer.statements();
                let (operation, release) = (is_complete(operation), is_complete(release));
                let command = question.operation().map(|asked| asked.command);
                if operation && command.is_some() && command == self.doubt.map(|(own, _)| own) {
                    self.proofs.push(Evidence::new(Path::User, epoch));
                }
                let owner = question.release().map(|asked| asked.owner.control_epoch);
                if release && owner.is_some() && owner == self.owed.map(|(_, epoch)| epoch) {
                    self.words.push(Evidence::new(Path::User, epoch));
                }
            }
            Event::Control {
                session_id,
                control_epoch,
                event,
            } => {
                let link = self
                    .link
                    .filter(|link| (link.session, link.epoch) == (*session_id, *control_epoch));
                if let Some(link) = link {
                    self.hear_control(event, link, now);
                }
            }
            _ => {}
        }
    }

    fn hear_lock(&mut self, event: &ControlEvent) {
        self.was_locked |= match event {
            ControlEvent::Observed(snapshot) => snapshot.lock.latest.is_some(),
            ControlEvent::StateRead {
                result: Ok(reading),
                ..
            } => reading.health.device_locked == Some(true),
            ControlEvent::StateRead {
                result: Err(failure),
                ..
            }
            | ControlEvent::CleanupFinished {
                result: Err(failure),
                ..
            }
            | ControlEvent::ConnectFailed { failure, .. }
            | ControlEvent::CommandFinished {
                error: Some(failure),
                ..
            } => failure.kind == ErrorKind::DeviceLocked,
            ControlEvent::HealthChecked { health, .. } => health.device_locked == Some(true),
            ControlEvent::GeometryRead { reading, .. } => {
                let refusal = reading.refusal.as_ref();
                refusal.is_some_and(|refusal| refusal.failure.kind == ErrorKind::DeviceLocked)
            }
            _ => false,
        };
    }

    fn hear_control(&mut self, event: &ControlEvent, link: Link, now: u64) {
        self.hear_lock(event);
        if let ControlEvent::StateRead { request_id, .. }
        | ControlEvent::HealthChecked { request_id, .. } = event
        {
            if *request_id <= self.check.1 || *request_id > self.check.0 {
                return;
            }
            if matches!(event, ControlEvent::StateRead { .. }) {
                self.check.1 = *request_id;
            }
        }
        if let ControlEvent::Observed(snapshot) = event {
            let latest = snapshot.capabilities.latest.as_ref();
            let own = latest.filter(|event| event.belongs_to(link.session, link.epoch));
            if let Some(BackendEventKind::CapabilitiesChanged {
                capability_revision,
            }) = own.map(|event| event.kind)
            {
                self.revision = self.revision.max(capability_revision);
            }
        }
        match event {
            ControlEvent::CommandFinished {
                sequence,
                delivery: Delivery::Unknown,
                ..
            } => {
                let command = CommandIdentity {
                    session_id: link.session,
                    control_epoch: link.epoch,
                    sequence: *sequence,
                };
                // Whether the state had sent it is checked by the invariants.
                if self.doubt.is_none() && self.seen.0 == Some(command) {
                    self.doubt = Some((command, Some(link)));
                    // A release that was asked for in the meantime had to wait for the command,
                    // so it begins after this step.
                    let release = self.release.filter(|(epoch, ..)| *epoch == link.epoch);
                    self.waited = release.map(|(_, id, attempt)| (id, attempt));
                    if self.sent == Some((command, true)) {
                        self.proofs.push(Evidence {
                            release: self.waited,
                            ..Evidence::new(Path::ReportedEnd, link.epoch)
                        });
                    }
                }
            }
            // Among lost events, the report is no proof. The same if the link is gone.
            ControlEvent::Observed(snapshot)
                if snapshot.operation.new_events > 0 && snapshot.lost_events == 0 =>
            {
                let is_own = |event: &BackendEvent| event.belongs_to(link.session, link.epoch);
                if snapshot.closed || snapshot.connection.latest.as_ref().is_some_and(is_own) {
                    return;
                }
                let latest = snapshot.operation.latest.filter(is_own);
                let kind = latest.map(|event| event.kind);
                let Some(BackendEventKind::OperationEnded { command_sequence }) = kind else {
                    return;
                };
                let command = CommandIdentity {
                    session_id: link.session,
                    control_epoch: link.epoch,
                    sequence: command_sequence,
                };
                if let Some((sent, is_over)) = &mut self.sent {
                    *is_over |= *sent == command;
                }
                let is_asked = self.seen.0 == Some(command) || self.is_about(command);
                if is_asked {
                    self.proofs.push(Evidence {
                        release: self.waited,
                        ..Evidence::new(Path::ReportedEnd, link.epoch)
                    });
                }
            }
            ControlEvent::Connected {
                isolation,
                capabilities,
                ..
            } => {
                self.revision = capabilities.capability_revision;
                let is_isolated = *isolation == OperationIsolation::Verified;
                let link = Link {
                    is_isolated,
                    ..link
                };
                self.link = Some(link);
                let old = self.doubt.and_then(|(_, old)| old);
                let proves = old.is_some_and(|old| {
                    old.epoch != link.epoch
                        && old.is_isolated
                        && is_isolated
                        && old.origin.is_same(&link.origin)
                });
                if proves {
                    self.proofs.push(Evidence::new(Path::Isolation, link.epoch));
                }
            }
            ControlEvent::CleanupFinished {
                cleanup_id,
                attempt,
                result,
                ..
            } => {
                let own = (link.epoch, *cleanup_id, *attempt);
                self.release.take_if(|release| *release == own);
                let was_asked = self.asked.contains(&own);
                if result.is_err() {
                    // The answer of the user was for this release. The next one needs another.
                    let own = Some((*cleanup_id, *attempt));
                    let is_left = |evidence: &Evidence| {
                        evidence.path != Path::User || evidence.release != own
                    };
                    self.proofs.retain(is_left);
                    self.words.retain(is_left);
                }
                if result.is_err() || !was_asked {
                    return;
                }
                for evidence in self.proofs.iter_mut().chain(&mut self.words) {
                    if evidence.release == Some((*cleanup_id, *attempt)) {
                        evidence.released_us = Some(now);
                    }
                }
                // What pressed last came before the reported end, but perhaps after a release that
                // began before it (KI-38).
                let ends = self
                    .proofs
                    .iter()
                    .filter(|proof| proof.is_end_on(link.epoch));
                let is_early =
                    ends.clone().count() > 0 && ends.clone().all(|end| end.released_us.is_none());
                if let Some((origin, _)) = self.owed.filter(|_| !is_early) {
                    if origin.is_same(&link.origin) {
                        self.words.push(Evidence {
                            released_us: Some(now),
                            checks: 1,
                            ..Evidence::new(Path::Release, link.epoch)
                        });
                    }
                }
            }
            ControlEvent::StateRead {
                request_id,
                began_us,
                result: Ok(reading),
            } if reading.health.device_locked != Some(true) => {
                let is_old = reading.capabilities.capability_revision < self.revision;
                let is_bad = is_old
                    || !super::is_from_the_check(&reading.health, *began_us, now)
                    || lacks_metrics(reading);
                self.use_up_if(is_bad, *began_us);
                // Something came after the state had asked for this one, so it waits for the next.
                let is_replaced = *request_id < self.check.0;
                if is_bad || is_replaced {
                    return;
                }
                let is_good = !self.was_locked && has_metrics(reading);
                for evidence in self.proofs.iter_mut().chain(&mut self.words) {
                    let is_later = evidence.released_us.is_some_and(|at| at <= *began_us);
                    let is_later = is_later && evidence.epoch == link.epoch;
                    evidence.checks += u32::from(is_later);
                    evidence.good_checks += u32::from(is_later && is_good);
                }
            }
            ControlEvent::StateRead {
                began_us,
                result: Err(_),
                ..
            } => self.use_up_if(true, *began_us),
            ControlEvent::HealthChecked {
                began_us,
                health,
                capability_revision,
                ..
            } => {
                let is_old = *capability_revision < self.revision;
                let is_bad = is_old || !super::is_from_the_check(health, *began_us, now);
                self.use_up_if(is_bad, *began_us);
            }
            _ => {}
        }
    }

    /// A check failed. What the user said before the release in front of it counts no more, also
    /// if another check has replaced this one (ADR-0013, point 4).
    fn use_up_if(&mut self, has_failed: bool, began_us: u64) {
        let is_left = |own: &Evidence| {
            let is_later = own.released_us.is_some_and(|at_us| at_us <= began_us);
            own.path != Path::User || !is_later || !has_failed
        };
        self.proofs.retain(is_left);
        self.words.retain(is_left);
    }

    fn is_about(&self, command: CommandIdentity) -> bool {
        self.doubt.is_some_and(|(own, _)| own == command)
    }

    fn see(&mut self, effect: &Effect) {
        match *effect {
            Effect::ReadState { request_id, .. } => self.check.0 = request_id,
            Effect::Dispatch(command) => {
                self.sent = Some((command, false));
                self.was_locked = false;
            }
            Effect::Connect {
                session_id,
                control_epoch,
                target,
            } => {
                self.link = Some(Link {
                    session: session_id,
                    epoch: control_epoch,
                    origin: Origin {
                        target,
                        choice: self.choice,
                    },
                    is_isolated: false,
                });
                // Nothing of an old connection counts on a new one.
                self.proofs.clear();
                self.words.retain(|word| word.path == Path::Release);
            }
            Effect::Release {
                control_epoch,
                cleanup_id,
                attempt,
                ..
            } => {
                self.release = Some((control_epoch, cleanup_id, attempt));
                self.asked.push((control_epoch, cleanup_id, attempt));
                if self.asked.len() > 8 {
                    self.asked.remove(0);
                }
                for evidence in self.proofs.iter_mut().chain(&mut self.words) {
                    if evidence.epoch == control_epoch && evidence.released_us.is_none() {
                        evidence.release = Some((cleanup_id, attempt));
                    }
                }
            }
            _ => {}
        }
    }

    fn ends(&mut self, before: Seen, effects: &[Effect]) -> Result<(), String> {
        let after = self.seen;
        if let Some(command) = before.0.filter(|_| before.0 != after.0) {
            let path = effects.iter().find_map(|effect| match effect {
                Effect::Report(Report::DoubtEnded(path)) => Some(*path),
                _ => None,
            });
            let path = path.ok_or("a doubt ended without a word")?;
            let is_proven = self
                .proofs
                .iter()
                .any(|proof| proof.path == path && proof.is_complete());
            rule!(
                is_proven,
                "{command:?} ended on {path:?}: {:?}",
                self.proofs
            );
            self.doubt = None;
            self.proofs.clear();
            self.ends[path as usize] += 1;
        } else if let Some(command) = after.0 {
            // Something new can make one check worthless, for example an unlock. What the user
            // said is used up by the first one, whatever it says.
            let mut proofs = self.proofs.iter().filter(|proof| proof.path != Path::User);
            let unused = proofs.find(|proof| proof.good_checks >= MANY_CHECKS);
            rule!(
                unused.is_none(),
                "{command:?} should have ended: {unused:?}"
            );
        }
        if let Some(owner) = before.1.filter(|_| before.1 != after.1) {
            let is_users = effects.contains(&Effect::Report(Report::ReleaseConfirmed));
            let path = if is_users { Path::User } else { Path::Release };
            let is_proven = self
                .words
                .iter()
                .any(|word| word.path == path && word.is_complete());
            rule!(is_proven, "{owner:?} ended on {path:?}: {:?}", self.words);
            self.owed = None;
            self.words.clear();
            self.releases[usize::from(is_users)] += 1;
        }
        if before.1.is_none() {
            self.words.clear();
        }
        Ok(())
    }

    fn link_of(&self, control_epoch: u64) -> Option<Link> {
        let mut links = [self.old_link, self.link].into_iter().flatten();
        links.find(|link| link.epoch == control_epoch)
    }

    fn begins(&mut self, effects: &[Effect]) -> Result<(), String> {
        if let (Some(command), None) = (self.seen.0, self.doubt) {
            // The state gave up on it: the target changed, or the session ended.
            self.doubt = Some((command, self.link_of(command.control_epoch)));
        }
        if let (Some(owner), None) = (self.seen.1, self.owed) {
            // The same step can have begun the next connection already.
            let link = self.link_of(owner.control_epoch);
            let link = link.ok_or_else(|| format!("{owner:?} pressed nothing"))?;
            self.owed = Some((link.origin, owner.control_epoch));
            // An older release says nothing about what was pressed since then.
            let is_new = |own: &(u64, u64, u32)| {
                effects.iter().any(|effect| {
                    matches!(*effect, Effect::Release { control_epoch, cleanup_id, attempt, .. }
                        if (control_epoch, cleanup_id, attempt) == *own)
                })
            };
            self.asked.retain(is_new);
        }
        Ok(())
    }
}
