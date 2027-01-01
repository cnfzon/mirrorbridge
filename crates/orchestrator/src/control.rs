//! The control connection as the reducer sees it.

use mirrorbridge_contracts::{
    BackendEventKind, Capabilities, CommandIdentity, ControlState, CoordinateMode,
    OperationIsolation, RecoveryReason,
};
use mirrorbridge_control::{CommandValidator, EventSnapshot, SlotReading};

use crate::event::ControlTarget;
use crate::heartbeat::Heartbeat;
use crate::pace::Pace;
use crate::queue::{GestureMove, Keys};
use crate::recovery::Origin;
use crate::repeat::Repeats;
use crate::retry::Retry;

/// An event that nobody read for so long counts as lost (ADR-0004, point 7).
/// `[ASSUMPTION]`
const UNREAD_LIMIT_US: u64 = 1_000_000;

/// Whether the state of the connection has to be read before control is `Ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Validation {
    NotNeeded,
    Needed,
    Reading {
        request_id: u64,
        /// Something has to be proven: a new connection, or one whose state nobody knows. One
        /// failure is enough then. Otherwise it is a regular heartbeat.
        is_proof: bool,
        /// Its health report came already, and it was no good one: not from the time of the
        /// check, or with abilities that are older than the known ones.
        is_useless: bool,
        /// An unlock was reported since the check was requested. Every earlier one is older than
        /// the answer.
        saw_unlock: bool,
    },
}

/// What the backend has said about the end of a command on the phone. One operation ends once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum EndReport {
    #[default]
    None,
    /// Events were lost beside the report, so it does not count.
    AmongLosses,
    /// The first part of path A, also if the result is not known yet.
    Valid,
}

/// A command that was handed to the backend and has not ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RunningCommand {
    pub identity: CommandIdentity,
    pub duration_ms: u32,
    pub origin: Origin,
    /// What the backend had declared for its connection. Nothing that it or another one says
    /// later replaces this.
    pub isolation: OperationIsolation,
    /// It changes what is pressed.
    pub holds: bool,
    /// Something may be pressed on the phone while it runs: by itself, or since before. No
    /// other command starts in the meantime, so this cannot change.
    pub may_hold: bool,
    /// It is a movement within a gesture.
    pub gesture_move: Option<GestureMove>,
    /// It is a movement of the pointer outside of a gesture.
    pub free_move: bool,
    /// Its own time limit, counted from its dispatch. It never changes.
    pub limit_us: u64,
    /// The end of its grace time, since something closed input. It only becomes earlier.
    pub grace_until_us: Option<u64>,
    /// The actor was told to give up on it. Its result is still to come.
    pub is_dropped: bool,
    /// The end can be reported while the call still waits for an answer.
    pub end: EndReport,
}

impl RunningCommand {
    /// When the actor gives up on it.
    pub fn drop_at_us(&self) -> u64 {
        self.grace_until_us
            .map_or(self.limit_us, |until_us| until_us.min(self.limit_us))
    }

    /// Something closed input. A later reason never extends an earlier grace time.
    pub fn shorten(&mut self, until_us: u64) {
        let earlier = self
            .grace_until_us
            .map_or(until_us, |old| old.min(until_us));
        self.grace_until_us = Some(earlier);
    }
}

/// What the backend holds, whether it can still be used or not (KI-34).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Link {
    /// Nothing.
    Closed,
    /// Perhaps a link, so `disconnect` is needed.
    Open,
    /// `disconnect` was requested, and its end is still to come. There is only one for each
    /// connection, and nothing new begins before.
    Closing,
}

/// How much of the event channel was already processed. The counters of one
/// connection never go back, so a repeated or older snapshot contains no news.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Seen {
    sequence: u64,
    connection: u64,
    lock: u64,
    authorization: u64,
    capabilities: u64,
    geometry: u64,
    operation: u64,
    stale: u64,
}

