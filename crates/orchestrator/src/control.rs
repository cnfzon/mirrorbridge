//! The control connection as the reducer sees it.

use mirrorbridge_contracts::{
    BackendEventKind, BackendKind, Capabilities, CommandIdentity, ControlState, CoordinateMode,
    Counter, RecoveryReason,
};
use mirrorbridge_control::{CommandValidator, EventSnapshot, SlotReading};

use crate::event::{ControlTarget, DeviceHandle};
use crate::pace::Pace;
use crate::queue::{GestureMove, Keys};

/// An event that nobody read for so long counts as lost (ADR-0004, point 7).
/// `[ASSUMPTION]`
const UNREAD_LIMIT_US: u64 = 1_000_000;

/// Phones whose lock is remembered while another one is controlled. `[ASSUMPTION]`
const LEFT_PHONES: usize = 4;

/// A phone that was locked when the user chose another target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LeftLocked {
    /// `None` can be any phone.
    device: Option<DeviceHandle>,
    awaits_unlock: bool,
    lock_proven_us: Option<u64>,
}

/// Whether the state of the connection has to be read before control is `Ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Validation {
    NotNeeded,
    Needed,
    Reading { request_id: u64 },
}

/// A command that was handed to the backend and has not ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RunningCommand {
    pub identity: CommandIdentity,
    pub duration_ms: u32,
    pub backend: BackendKind,
    pub device: Option<DeviceHandle>,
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
    pub authorization_lost: bool,
    /// The phone was locked, even if it is unlocked again.
    pub locked: bool,
    /// The last word is that the phone is unlocked, since this time.
    pub unlocked_us: Option<u64>,
    pub capabilities: Option<u64>,
    pub geometry: bool,
    pub events_lost: bool,
    /// The snapshot proves the end of the command in doubt, and nothing in it
    /// casts doubt on that proof.
    pub operation_ended: bool,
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
    pub state: ControlState,
    pub recovery: Option<RecoveryReason>,
    pub was_ready: bool,

    /// 0 before the first attempt.
    pub epoch: u64,
    /// The backend may still hold a link, so `disconnect` is needed.
    pub open: bool,
    pub connecting: bool,
    /// The connection can be used.
    pub connected: bool,
    /// A command said that the connection is gone. Only a last release may still use it.
    pub is_dying: bool,
    pub capabilities: Option<Capabilities>,
    /// Oldest capability revision that a read may report.
    pub min_revision: u64,
    pub validator: Option<CommandValidator>,
    /// Keys that are pressed. The validator knows only buttons and fingers.
    pub keys: Keys,
    pub pace: Pace,
    pub validation: Validation,
    seen: Seen,

    /// `DeviceLocked` is set until a health check after the unlock passed.
    pub locked: bool,
    /// The lock was seen on this phone. Otherwise it is one of `left_locked`.
    pub saw_lock: bool,
    /// No unlock was reported yet, so a health check would be useless.
    pub awaits_unlock: bool,
    /// When a command failed because the phone is locked. An unlock that was seen earlier
    /// may be older than that lock, so it is no proof of the opposite.
    pub lock_proven_us: Option<u64>,
    /// A lock belongs to the phone, and only a proof ends it (ADR-0003).
    left_locked: [Option<LeftLocked>; LEFT_PHONES],
    /// There was no room for a locked phone, so every other one may be that phone.
    has_left_more: bool,
    pub target_confirmed: bool,

    pub last_sequence: u64,
    pub running: Option<RunningCommand>,

    /// The reconnect that the state asks for.
    pub attempt: Option<u64>,
    pub automatic_starts: Counter,
}

impl Control {
    pub const fn new(target: Option<ControlTarget>) -> Self {
        Self {
            target,
            replacement: None,
            state: match target {
                Some(_) => ControlState::Offline,
                None => ControlState::Disabled,
            },
            recovery: None,
            was_ready: false,
            epoch: 0,
            open: false,
            connecting: false,
            connected: false,
            is_dying: false,
            capabilities: None,
            min_revision: 0,
            validator: None,
            keys: Keys::new(),
            pace: Pace::new(),
            validation: Validation::NotNeeded,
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
            saw_lock: false,
            awaits_unlock: false,
            lock_proven_us: None,
            left_locked: [None; LEFT_PHONES],
            has_left_more: false,
            target_confirmed: false,
            last_sequence: 0,
            running: None,
            attempt: None,
            automatic_starts: Counter::new(),
        }
    }

