//! When one side tries again, and when it gives up (ADR-0006, ADR-0014, ADR-0024 to
//! ADR-0027).
//!
//! The stream and control have one [`Retry`] each, and neither ever reads the other. It is a
//! value without a clock, and it starts nothing: the reducer asks it and creates the effects.
//!
//! Eight things are kept apart on purpose, because each one ends for reasons of its own:
//!
//! | Value | Ends or starts again with |
//! |---|---|
//! | `charged`, the attempts of this cycle | Healthy for 30 s without a lock, the user, a new target |
//! | `cycle` and its cooldown | The same |
//! | `window`, the last automatic starts | Its own time, the user, a new target |
//! | `lock.refusals` | A proof that the phone is not locked, healthy for 30 s, the user, a new target |
//! | `lock.since_us` | The same, and the end of a wait for a reported unlock |
//! | `span`, how long the side is healthy | Everything that casts doubt on it |
//! | `trial`, the attempt that runs | Its first result |
//! | `request`, the attempt that waits | Its start, or whatever makes it useless |

use mirrorbridge_contracts::Counter;

/// Attempts of one cycle. `[ASSUMPTION]`
pub(crate) const ATTEMPTS: u8 = 5;
/// Cycles of control. The stream has one. `[ASSUMPTION]`
pub(crate) const CONTROL_CYCLES: u8 = 2;
/// Base delay before each attempt of a cycle, in microseconds. `[ASSUMPTION]`
const BASE_US: [u64; ATTEMPTS as usize] = [500_000, 1_000_000, 2_000_000, 4_000_000, 8_000_000];
/// The factor is between 800 and 1,200 thousandths. `[ASSUMPTION]`
const LEAST_FACTOR: u64 = 800;
const FACTORS: u64 = 401;
/// At most this many automatic starts in any [`WINDOW_US`]. `[ASSUMPTION]`
const WINDOW_STARTS: usize = 5;
pub(crate) const WINDOW_US: u64 = 60_000_000;
/// From the last failure of a cycle to the first start of the next one. `[ASSUMPTION]`
pub(crate) const COOLDOWN_US: u64 = 30_000_000;
/// A span of proven health this long renews the budget (ADR-0025). `[ASSUMPTION]`
pub(crate) const HEALTHY_US: u64 = 30_000_000;
/// More than this between two proofs of control begins a new span. `[ASSUMPTION]`
pub(crate) const PROOF_GAP_US: u64 = 5_000_000;
/// The stream may be `Stalled` for less than this without a new span. `[ASSUMPTION]`
pub(crate) const STALL_US: u64 = 1_000_000;
/// From one start that a locked phone refused to the next one (ADR-0024). `[ASSUMPTION]`
/// `[VERIFY_ON_DEVICE]`
pub(crate) const LOCK_PACE_US: u64 = 30_000_000;
/// So long after the first refusal, only the user goes on. `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`
pub(crate) const LOCK_LIMIT_US: u64 = 300_000_000;
/// With so many refusals, only the user goes on. `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`
pub(crate) const MAX_REFUSALS: u8 = 11;
/// The longest wait that a backend may ask for (ADR-0026). `[ASSUMPTION]`
const HINT_LIMIT_MS: u64 = 300_000;
const HINT_LIMIT_US: u64 = HINT_LIMIT_MS * 1_000;

/// Separates the random factors of the two sides.
const STREAM_SALT: u64 = 0x5354_5245_414D_5F31;
const CONTROL_SALT: u64 = 0x434F_4E54_524F_4C31;

/// The attempt that runs. Its identity is the epoch of its connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Trial {
    began_us: u64,
    /// Only an automatic start costs an attempt.
    is_automatic: bool,
}

/// The attempt that waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Request {
    pub attempt_id: u64,
    /// The user asked for it. Nothing but the old connection delays it.
    pub by_user: bool,
    /// When the failure was found.
    pub failed_us: u64,
    pub requested_us: u64,
    /// Fixed with the request, so no later look can draw another one.
    delay_us: u64,
    /// A test wants it now.
    #[cfg(feature = "test-fixtures")]
    is_forced: bool,
}

/// Time between the first and the newest proof of health.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    since_us: u64,
    last_us: u64,
}

/// The phone refused attempts because it is locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Refusals {
    count: u8,
    /// `None` while control waits for a reported unlock.
    since_us: Option<u64>,
}

