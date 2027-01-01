//! What ADR-0006, ADR-0014, ADR-0024 to ADR-0027 and ADR-0031 demand, written down a second time.
//!
//! A judge hears what happened and sees the effects. It calculates when the next automatic
//! start has to come, to the microsecond, and refuses every other one. It uses no code and no
//! constant of the product. It keeps lists of what happened and counts in them, where the
//! product keeps totals.
#![allow(dead_code)] // Each test binary uses only a part.

use mirrorbridge_contracts::{ControlState, ErrorKind, StreamState};
use mirrorbridge_orchestrator::{Effect, RetryStatus, State};

const MS: u64 = 1_000;
const S: u64 = 1_000 * MS;
const BASES: [u64; 5] = [500, 1_000, 2_000, 4_000, 8_000];
const WINDOW: u64 = 60 * S;
const LOCK_PAUSE: u64 = 300 * S;

/// The random factor in thousandths, from the text of the design.
pub fn factor(seed: u64, side: &[u8; 8], start: u64) -> u64 {
    fn spread(value: u64) -> u64 {
        let mut z = u128::from(value) + 0x9E37_79B9_7F4A_7C15;
        z &= u128::from(u64::MAX);
        z = ((z ^ (z >> 30)) * 0xBF58_476D_1CE4_E5B9) & u128::from(u64::MAX);
        z = ((z ^ (z >> 27)) * 0x94D0_49BB_1331_11EB) & u128::from(u64::MAX);
        u64::try_from(z ^ (z >> 31)).expect("64 bits")
    }
    let side = spread(seed ^ u64::from_be_bytes(*side));
    800 + spread(side ^ spread(start)) % 401
}

/// The first time from `at` on at which fewer than five starts are in the last 60 s.
fn with_room(starts: &[u64], mut at: u64) -> u64 {
    loop {
        let recent: Vec<_> = starts
            .iter()
            .filter(|start| **start + WINDOW > at)
            .collect();
        if recent.len() < 5 {
            return at;
        }
        at = *recent[recent.len() - 5] + WINDOW;
    }
}

/// Until when a hint asks to wait. One above five minutes is a case for the user.
fn wait_end(now: u64, hint: Option<u64>) -> Option<u64> {
    hint.map(|ms| {
        if ms > 300_000 {
            u64::MAX
        } else {
            now + ms * MS
        }
    })
}

type Refusal = (ErrorKind, Option<u64>);

/// What the control judge hears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    Connected,
    ConnectFailed(ErrorKind, Option<u64>),
    /// Nobody called the backend, because the five minutes were over.
    Withheld,
    Released(Result<(), Refusal>),
    /// The time of the report, or the error.
    Checked(Result<u64, Refusal>),
    /// The channel says that the link is gone.
    Gone,
    /// `disconnect` returned.
    LinkClosed,
    CommandEnded,
    /// The time that the report has.
    Locked(u64),
    Unlocked(u64),
    EventsLost,
    AuthorizationLost,
    Retry,
    Authorized,
    Selected,
    Stopped,
}

impl Fact {
    pub const fn is_of_user(&self) -> bool {
        matches!(
            self,
            Self::Retry | Self::Authorized | Self::Selected | Self::Stopped
        )
    }
}

/// A wait for the next automatic start.
#[derive(Debug, Clone, Copy)]
struct Rest {
    failed: u64,
    /// The latest of all limits that do not depend on the window and the lock.
    not_before: u64,
    pace: Option<Pace>,
}

/// The locked phone is not called more often than this.
#[derive(Debug, Clone, Copy)]
struct Pace {
    until: u64,
    /// When the refused call began. An unlock from then on ends the pace.
    called: u64,
}

impl Rest {
    fn ends(&self) -> u64 {
        self.not_before.max(self.pace.map_or(0, |pace| pace.until))
    }
}

/// Control waits for a reported unlock.
#[derive(Debug, Clone, Copy)]
struct Wait {
    refused: u64,
    pace: Pace,
    hinted: Option<u64>,
}

/// A release failed on a phone that is locked for certain, and the connection stays for the next
/// attempt (ADR-0031).
#[derive(Debug, Clone, Copy)]
struct Hold {
    failed: u64,
    /// For the next start, if the connection ends before the next attempt.
    pace: Option<Pace>,
    hinted: Option<u64>,
    /// The phone is not locked any more.
    is_allowed: bool,
}

