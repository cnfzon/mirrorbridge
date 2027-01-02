//! What is left of the past on a phone, and which way out of it is open (ADR-0004, point 5,
//! ADR-0012, ADR-0013 and ADR-0028).
//!
//! | | Meaning | Ends |
//! |---|---|---|
//! | [`Doubt`](crate::Doubt) | Nobody knows whether an operation still acts on a phone | Path A, B or C |
//! | [`Obligation`] | Something that was pressed may still be pressed | A release by its origin, or the user |
//!
//! Both belong to the process, and there is at most one of each: only an open gate can cause
//! one, and either of them keeps it closed. They have separate conditions and separate ends,
//! also if one question of the user is about both.
//!
//! Nothing here opens input. A way that worked to its end takes one entry away, and the gate
//! still asks every closing cause.

use std::fmt;

use mirrorbridge_contracts::{BackendKind, CommandIdentity, OperationIsolation};

use crate::control::Control;
use crate::event::DeviceHandle;
use crate::state::{Core, Session};

/// How long the original connection waits for the reported end before anything else begins
/// (ADR-0004, point 5, and ADR-0028). Counted from the moment when the result became unknown.
/// `[ASSUMPTION]`
pub const PATH_A_US: u64 = 2_000_000;

/// Where something comes from that was pressed or sent (ADR-0012, point 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Origin {
    pub backend: BackendKind,
    /// Hidden in `Debug`.
    pub device: Option<DeviceHandle>,
    /// The choice of a target. No other one in the process has this number.
    pub selection: u64,
}

impl Origin {
    /// The same choice of the user, or the same backend with the same identified device. The
    /// kind of the backend alone says nothing, and two phones that nobody has identified are
    /// never the same one.
    pub fn is_same(self, other: Self) -> bool {
        let is_same_device = self.device.is_some() && self.device == other.device;
        self.selection == other.selection || (self.backend == other.backend && is_same_device)
    }
}

/// Something that this process pressed may still be pressed (ADR-0012).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Obligation {
    pub origin: Origin,
    /// For the diagnostics and to name it in a question. It decides nothing.
    pub control_epoch: u64,
}

/// The connection on which something may still be pressed (ADR-0012). Only a release by the
/// same origin or the user ends that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseOwner {
    /// Category of the backend.
    pub backend: BackendKind,
    /// Its control epoch.
    pub control_epoch: u64,
}

/// How a doubt or a pending release ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// Path A: the backend reported the end of the operation on the original connection.
    ReportedEnd,
    /// Path B: a new connection to the same phone, which the old operation cannot reach.
    Isolation,
    /// Path C: the user confirmed it.
    User,
    /// Only for a pending release: the backend that pressed it releases it.
    Release,
}

/// Why neither the user nor the actor can end it now.
///
/// If several reasons hold, this is the one that has to go first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    /// No session runs.
    NoSession,
    /// The session only mirrors.
    NoControl,
    /// The first [`PATH_A_US`] belong to the original connection. Nothing else begins before,
    /// also if nothing more can come from it, see [`RecoveryStatus::hears_end`].
    WaitsForEnd,
    /// The backend never declared how long the operation can act, so nobody can say that it is
    /// over. This does not change any more (ADR-0013, condition 4).
    LimitUnknown,
    /// Control needs the user first: an authorization, another target or a retry.
    NeedsUser,
    /// There is no usable connection.
    NotConnected,
    /// The phone is locked, or nobody has shown yet that it is not.
    Locked,
    /// A release or a check of the connection has not ended.
    Checking,
    /// The backend that pressed it could not release it. It tries again later, on this connection or
    /// on its next one.
    ReleaseFailed,
    /// No iPhone sends a picture.
    NoPicture,
    /// The user has not confirmed that the phone in the picture is the controlled one, for this
    /// connection and this picture. An older confirmation can be enough for the gate, but not
    /// for a question about the past.
    TargetUnconfirmed,
    /// The operation could still act, by the limit that its backend declared.
    TooEarly,
}

/// The way out of a doubt or of a pending release at this moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// It goes on by itself, and nobody has to do anything.
    InProgress(Path),
    /// The user is asked, see [`RecoveryStatus::question`].
    Offered,
    /// Input stays closed for now.
    Unavailable(Obstacle),
}