    /// The replacement takes the place of the old target, which has cleaned up.
    ///
    /// The lock of the old phone is kept for the time when somebody chooses it again. A lock
    /// counts for the new phone if both can be the same one.
    pub fn change_target(&mut self, next: ControlTarget) {
        let old = self.target.and_then(|target| target.device);
        let is_locked = self.locked || self.awaits_unlock || self.lock_proven_us.is_some();
        let saw_lock = std::mem::take(&mut self.saw_lock);
        if saw_lock || !is_locked {
            // What was seen on the old phone replaces what was known about it before.
            for left in &mut self.left_locked {
                left.take_if(|left| left.device == old);
            }
        }
        if saw_lock && is_locked {
            let left = LeftLocked {
                device: old,
                awaits_unlock: self.awaits_unlock,
                lock_proven_us: self.lock_proven_us,
            };
            match self.left_locked.iter_mut().find(|place| place.is_none()) {
                Some(place) => *place = Some(left),
                None => self.has_left_more = true,
            }
        }
        self.locked = self.has_left_more;
        self.awaits_unlock = self.has_left_more;
        self.lock_proven_us = None;
        for left in self.left_locked.iter().flatten() {
            if left.device.zip(next.device).is_none_or(|(a, b)| a == b) {
                self.locked = true;
                self.awaits_unlock |= left.awaits_unlock;
                self.lock_proven_us = self.lock_proven_us.max(left.lock_proven_us);
            }
        }
        self.target = Some(next);
        self.replacement = None;
        self.target_confirmed = false;
    }

    /// Starts a connection that is not open yet. Everything of the old one ends.
    pub fn begin_connection(&mut self, epoch: u64) {
        self.end_connection();
        self.epoch = epoch;
        self.attempt = None;
        self.min_revision = 0;
        self.seen = Seen::default();
        self.last_sequence = 0;
        self.pace = Pace::new();
        self.connecting = true;
        self.open = true;
    }

    /// The connection cannot be used any more.
    pub fn end_connection(&mut self) {
        self.connecting = false;
        self.connected = false;
        self.is_dying = false;
        self.capabilities = None;
        self.validator = None;
        self.keys.clear();
        self.validation = Validation::NotNeeded;
    }

    /// The mode of a connection that can be used.
    pub fn mode(&self) -> Option<CoordinateMode> {
        self.capabilities.as_ref().map(|c| c.coordinate_mode)
    }

    pub fn is_ready(&self) -> bool {
        self.state == ControlState::Ready
    }

    /// Only the user can leave these states.
    pub const fn needs_user(&self) -> bool {
        matches!(
            self.state,
            ControlState::Unauthorized | ControlState::Unsupported | ControlState::Failed
        )
    }

    pub fn set(&mut self, state: ControlState, recovery: Option<RecoveryReason>) {
        self.state = state;
        self.recovery = recovery;
        self.was_ready |= state == ControlState::Ready;
    }

    /// Compares a snapshot with everything that was seen before.
    pub fn observe(
        &mut self,
        snapshot: &EventSnapshot,
        session_id: u128,
        doubt: Option<CommandIdentity>,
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
        let mut news = News {
            // `Disconnected` is final, so it counts in every read.
            ended: fresh(&snapshot.connection, &mut seen.connection) > 0
                || snapshot.closed
                || snapshot
                    .connection
                    .latest
                    .is_some_and(|event| event.belongs_to(session_id, epoch)),
            authorization_lost: fresh(&snapshot.authorization, &mut seen.authorization) > 0,
            geometry: fresh(&snapshot.geometry, &mut seen.geometry) > 0,
            ..News::default()
        };
        let locks = fresh(&snapshot.lock, &mut seen.lock);
        if locks > 0 {
            let latest = snapshot.lock.latest;
            let unlock = latest.filter(|event| event.kind == BackendEventKind::DeviceUnlocked);
            news.unlocked_us = unlock.map(|event| event.observed_us);
            // An overwritten event may have been a lock.
            news.locked = locks > 1 || unlock.is_none();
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
        // `proves_end_of` knows only the snapshot. The rest is known here: the
        // event was not processed before, no event is missing, and the connection
        // that reports it still exists.
        news.operation_ended = operations > 0
            && !news.events_lost
            && !news.ended
            && doubt.is_some_and(|command| snapshot.proves_end_of(command));

        let foreign = snapshot.stale.counter.saturating_sub(seen.stale);
        seen.stale = seen.stale.max(snapshot.stale.counter);
        news.stale = stale.saturating_add(foreign);
        news
    }
}