/// The pace of a locked phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pace {
    until_us: u64,
    /// When the call began that the phone refused.
    called_us: u64,
}

/// The budget and the schedule of one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retry {
    seed: u64,
    cycles: u8,
    /// Automatic starts of the session. It also numbers the random factors.
    starts: Counter,
    charged: u8,
    cycle: u8,
    cooldown_until_us: Option<u64>,
    /// The last automatic starts, the oldest one first.
    window: [Option<u64>; WINDOW_STARTS],
    /// The newest start is an automatic one, and nobody has said yet when its call began.
    awaits_call: bool,
    trial: Option<Trial>,
    request: Option<Request>,
    span: Option<Span>,
    lock: Option<Refusals>,
    pace: Option<Pace>,
    /// `u64::MAX` for a wait that is longer than the limit.
    hint_until_us: Option<u64>,
}

/// What the schedule of one side looks like, for the user interface and the diagnostics.
/// It is a copy, and nothing can be changed with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryStatus {
    /// Attempts of this cycle that were used up.
    pub used_attempts: u8,
    /// The cycle, beginning with 1.
    pub cycle: u8,
    /// Automatic starts since the session began. One that was decided counts at once, and no
    /// more if the backend was not called for it in time (ADR-0024, rule 5).
    pub automatic_starts: u64,
    /// An attempt was started, and nobody knows yet whether it works.
    pub is_trying: bool,
    /// The earliest time of the next automatic start. `None` if none is planned. Something
    /// else can still hold it back, such as a release that has not returned.
    pub next_start_us: Option<u64>,
    /// Attempts in a row that the locked phone refused.
    pub refusals: u8,
}