/// What the window can show about the past. See [`State::recovery`](crate::State::recovery).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryStatus {
    /// `None` without a doubt.
    pub doubt: Option<Way>,
    /// `None` if no release is pending from before. The current connection can still have to
    /// clean up for itself.
    pub release: Option<Way>,
    /// The end of the operation in doubt can still be reported and help, and only on this
    /// connection. Whoever retries or chooses another target gives that up.
    ///
    /// It is a chance and no promise. The backend may never report it, or another report may
    /// have taken its place before anybody read it (ADR-0004, point 7).
    pub hears_end: bool,
    /// The end was reported on this connection, and the release that has to follow has not worked.
    /// It runs, it waits for its next attempt, or its attempts are used up, see
    /// [`doubt`](Self::doubt). Like `hears_end`, this is lost with the connection, and the two are
    /// never true together.
    pub awaits_release_after_end: bool,
    /// What the user is asked now.
    pub question: Option<RecoveryQuestion>,
}

/// The operation that a question is about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AskedOperation {
    /// The command, with its own session and connection.
    pub command: CommandIdentity,
    /// Category of the backend that ran it.
    pub backend: BackendKind,
}

/// Leaves out the session.
impl fmt::Debug for AskedOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AskedOperation")
            .field("control_epoch", &self.command.control_epoch)
            .field("sequence", &self.command.sequence)
            .field("backend", &self.backend)
            .finish_non_exhaustive()
    }
}

/// The pending release that a question is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskedRelease {
    /// The connection that pressed it.
    pub owner: ReleaseOwner,
    /// The choice of its target.
    pub selection: u64,
}

/// Everything that a question depends on. If any of it changes, nobody may answer it any more.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    pub session_id: u128,
    pub stream_epoch: u64,
    pub control_epoch: u64,
    pub operation: Option<AskedOperation>,
    pub release: Option<AskedRelease>,
}

/// The state asks the user whether an operation from before is over (ADR-0013).
///
/// It comes only from the state, with [`Effect::AskRecovery`](crate::Effect::AskRecovery). The
/// window has to show each part that is present with its two [`Statements`], and with ways to go
/// on without input and to end the session. **It never answers by itself:** no box is ticked in
/// advance, no time runs out, and a closed window is no answer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RecoveryQuestion {
    pub(crate) request_id: u64,
    pub(crate) asked: Asked,
}

impl RecoveryQuestion {
    /// No other question of the process has this number.
    #[must_use]
    pub const fn request_id(&self) -> u64 {
        self.request_id
    }

    /// The operation whose result is unknown, if the question is about one.
    #[must_use]
    pub const fn operation(&self) -> Option<AskedOperation> {
        self.asked.operation
    }

    /// The release that is still pending, if the question is about one.
    #[must_use]
    pub const fn release(&self) -> Option<AskedRelease> {
        self.asked.release
    }

    /// Any question, for the tests of what the state accepts.
    #[cfg(feature = "test-fixtures")]
    #[must_use]
    pub const fn for_test(
        request_id: u64,
        session_id: u128,
        (stream_epoch, control_epoch): (u64, u64),
        operation: Option<AskedOperation>,
        release: Option<AskedRelease>,
    ) -> Self {
        Self {
            request_id,
            asked: Asked {
                session_id,
                stream_epoch,
                control_epoch,
                operation,
                release,
            },
        }
    }
}

/// Leaves out the session.
impl fmt::Debug for RecoveryQuestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoveryQuestion")
            .field("request_id", &self.request_id)
            .field("stream_epoch", &self.asked.stream_epoch)
            .field("control_epoch", &self.asked.control_epoch)
            .field("operation", &self.asked.operation)
            .field("release", &self.asked.release)
            .finish_non_exhaustive()
    }
}

/// What the user says about one part of a question. Only both together count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Statements {
    /// "This is the affected phone."
    pub is_affected_phone: bool,
    /// "The earlier operation has stopped, and no key or touch is still held."
    pub has_stopped: bool,
}