/// What a read of the event channel newly shows. Nothing else is derived from it:
/// an empty slot is no statement about the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct News {
    pub ended: bool,
    /// Only the channel has ended, and the backend never said that the link has. So it may still
    /// live, and somebody has to close it (ADR-0030).
    pub is_silent: bool,
    pub authorization_lost: bool,
    /// The phone was locked at this time or, if it is unlocked again, before it.
    pub locked_us: Option<u64>,
    /// The last word is that the phone is unlocked, since this time.
    pub unlocked_us: Option<u64>,
    pub capabilities: Option<u64>,
    pub geometry: bool,
    /// When the backend saw that change, if it is the only one and nothing is missing.
    pub geometry_us: Option<u64>,
    pub events_lost: bool,
    /// What the snapshot newly says about the end of the command that runs or is in doubt.
    pub end: EndReport,
    /// Events of other connections.
    pub stale: u64,
    pub dropped_notices: u64,
    pub lost_events: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Control {
    /// `None` in a mirror-only session.
    pub target: Option<ControlTarget>,
    /// The target to use as soon as the old backend cleaned up.
    pub replacement: Option<ControlTarget>,
    /// The number of the choice of `target`. Every choice has a new one, also of the same target.
    pub selection: u64,
    pub state: ControlState,
    pub recovery: Option<RecoveryReason>,
    pub was_ready: bool,

    /// 0 before the first attempt.
    pub epoch: u64,
    pub link: Link,
    pub connecting: bool,
    /// The connection can be used.
    pub connected: bool,
    /// A command said that the connection is gone. Only a last release may still use it.
    pub is_dying: bool,
    pub capabilities: Option<Capabilities>,
    /// What the backend declares for this connection.
    pub isolation: OperationIsolation,
    /// The backend says by itself when the phone is locked and unlocked.
    pub reports_events: bool,
    /// Oldest capability revision that a read may report.
    pub min_revision: u64,
    pub validator: Option<CommandValidator>,
    /// Keys that are pressed. The validator knows only buttons and fingers.
    pub keys: Keys,
    pub pace: Pace,
    pub validation: Validation,
    /// A proof ended with the error "locked". The connection works, but nothing was proven, so
    /// the next heartbeat has to prove it. Asking at once could go on for ever.
    pub owes_proof: bool,
    pub heartbeat: Heartbeat,
    /// The last check that was requested, and the last one that has ended. The backend works on
    /// one at a time and in this order, so everything in between can still answer.
    last_check: u64,
    ended_check: u64,
    seen: Seen,

    /// `DeviceLocked` is set until a health check after the unlock passed.
    pub locked: bool,
    /// No unlock was reported yet, so a health check would be useless.
    pub awaits_unlock: bool,
    /// Only an unlock that was seen at this time or later ends the lock. A backend may report
    /// an older one, for example from another connection.
    pub unlock_from_us: Option<u64>,
    /// The phone was unlocked at this time, by its own report or by a health check that began
    /// then. A call that began earlier and says "locked" is perhaps older, so a new check finds
    /// out. This time alone never ends a lock.
    pub unlocked_us: Option<u64>,
    /// The user left a locked phone, so every later target of this session has to prove that
    /// its phone is not locked.
    left_locked: bool,
    /// The stream epoch and the control epoch for which the user confirmed the target last.
    ///
    /// The gate asks only whether there is one: it ends with another target or a new sender
    /// without a proof (ADR-0002, D2). A question about the past needs one for the epochs of
    /// now, see [`is_target_confirmed_now`](crate::recovery::is_target_confirmed_now).
    pub target_confirmed: Option<(u64, u64)>,

    pub last_sequence: u64,
    pub running: Option<RunningCommand>,

    /// A release of this connection succeeded, and none failed since.
    pub has_released: bool,
    /// When the locked phone refused, while control waits for a reported unlock.
    pub refused_us: u64,
    /// When the state last heard that events are missing.
    pub lost_us: Option<u64>,
    /// This connection said that the phone is locked, and since then no event is missing. An
    /// event counts from its own time, and an answer from the start of its call.
    pub lock_seen_us: Option<u64>,
    /// The release of this connection that failed and waits for another attempt here.
    pub repeats: Repeats,
    /// When it tries again.
    pub retry: Retry,
}

impl Control {
    pub const fn new(target: Option<ControlTarget>, selection: u64, retry_seed: u64) -> Self {
        Self {
            target,
            replacement: None,
            selection,
            state: match target {
                Some(_) => ControlState::Offline,
                None => ControlState::Disabled,
            },
            recovery: None,
            was_ready: false,
            epoch: 0,
            link: Link::Closed,
            connecting: false,
            connected: false,
            is_dying: false,
            capabilities: None,
            isolation: OperationIsolation::NotGuaranteed,
            reports_events: false,
            min_revision: 0,
            validator: None,
            keys: Keys::new(),
            pace: Pace::new(),
            validation: Validation::NotNeeded,
            owes_proof: false,
            heartbeat: Heartbeat::NONE,
            last_check: 0,
            ended_check: 0,
            seen: Seen {
                sequence: 0,
                connection: 0,
                lock: 0,
                authorization: 0,
                capabilities: 0,
                geometry: 0,
                operation: 0,
                stale: 0,
            },
            locked: false,
            awaits_unlock: false,
            unlock_from_us: None,
            unlocked_us: None,
            left_locked: false,
            target_confirmed: None,
            last_sequence: 0,
            running: None,
            has_released: false,
            refused_us: 0,
            lost_us: None,
            lock_seen_us: None,
            repeats: Repeats::NONE,
            retry: Retry::of_control(retry_seed),
        }
    }