#[derive(Debug, Clone, Default)]
struct Connection {
    /// When this connection said that the phone is locked, if no event is missing since then.
    locked: Option<u64>,
    hold: Option<Hold>,
    /// The releases that it repeated since the last one that worked.
    repeats: u32,
    /// The first release has not returned.
    is_new: bool,
    has_released: bool,
    /// The times of the good reports since the last interruption.
    proofs: Vec<u64>,
    bad_checks: u32,
    /// Until when an error asked to wait that ends this connection.
    hint: Option<u64>,
    /// The same for the event of this transition. It counts only if that ends the connection.
    own_hint: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Attempt {
    began: u64,
    is_automatic: bool,
}

/// The rules of control.
#[derive(Debug, Clone)]
pub struct ControlJudge {
    seed: u64,
    /// The automatic starts since the user began again. The window looks only at them.
    starts: Vec<u64>,
    /// Every automatic start of the session.
    pub all_starts: Vec<u64>,
    /// What each attempt since the last reset of the budget was charged for.
    pub charged: Vec<u64>,
    pub cycle: u32,
    /// The refusals in a row.
    refusals: Vec<u64>,
    /// Since when the five minutes run.
    clock: Option<u64>,
    attempt: Option<Attempt>,
    connection: Option<Connection>,
    rest: Option<Rest>,
    waits: Option<Wait>,
    is_over: bool,
    by_user: bool,
    is_first: bool,
    is_stopped: bool,
    is_locked: bool,
    is_closing: bool,
    last_closed: Option<u64>,
    is_releasing: bool,
    release_began: Option<u64>,
    /// The last reported unlock, and the last report that events are missing.
    unlocked: Option<u64>,
    lost: Option<u64>,
    /// An unlock from then on ends the lock that is known.
    lock_ends_from: Option<u64>,
    /// How often a release waited for the unlock, and how often it was repeated after it.
    pub holds: u32,
    pub repeated: u32,
    /// The epoch of the link that the backend holds.
    link: Option<u64>,
    in_doubt: bool,
    is_commanding: bool,
    reports_events: bool,
    pub resets: u32,
    /// Spans that began again because two reports were too far apart.
    pub gaps: u32,
    /// Hints of an old connection that came while the next start was planned already.
    pub late_hints: u32,
    pub worst_run: usize,
    since_reset: usize,
}

impl ControlJudge {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            starts: Vec::new(),
            all_starts: Vec::new(),
            charged: Vec::new(),
            cycle: 1,
            refusals: Vec::new(),
            clock: None,
            attempt: None,
            connection: None,
            rest: None,
            waits: None,
            is_over: false,
            by_user: false,
            is_first: true,
            is_stopped: false,
            is_locked: false,
            is_closing: false,
            last_closed: None,
            is_releasing: false,
            release_began: None,
            unlocked: None,
            lost: None,
            lock_ends_from: None,
            holds: 0,
            repeated: 0,
            link: None,
            in_doubt: false,
            is_commanding: false,
            reports_events: true,
            resets: 0,
            gaps: 0,
            late_hints: 0,
            worst_run: 0,
            since_reset: 0,
        }
    }

    pub const fn seed(&self) -> u64 {
        self.seed
    }

    pub fn without_events(&mut self) {
        self.reports_events = false;
    }

    pub const fn has_given_up(&self) -> bool {
        self.is_over
    }

    fn reset_all(&mut self) {
        self.starts.clear();
        self.charged.clear();
        self.cycle = 1;
        self.refusals.clear();
        self.clock = None;
        self.rest = None;
        self.waits = None;
        self.is_over = false;
        self.since_reset = 0;
    }

    fn give_up(&mut self) {
        self.is_over = true;
        self.rest = None;
        self.waits = None;
        self.attempt = None;
    }

    fn pauses(&self, now: u64) -> bool {
        self.refusals.len() >= 11 || self.clock.is_some_and(|since| now >= since + LOCK_PAUSE)
    }

    /// The attempt has its result and costs one of the five.
    fn charge(&mut self, now: u64) {
        if self.attempt.take().is_some_and(|a| a.is_automatic) {
            self.charged.push(now);
        }
    }

    /// Another automatic attempt has to follow. `hinted` is the end of the wait that an error
    /// asked for.
    fn fail(&mut self, now: u64, failed: u64, hinted: Option<u64>, pace: Option<Pace>) {
        self.connection = None;
        if self.is_over || self.by_user {
            return;
        }
        if hinted == Some(u64::MAX) || self.pauses(now) {
            return self.give_up();
        }
        let hinted = hinted.unwrap_or(0);
        if let Some(rest) = &mut self.rest {
            // It waits already.
            rest.not_before = rest.not_before.max(hinted);
            rest.pace = pace.or(rest.pace);
            if hinted > rest.failed + 300 * S {
                self.give_up();
            }
            return;
        }
        let mut cooldown = 0;
        if self.charged.len() == 5 {
            if self.cycle == 2 {
                return self.give_up();
            }
            self.cycle = 2;
            self.charged.clear();
            cooldown = failed + 30 * S;
        }
        let number = self.all_starts.len() as u64 + 1;
        let delay = BASES[self.charged.len()] * factor(self.seed, b"CONTROL1", number);
        let not_before = [now, failed + delay, cooldown, hinted];
        self.rest = Some(Rest {
            failed,
            not_before: not_before.into_iter().max().unwrap_or(now),
            pace,
        });
    }

    /// The locked phone refused the attempt, or a later release of a connection.
    ///
    /// If an unlock was reported while the call ran, nobody knows which was first. Then nobody
    /// waits for the unlock, and the 30 s do not count.
    fn refuse(&mut self, now: u64, hint: Option<u64>, link_works: bool) {
        let began = self.attempt.take().map(|attempt| attempt.began);
        let called = if link_works {
            self.release_began
        } else {
            began
        };
        let is_unclear = called.is_some_and(|at| self.unlocked.is_some_and(|unlock| unlock >= at));
        let pace = Pace {
            until: began.unwrap_or(now) + 30 * S,
            called: called.unwrap_or(now),
        };
        let pace = (!is_unclear).then_some(pace);
        if began.is_some() {
            self.refusals.push(now);
            self.clock.get_or_insert(now);
        }
        if self.pauses(now) || hint.is_some_and(|ms| ms > 300_000) {
            self.connection = None;
            return self.give_up();
        }
        let hinted = wait_end(now, hint);
        // The unlock can be one of the events that were lost during the call. Then nobody waits
        // for a report, and the five minutes go on.
        let is_lost = called.is_some_and(|at| self.lost.is_some_and(|lost| lost >= at));
        match pace.filter(|_| link_works && self.reports_events) {
            Some(pace) if !is_lost => {
                self.connection = None;
                if self.charged.len() == 5 && self.cycle == 2 {
                    return self.give_up();
                }
                self.clock = None;
                self.waits = Some(Wait {
                    refused: now,
                    pace,
                    hinted,
                });
            }
            Some(pace) => self.fail(now, now, hinted, Some(pace)),
            None => {
                let pace = pace.filter(|_| began.is_some());
                self.fail(now, now, hinted, pace);
            }
        }
    }

    fn end_wait(&mut self, now: u64, failed: u64) {
        if let Some(wait) = self.waits.take() {
            if !self.refusals.is_empty() {
                self.clock.get_or_insert(now);
            }
            self.fail(now, wait.refused.max(failed), wait.hinted, Some(wait.pace));
        }
    }

    /// The release waits for the unlock on its own connection. An attempt has its result, and the
    /// wait costs nothing more.
    fn hold(&mut self, now: u64, hint: Option<u64>) {
        self.charge(now);
        self.clock = None;
        self.holds += 1;
        let pace = Pace {
            until: now + 30 * S,
            called: self.release_began.unwrap_or(now),
        };
        if let Some(connection) = &mut self.connection {
            connection.hold = Some(Hold {
                failed: now,
                pace: Some(pace),
                hinted: wait_end(now, hint),
                is_allowed: false,
            });
        }
    }

    /// Something shows that the phone is not locked any more, or that it is locked again.
    fn allow(&mut self, now: u64, is_allowed: bool) {
        let connection = self.connection.as_mut();
        let Some(hold) = connection.and_then(|connection| connection.hold.as_mut()) else {
            return;
        };
        hold.is_allowed = is_allowed;
        if !is_allowed {
            self.clock = None;
        } else if !self.refusals.is_empty() {
            self.clock.get_or_insert(now);
        }
    }

    /// The connection ends during such a wait, or nobody would hear of the unlock any more.
    fn end_hold(&mut self, now: u64, failed: u64, hint: Option<u64>) {
        let hold = self.connection.take().and_then(|own| own.hold);
        if hold.is_some() && !self.refusals.is_empty() {
            self.clock.get_or_insert(now);
        }
        let hinted = hint.max(hold.and_then(|hold| hold.hinted));
        self.fail(now, failed, hinted, hold.and_then(|hold| hold.pace));
    }

    /// The phone was unlocked then. That ends the pace of a call that had begun before, whether
    /// anybody still waited for it or not.
    fn end_pace(&mut self, at: u64) {
        let hold = self.connection.as_mut().and_then(|own| own.hold.as_mut());
        let hold = hold.map(|hold| &mut hold.pace);
        for pace in hold
            .into_iter()
            .chain(self.rest.as_mut().map(|rest| &mut rest.pace))
        {
            pace.take_if(|pace| at >= pace.called);
        }
    }

    fn is_locked_for_certain(&self) -> bool {
        let locked = self.connection.as_ref().and_then(|own| own.locked);
        let is_newer = |at| self.unlocked.is_none_or(|unlocked| unlocked < at);
        self.reports_events && self.is_locked && locked.is_some_and(is_newer)
    }

    /// The good answer to a check that began then. It counts like a report.
    pub fn phone_was_unlocked(&mut self, began: u64) {
        self.unlocked = self.unlocked.max(Some(began));
        if !self.is_locked {
            self.lock_ends_from = None;
            self.end_pace(began);
        }
    }

    /// The check that control waited for began then, and the phone was locked.
    pub fn phone_was_locked(&mut self, now: u64, began: u64) {
        self.lock_ends_from = self.lock_ends_from.max(Some(now + 1));
        if let Some(connection) = &mut self.connection {
            connection.locked = connection.locked.max(Some(began));
        }
        self.allow(now, false);
    }

    /// A good check has answered during the wait. What follows from it?
    pub fn was_checked(&mut self, now: u64, began: u64) {
        let hold = self.connection.as_ref().and_then(|own| own.hold);
        let Some(hold) = hold else { return };
        if !self.is_locked {
            if began >= hold.failed {
                self.allow(now, true);
            }
        } else if !self.is_locked_for_certain() {
            // It cannot tell, so nobody waits any longer.
            self.end_hold(now, hold.failed, None);
        }
    }

    /// The backend was called later than the state asked for it. Every limit counts from the call
    /// (CR-52).
    pub fn was_called(&mut self, at: u64) {
        let Some(attempt) = &mut self.attempt else {
            return;
        };
        attempt.began = at;
        if attempt.is_automatic {
            for starts in [&mut self.starts, &mut self.all_starts] {
                starts.pop();
                starts.push(at);
            }
        }
    }

    /// The automatic start that was just decided would reach the backend at this time, which is
    /// the end of the five minutes or later. Then nobody makes the call (CR-54).
    pub fn is_too_late(&self, at: u64) -> bool {
        let is_automatic = self.attempt.is_some_and(|attempt| attempt.is_automatic);
        is_automatic && self.pauses(at)
    }

    /// The backend never heard of the last start, so it was none.
    fn take_back(&mut self) {
        if self.attempt.take().is_some_and(|a| a.is_automatic) {
            self.starts.pop();
            self.all_starts.pop();
            self.since_reset -= 1;
        }
    }

    pub fn hear(&mut self, now: u64, fact: Option<Fact>, is_locked: bool, in_doubt: bool) {
        // Evidence that the phone is not locked ends the row of refusals.
        if self.is_locked && !is_locked {
            self.refusals.clear();
            self.clock = None;
        }
        self.is_locked = is_locked;
        self.in_doubt = in_doubt;
        // Nobody knows what a call left behind that ran out of time, so its link has to close.
        let has_no_link = match fact {
            Some(Fact::ConnectFailed(kind, _)) => kind != ErrorKind::Timeout,
            fact => matches!(fact, Some(Fact::Gone | Fact::Withheld)),
        };
        if has_no_link {
            self.link = None;
        }
        let Some(fact) = fact else { return };
        if self.is_stopped {
            if fact == Fact::LinkClosed {
                self.is_closing = false;
            }
            return;
        }
        match fact {
            Fact::Connected => {
                self.connection = Some(Connection {
                    is_new: true,
                    ..Connection::default()
                });
            }
            Fact::ConnectFailed(kind, hint) => match kind {
                // After a choice of the user it is about a target that no longer matters.
                _ if is_final(kind) && !self.by_user => self.give_up(),
                ErrorKind::DeviceLocked => self.refuse(now, hint, false),
                _ => {
                    self.charge(now);
                    self.fail(now, now, wait_end(now, hint), None);
                }
            },
            Fact::Withheld => {
                self.take_back();
                self.fail(now, now, None, None);
            }
            Fact::Released(result) => self.released(now, result, in_doubt),
            Fact::Checked(result) => self.checked(now, result),
            Fact::Gone => {
                self.is_closing = false;
                self.is_releasing = false;
                let hint = self.connection.as_ref().and_then(|link| link.hint);
                if self
                    .connection
                    .as_ref()
                    .is_some_and(|own| own.hold.is_some())
                {
                    self.end_hold(now, now, hint);
                } else if self.waits.is_some() {
                    // The end of the link is a failure of its own.
                    self.end_wait(now, now);
                } else if self.attempt.is_some() || self.connection.is_some() {
                    // The failure that made the link useless counts with its hint.
                    self.charge(now);
                    self.fail(now, now, hint, None);
                }
            }
            Fact::LinkClosed => self.is_closing = false,
            Fact::CommandEnded => self.is_commanding = false,
            Fact::Locked(at) => {
                self.lock_ends_from = self.lock_ends_from.max(Some(at));
                if let Some(connection) = &mut self.connection {
                    connection.locked = connection.locked.max(Some(at));
                }
                if now >= at + S {
                    self.events_lost(now);
                }
                self.allow(now, false);
            }
            Fact::Unlocked(at) => {
                self.unlocked = self.unlocked.max(Some(at));
                if now >= at + S {
                    // Nobody read the channel for a second, so something else can be missing.
                    self.events_lost(now);
                }
                // Only the first report after a lock says something new.
                if self.lock_ends_from.take_if(|from| at >= *from).is_some() {
                    self.allow(now, true);
                }
                self.end_wait(now, 0);
                self.end_pace(at);
            }
            Fact::EventsLost => {
                self.events_lost(now);
                self.end_wait(now, 0);
            }
            // After a choice of the user it is about a backend that no longer matters.
            Fact::AuthorizationLost if self.by_user => {}
            Fact::AuthorizationLost => self.give_up(),
            Fact::Retry | Fact::Authorized => {
                self.reset_all();
                self.attempt = None;
                self.connection = None;
                self.by_user = true;
            }
            Fact::Selected => {
                self.reset_all();
                self.attempt = None;
                self.connection = None;
                self.by_user = true;
            }
            Fact::Stopped => {
                self.is_stopped = true;
                self.give_up();
            }
        }
    }

    fn events_lost(&mut self, now: u64) {
        self.lost = Some(now);
        if let Some(connection) = &mut self.connection {
            connection.locked = None;
        }
    }

    fn released(&mut self, now: u64, result: Result<(), Refusal>, in_doubt: bool) {
        self.is_releasing = false;
        let Some(connection) = &mut self.connection else {
            return self.fails_late(now, result.err());
        };
        connection.is_new = false;
        connection.has_released = result.is_ok();
        let Err((kind, hint)) = result else {
            connection.repeats = 0;
            return;
        };
        connection.proofs.clear();
        connection.own_hint = wait_end(now, hint);
        if is_final(kind) {
            return self.give_up();
        }
        // Whether the link failed before the release did, nobody has to ask the lock.
        let is_working = !in_doubt && connection.hint.is_none();
        if kind == ErrorKind::DeviceLocked && is_working {
            return self.refuse(now, hint, true);
        }
        let is_passing = matches!(
            kind,
            ErrorKind::Transient | ErrorKind::Timeout | ErrorKind::Cancelled
        );
        let is_bounded = connection.repeats < 2 && hint.is_none_or(|ms| ms <= 300_000);
        let may_wait = is_passing && is_working && is_bounded;
        if may_wait && self.is_locked_for_certain() && !self.pauses(now) {
            self.hold(now, hint);
        }
    }

    /// The link ended while the call ran. Its answer can still say that only the user can go on,
    /// or that the next start has to wait.
    fn fails_late(&mut self, now: u64, refusal: Option<Refusal>) {
        let Some((kind, hint)) = refusal else { return };
        if self.by_user {
            return;
        }
        if is_final(kind) {
            self.give_up();
        } else if self.rest.is_some() {
            self.late_hints += u32::from(hint.is_some_and(|ms| ms > 0));
            self.fail(now, now, wait_end(now, hint), None);
        }
    }

    fn checked(&mut self, now: u64, result: Result<u64, Refusal>) {
        let Some(connection) = &mut self.connection else {
            return self.fails_late(now, result.err());
        };
        match result {
            Ok(observed) => {
                connection.bad_checks = 0;
                let last = connection.proofs.last();
                if last.is_some_and(|last| observed > last + 5 * S) {
                    connection.proofs.clear();
                    self.gaps += 1;
                }
                let has_released = connection.has_released;
                if has_released {
                    connection.proofs.push(observed);
                }
                let span = connection
                    .proofs
                    .first()
                    .map_or(0, |first| observed - first);
                self.charge(now);
                if has_released && span >= 30 * S {
                    self.refusals.clear();
                    self.clock = None;
                    if !self.is_locked {
                        self.charged.clear();
                        self.cycle = 1;
                        self.resets += 1;
                        self.since_reset = 0;
                    }
                }
            }
            Err((ErrorKind::DeviceLocked, _)) => self.charge(now),
            Err((kind, _)) if is_final(kind) => self.give_up(),
            Err((kind, hint)) => {
                connection.proofs.clear();
                connection.bad_checks += 1;
                connection.own_hint = wait_end(now, hint);
                let is_gone = matches!(kind, ErrorKind::TransportLost | ErrorKind::StaleSession);
                if is_gone || connection.bad_checks == 3 {
                    connection.hint = connection.hint.max(connection.own_hint).max(Some(0));
                }
            }
        }
    }

    /// The time of the next automatic start, if nothing else happens.
    pub fn expected(&self) -> Option<u64> {
        let rest = self.rest?;
        let at = with_room(&self.starts, rest.ends());
        Some(at)
    }

    /// Something of the old connection has to end first.
    const fn is_held(&self) -> bool {
        self.is_closing || self.is_releasing || self.is_commanding
    }

    pub fn look(&mut self, now: u64, effects: &[Effect]) -> Result<(), String> {
        // When a connection is over is a rule of S4 with tests of its own. Whoever ends one
        // closes its link in the same moment (KI-34).
        let closes = |effect: &Effect| matches!(effect, Effect::Disconnect { .. });
        if effects.iter().any(closes) {
            if self.waits.is_some() && !self.is_over && !self.by_user {
                // Nobody could report the unlock any more.
                return Err(format!(
                    "{now}: a closed link during the wait for the unlock"
                ));
            }
            if let Some(connection) = &self.connection {
                let hint = connection.hint.max(connection.own_hint);
                self.charge(now);
                self.end_hold(now, now, hint);
            }
        } else if let Some(connection) = &mut self.connection {
            connection.own_hint = None;
        }
        let expected = self.expected();
        let is_paused = self.rest.is_some() && self.pauses(now);
        let hold = self.connection.as_ref().and_then(|own| own.hold);
        let is_allowed = hold
            .is_some_and(|hold| hold.is_allowed && hold.hinted.is_none_or(|hinted| now >= hinted));
        let releases = |effect: &Effect| matches!(effect, Effect::Release { .. });
        let releases = effects.iter().filter(|effect| releases(effect)).count();
        if let (Some(hold), Some(connection)) = (hold, &mut self.connection) {
            if releases > usize::from(is_allowed) {
                return Err(format!("{now}: a release too early, {hold:?}"));
            }
            if releases == 1 {
                connection.hold = None;
                connection.repeats += 1;
                self.repeated += 1;
            } else if is_allowed && !self.is_held() {
                return Err(format!("{now}: no release, {hold:?}"));
            }
        }
        let mut connects = 0;
        let mut closes_now = false;
        for effect in effects {
            match effect {
                Effect::Connect { control_epoch, .. } => {
                    connects += 1;
                    // The user need not wait: the old link is closed first in the same moment.
                    let is_closing = self.is_closing && !(self.by_user && closes_now);
                    if self.is_releasing || self.is_commanding || is_closing {
                        return Err(format!("{now}: a connection too early"));
                    }
                    self.link = Some(*control_epoch);
                }
                Effect::Disconnect { control_epoch, .. } => {
                    if self.last_closed == Some(*control_epoch) {
                        return Err(format!("{now}: a second disconnect of {control_epoch}"));
                    }
                    self.last_closed = Some(*control_epoch);
                    self.is_closing = true;
                    self.link = None;
                    closes_now = true;
                }
                // The end of the link can be in the same batch.
                Effect::Release { control_epoch, .. } if self.link == Some(*control_epoch) => {
                    self.is_releasing = true;
                    self.release_began = Some(now);
                }
                Effect::Dispatch(_) => self.is_commanding = true,
                _ => {}
            }
        }
        if connects > 1 {
            return Err(format!("{now}: {connects} connections at once"));
        }
        let is_due = !is_paused && expected.is_some_and(|at| at <= now);
        if connects == 0 {
            if is_due && !self.is_held() {
                return Err(format!("{now}: no start, expected at {expected:?}"));
            }
            if is_paused {
                self.give_up();
            }
            return self.look_at_the_link(now);
        }
        if self.is_stopped {
            return Err(format!("{now}: a start after the end"));
        }
        let is_automatic = !self.by_user && !self.is_first;
        if is_automatic {
            if !is_due {
                return Err(format!("{now}: a start, expected at {expected:?}"));
            }
            let recent = self.starts.iter().filter(|start| **start + WINDOW > now);
            if recent.count() >= 5 {
                return Err(format!("{now}: the sixth start in 60 s"));
            }
            self.starts.push(now);
            self.all_starts.push(now);
            self.since_reset += 1;
            self.worst_run = self.worst_run.max(self.since_reset);
            if self.since_reset > 110 {
                return Err(format!("{now}: more than 110 starts without a reset"));
            }
        }
        self.by_user = false;
        self.is_first = false;
        self.rest = None;
        self.connection = None;
        // What the old connection still does is of no interest to the new one.
        (self.is_closing, self.is_releasing) = (false, false);
        self.attempt = Some(Attempt {
            began: now,
            is_automatic,
        });
        Ok(())
    }

    /// Nobody keeps a link that nobody can use (KI-34).
    fn look_at_the_link(&self, now: u64) -> Result<(), String> {
        let is_useless = self.rest.is_some() || self.is_over;
        let is_free = !self.is_releasing && !self.is_commanding && !self.is_stopped;
        // The end of the operation can still be reported while the connection works.
        let is_awaited = self.in_doubt && self.connection.is_some();
        if self.link.is_some() && is_useless && is_free && !is_awaited {
            return Err(format!("{now}: the old link stays open"));
        }
        Ok(())
    }

    /// Whether the user can do this now, if the judge can tell. `state` is what the window
    /// showed, and `is_checking` says that a check may run.
    pub fn accepts(&self, fact: Fact, state: ControlState, is_checking: bool) -> Option<bool> {
        match fact {
            Fact::Retry => {
                let is_useful = match state {
                    ControlState::Unauthorized => false,
                    ControlState::Ready => self.is_locked,
                    _ => true,
                };
                let is_releasing = self.is_releasing && self.connection.is_some();
                let is_busy =
                    self.attempt.is_some() || self.is_commanding || self.by_user || is_releasing;
                if self.is_first || !is_useful || is_busy {
                    return Some(false);
                }
                // The proof after an event goes first, and a heartbeat does not.
                (!is_checking).then_some(true)
            }
            Fact::Authorized => Some(state == ControlState::Unauthorized),
            Fact::Stopped => Some(true),
            _ => None,
        }
    }

    /// What the state shows has to say the same.
    pub fn compare(
        &self,
        now: u64,
        status: Option<RetryStatus>,
        state: &State,
    ) -> Result<(), String> {
        let (Some(status), false) = (status, self.is_stopped) else {
            return Ok(());
        };
        let found = (
            usize::from(status.used_attempts),
            u32::from(status.cycle),
            status.automatic_starts,
            status.next_start_us,
            usize::from(status.refusals),
        );
        let expected = (
            self.charged.len(),
            self.cycle,
            self.all_starts.len() as u64,
            self.expected(),
            self.refusals.len(),
        );
        if self.is_over {
            let view = state.snapshot().map(|view| view.control.state);
            let is_over = matches!(
                view,
                Some(ControlState::Failed | ControlState::Unauthorized | ControlState::Unsupported)
            );
            if !is_over || status.next_start_us.is_some() || status.is_trying {
                return Err(format!(
                    "{now}: only the user goes on, but {view:?} {status:?}"
                ));
            }
            return Ok(());
        }
        if found != expected {
            return Err(format!("{now}: {found:?}, expected {expected:?}"));
        }
        if status.is_trying != self.attempt.is_some() {
            return Err(format!("{now}: {status:?}, expected {:?}", self.attempt));
        }
        Ok(())
    }
}