impl Statements {
    const fn are_complete(self) -> bool {
        self.is_affected_phone && self.has_stopped
    }
}

/// The answer of the user to one question. It counts once, and only while the state still asks
/// this question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryConfirmation {
    question: RecoveryQuestion,
    operation: Statements,
    release: Statements,
}

impl RecoveryConfirmation {
    /// The answer to a question that the user saw. A part that the question does not have, or
    /// without both statements, confirms nothing.
    #[must_use]
    pub const fn new(
        question: RecoveryQuestion,
        operation: Statements,
        release: Statements,
    ) -> Self {
        Self {
            question,
            operation,
            release,
        }
    }

    /// The question that the user saw.
    #[must_use]
    pub const fn question(&self) -> &RecoveryQuestion {
        &self.question
    }

    /// What the user said about the operation and about the release.
    #[must_use]
    pub const fn statements(&self) -> (Statements, Statements) {
        (self.operation, self.release)
    }

    pub(crate) const fn session_id(&self) -> u128 {
        self.question.asked.session_id
    }

    /// It answers this question and no other.
    pub(crate) fn answers(&self, question: Option<&RecoveryQuestion>) -> bool {
        question == Some(&self.question)
    }

    /// Which parts are confirmed: the operation and the release.
    pub(crate) const fn parts(&self) -> (bool, bool) {
        let asked = &self.question.asked;
        (
            asked.operation.is_some() && self.operation.are_complete(),
            asked.release.is_some() && self.release.are_complete(),
        )
    }
}

/// What the next good check of this connection ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Clearing {
    /// The doubt, on this path.
    pub doubt: Option<Path>,
    /// The obligation, because the user said so. A release by its origin needs no check.
    pub obligation: bool,
    /// When the release succeeded that began after the evidence. Only a check that begins then
    /// or later counts.
    pub released_us: Option<u64>,
}

/// The part of the session. It ends with its connection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Recovery {
    pub question: Option<RecoveryQuestion>,
    pub clearing: Option<Clearing>,
}

impl Recovery {
    /// The user has answered, the release has worked, and this check began after it.
    pub fn tests_the_answer(&self, began_us: u64) -> bool {
        self.clearing.is_some_and(|clearing| {
            let is_users = clearing.obligation || clearing.doubt == Some(Path::User);
            is_users && clearing.released_us.is_some_and(|at_us| began_us >= at_us)
        })
    }

    /// Only a good check is missing for path A: the end was reported on this connection, and the
    /// release after that has worked. Then this connection is worth more than any other one
    /// (ADR-0028 and ADR-0032).
    pub fn completes_path_a(&self) -> bool {
        self.clearing.is_some_and(|clearing| {
            clearing.doubt == Some(Path::ReportedEnd) && clearing.released_us.is_some()
        })
    }
}

/// The doubt began on the connection that exists now, so only this one can report its end.
pub(crate) fn is_original(core: &Core, s: &Session) -> bool {
    core.doubt.is_some_and(|doubt| {
        let command = doubt.command.identity;
        s.control.connected
            && (command.session_id, command.control_epoch) == (s.id, s.control.epoch)
    })
}

/// Path A can still begin. It needs a report, and then a check of the same connection.
pub(crate) fn hears_end(core: &Core, s: &Session) -> bool {
    let control = &s.control;
    core.doubt.is_some_and(|doubt| doubt.awaits_end())
        && is_original(core, s)
        && s.teardown.is_none()
        && control.reports_events
        && control.can_be_checked()
        && !core.exhausted
}

/// The end was reported on this connection, and the release after it has not worked yet. Nothing
/// else is missing for path A but a check after that release (ADR-0033).
pub(crate) fn awaits_release_after_end(core: &Core, s: &Session) -> bool {
    proof(core, s) == Some(Path::ReportedEnd) && !s.recovery.completes_path_a()
}

/// That release has failed, and its next attempt comes by itself: with the next good check, or with
/// the unlock. If the backend asked to wait for longer, the user can be faster.
fn repeats_soon(core: &Core, s: &Session) -> bool {
    awaits_release_after_end(core, s) && s.control.repeats.is_soon(core.now_us)
}