    /// The replacement takes the place of the old target, which has cleaned up.
    ///
    /// Only an unlock and a health check after it end a lock (ADR-0003). Nobody hears of an
    /// unlock of a phone that was left, and a target need not name its phone. So once a locked
    /// phone was left, a health check that cannot tell is not enough for any target. Neither
    /// is an unlock from before the change, which may have been another phone.
    pub fn change_target(&mut self, next: ControlTarget, selection: u64, now_us: u64) {
        self.left_locked |= self.locked;
        self.locked = self.left_locked;
        self.awaits_unlock = self.left_locked;
        self.unlock_from_us = self.left_locked.then(|| now_us.saturating_add(1));
        self.target = Some(next);
        self.selection = selection;
        self.replacement = None;
        self.target_confirmed = None;
    }

    /// Where everything comes from that this connection presses. `None` without control.
    pub fn origin(&self) -> Option<Origin> {
        self.target.map(|target| Origin {
            backend: target.backend,
            device: target.device,
            selection: self.selection,
        })
    }

    /// The state of the connection still has to be proven.
    pub const fn is_unproven(&self) -> bool {
        self.owes_proof
            || matches!(
                self.validation,
                Validation::Needed | Validation::Reading { is_proof: true, .. }
            )
    }

    /// This is the answer to the last health check, and nothing happened since that makes it
    /// useless.
    pub fn awaits_state(&self, answer: u64) -> bool {
        matches!(self.validation, Validation::Reading { request_id, .. } if request_id == answer)
    }

    /// A check runs.
    pub const fn is_checking(&self) -> bool {
        matches!(self.validation, Validation::Reading { .. })
    }

    /// Whether the health report of the running check is a good one. Otherwise the check has
    /// failed, whatever its rest says. A check that was interrupted brings a second report, and
    /// only that counts.
    pub fn report_came(&mut self, is_good: bool) {
        if let Validation::Reading { is_useless, .. } = &mut self.validation {
            *is_useless = !is_good;
        }
    }

    pub const fn is_useless(&self) -> bool {
        matches!(
            self.validation,
            Validation::Reading {
                is_useless: true,
                ..
            }
        )
    }

    pub const fn saw_unlock(&self) -> bool {
        matches!(
            self.validation,
            Validation::Reading {
                saw_unlock: true,
                ..
            }
        )
    }

    /// The newest revision of the abilities that anybody has mentioned.
    pub fn known_revision(&self) -> u64 {
        let own = self.capabilities.as_ref();
        own.map_or(0, |own| own.capability_revision)
            .max(self.min_revision)
    }

    /// The running check may have seen the time before something that is known now. A new one
    /// follows. A heartbeat is still due, so nothing has to ask for it.
    pub fn void_check(&mut self) {
        if let Validation::Reading { is_proof, .. } = self.validation {
            self.validation = if is_proof {
                Validation::Needed
            } else {
                Validation::NotNeeded
            };
        }
    }

    /// Something has to be proven again. A check that already runs is no proof.
    pub fn need_proof(&mut self) {
        self.void_check();
        self.validation = Validation::Needed;
    }

    /// The next check.
    pub fn check(&mut self, request_id: u64, is_needed: bool) {
        let is_proof = std::mem::take(&mut self.owes_proof) || is_needed;
        self.last_check = request_id;
        self.validation = Validation::Reading {
            request_id,
            is_proof,
            is_useless: false,
            saw_unlock: false,
        };
    }

    /// This check was requested on this connection. Its answer may have come already.
    pub const fn was_asked(&self, answer: u64) -> bool {
        answer <= self.last_check
    }

    /// This check was requested on this connection and has not ended. If nobody waits for it
    /// any more, only its bad news counts.
    pub const fn is_unanswered(&self, answer: u64) -> bool {
        self.ended_check < answer && answer <= self.last_check
    }

    /// The last answer of this check has arrived.
    pub fn check_ended(&mut self, answer: u64) {
        if self.is_unanswered(answer) {
            self.ended_check = answer;
        }
    }