const fn is_final(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::AuthExpired
            | ErrorKind::PermissionDenied
            | ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
            | ErrorKind::UnsupportedOperation
    )
}

/// What the stream judge hears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamFact {
    Sender,
    /// The time at which the picture arrived. It is evidence too.
    Picture(u64),
    Evidence,
    Closed,
    Fatal,
    Stopped,
}

/// The rules of the stream. The evidence is a message of the iPhone (E2).
#[derive(Debug, Clone)]
pub struct StreamJudge {
    seed: u64,
    pub starts: Vec<u64>,
    pub charged: Vec<u64>,
    /// An automatic start without a result.
    is_trying: bool,
    /// When the wait for a sender or a picture ends.
    show_until: Option<u64>,
    /// When the sender connected, and its evidence.
    sender: Option<Vec<u64>>,
    is_shown: bool,
    /// When the stream was `Live` for the first time, and since when it is not.
    live_since: Option<u64>,
    stalled_since: Option<u64>,
    rest: Option<Rest>,
    pub is_over: bool,
    is_running: bool,
    pub waits: u32,
    pub resets: u32,
    /// How often it stood still for so long that the span ended.
    pub stalls: u32,
    /// A new receiver that is no automatic start.
    begins_again: bool,
    /// The last receiver is an automatic start.
    is_automatic: bool,
    is_waiting: bool,
}