/// The operation in doubt cannot reach a new connection to this target (path B). Both ends need
/// the evidence: the connection on which the operation began and the one that exists now, if
/// there is one.
pub(crate) fn is_isolated(core: &Core, control: &Control) -> bool {
    let is_verified = |isolation| isolation == OperationIsolation::Verified;
    let origin = control.origin();
    core.doubt.is_some_and(|doubt| {
        is_verified(doubt.command.isolation)
            && origin.is_some_and(|origin| doubt.command.origin.is_same(origin))
            && (!control.connected || is_verified(control.isolation))
    })
}

/// This connection is the new one of path B.
pub(crate) fn is_rebuilt(core: &Core, s: &Session) -> bool {
    s.control.connected && !is_original(core, s) && is_isolated(core, &s.control)
}

/// What the backend shows about the doubt, so that a release of this connection and a check
/// after it end it: the end of the operation (path A), or that it cannot reach this connection
/// (path B).
pub(crate) fn proof(core: &Core, s: &Session) -> Option<Path> {
    let is_over = core.doubt.is_some_and(|doubt| doubt.end_reported());
    if s.teardown.is_some() || !s.control.can_be_checked() {
        None
    } else if is_over && is_original(core, s) {
        Some(Path::ReportedEnd)
    } else {
        is_rebuilt(core, s).then_some(Path::Isolation)
    }
}

/// Path B has to begin: the original connection had its time.
pub(crate) fn must_rebuild(core: &Core, s: &Session) -> bool {
    let waits = core
        .doubt
        .is_none_or(|doubt| core.now_us < doubt.waits_until_us());
    // A phone that is locked refuses the next connection, and that costs an attempt. The start
    // waits for the unlock then (RT-X-03). Without another attempt, the connection stays: it can
    // still report the end.
    let control = &s.control;
    let is_possible = !control.locked && !control.needs_user() && control.retry.has_next();
    let is_ending = s.recovery.clearing.is_some();
    is_original(core, s) && is_isolated(core, control) && !waits && !is_ending && is_possible
}

/// The user confirmed the target for the picture and the connection of now (ADR-0013,
/// condition 5).
///
/// Whoever answers a question speaks about the phone at the other end at this moment. A
/// confirmation from before a reconnect says nothing about that: the user has not looked since,
/// and the affected phone and the controlled one can be two.
pub(crate) fn is_target_confirmed_now(s: &Session) -> bool {
    s.control.target_confirmed == Some((s.stream.epoch, s.control.epoch))
}

/// What stands in the way of everything that needs the current connection and the user.
fn obstacle(core: &Core, s: &Session) -> Option<Obstacle> {
    let control = &s.control;
    if core.exhausted || control.needs_user() {
        Some(Obstacle::NeedsUser)
    } else if !control.connected || control.is_dying || control.is_leaving() {
        Some(Obstacle::NotConnected)
    } else if control.locked {
        Some(Obstacle::Locked)
    } else if s.cleanup.is_calling() || control.is_unproven() || s.recovery.clearing.is_some() {
        Some(Obstacle::Checking)
    } else if s.stream.liveness().is_none() {
        Some(Obstacle::NoPicture)
    } else if !is_target_confirmed_now(s) {
        Some(Obstacle::TargetUnconfirmed)
    } else {
        None
    }
}

/// The session, if it runs and controls something.
fn controlled(session: Option<&Session>) -> Result<(&Session, Origin), Way> {
    let session = session.filter(|session| session.teardown.is_none());
    let session = session.ok_or(Way::Unavailable(Obstacle::NoSession))?;
    let origin = session.control.origin();
    let origin = origin.ok_or(Way::Unavailable(Obstacle::NoControl))?;
    Ok((session, origin))
}