    /// A check has waited for so long that it goes before new commands (ADR-0016).
    pub fn is_overdue(&self, now_us: u64) -> bool {
        self.connected && !self.needs_user() && self.heartbeat.is_overdue(now_us)
    }

    /// An unlock was reported. It ends every lock that was seen before.
    ///
    /// The backend and the actor use the same clock. If the unlock is from the future, they do
    /// not, and nobody can compare its time with the time of a lock. Then only a health check
    /// proves that the phone is not locked, and it is worth to ask for one.
    pub fn end_older_lock(&mut self, observed_us: u64, now_us: u64) {
        self.unlocked_at(observed_us.min(now_us));
        if observed_us <= now_us {
            self.unlock_from_us
                .take_if(|from_us| observed_us >= *from_us);
        }
    }

    /// Whether an answer "locked" to a call that began at this time can be older than the last
    /// unlock. The call does not say when it saw the lock.
    pub fn was_unlocked_since(&self, began_us: u64) -> bool {
        self.unlocked_us.is_some_and(|at_us| at_us >= began_us)
    }

    /// The phone is locked, and this connection will report the unlock. It said so itself, and
    /// since then no event is missing and no unlock was seen. Only then it makes sense to wait
    /// for the report.
    pub fn is_surely_locked(&self) -> bool {
        let is_newer = |seen_us| self.unlocked_us.is_none_or(|at_us| at_us < seen_us);
        self.locked && self.reports_events && self.lock_seen_us.is_some_and(is_newer)
    }

    /// Events are missing, and the unlock may be one of them.
    pub fn events_lost(&mut self, now_us: u64) {
        self.lost_us = Some(now_us);
        self.lock_seen_us = None;
    }

    /// The time of a call, if no event was lost since then. Otherwise its answer may be older than
    /// what is missing.
    pub fn since_loss(&self, began_us: u64) -> Option<u64> {
        let is_later = self.lost_us.is_none_or(|lost_us| lost_us < began_us);
        is_later.then_some(began_us)
    }

    /// The phone was unlocked at this time.
    pub fn unlocked_at(&mut self, at_us: u64) {
        self.unlocked_us = self.unlocked_us.max(Some(at_us));
    }

    /// Starts a connection that is not open yet. Everything of the old one ends.
    pub fn begin_connection(&mut self, epoch: u64) {
        self.end_connection();
        self.epoch = epoch;
        self.min_revision = 0;
        self.seen = Seen::default();
        self.last_sequence = 0;
        self.pace = Pace::new();
        self.connecting = true;
        self.link = Link::Open;
    }

    /// The connection cannot be used any more.
    pub fn end_connection(&mut self) {
        self.connecting = false;
        self.connected = false;
        self.is_dying = false;
        self.capabilities = None;
        self.isolation = OperationIsolation::NotGuaranteed;
        self.validator = None;
        self.keys.clear();
        self.validation = Validation::NotNeeded;
        self.owes_proof = false;
        self.heartbeat = Heartbeat::NONE;
        self.has_released = false;
        self.lock_seen_us = None;
        self.repeats = Repeats::NONE;
        self.retry.end_span();
    }

    /// The mode of a connection that can be used.
    pub fn mode(&self) -> Option<CoordinateMode> {
        self.capabilities.as_ref().map(|c| c.coordinate_mode)
    }

    pub fn is_ready(&self) -> bool {
        self.state == ControlState::Ready
    }

    /// Another connection follows anyway, because the user wants it. So nothing that the old one
    /// still says can change the plan. What it says about the phone counts.
    pub fn is_leaving(&self) -> bool {
        self.replacement.is_some() || self.retry.is_users()
    }

    /// Only the user can leave these states.
    pub const fn needs_user(&self) -> bool {
        matches!(
            self.state,
            ControlState::Unauthorized | ControlState::Unsupported | ControlState::Failed
        )
    }

    /// This connection works, and no other one follows. So it still gets its checks.
    pub fn can_be_checked(&self) -> bool {
        self.connected && !self.is_dying && !self.needs_user() && !self.is_leaving()
    }

    pub fn set(&mut self, state: ControlState, recovery: Option<RecoveryReason>) {
        self.state = state;
        self.recovery = recovery;
        self.was_ready |= state == ControlState::Ready;
    }