/// The finalizer of `SplitMix64`: every bit of the input changes about half of the output. It
/// needs to spread the delays, and nothing depends on it being hard to guess.
const fn mix(value: u64) -> u64 {
    let value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

/// The delay before the start with this number, in microseconds: `base * factor / 1000`,
/// rounded down. Integers only, so it is the same everywhere.
const fn delay_us(seed: u64, start: u64, base_us: u64) -> u64 {
    let factor = LEAST_FACTOR + mix(seed ^ mix(start)) % FACTORS;
    base_us * factor / 1_000
}

impl Retry {
    pub const fn of_stream(seed: u64) -> Self {
        Self::new(mix(seed ^ STREAM_SALT), 1)
    }

    pub const fn of_control(seed: u64) -> Self {
        Self::new(mix(seed ^ CONTROL_SALT), CONTROL_CYCLES)
    }

    const fn new(seed: u64, cycles: u8) -> Self {
        Self {
            seed,
            cycles,
            starts: Counter::new(),
            charged: 0,
            cycle: 0,
            cooldown_until_us: None,
            window: [None; WINDOW_STARTS],
            awaits_call: false,
            trial: None,
            request: None,
            span: None,
            lock: None,
            pace: None,
            hint_until_us: None,
        }
    }

    /// The user begins again, or there is another target: a fresh budget and an empty window.
    /// The number of starts goes on, so no random factor comes twice.
    pub fn renew(&mut self) {
        let starts = self.starts;
        *self = Self {
            starts,
            ..Self::new(self.seed, self.cycles)
        };
    }

    /// Nothing more starts by itself, and what runs is not counted any more.
    pub fn cancel(&mut self) {
        self.trial = None;
        self.request = None;
        self.span = None;
        self.pace = None;
        self.hint_until_us = None;
    }

    // --- Requests -----------------------------------------------------------

    pub const fn request(&self) -> Option<&Request> {
        self.request.as_ref()
    }

    /// The request of an automatic attempt.
    pub fn automatic(&self) -> Option<&Request> {
        self.request.as_ref().filter(|request| !request.by_user)
    }

    /// The user asked for an attempt that has not started.
    pub fn is_users(&self) -> bool {
        self.request.is_some_and(|request| request.by_user)
    }

    /// Whether the budget has another automatic attempt, in this cycle or in the next one.
    pub const fn has_next(&self) -> bool {
        self.charged < ATTEMPTS || self.cycle + 1 < self.cycles
    }

    /// Whether another automatic attempt is allowed at all. After the last one of a cycle, the
    /// next cycle begins with its cooldown, which counts from the failure.
    #[must_use]
    pub fn may_go_on(&mut self, failed_us: u64, now_us: u64) -> bool {
        if self.is_over(now_us) || !self.has_next() {
            return false;
        }
        if self.charged >= ATTEMPTS {
            self.cycle += 1;
            self.charged = 0;
            self.cooldown_until_us = Some(failed_us.saturating_add(COOLDOWN_US));
        }
        true
    }

    /// Plans the next automatic attempt. The caller asked [`may_go_on`](Self::may_go_on), and no
    /// request waits. If the transport reported the failure, the first attempt has no delay
    /// (ADR-0014).
    pub fn plan(&mut self, attempt_id: u64, failed_us: u64, now_us: u64, is_reported: bool) {
        let base_us = if is_reported && self.charged == 0 {
            0
        } else {
            BASE_US[usize::from(self.charged.min(ATTEMPTS - 1))]
        };
        let start = self.starts.last().saturating_add(1);
        self.request = Some(Request {
            attempt_id,
            by_user: false,
            failed_us,
            requested_us: now_us,
            delay_us: delay_us(self.seed, start, base_us),
            #[cfg(feature = "test-fixtures")]
            is_forced: false,
        });
    }

    /// The transport reported its end while an attempt waits. If it is the first one, the rest
    /// of its delay is not needed (ADR-0014).
    pub fn close_reported(&mut self) {
        if let Some(request) = &mut self.request {
            if self.charged == 0 {
                request.delay_us = 0;
            }
        }
    }

    /// The user wants an attempt now, whatever the schedule says.
    pub fn plan_for_user(&mut self, attempt_id: u64, now_us: u64) {
        self.renew();
        self.request = Some(Request {
            attempt_id,
            by_user: true,
            failed_us: now_us,
            requested_us: now_us,
            delay_us: 0,
            #[cfg(feature = "test-fixtures")]
            is_forced: false,
        });
    }

    /// The failure is over before the attempt has started.
    pub fn withdraw(&mut self) {
        self.request = None;
    }

    #[cfg(feature = "test-fixtures")]
    pub fn force(&mut self) {
        if let Some(request) = &mut self.request {
            request.is_forced = true;
        }
    }

    /// The earliest time at which the waiting attempt may start: the latest of all limits.
    pub fn earliest_us(&self) -> Option<u64> {
        let request = self.request?;
        #[cfg(feature = "test-fixtures")]
        if request.is_forced {
            return Some(request.requested_us);
        }
        if request.by_user {
            return Some(request.requested_us);
        }
        let backoff_us = request.failed_us.saturating_add(request.delay_us);
        // With room in the window, its oldest place is empty.
        let window_us = self.window[0].map(|at_us| at_us.saturating_add(WINDOW_US));
        let limits = [
            Some(backoff_us),
            window_us,
            self.cooldown_until_us,
            self.pace.map(|pace| pace.until_us),
            self.hint_until_us,
        ];
        let latest = limits.into_iter().flatten().max();
        Some(latest.unwrap_or(0).max(request.requested_us))
    }

    pub fn is_due(&self, now_us: u64) -> bool {
        self.earliest_us().is_some_and(|at_us| at_us <= now_us)
    }

    /// Every time at which the waiting attempt starts or is given up.
    pub fn deadlines(&self) -> impl Iterator<Item = u64> {
        let waits = self.automatic().is_some();
        let start = self.earliest_us().filter(|_| waits);
        let pause = self.lock.and_then(|lock| lock.since_us);
        let pause = pause.filter(|_| waits);
        let pause = pause.map(|since_us| since_us.saturating_add(LOCK_LIMIT_US));
        start.into_iter().chain(pause)
    }

    /// The waiting attempt will not start by itself in a time that anybody could wait for.
    pub fn is_hopeless(&self, now_us: u64) -> bool {
        let Some(request) = self.automatic() else {
            return false;
        };
        let limit_us = request.failed_us.saturating_add(HINT_LIMIT_US);
        self.is_over(now_us)
            || self
                .hint_until_us
                .is_some_and(|until_us| until_us > limit_us)
            || self.earliest_us() == Some(u64::MAX)
    }

    /// The lock has lasted too long, or the backend wants a longer wait than anybody accepts.
    pub fn is_over(&self, now_us: u64) -> bool {
        let is_locked_out = self.lock.is_some_and(|lock| {
            let limit_us = lock
                .since_us
                .map(|since_us| since_us.saturating_add(LOCK_LIMIT_US));
            lock.count >= MAX_REFUSALS || limit_us.is_some_and(|limit_us| now_us >= limit_us)
        });
        is_locked_out || self.hint_until_us == Some(u64::MAX)
    }

    // --- Attempts -----------------------------------------------------------

    /// The waiting attempt starts. `false` if the last number is used up.
    #[must_use]
    pub fn start(&mut self, now_us: u64) -> bool {
        let is_automatic = self.automatic().is_some();
        self.begin(now_us, is_automatic);
        if !is_automatic {
            return true;
        }
        self.window.rotate_left(1);
        self.window[WINDOW_STARTS - 1] = Some(now_us);
        self.starts.advance().is_some()
    }

    /// The first connection to a target. Nothing failed before.
    pub fn begin_first(&mut self, now_us: u64) {
        self.begin(now_us, false);
    }

    fn begin(&mut self, now_us: u64, is_automatic: bool) {
        self.request = None;
        self.cooldown_until_us = None;
        self.pace = None;
        self.hint_until_us = None;
        self.span = None;
        self.awaits_call = is_automatic;
        self.trial = Some(Trial {
            began_us: now_us,
            is_automatic,
        });
    }

    /// The last start was performed at this time: the backend or the application was called. That
    /// can be after [`start`](Self::start): the actor may have to close a link first, and it may
    /// not be polled at once. The window and the pace of a lock are about the calls, so both count
    /// from here (CR-52).
    ///
    /// It moves the one entry of an automatic start, once, whatever has become of the attempt
    /// since. No other entry ever moves.
    pub fn called(&mut self, at_us: u64) {
        if let Some(trial) = &mut self.trial {
            trial.began_us = trial.began_us.max(at_us);
        }
        if std::mem::take(&mut self.awaits_call) {
            let last = &mut self.window[WINDOW_STARTS - 1];
            *last = (*last).max(Some(at_us));
        }
    }

    /// Whether the last start can still be performed at this time. The five minutes of a locked
    /// phone end every automatic start, also one that was decided before and has not reached the
    /// backend (ADR-0024, rule 5). The user is never too late.
    pub fn may_call(&self, now_us: u64) -> bool {
        !(self.awaits_call && self.is_over(now_us))
    }

    /// Nobody will perform the last start, so it was none. It costs no attempt. If it was an
    /// automatic one, its number and its place in the window are free again. The entry that had to
    /// leave the window for it was 60 s old then, so nothing needs it any more.
    pub fn take_back(&mut self) {
        self.trial = None;
        if !std::mem::take(&mut self.awaits_call) {
            return;
        }
        self.window[WINDOW_STARTS - 1] = None;
        self.window.rotate_right(1);
        let before = self.starts.last().saturating_sub(1);
        self.starts = Counter::new();
        let _ = self.starts.advance_by(before);
    }

    /// Something else starts that is no automatic attempt. What [`called`](Self::called) reports
    /// from now on is about that.
    pub fn starts_other(&mut self) {
        self.awaits_call = false;
    }

    /// When the attempt that runs has started.
    pub fn trial_began_us(&self) -> Option<u64> {
        self.trial.map(|trial| trial.began_us)
    }

    /// The attempt has its result: it works, or it failed. It is taken out here, so nothing
    /// can charge it twice.
    pub fn charge(&mut self) {
        if self.trial.take().is_some_and(|trial| trial.is_automatic) {
            self.charged = self.charged.saturating_add(1).min(ATTEMPTS);
        }
    }

    // --- Locked phone -------------------------------------------------------

    /// The locked phone refused the attempt that runs, in a call that began at `called_us`. That
    /// costs none of the budget. If an unlock may be the newer news, the next start does not have
    /// to wait for the pace.
    pub fn refused(&mut self, now_us: u64, called_us: u64, saw_unlock: bool) {
        let Some(trial) = self.trial.take() else {
            return;
        };
        let lock = self.lock.get_or_insert(Refusals {
            count: 0,
            since_us: None,
        });
        lock.count = lock.count.saturating_add(1).min(MAX_REFUSALS);
        lock.since_us.get_or_insert(now_us);
        if !saw_unlock {
            self.pace_from(trial.began_us, called_us);
        }
    }

    pub fn pace_from(&mut self, at_us: u64, called_us: u64) {
        self.pace = Some(Pace {
            until_us: at_us.saturating_add(LOCK_PACE_US),
            called_us,
        });
    }

    /// The phone was unlocked at this time. If that was after the start of the refused call,
    /// nobody knows which was first, and the next start does not wait for the pace.
    pub fn unlocked(&mut self, at_us: u64) {
        self.pace.take_if(|pace| at_us >= pace.called_us);
    }

    /// Something newer has settled the refusal or the failure that the pace belonged to.
    pub fn end_pace(&mut self) {
        self.pace = None;
    }

    /// Control waits for a reported unlock. That wait has no limit.
    pub fn stop_lock_clock(&mut self) {
        if let Some(lock) = &mut self.lock {
            lock.since_us = None;
        }
    }

    /// That wait is over. The limit begins again.
    pub fn restart_lock_clock(&mut self, now_us: u64) {
        if let Some(lock) = &mut self.lock {
            lock.since_us.get_or_insert(now_us);
        }
    }

    /// The phone is proven not to be locked.
    pub fn forget_refusals(&mut self) {
        self.lock = None;
    }

    // --- Hints --------------------------------------------------------------

    /// A backend says that nothing earlier makes sense. It can only make the wait longer.
    pub fn hint(&mut self, now_us: u64, retry_after_ms: Option<u64>) {
        let until_us = match retry_after_ms {
            None | Some(0) => return,
            Some(ms) if ms > HINT_LIMIT_MS => u64::MAX,
            Some(ms) => now_us.saturating_add(ms * 1_000),
        };
        self.hint_until_us = self.hint_until_us.max(Some(until_us));
    }

    // --- Health -------------------------------------------------------------

    /// The side was healthy at this time. Returns whether it has been for long enough. Only
    /// proofs count, and time alone never does.
    pub fn proven(&mut self, at_us: u64, longest_gap_us: Option<u64>) -> bool {
        let span = self.span.get_or_insert(Span {
            since_us: at_us,
            last_us: at_us,
        });
        let gap_us = at_us.saturating_sub(span.last_us);
        if longest_gap_us.is_some_and(|longest_us| gap_us > longest_us) {
            span.since_us = at_us;
        }
        span.last_us = span.last_us.max(at_us);
        self.is_healthy()
    }

    /// The proofs reach over 30 s.
    pub fn is_healthy(&self) -> bool {
        self.span
            .is_some_and(|span| span.last_us.saturating_sub(span.since_us) >= HEALTHY_US)
    }

    pub const fn has_span(&self) -> bool {
        self.span.is_some()
    }

    pub fn end_span(&mut self) {
        self.span = None;
    }

    /// The side was healthy for long enough. The window stays.
    pub fn renew_budget(&mut self) {
        self.charged = 0;
        self.cycle = 0;
        self.cooldown_until_us = None;
    }

    // --- Views --------------------------------------------------------------

    pub const fn starts(&self) -> u64 {
        self.starts.last()
    }

    pub fn status(&self) -> RetryStatus {
        RetryStatus {
            used_attempts: self.charged,
            cycle: self.cycle + 1,
            automatic_starts: self.starts.last(),
            is_trying: self.trial.is_some(),
            next_start_us: self.earliest_us().filter(|_| self.automatic().is_some()),
            refusals: self.lock.map_or(0, |lock| lock.count),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;

    /// One automatic attempt that fails at once. Returns the start.
    fn fail_one(retry: &mut Retry, failed_us: u64) -> Option<u64> {
        if !retry.may_go_on(failed_us, failed_us) {
            return None;
        }
        retry.plan(1, failed_us, failed_us, false);
        let at_us = retry.earliest_us().expect("a request");
        assert!(!retry.is_due(at_us - 1) && retry.is_due(at_us));
        assert!(retry.start(at_us));
        assert!(retry.request().is_none());
        retry.charge();
        retry.charge(); // The second report about the same attempt.
        Some(at_us)
    }

    fn delays(seed: u64) -> [u64; 5] {
        let mut start = 0;
        BASE_US.map(|base_us| {
            start += 1;
            delay_us(seed, start, base_us)
        })
    }

    /// Calculated by a separate program in another language from the formula in the design.
    #[test]
    fn the_delays_match_the_published_vectors() {
        for (seed, stream, control) in [
            (
                0,
                [541_500, 1_186_000, 1_600_000, 4_668_000, 9_392_000],
                [514_000, 1_183_000, 2_218_000, 3_756_000, 7_464_000],
            ),
            (
                0x4D42_0B35,
                [413_000, 899_000, 2_172_000, 3_700_000, 6_880_000],
                [515_500, 889_000, 2_040_000, 4_016_000, 7_384_000],
            ),
            (
                u64::MAX,
                [414_500, 1_036_000, 2_392_000, 3_784_000, 6_632_000],
                [402_500, 904_000, 1_762_000, 4_700_000, 8_328_000],
            ),
        ] {
            assert_eq!(delays(Retry::of_stream(seed).seed), stream, "{seed:#x}");
            assert_eq!(delays(Retry::of_control(seed).seed), control, "{seed:#x}");
        }
    }

    #[test]
    fn every_factor_occurs_and_none_is_outside_its_limits() {
        let mut counts = [0_u32; FACTORS as usize];
        for start in 0..100_000 {
            let factor = delay_us(0x4D42_0B35, start, 1_000);
            counts[usize::try_from(factor - LEAST_FACTOR).expect("small")] += 1;
        }
        // About 249 each.
        assert!(counts.iter().all(|count| (150..350).contains(count)));
        assert_eq!(delay_us(1, 1, 0), 0, "no delay stays none");
    }

    #[test]
    fn five_failures_use_up_a_cycle_and_control_has_two() {
        let mut stream = Retry::of_stream(3);
        let mut at_us = 100 * S;
        for _ in 0..5 {
            at_us = fail_one(&mut stream, at_us).expect("a start");
        }
        assert_eq!(fail_one(&mut stream, at_us), None);
        assert_eq!(stream.starts(), 5);

        let mut control = Retry::of_control(3);
        let mut starts = Vec::new();
        let mut at_us = 100 * S;
        while let Some(start) = fail_one(&mut control, at_us) {
            starts.push(start);
            at_us = start;
        }
        assert_eq!(starts.len(), 10);
        assert!(starts[5] >= starts[4] + COOLDOWN_US);
        assert_eq!(control.status().cycle, 2);
        assert_eq!(control.status().used_attempts, 5);
    }

    /// The window holds the starts of the last 60 s without the one exactly 60 s ago.
    #[test]
    fn the_sixth_start_waits_until_the_first_one_is_60_s_old() {
        let mut retry = Retry::of_control(3);
        for second in 0..5 {
            retry.renew_budget();
            assert!(retry.may_go_on(second * S, second * S));
            retry.plan(1, second * S, second * S, true);
            assert_eq!(retry.earliest_us(), Some(second * S), "at once");
            assert!(retry.start(second * S));
            retry.charge();
        }
        retry.renew_budget();
        retry.plan(1, 5 * S, 5 * S, true);
        assert_eq!(retry.earliest_us(), Some(WINDOW_US));
        assert!(!retry.is_due(WINDOW_US - 1) && retry.is_due(WINDOW_US));
        assert!(retry.start(WINDOW_US));
        // The next one waits for the second one.
        retry.charge();
        retry.renew_budget();
        retry.plan(1, WINDOW_US, WINDOW_US, true);
        assert_eq!(retry.earliest_us(), Some(WINDOW_US + S));
        // The user waits for nobody, and begins with an empty window.
        retry.plan_for_user(2, WINDOW_US);
        assert!(retry.is_users() && retry.is_due(WINDOW_US));
        assert!(retry.start(WINDOW_US));
        assert_eq!(retry.window, [None; WINDOW_STARTS]);
        assert_eq!(retry.starts(), 6, "the user's attempt is not automatic");
    }

    #[test]
    fn an_attempt_of_the_user_costs_nothing() {
        let mut retry = Retry::of_control(3);
        retry.begin_first(S);
        retry.charge();
        retry.plan_for_user(1, 2 * S);
        assert!(retry.start(2 * S));
        retry.charge();
        assert_eq!((retry.charged, retry.starts()), (0, 0));
    }

    #[test]
    fn a_hint_only_makes_the_wait_longer() {
        for (hint, expected) in [
            (None, Some(2 * S)),
            (Some(0), Some(2 * S)),
            (Some(1_000), Some(2 * S)),
            (Some(1_001), Some(2 * S + 1_000)),
            (Some(120_000), Some(121 * S)),
            (Some(300_000), Some(301 * S)),
        ] {
            let mut retry = Retry::of_control(3);
            retry.charged = 1;
            retry.plan(1, S, S, false);
            if let Some(request) = &mut retry.request {
                request.delay_us = S;
            }
            retry.hint(S, hint);
            assert_eq!(retry.earliest_us(), expected, "{hint:?}");
            assert!(!retry.is_hopeless(S), "{hint:?}");
        }
        for hint in [300_001, u64::MAX / 1_000, u64::MAX] {
            let mut retry = Retry::of_control(3);
            retry.plan(1, S, S, false);
            retry.hint(S, Some(hint));
            assert!(retry.is_hopeless(S), "{hint}");
            retry.hint(S, Some(1));
            assert!(retry.is_hopeless(S), "a shorter one changes nothing");
            retry.plan_for_user(2, S);
            assert!(
                retry.is_due(S) && !retry.is_hopeless(S),
                "but the user does"
            );
        }
    }

    /// The limit counts from the first failure of the wait, so hints that keep coming end it.
    #[test]
    fn repeated_hints_do_not_wait_for_ever() {
        let mut retry = Retry::of_control(3);
        retry.plan(1, 0, 0, false);
        for second in 0..=200 {
            retry.hint(second * S, Some(100_000));
            assert!(!retry.is_hopeless(second * S), "{second}");
            assert_eq!(retry.earliest_us(), Some((second + 100) * S));
        }
        retry.hint(200 * S + 1, Some(100_000));
        assert!(retry.is_hopeless(200 * S + 1));
    }

    #[test]
    fn a_locked_phone_costs_a_start_but_no_attempt() {
        let mut retry = Retry::of_control(3);
        let mut at_us = 0;
        retry.begin_first(0);
        for count in 1..MAX_REFUSALS {
            retry.refused(at_us + 100, at_us, false);
            retry.refused(at_us + 200, at_us, false); // The same attempt again.
            assert_eq!(retry.status().refusals, count);
            assert!(retry.may_go_on(at_us + 200, at_us + 200));
            retry.plan(1, at_us + 200, at_us + 200, false);
            at_us += LOCK_PACE_US;
            // The pace counts from start to start, and the limit from the first refusal.
            assert_eq!(retry.earliest_us(), Some(at_us));
            assert!(!retry.is_hopeless(at_us));
            assert!(retry.start(at_us));
        }
        assert_eq!((retry.charged, retry.starts()), (0, 10));
        retry.refused(at_us + 50, at_us, false);
        assert_eq!(retry.status().refusals, MAX_REFUSALS);
        assert!(!retry.may_go_on(at_us + 50, at_us + 50), "the eleventh");
    }

    #[test]
    fn the_lock_ends_the_wait_after_five_minutes_or_eleven_refusals() {
        let mut retry = Retry::of_control(3);
        retry.begin_first(0);
        retry.refused(7, 0, false);
        assert!(!retry.is_over(LOCK_LIMIT_US + 6));
        assert!(retry.is_over(LOCK_LIMIT_US + 7));
        retry.stop_lock_clock();
        assert!(
            !retry.is_over(u64::MAX - 1),
            "a reported unlock may take long"
        );
        retry.restart_lock_clock(LOCK_LIMIT_US);
        assert!(retry.is_over(2 * LOCK_LIMIT_US));

        // With an unlock in between there is no pace, so the count decides.
        let mut retry = Retry::of_control(3);
        for count in 1..=MAX_REFUSALS {
            assert!(!retry.is_over(S), "{count}");
            retry.begin_first(S);
            retry.refused(S, S, true);
        }
        assert!(retry.is_over(S));
        retry.forget_refusals();
        assert!(!retry.is_over(S));
    }

    /// CR-54. A start that was decided in time can still be too late for its call. The limit is
    /// exact, and the user has none.
    #[test]
    fn the_five_minutes_also_end_a_start_that_was_decided_in_time() {
        let mut retry = Retry::of_control(3);
        retry.begin_first(0);
        retry.refused(7, 0, false);
        let end_us = LOCK_LIMIT_US + 7;
        assert!(retry.may_call(end_us), "the first connection is the user's");
        retry.plan(1, 7, 7, false);
        assert!(retry.start(end_us - 1));
        assert!(retry.may_call(end_us - 1));
        assert!(!retry.may_call(end_us) && !retry.may_call(u64::MAX));
        // The call was made, so nobody asks any more.
        retry.called(end_us - 1);
        assert!(retry.may_call(end_us));
        // The same for a start of the user, whatever the schedule says.
        retry.plan_for_user(2, end_us);
        assert!(retry.start(end_us));
        retry.lock = Some(Refusals {
            count: MAX_REFUSALS,
            since_us: Some(0),
        });
        assert!(retry.is_over(end_us) && retry.may_call(end_us));
    }

    /// CR-54. Whoever takes a start back has the schedule from before it, except for the plan.
    #[test]
    fn a_start_without_a_call_was_none() {
        for earlier in 0..8 {
            let mut retry = Retry::of_control(3);
            let mut at_us = 100 * S;
            for _ in 0..earlier {
                at_us = fail_one(&mut retry, at_us).expect("a start");
                retry.called(at_us);
            }
            assert!(retry.may_go_on(at_us, at_us));
            let mut before = retry;
            retry.plan(1, at_us, at_us, false);
            let due_us = retry.earliest_us().expect("a plan");
            assert!(retry.start(due_us));
            assert_eq!(retry.starts(), earlier + 1);
            retry.take_back();
            // What left the window for that start does not come back.
            for at_us in before.window.iter_mut().filter(|_| earlier >= 5).take(1) {
                assert!(at_us.is_some_and(|at_us| at_us + WINDOW_US <= due_us));
                *at_us = None;
            }
            before.cooldown_until_us = None;
            assert_eq!(retry, before, "{earlier}");
            // Again, and later reports, change nothing.
            retry.take_back();
            retry.called(due_us + S);
            retry.charge();
            assert_eq!(retry, before, "{earlier}");
        }
    }

    /// The start of a user has no place in the window and no number.
    #[test]
    fn a_start_of_the_user_without_a_call_takes_nothing_else_with_it() {
        let mut retry = Retry::of_control(3);
        let first = fail_one(&mut retry, S).expect("a start");
        let window = retry.window;
        retry.begin_first(first + S);
        retry.take_back();
        assert_eq!((retry.window, retry.starts()), (window, 1));
        assert!(!retry.status().is_trying);
    }

    #[test]
    fn a_span_needs_30_s_of_proofs_without_a_gap() {
        let proofs = |step_us: u64, until_us: u64| {
            let mut retry = Retry::of_control(3);
            let mut at_us = 0;
            while at_us <= until_us {
                let _ = retry.proven(at_us, Some(PROOF_GAP_US));
                at_us += step_us;
            }
            retry.is_healthy()
        };
        assert!(proofs(PROOF_GAP_US, HEALTHY_US));
        assert!(!proofs(PROOF_GAP_US, HEALTHY_US - 1));
        assert!(!proofs(PROOF_GAP_US + 1, 10 * HEALTHY_US));
        assert!(!proofs(1, 29), "time alone is no proof");
        let mut retry = Retry::of_control(3);
        assert!(!retry.proven(5, None));
        assert!(!retry.proven(5 + HEALTHY_US - 1, None));
        assert!(retry.proven(5 + HEALTHY_US, None));
        retry.end_span();
        assert!(!retry.is_healthy() && !retry.has_span());
    }

    #[test]
    fn a_reported_end_removes_only_the_first_delay() {
        let mut retry = Retry::of_stream(3);
        retry.plan(1, S, S, false);
        retry.close_reported();
        assert_eq!(retry.earliest_us(), Some(S));
        let mut retry = Retry::of_stream(3);
        retry.charged = 1;
        retry.plan(1, S, S, true);
        let before = retry.earliest_us();
        retry.close_reported();
        assert_eq!(retry.earliest_us(), before);
        assert!(before >= Some(S + 800_000));
    }

    #[test]
    fn the_end_of_the_clock_and_of_the_counter_stop_everything() {
        let mut retry = Retry::of_control(3);
        retry.plan(1, u64::MAX - 1, u64::MAX - 1, false);
        assert_eq!(retry.earliest_us(), Some(u64::MAX));
        assert!(retry.is_hopeless(u64::MAX - 1));

        let mut retry = Retry::of_control(3);
        let _ = retry.starts.advance_by(u64::MAX - 1);
        retry.plan(1, 0, 0, false);
        assert!(retry.start(S), "the last number");
        retry.plan(1, 0, 0, false);
        assert!(!retry.start(S), "none is left");
    }
}