/// The way out of the doubt. `None` without one.
pub(crate) fn way_of_doubt(core: &Core, session: Option<&Session>) -> Option<Way> {
    let doubt = core.doubt.as_ref()?;
    let (s, _) = match controlled(session) {
        Ok(found) => found,
        Err(way) => return Some(way),
    };
    if let Some(path) = s.recovery.clearing.and_then(|clearing| clearing.doubt) {
        return Some(Way::InProgress(path));
    }
    let is_repeating = awaits_release_after_end(core, s) && s.cleanup.is_calling();
    if is_repeating || repeats_soon(core, s) {
        return Some(if s.control.locked && !is_repeating {
            Way::Unavailable(Obstacle::Locked)
        } else {
            Way::InProgress(Path::ReportedEnd)
        });
    }
    if is_original(core, s) && core.now_us < doubt.waits_until_us() {
        return Some(Way::Unavailable(Obstacle::WaitsForEnd));
    }
    let obstacle = obstacle(core, s);
    if is_isolated(core, &s.control) {
        // Every connection to come proves it, so nobody asks the user.
        let is_over = is_original(core, s) && !s.control.retry.has_next();
        return Some(match obstacle {
            Some(it @ (Obstacle::NeedsUser | Obstacle::Locked)) => Way::Unavailable(it),
            _ if is_over => Way::Unavailable(Obstacle::NeedsUser),
            _ => Way::InProgress(Path::Isolation),
        });
    }
    let Some(limit_us) = doubt.limit_us else {
        return Some(Way::Unavailable(Obstacle::LimitUnknown));
    };
    let is_early = core.now_us < limit_us;
    let obstacle = obstacle.or(is_early.then_some(Obstacle::TooEarly));
    Some(obstacle.map_or(Way::Offered, Way::Unavailable))
}

/// The way out of the obligation. `None` without one.
pub(crate) fn way_of_release(core: &Core, session: Option<&Session>) -> Option<Way> {
    let obligation = core.obligation.as_ref()?;
    let (s, origin) = match controlled(session) {
        Ok(found) => found,
        Err(way) => return Some(way),
    };
    if s.recovery
        .clearing
        .is_some_and(|clearing| clearing.obligation)
    {
        return Some(Way::InProgress(Path::User));
    }
    let obstacle = obstacle(core, s);
    if obligation.origin.is_same(origin) {
        // Its own backend releases it. That is better evidence than what anybody says.
        if s.cleanup.is_calling() || (repeats_soon(core, s) && !s.control.locked) {
            return Some(Way::InProgress(Path::Release));
        }
        // Nobody asks the user about it, so neither a picture nor a look at it would help.
        let helps =
            |it: &Obstacle| !matches!(it, Obstacle::NoPicture | Obstacle::TargetUnconfirmed);
        let obstacle = obstacle.filter(helps);
        return Some(Way::Unavailable(
            obstacle.unwrap_or(Obstacle::ReleaseFailed),
        ));
    }
    Some(obstacle.map_or(Way::Offered, Way::Unavailable))
}

/// What the user has to be asked at this moment.
pub(crate) fn wanted(core: &Core, s: &Session) -> Option<Asked> {
    let offers = |way| way == Some(Way::Offered);
    let operation = core.doubt.filter(|_| offers(way_of_doubt(core, Some(s))));
    let release = core.obligation;
    let release = release.filter(|_| offers(way_of_release(core, Some(s))));
    (operation.is_some() || release.is_some()).then(|| Asked {
        session_id: s.id,
        stream_epoch: s.stream.epoch,
        control_epoch: s.control.epoch,
        operation: operation.map(|doubt| AskedOperation {
            command: doubt.command.identity,
            backend: doubt.command.origin.backend,
        }),
        release: release.map(|obligation| AskedRelease {
            owner: obligation.owner(),
            selection: obligation.origin.selection,
        }),
    })
}

impl Obligation {
    pub const fn owner(&self) -> ReleaseOwner {
        ReleaseOwner {
            backend: self.origin.backend,
            control_epoch: self.control_epoch,
        }
    }
}

/// When a way opens or begins without an event.
pub(crate) fn deadlines(core: &Core, s: &Session) -> impl Iterator<Item = u64> {
    let doubt = core.doubt.filter(|_| s.teardown.is_none());
    let waits = doubt.filter(|_| is_original(core, s));
    let limit = doubt.filter(|_| s.control.connected);
    let waits_until_us = waits.map(|doubt| doubt.waits_until_us());
    waits_until_us
        .into_iter()
        .chain(limit.and_then(|doubt| doubt.limit_us))
}