    /// Compares a snapshot with everything that was seen before. `command` is the one that runs
    /// or is in doubt. There is never one of each.
    pub fn observe(
        &mut self,
        snapshot: &EventSnapshot,
        session_id: u128,
        command: Option<CommandIdentity>,
        now_us: u64,
    ) -> News {
        let epoch = self.epoch;
        let mut stale = 0;
        // Returns how many new events a slot has. The sender numbers them itself,
        // so a foreign identity in a slot would be a defect. It counts as stale.
        let mut fresh = |slot: &SlotReading, seen: &mut u64| {
            let new = slot.counter.saturating_sub(*seen).min(slot.new_events);
            *seen = (*seen).max(slot.counter);
            let own = slot
                .latest
                .is_some_and(|event| event.belongs_to(session_id, epoch));
            if own {
                new
            } else {
                stale += new;
                0
            }
        };
        let seen = &mut self.seen;
        // `Disconnected` is final, so it counts in every read.
        let is_reported = fresh(&snapshot.connection, &mut seen.connection) > 0
            || snapshot
                .connection
                .latest
                .is_some_and(|event| event.belongs_to(session_id, epoch));
        let mut news = News {
            ended: is_reported || snapshot.closed,
            is_silent: !is_reported,
            authorization_lost: fresh(&snapshot.authorization, &mut seen.authorization) > 0,
            ..News::default()
        };
        let changes = fresh(&snapshot.geometry, &mut seen.geometry);
        news.geometry = changes > 0;
        let locks = fresh(&snapshot.lock, &mut seen.lock);
        if locks > 0 {
            let latest = snapshot.lock.latest;
            let unlock = latest.filter(|event| event.kind == BackendEventKind::DeviceUnlocked);
            news.unlocked_us = unlock.map(|event| event.observed_us);
            // An overwritten event may have been a lock. The later one of the two known times
            // counts, whatever the order of the reports is.
            let is_locked = locks > 1 || unlock.is_none();
            let latest_us = latest.filter(|_| is_locked).map(|event| event.observed_us);
            news.locked_us = latest_us.max(snapshot.lock.first_unread_us.filter(|_| is_locked));
        }
        if fresh(&snapshot.capabilities, &mut seen.capabilities) > 0 {
            if let Some(BackendEventKind::CapabilitiesChanged {
                capability_revision,
            }) = snapshot.capabilities.latest.map(|event| event.kind)
            {
                news.capabilities = Some(capability_revision);
            }
        }
        let operations = fresh(&snapshot.operation, &mut seen.operation);

        let newer = snapshot.last_sequence > seen.sequence;
        seen.sequence = seen.sequence.max(snapshot.last_sequence);
        if newer {
            news.lost_events = snapshot.lost_events;
            news.dropped_notices = snapshot.dropped_notices;
        }
        let slots = [
            &snapshot.connection,
            &snapshot.lock,
            &snapshot.authorization,
            &snapshot.capabilities,
            &snapshot.geometry,
            &snapshot.operation,
        ];
        let is_old = |slot: &SlotReading| {
            let first_us = slot.first_unread_us.filter(|_| slot.new_events > 0);
            first_us.is_some_and(|at_us| now_us >= at_us.saturating_add(UNREAD_LIMIT_US))
        };
        news.events_lost = news.lost_events > 0 || (newer && slots.into_iter().any(is_old));
        let change = snapshot.geometry.latest.map(|event| event.observed_us);
        news.geometry_us = change.filter(|_| changes == 1 && !news.events_lost);
        // `proves_end_of` knows only the snapshot. The rest is known here: the
        // event was not processed before, no event is missing, and the connection
        // that reports it still exists. A report that waited is as true as before.
        let is_end = operations > 0
            && !news.ended
            && command.is_some_and(|command| snapshot.proves_end_of(command));
        news.end = match is_end {
            false => EndReport::None,
            true if news.lost_events > 0 => EndReport::AmongLosses,
            true => EndReport::Valid,
        };

        let foreign = snapshot.stale.counter.saturating_sub(seen.stale);
        seen.stale = seen.stale.max(snapshot.stale.counter);
        news.stale = stale.saturating_add(foreign);
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is missing can be newer than an answer to a call from before, and nobody knows which was
    /// first within one microsecond.
    #[test]
    fn a_call_counts_only_if_it_began_after_the_loss() {
        let mut control = Control::new(None, 1, 1);
        assert_eq!(control.since_loss(0), Some(0), "nothing was lost");
        control.events_lost(10);
        assert_eq!(control.since_loss(9), None);
        assert_eq!(control.since_loss(10), None);
        assert_eq!(control.since_loss(11), Some(11));
    }
}