impl StreamJudge {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            starts: Vec::new(),
            charged: Vec::new(),
            is_trying: false,
            show_until: None,
            sender: None,
            is_shown: false,
            live_since: None,
            stalled_since: None,
            rest: None,
            is_over: false,
            is_running: false,
            waits: 0,
            resets: 0,
            stalls: 0,
            begins_again: false,
            is_automatic: false,
            is_waiting: false,
        }
    }

    /// The last evidence is 1,000 ms old, so nobody knows whether the phone is still there.
    fn is_dead(&self, now: u64) -> bool {
        let newest = self.sender.as_ref().and_then(|times| times.last());
        newest.is_some_and(|at| now >= at + S)
    }

    fn settle(&mut self, now: u64) {
        if std::mem::take(&mut self.is_trying) {
            self.charged.push(now);
        }
    }

    fn end(&mut self) {
        self.is_over = true;
        self.rest = None;
        self.show_until = None;
        self.sender = None;
        self.is_trying = false;
    }

    fn fail(&mut self, now: u64, failed: u64, is_reported: bool) {
        self.settle(now);
        self.sender = None;
        self.show_until = None;
        self.live_since = None;
        self.stalled_since = None;
        if self.charged.len() == 5 {
            return self.end();
        }
        let number = self.starts.len() as u64 + 1;
        let delay = BASES[self.charged.len()] * factor(self.seed, b"STREAM_1", number);
        let is_free = is_reported && self.charged.is_empty();
        self.rest = Some(Rest {
            failed,
            not_before: now.max(failed + if is_free { 0 } else { delay }),
            pace: None,
        });
    }

    /// The application was told to start the receiver later than the state asked for it. The
    /// window counts from there. The wait for a picture does not (KI-40).
    pub fn was_called(&mut self, at: u64) {
        if self.is_automatic {
            self.starts.pop();
            self.starts.push(at);
        }
    }

    /// The deadlines that have passed come before the event.
    fn pass(&mut self, now: u64) {
        let newest = self.sender.as_ref().and_then(|times| times.last().copied());
        let lost = newest.map(|at| at + 2 * S).filter(|at| *at <= now);
        let shown = self.show_until.filter(|at| *at <= now);
        // The earlier one counts, and the loss comes first at the same moment.
        if let Some(at) = lost.filter(|at| shown.is_none_or(|shown| *at <= shown)) {
            // `Dead` begins 1,000 ms after the newest evidence, and that is the failure.
            return self.fail(now, at - S, false);
        }
        if shown.is_some() {
            self.settle(now);
            self.show_until = None;
            self.waits += 1;
            if self.charged.len() == 5 {
                return self.end();
            }
            self.begins_again = self.sender.take().is_some();
            self.is_waiting = true;
        }
    }

    pub fn hear(&mut self, now: u64, fact: Option<StreamFact>, live: Option<StreamState>) {
        if !self.is_over {
            self.pass(now);
        }
        if self.is_dead(now) {
            self.live_since = None;
        }
        match fact {
            Some(StreamFact::Stopped | StreamFact::Fatal) => {
                self.end();
                self.begins_again = false;
            }
            _ if self.is_over => {}
            // The old sender is gone, and whatever else it says is of an old epoch.
            _ if self.begins_again => {}
            Some(StreamFact::Sender) if self.sender.is_none() && self.rest.is_none() => {
                self.sender = Some(vec![now]);
                self.show_until = Some(now + 5 * S);
                self.is_waiting = false;
            }
            Some(StreamFact::Picture(received)) if self.sender.is_some() => {
                if let Some(times) = &mut self.sender {
                    times.push(times.last().copied().unwrap_or(0).max(received));
                }
                self.show_until = None;
                self.settle(now);
            }
            Some(StreamFact::Evidence) => {
                if let Some(times) = &mut self.sender {
                    times.push(now);
                }
            }
            Some(StreamFact::Closed) if self.sender.is_some() => {
                // It can have been `Dead` for a moment already.
                let newest = self.sender.as_ref().and_then(|times| times.last().copied());
                let dead = newest.map_or(now, |at| at + S);
                self.fail(now, now.min(dead), true);
            }
            _ => {}
        }
        // The span of ADR-0025.
        let Some(times) = &self.sender else { return };
        let newest = times.last().copied().unwrap_or(now);
        if self.stalled_since.is_some_and(|since| now >= since + S) {
            self.stalls += u32::from(self.live_since.take().is_some());
        }
        if live == Some(StreamState::Live) {
            self.stalled_since = None;
            let since = *self.live_since.get_or_insert(now);
            if newest >= since + 30 * S {
                self.resets += u32::from(!self.charged.is_empty());
                self.charged.clear();
            }
        } else {
            self.stalled_since.get_or_insert(now);
        }
    }

    pub fn expected(&self) -> Option<u64> {
        Some(with_room(&self.starts, self.rest?.not_before))
    }

    pub fn look(&mut self, now: u64, effects: &[Effect]) -> Result<(), String> {
        let is_start = |effect: &&Effect| matches!(effect, Effect::StartReceiver { .. });
        let count = effects.iter().filter(is_start).count();
        let expected = self.expected();
        let is_due = expected.is_some_and(|at| at <= now);
        let is_first = !std::mem::replace(&mut self.is_running, true) && count == 1;
        let again = std::mem::take(&mut self.begins_again);
        match (count, is_first || again, is_due) {
            (0, false, false) => Ok(()),
            (1, true, false) => {
                self.is_automatic = false;
                Ok(())
            }
            (1, false, true) => {
                self.is_automatic = true;
                self.rest = None;
                self.is_trying = true;
                self.show_until = Some(now + 5 * S);
                self.starts.push(now);
                let recent = self.starts.iter().filter(|start| **start + WINDOW > now);
                if recent.count() > 5 {
                    return Err(format!("{now}: the sixth start in 60 s"));
                }
                Ok(())
            }
            _ => Err(format!(
                "{now}: {count} receivers, expected at {expected:?}, again {again}"
            )),
        }
    }

    pub fn compare(
        &self,
        status: Option<RetryStatus>,
        live: Option<StreamState>,
    ) -> Result<(), String> {
        let Some(status) = status else { return Ok(()) };
        if self.is_over {
            return if status.next_start_us.is_none() && !status.is_trying {
                Ok(())
            } else {
                Err(format!("the stream has ended, but {status:?}"))
            };
        }
        let found = (
            usize::from(status.used_attempts),
            status.automatic_starts,
            status.next_start_us,
            status.is_trying,
        );
        let expected = (
            self.charged.len(),
            self.starts.len() as u64,
            self.expected(),
            self.is_trying,
        );
        if found != expected {
            return Err(format!("stream: {found:?}, expected {expected:?}"));
        }
        if self.is_waiting && live != Some(StreamState::Discovering) {
            return Err(format!("{live:?} while the receiver waits for the user"));
        }
        Ok(())
    }
}
