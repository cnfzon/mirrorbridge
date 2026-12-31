//! Random worlds for the heartbeat, and a judge outside of it.
//!
//! The judge reads only the looks of the rig: the calls, what the backend answered, what the
//! test did, and what the state showed. It has its own copy of every number, and it follows
//! the rules of ADR-0016, ADR-0017 and ADR-0018 without any code of the product.
#![allow(dead_code)] // Each test binary uses only a part.

use mirrorbridge_contracts::{
    ControlCommand, CoordinateMode, DeviceMetrics, ErrorKind, HealthReport, Rotation,
};
use mirrorbridge_control::mock::{Fault, MockScript};
use mirrorbridge_orchestrator::{Event, Subsystem, UiEvent, UserEvent};
use proptest::prelude::*;
use proptest::sample::select;
use proptest::strategy::Union;

use crate::rig::{Act, Change, Look, Mark, Method, Rig, View};
use crate::support::{
    button, capabilities, dpi, landscape, metrics, motion, other_target, scroll, tap, CENTER, MS,
};

const INTERVAL: u64 = 1_000 * MS;
const LIMIT: u64 = 1_500 * MS;
const PATIENCE: u64 = 1_000 * MS;
/// A gesture of 5 s with its reserve.
const LONGEST_COMMAND: u64 = 6_500 * MS;
const UNREAD_LIMIT: u64 = 1_000 * MS;
const RELEASE: u64 = 1_000 * MS;
const CONNECT: u64 = 5_000 * MS;
/// ADR-0006 and the design of the actor.
const MOST_TURNS: usize = 8;

/// What the metrics say from now on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metrics {
    Normal,
    Other,
    Senseless,
    Missing,
    Fail,
}

/// How the next report is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Locked,
    CannotTell,
    Unauthorized,
    Disconnected,
    TooOld,
    FromTheFuture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait(u64),
    Tap,
    Scroll,
    Move,
    /// Movements every 8 ms.
    Stream(u8),
    /// Taps every 40 ms.
    Taps(u8),
    Long(u32),
    /// The button goes down, moves, and goes up.
    Drag(u8),
    /// How long the health part and the metrics take, in milliseconds.
    Cost(u32, u32),
    HealthFails(Option<ErrorKind>),
    HealthHangs(bool),
    MetricsHang(bool),
    Metrics(Metrics),
    Say(Said),
    Lock,
    Unlock,
    Gap,
    Capabilities,
    Dpi,
    Geometry,
    Disconnect,
    Leave,
    Stop,
    Stall(u64),
    Late(u64),
    /// This long after the next check began, something else happens.
    During(u64, What),
    /// A gesture of 5 s begins, and this long afterwards something else happens.
    Cut(u64, What),
    /// The user and the world repair what they can.
    Recover,
}

/// What happens while a call runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Lock,
    Unlock,
    Gap,
    Capabilities,
    Dpi,
    Tap,
}

impl What {
    const fn step(self) -> Step {
        match self {
            Self::Lock => Step::Lock,
            Self::Unlock => Step::Unlock,
            Self::Gap => Step::Gap,
            Self::Capabilities => Step::Capabilities,
            Self::Dpi => Step::Dpi,
            Self::Tap => Step::Tap,
        }
    }
}

/// How often each kind of step comes.
#[derive(Debug, Clone, Copy)]
pub struct Focus {
    pub waits: u32,
    pub commands: u32,
    pub streams: u32,
    pub costs: u32,
    pub failures: u32,
    pub metrics: u32,
    pub reports: u32,
    pub news: u32,
    pub changes: u32,
    pub during: u32,
    pub cuts: u32,
    pub ends: u32,
    pub sleeps: u32,
    pub recover: u32,
}

impl Focus {
    pub const NONE: Self = Self {
        waits: 6,
        commands: 0,
        streams: 0,
        costs: 0,
        failures: 0,
        metrics: 0,
        reports: 0,
        news: 0,
        changes: 0,
        during: 0,
        cuts: 0,
        ends: 0,
        sleeps: 0,
        recover: 0,
    };
}

pub fn step(focus: Focus) -> impl Strategy<Value = Step> {
    let waits = [
        1,
        MS,
        20 * MS,
        100 * MS,
        300 * MS,
        999 * MS,
        1_000 * MS,
        1_001 * MS,
        1_500 * MS,
        3_000 * MS,
    ];
    let parts = || select(vec![0_u32, 0, 20, 200, 700, 1_000, 1_497, 1_498, 1_600]);
    let uncertain = select(vec![
        None,
        Some(ErrorKind::Transient),
        Some(ErrorKind::Transient),
        Some(ErrorKind::Timeout),
        Some(ErrorKind::Internal),
        Some(ErrorKind::Cancelled),
    ]);
    let commands = prop_oneof![
        3 => Just(Step::Tap),
        1 => Just(Step::Scroll),
        2 => Just(Step::Move),
        2 => select(vec![20_u32, 700, 5_000]).prop_map(Step::Long),
    ];
    let streams = prop_oneof![
        3 => (1..200_u8).prop_map(Step::Stream),
        2 => (1..50_u8).prop_map(Step::Taps),
        1 => (1..100_u8).prop_map(Step::Drag),
    ];
    let failures = prop_oneof![
        3 => uncertain.prop_map(Step::HealthFails),
        1 => any::<bool>().prop_map(Step::HealthHangs),
    ];
    let measured = prop_oneof![
        4 => select(vec![
            Metrics::Normal,
            Metrics::Normal,
            Metrics::Other,
            Metrics::Senseless,
            Metrics::Missing,
            Metrics::Fail,
        ])
        .prop_map(Step::Metrics),
        1 => any::<bool>().prop_map(Step::MetricsHang),
    ];
    let said = select(vec![
        Said::Locked,
        Said::Locked,
        Said::CannotTell,
        Said::Unauthorized,
        Said::Disconnected,
        Said::TooOld,
        Said::FromTheFuture,
    ]);
    let news = select(vec![
        Step::Lock,
        Step::Unlock,
        Step::Gap,
        Step::Capabilities,
    ]);
    let after = || select(vec![0, 1, MS, 10 * MS, 200 * MS, 700 * MS, 1_499 * MS]);
    let what = || {
        select(vec![
            What::Lock,
            What::Unlock,
            What::Gap,
            What::Capabilities,
            What::Dpi,
            What::Tap,
        ])
    };
    let during = (after(), what()).prop_map(|(time, what)| Step::During(time, what));
    let cuts = (after(), what()).prop_map(|(time, what)| Step::Cut(time, what));
    let changes = select(vec![Step::Dpi, Step::Geometry]);
    let ends = select(vec![Step::Disconnect, Step::Leave, Step::Stop]);
    let sleeps = prop_oneof![
        select(vec![5 * MS, 400 * MS, 1_600 * MS, 60_000 * MS]).prop_map(Step::Stall),
        select(vec![0, MS, 20 * MS, 100 * MS]).prop_map(Step::Late),
    ];
    let mut all = vec![
        (
            focus.waits,
            select(waits.to_vec()).prop_map(Step::Wait).boxed(),
        ),
        (focus.commands, commands.boxed()),
        (focus.streams, streams.boxed()),
        (
            focus.costs,
            (parts(), parts())
                .prop_map(|(health, metrics)| Step::Cost(health, metrics))
                .boxed(),
        ),
        (focus.failures, failures.boxed()),
        (focus.metrics, measured.boxed()),
        (focus.reports, said.prop_map(Step::Say).boxed()),
        (focus.news, news.boxed()),
        (focus.changes, changes.boxed()),
        (focus.during, during.boxed()),
        (focus.cuts, cuts.boxed()),
        (focus.ends, ends.boxed()),
        (focus.sleeps, sleeps.boxed()),
        (focus.recover, Just(Step::Recover).boxed()),
    ];
    all.retain(|(weight, _)| *weight > 0);
    Union::new_weighted(all)
}

pub const OTHER: DeviceMetrics = DeviceMetrics {
    width_pt: 400.0,
    height_pt: 866.0,
    scale: 3.0,
    rotation: Rotation::R0,
};

pub struct World {
    pub rig: Rig,
    pub mode: CoordinateMode,
    reports_events: bool,
    gesture: u64,
    is_large: bool,
    is_landscape: bool,
}

impl World {
    pub fn new(mode: CoordinateMode, reports_events: bool) -> Self {
        let mut rig = Rig::new(mode, |script| script.reports_events = reports_events);
        rig.stage().looks = Some(Vec::new());
        rig.is_strict = true;
        rig.open();
        Self {
            rig,
            mode,
            reports_events,
            gesture: 0,
            is_large: false,
            is_landscape: false,
        }
    }

    /// The next backend is like the first one.
    fn prepare_backend(&self) {
        let mut stage = self.rig.stage();
        if stage.scripts.is_empty() {
            stage.scripts.push_back(MockScript {
                capabilities: capabilities(self.mode),
                reports_events: self.reports_events,
                ..MockScript::default()
            });
        }
    }

    pub fn play(&mut self, steps: &[Step]) {
        for step in steps {
            self.apply(*step);
        }
        self.rig.run(20 * MS);
    }

    fn give(&mut self, gesture: Option<u64>, command: ControlCommand) {
        // A full queue is an answer too.
        let _ = self.rig.submit(gesture, command);
        self.rig.settle();
    }

    #[allow(clippy::too_many_lines)] // One line for most steps.
    pub fn apply(&mut self, step: Step) {
        self.prepare_backend();
        let is_live = self.rig.is_live();
        // Without events, nobody hears of it before the next call.
        let hears = is_live && self.reports_events;
        let act = |rig: &Rig, act| {
            let is_own = matches!(act, Act::Leave | Act::Stop);
            if hears || (is_live && is_own) {
                rig.act(act);
            }
        };
        match step {
            Step::Wait(time) => self.rig.run(time),
            Step::Tap => self.give(None, tap()),
            Step::Scroll => self.give(None, scroll(Some(CENTER))),
            Step::Move => self.give(None, motion()),
            Step::Stream(count) => {
                for _ in 0..count {
                    self.give(None, motion());
                    self.rig.run(8 * MS);
                }
            }
            Step::Taps(count) => {
                for _ in 0..count {
                    self.give(None, tap());
                    self.rig.run(40 * MS);
                }
            }
            Step::Long(duration_ms) => {
                self.gesture += 1;
                let at = CENTER;
                let command = ControlCommand::LongPress { at, duration_ms };
                self.give(Some(self.gesture), command);
            }
            Step::Drag(count) => {
                self.gesture += 1;
                let gesture = Some(self.gesture);
                self.rig.act(Act::Hold(true));
                self.give(gesture, button(true));
                for _ in 0..count {
                    self.rig.run(8 * MS);
                    self.give(gesture, motion());
                }
                self.rig.run(8 * MS);
                self.give(gesture, button(false));
                self.rig.act(Act::Hold(false));
            }
            Step::Cost(health, metrics) => {
                let mut stage = self.rig.stage();
                stage.health_us = u64::from(health) * MS;
                stage.metrics_us = u64::from(metrics) * MS;
            }
            Step::HealthFails(kind) => self.rig.stage().health_fails = kind,
            Step::HealthHangs(hangs) => self.rig.stage().stuck.health = hangs,
            Step::MetricsHang(hang) => self.rig.stage().stuck.metrics = hang,
            Step::Metrics(what) => self.set_metrics(what),
            Step::Say(what) => {
                let change: Change = match what {
                    Said::Locked => |_, report| report.device_locked = Some(true),
                    Said::CannotTell => |_, report| report.device_locked = None,
                    Said::Unauthorized => |_, report| report.authenticated = false,
                    Said::Disconnected => |_, report| report.connected = false,
                    // Every check of the mock takes at least 1 ms, so this is before it.
                    Said::TooOld => |_, report| report.observed_us = 1,
                    Said::FromTheFuture => |_, report| report.observed_us += 1,
                };
                self.rig.stage().reports.push_back(change);
            }
            Step::Lock => {
                act(&self.rig, Act::Lock);
                self.rig.fault(Fault::DeviceLocked);
            }
            Step::Unlock => {
                act(&self.rig, Act::Unlock);
                self.rig.fault(Fault::DeviceUnlocked);
            }
            Step::Gap => {
                act(&self.rig, Act::Unproven);
                self.rig.fault(Fault::EventsLost(1));
            }
            Step::Capabilities => {
                let news = if self.reports_events {
                    Act::Unproven
                } else {
                    Act::NewAbilities
                };
                if is_live {
                    self.rig.act(news);
                }
                let new = Box::new(capabilities(self.mode));
                self.rig.fault(Fault::CapabilitiesChanged(new));
            }
            Step::Dpi => {
                self.is_large = !self.is_large;
                let value = if self.is_large { 144 } else { 96 };
                self.rig.ui(UiEvent::DpiChanged(dpi(value)));
            }
            Step::Geometry => {
                self.is_landscape = !self.is_landscape;
                let now = self.is_landscape.then(landscape);
                let new = now.unwrap_or_else(crate::support::portrait);
                self.rig.fault(Fault::GeometryChanged(Some(new)));
            }
            Step::Disconnect => {
                act(&self.rig, Act::Gone);
                self.rig.fault(Fault::Disconnect);
            }
            Step::Leave => {
                act(&self.rig, Act::Leave);
                self.rig.user(UserEvent::SelectControl(other_target()));
            }
            Step::Stop => {
                act(&self.rig, Act::Stop);
                self.rig.user(UserEvent::Stop);
            }
            Step::Stall(time) => {
                self.rig.act(Act::Late(time));
                self.rig.stall(time);
            }
            Step::Late(late) => {
                self.rig.act(Act::Late(late));
                self.set_late(late);
            }
            Step::During(after, what) => {
                let before = self.rig.calls(Method::Health);
                for _ in 0..1_100 {
                    if self.rig.calls(Method::Health) > before {
                        break;
                    }
                    self.rig.run(MS);
                }
                self.rig.run(after);
                self.apply(what.step());
            }
            Step::Cut(after, what) => {
                self.apply(Step::Long(5_000));
                self.rig.run(20 * MS + after);
                self.apply(what.step());
            }
            Step::Recover => self.recover(),
        }
        self.rig.settle();
    }

    fn set_metrics(&mut self, what: Metrics) {
        let mut stage = self.rig.stage();
        stage.metrics_fail = None;
        stage.metrics_are = None;
        match what {
            Metrics::Normal => {}
            Metrics::Other => stage.metrics_are = Some(OTHER),
            Metrics::Senseless => stage.metrics_are = Some(metrics(-1.0, 800.0)),
            Metrics::Missing => stage.metrics_fail = Some(Ok(())),
            Metrics::Fail => stage.metrics_fail = Some(Err(ErrorKind::Transient)),
        }
    }

    fn set_late(&mut self, late: u64) {
        *self.rig.late_us.lock().expect("no panic") = late;
        // The timer that is already set belongs to the lateness before.
        self.rig.poll_once();
        self.rig.settle();
    }

    fn recover(&mut self) {
        {
            let mut stage = self.rig.stage();
            stage.stuck = crate::rig::Stuck::default();
            (stage.health_us, stage.metrics_us) = (0, 0);
            stage.health_fails = None;
            stage.reports.clear();
        }
        self.set_metrics(Metrics::Normal);
        self.set_late(0);
        self.rig.run(1_600 * MS); // Whatever still hangs ends.
        if self.is_landscape {
            self.apply(Step::Geometry);
        }
        if !self.rig.is_live() {
            return;
        }
        if self.reports_events {
            self.rig.act(Act::Unlock);
        }
        self.rig.fault(Fault::DeviceUnlocked);
        self.rig.fault(Fault::Reauthorized);
        self.rig.user(UserEvent::Reauthorized);
        self.rig.run(100 * MS);
        if let Some(attempt_id) = self.rig.state().needed_attempt(Subsystem::Control) {
            self.rig.send(Event::AttemptDue {
                session_id: self.rig.session,
                subsystem: Subsystem::Control,
                attempt_id,
            });
        }
        self.prepare_backend();
        for _ in 0..30 {
            self.rig.frame();
            self.rig.run(10 * MS);
        }
        if self.rig.state().control_epoch().is_some() {
            self.rig.confirm();
        }
        self.rig.run(20 * MS);
    }

    pub fn story(&self) -> String {
        let stage = self.rig.stage();
        let looks = stage.looks.as_deref().unwrap_or_default();
        let lines = looks.iter().map(|(at, look)| format!("{at}: {look:?}\n"));
        let lines: Vec<String> = lines.collect();
        lines[lines.len().saturating_sub(120)..].concat()
    }
}

/// How often something happened that a property is about.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tally {
    pub checks: u64,
    pub good: u64,
    pub failed: u64,
    pub third_failures: u64,
    pub interrupted: u64,
    /// Commands that ended well, and interruptions, after a failure.
    pub commands_after_failure: u64,
    pub interruptions_after_failure: u64,
    pub metrics_lost: u64,
    pub metrics_returned: u64,
    pub aimed: u64,
    pub locks_from_checks: u64,
    pub half_locks: u64,
    pub proofs: u64,
    pub failed_proofs: u64,
    pub useless: u64,
    pub untimely: u64,
    pub revisions: u64,
    pub overdue: u64,
    pub longest_wait_us: u64,
    pub releases_instead: u64,
    pub doubts: u64,
    pub good_in_doubt: u64,
    pub deep_polls: u64,
}

impl Tally {
    pub fn add(&mut self, other: &Self) {
        macro_rules! sum {
            ($($field:ident),*) => { $(self.$field += other.$field;)* };
        }
        sum!(
            checks,
            good,
            failed,
            third_failures,
            interrupted,
            commands_after_failure,
            interruptions_after_failure,
            metrics_lost,
            metrics_returned,
            aimed,
            locks_from_checks,
            half_locks,
            proofs,
            failed_proofs,
            useless,
            untimely,
            revisions,
            overdue,
            releases_instead,
            doubts,
            good_in_doubt,
            deep_polls
        );
        self.longest_wait_us = self.longest_wait_us.max(other.longest_wait_us);
    }
}

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(format!($($text)+));
        }
    };
}

/// One check that runs.
#[derive(Debug, Clone, Copy)]
struct Check {
    began: u64,
    /// Something was going to be proven.
    is_proof: bool,
    report: Option<HealthReport>,
    /// The health part ended well, and this is the time.
    healthy_at: Option<u64>,
    /// Something happened that makes its good news useless.
    is_useless: bool,
    /// The backend was asked for its abilities, and they are newer than the known ones.
    has_new_abilities: bool,
    /// The report is not from the time of the check.
    is_untimely: bool,
    saw_unlock: bool,
}

impl Check {
    /// The report was made for this check and within its limit, also if it is heard later
    /// (ADR-0021).
    fn is_in_time(&self, report: &HealthReport, at: u64) -> bool {
        (self.began..=at.min(self.began + LIMIT)).contains(&report.observed_us)
    }

    /// An unlock since then can be newer than a lock that the check has seen.
    fn unclear_since(&self) -> Option<u64> {
        (self.is_useless || self.saw_unlock).then_some(self.began)
    }
}

#[derive(Debug, Default)]
struct Judge {
    reports_events: bool,
    /// Nobody has seen the newest abilities yet.
    new_abilities: bool,
    mode: CoordinateMode2,
    tally: Tally,
    view: View,
    active: Option<Method>,
    check: Option<Check>,
    /// The last error of the call that returns now.
    erred: Option<ErrorKind>,
    failures: u8,
    /// The connection may end, and for a reason that is not the metrics.
    may_end: bool,
    is_connected: bool,
    /// The link has ended, and nothing can come over it any more.
    is_gone: bool,
    needs_proof: bool,
    /// The process slept for so long that an event could count as lost (ADR-0004, point 7).
    /// The judge does not see the events of the backend, so both kinds of check are right.
    vague_since: Option<u64>,
    /// Input may only open after a good health check that began at this time or later.
    proof_from: Option<u64>,
    last_good: Option<u64>,
    is_locked: bool,
    /// The backend still has to report the end of this lock.
    owes_unlock: bool,
    /// An unlock was reported since the last lock and the last change of the phone. The next one
    /// is only a repetition.
    knows_unlock: bool,
    /// Nobody knows whether the last lock or the last unlock was first.
    is_unclear: bool,
    unclear_at: Option<u64>,
    /// When the last good answer came, and the failures before it.
    before_good: Option<(u64, u8)>,
    unclear_good: Option<(u64, u8)>,
    unlocked_at: Option<u64>,
    is_unusable: bool,
    /// The last answer about the metrics, if there is one.
    metrics: Option<DeviceMetrics>,
    asked_metrics: u64,
    due: Option<u64>,
    last_began: Option<u64>,
    /// For how long the user held something, and since when.
    held_us: u64,
    held_since: Option<u64>,
    /// What may still follow after the user let go: the last movement and the end itself.
    ends: u8,
    late_us: u64,
    /// Input closed at this time while a check ran.
    closed_during_check: Option<u64>,
}

/// `CoordinateMode` has no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CoordinateMode2 {
    has_positions: bool,
}

impl Judge {
    fn bad(&mut self, at: u64) -> Result<(), String> {
        let check = self.check.take().expect("a check ends");
        if check.is_useless {
            // It proves nothing, but the backend did not answer.
            self.new_abilities |= check.has_new_abilities;
            self.tally.useless += 1;
            self.failures += 1;
            if self.failures >= 3 {
                self.tally.third_failures += 1;
                self.may_end = true;
            }
            return Ok(());
        }
        self.ended(&check, at)?;
        self.new_abilities |= check.has_new_abilities;
        self.tally.failed += 1;
        self.failures += 1;
        if check.is_proof || self.vague_since.is_some() {
            self.tally.failed_proofs += 1;
            self.may_end = true;
        } else if self.failures >= 3 {
            self.tally.third_failures += 1;
            self.may_end = true;
        }
        Ok(())
    }

    /// The whole check ended, and its health part was good.
    fn good(&mut self, at: u64) -> Result<(), String> {
        let check = self.check.take().expect("a check ends");
        if check.is_useless {
            self.new_abilities |= check.has_new_abilities;
            self.tally.useless += 1;
            return Ok(());
        }
        if check.is_untimely {
            // Newer abilities count whatever the report is worth (ADR-0021).
            let is_news = check.has_new_abilities && self.view.is_ready;
            let mut check = check;
            check.has_new_abilities &= !is_news;
            self.check = Some(check);
            self.bad(at)?;
            if is_news {
                self.needs_proof = true;
                self.proof_from = Some(at);
            }
            return Ok(());
        }
        self.ended(&check, at)?;
        self.tally.good += 1;
        self.tally.good_in_doubt += u64::from(self.view.in_doubt);
        self.before_good = Some((at, self.failures));
        self.failures = 0;
        self.last_good = Some(check.began);
        // A check from before the pause proves nothing about it.
        self.vague_since.take_if(|since| check.began >= *since);
        if check.is_proof {
            self.tally.proofs += 1;
            self.needs_proof = std::mem::take(&mut self.is_unclear);
        }
        if check.has_new_abilities && self.view.is_ready {
            self.needs_proof = true;
            self.proof_from = Some(at);
        }
        Ok(())
    }

    /// P2 and P11: the next one is due 1,000 ms after the start of this one.
    fn ended(&mut self, check: &Check, at: u64) -> Result<(), String> {
        self.waited(check.began)?;
        self.held_since = self.held_since.map(|_| at);
        self.due = Some((check.began + INTERVAL).max(at));
        self.held_us = 0;
        Ok(())
    }

    fn waited(&mut self, until: u64) -> Result<(), String> {
        let Some(due) = self.due.filter(|due| *due <= until) else {
            return Ok(());
        };
        let wait = until - due;
        let held = self.held_us
            + self
                .held_since
                .map_or(0, |since| until.saturating_sub(since));
        let bound = PATIENCE + LONGEST_COMMAND + RELEASE + LIMIT + held + self.late_us;
        rule!(
            wait <= bound,
            "P11: a check waited {wait} us until {until}, more than {bound}"
        );
        self.tally.longest_wait_us = self.tally.longest_wait_us.max(wait);
        self.tally.overdue += u64::from(wait >= PATIENCE);
        Ok(())
    }

    fn end_connection(&mut self) {
        self.is_connected = false;
        self.check = None;
        self.due = None;
        self.failures = 0;
        self.metrics = None;
    }

    fn interrupt(&mut self) {
        if let Some(check) = self.check.take() {
            self.new_abilities |= check.has_new_abilities;
            self.tally.interrupted += 1;
            self.tally.interruptions_after_failure += u64::from(self.failures > 0);
        }
    }

    fn call(&mut self, at: u64, method: Method, next: Option<&(u64, Look)>) -> Result<(), String> {
        rule!(
            self.active.is_none(),
            "P1: {method:?} during {:?}",
            self.active
        );
        self.active = Some(method);
        self.erred = None;
        let closed = self.closed_during_check.take();
        if !matches!(method, Method::Metrics) || self.check.is_some_and(|c| c.healthy_at.is_none())
        {
            self.interrupt(); // Something came between the two parts.
        }
        match method {
            Method::Health => {
                rule!(self.is_connected, "a check without a connection at {at}");
                rule!(
                    self.failures < 3,
                    "P3: a check at {at} after the third failure"
                );
                // P2: only something new to prove makes one before its time.
                rule!(
                    self.needs_proof
                        || self.vague_since.is_some()
                        || self.due.is_some_and(|due| at >= due),
                    "P2: a check at {at}, due at {:?}",
                    self.due
                );
                self.tally.checks += 1;
                self.last_began = Some(at);
                self.check = Some(Check {
                    began: at,
                    is_proof: self.needs_proof,
                    report: None,
                    healthy_at: None,
                    is_useless: false,
                    saw_unlock: false,
                    has_new_abilities: false,
                    is_untimely: false,
                });
            }
            Method::Metrics => {
                self.asked_metrics = at;
                rule!(
                    self.mode.has_positions,
                    "D4: a relative backend was asked for metrics"
                );
            }
            Method::Execute(_) => {
                rule!(
                    !self.is_locked,
                    "P6: a command at {at} although the phone is locked"
                );
                rule!(!self.is_unusable, "P6: a command at {at} after the end");
                rule!(
                    self.failures < 3,
                    "P3: a command at {at} after the third failure"
                );
                let is_overdue = self.due.is_some_and(|due| at >= due + PATIENCE);
                let is_end = is_overdue && self.held_since.is_none();
                rule!(
                    !is_end || self.ends > 0,
                    "P11: a command at {at}, and a check was due at {:?}",
                    self.due
                );
                self.ends -= u8::from(is_end);
                rule!(!self.view.in_doubt, "P13: a command at {at} in doubt");
                // A wheel without positions ignores the one of a scroll (ADR-0010).
                if let Some((_, Look::Aimed)) = next.filter(|_| self.mode.has_positions) {
                    self.tally.aimed += 1;
                    let known = self.metrics.filter(|m| m.validate().is_ok());
                    rule!(
                        known.is_some() && known == self.view.metrics,
                        "P9: a position at {at} with {:?}, last read {:?}",
                        self.view.metrics,
                        self.metrics
                    );
                }
            }
            Method::Release => {
                if let Some(closed) = closed {
                    self.tally.releases_instead += 1;
                    rule!(at == closed, "P12: closed at {closed}, released at {at}");
                }
            }
            Method::Disconnect => {
                rule!(self.may_end, "P3/P8: a disconnect at {at} without a reason");
                self.end_connection();
            }
            Method::Connect => {}
        }
        Ok(())
    }

    fn end_of_call(&mut self, at: u64, method: Method, mark: Mark) -> Result<(), String> {
        rule!(self.active.take() == Some(method), "P1: {method:?} twice");
        let is_late = |since: u64| at >= since + LIMIT;
        match (method, mark) {
            (Method::Connect, Mark::Returned) if self.erred.is_none() => {
                (self.is_connected, self.is_gone) = (true, false);
                self.is_unusable = false;
                self.may_end = false;
                self.failures = 0;
                self.needs_proof = true;
                self.proof_from = Some(at);
                self.due = Some(at);
                self.metrics = None;
            }
            (Method::Connect, _) => self.may_end = true,
            (Method::Health, Mark::Returned) => {
                let check = self.check.expect("it runs");
                if let Some(kind) = self.erred {
                    if self.is_certain(at, check.unclear_since(), kind) {
                        return self.no_answer(at);
                    }
                    return self.bad(at);
                }
                let report = check.report.expect("a report");
                self.hear(at, &check, &report);
                let is_fresh = check.is_in_time(&report, at);
                if !report.connected || !report.authenticated {
                    self.is_unusable = true;
                    self.may_end = true;
                    return self.no_answer(at);
                }
                self.tally.untimely += u64::from(!is_fresh);
                if let Some(check) = &mut self.check {
                    check.healthy_at = Some(at);
                    check.is_untimely = !is_fresh;
                    check.has_new_abilities = std::mem::take(&mut self.new_abilities);
                }
                if !self.mode.has_positions {
                    return self.good(at);
                }
                if !check.is_useless {
                    if is_fresh {
                        self.before_good = Some((at, self.failures));
                        self.failures = 0; // This question is answered.
                    }
                    // P10: newer abilities count at once, and the metrics do not matter any more.
                    if let Some(check) = &mut self.check {
                        if check.has_new_abilities && self.view.is_ready {
                            check.has_new_abilities = false;
                            check.is_useless = true;
                            self.needs_proof = true;
                            self.proof_from = Some(at);
                        }
                    }
                }
            }
            (Method::Health, _) => {
                let check = self.check.expect("it runs");
                if is_late(check.began) {
                    return self.bad(at);
                }
                self.interrupt();
            }
            (Method::Metrics, Mark::Returned) => {
                if let Some(kind) = self.erred {
                    self.lose_metrics();
                    let since = match self.check {
                        Some(check) => check.unclear_since(),
                        None => Some(self.asked_metrics),
                    };
                    if self.is_certain(at, since, kind) {
                        return self.no_answer(at);
                    }
                }
                if self.check.is_some() {
                    return self.good(at);
                }
            }
            (Method::Metrics, _) => {
                let since = self.check.map_or(self.asked_metrics, |check| check.began);
                if is_late(since) {
                    self.lose_metrics();
                    if self.check.is_some() {
                        return self.good(at);
                    }
                }
                self.interrupt();
            }
            (Method::Execute(_), _) => {
                if let Some(kind) = self.erred {
                    self.is_certain(at, None, kind);
                    self.needs_proof = true;
                    self.proof_from = Some(at);
                }
                self.tally.commands_after_failure += u64::from(self.failures > 0);
            }
            // A release that failed ends the connection, whatever the checks say.
            (Method::Release, _) => {
                self.may_end |= self.erred.is_some() || mark == Mark::Dropped;
            }
            _ => {}
        }
        Ok(())
    }

    /// Some errors say what is wrong, whatever was asked.
    fn is_certain(&mut self, at: u64, since: Option<u64>, kind: ErrorKind) -> bool {
        match kind {
            ErrorKind::DeviceLocked => {
                self.lock(at, since);
                self.proof_from = Some(at);
                self.needs_proof = true;
            }
            ErrorKind::TransportLost
            | ErrorKind::AuthExpired
            | ErrorKind::PermissionDenied
            | ErrorKind::HardwareUnsupported
            | ErrorKind::ProtocolMismatch
            | ErrorKind::StaleSession => {
                self.is_unusable = true;
                self.may_end = true;
            }
            _ => return false,
        }
        true
    }

    /// The check ended with something else than a count.
    fn no_answer(&mut self, at: u64) -> Result<(), String> {
        if let Some(check) = self.check.take() {
            self.ended(&check, at)?;
        }
        Ok(())
    }

    fn lose_metrics(&mut self) {
        self.tally.metrics_lost += u64::from(self.metrics.is_some());
        self.metrics = None;
    }

    /// The phone was locked at some time since a question was asked, or now. An unlock from the
    /// same time may be the newer one, and no other one has to follow. So a check finds out.
    fn lock(&mut self, at: u64, since: Option<u64>) {
        self.is_locked = true;
        self.owes_unlock = true;
        self.knows_unlock = false;
        if since.is_some_and(|since| self.unlocked_at.is_some_and(|unlock| unlock >= since)) {
            self.owes_unlock = false;
            self.is_unclear = true;
            self.unclear_at = Some(at);
            self.proof_from = Some(at);
            self.needs_proof = true;
        }
    }

    /// What a report says about the lock.
    fn hear(&mut self, at: u64, check: &Check, report: &HealthReport) {
        if report.device_locked == Some(true) {
            self.lock(at, check.unclear_since());
            self.tally.locks_from_checks += 1;
            self.tally.half_locks += u64::from(self.mode.has_positions);
            self.proof_from = self.proof_from.max(Some(check.began + 1));
        }
        let is_fresh = check.is_in_time(report, at);
        // Whoever reports a lock has to report the unlock too (ADR-0018).
        let is_enough = check.is_proof || !self.reports_events || !self.owes_unlock;
        if report.device_locked == Some(false) && is_fresh && !check.is_useless && is_enough {
            self.is_locked = false;
        }
    }

    fn test(&mut self, at: u64, act: Act) {
        let proves = |check: Check| check.is_proof && !check.is_useless;
        let is_proving = self.check.is_some_and(proves);
        let mut spoil = || {
            if let Some(check) = &mut self.check {
                check.is_useless = true;
            }
        };
        match act {
            // Without a connection nobody can report it. The first check of the next one asks.
            Act::Lock | Act::Unlock
                if (self.is_gone || !self.is_connected) && self.active.is_none() => {}
            Act::Lock => {
                spoil();
                self.is_locked = true;
                self.owes_unlock = true;
                self.knows_unlock = false;
                self.proof_from = Some(at);
                self.needs_proof = true;
            }
            Act::Unlock => {
                // It says something new only if a lock was known. A proof that began after that
                // lock does not begin again for a repetition, or if the application has not heard
                // of the lock, for example because it changed the target then.
                // An unlock from the same moment as an answer "locked" is not the newer one.
                let is_same_time = self.unclear_at == Some(at);
                let repeats =
                    is_proving && (self.knows_unlock || !self.view.is_locked || is_same_time);
                let is_news = (self.is_locked || self.view.is_locked) && !repeats;
                self.knows_unlock |= !is_same_time;
                if is_news {
                    spoil();
                } else if let Some(check) = &mut self.check {
                    check.saw_unlock = true;
                }
                self.unlocked_at = Some(at);
                // The user can leave a phone before the application has heard of its unlock. It then
                // still shows the lock, and the next unlock is worth a check too.
                if (std::mem::take(&mut self.is_locked) || self.view.is_locked) && is_news {
                    self.proof_from = Some(at);
                    self.needs_proof = true;
                }
            }
            Act::Unproven => {
                spoil();
                // News from the same moment as a good answer can take it back.
                self.unclear_good = self.before_good.filter(|(good, _)| *good == at);
                self.proof_from = Some(at);
                self.needs_proof = true;
            }
            Act::Gone => {
                self.is_gone = true;
                self.is_unusable = true;
                self.may_end = true;
            }
            Act::NewAbilities => self.new_abilities = true,
            Act::Leave | Act::Stop => {
                self.may_end = true;
                self.knows_unlock = false;
            }
            Act::Hold(true) => self.held_since = Some(at),
            Act::Hold(false) => {
                self.ends = 2;
                if let Some(since) = self.held_since.take() {
                    self.held_us += at - since;
                }
            }
            Act::Late(time) => {
                self.late_us += 3 * time;
                if self.reports_events && time >= UNREAD_LIMIT {
                    self.vague_since = Some(at + time);
                }
            }
        }
    }

    fn show(&mut self, at: u64, new: View) -> Result<(), String> {
        let old = std::mem::replace(&mut self.view, new);
        if new.epoch == old.epoch {
            rule!(
                new.revision.is_none() || new.revision >= old.revision,
                "P10: revision {:?} after {:?}",
                new.revision,
                old.revision
            );
            let is_newer = old.revision.is_some() && new.revision > old.revision;
            self.tally.revisions += u64::from(is_newer);
        }
        self.tally.doubts += u64::from(new.in_doubt && !old.in_doubt);
        // The judge of the past looks for the proof (S6).
        rule!(
            new.in_doubt || !old.in_doubt || new.is_ready,
            "P13: a doubt ended at {at} without a check"
        );
        if new.attempt.is_some() && old.attempt.is_none() {
            rule!(self.may_end, "P3/P8: an attempt at {at} without a reason");
        }
        if new.is_open && !old.is_open {
            rule!(!self.is_locked, "P7: input opens at {at} with a lock");
            rule!(!self.is_unusable, "P7: input opens at {at} after the end");
            rule!(!new.in_doubt, "P13: input opens at {at} in doubt");
            rule!(
                self.proof_from
                    .is_none_or(|from| self.last_good >= Some(from)),
                "P7: input opens at {at}, proven since {:?}, needed since {:?}",
                self.last_good,
                self.proof_from
            );
        }
        if old.is_open && !new.is_open {
            self.closed_during_check = self.check.map(|_| at);
        }
        if new.metrics.is_some() && old.metrics.is_none() {
            self.tally.metrics_returned += 1;
        }
        rule!(
            new.metrics.is_none() || new.metrics == self.metrics || !new.is_open,
            "P9: {:?} in use, last read {:?}",
            new.metrics,
            self.metrics
        );
        Ok(())
    }

    /// Nothing more happens at this moment.
    fn settled(&mut self, at: u64) -> Result<(), String> {
        let shown = self.view.failures;
        if let Some((_, failures)) = self.unclear_good.take() {
            if shown == Some(failures) {
                self.failures = failures;
            }
        }
        // The end of a connection may still have to wait for its release.
        rule!(
            shown.is_none() || self.may_end || shown == Some(self.failures),
            "P3: {shown:?} failures shown at {at}, and {} were seen",
            self.failures
        );
        Ok(())
    }
}

impl World {
    pub fn judge(&self) -> Result<Tally, String> {
        let stage = self.rig.stage();
        stage
            .judge_past()
            .map_err(|broken| format!("P13: {broken}"))?;
        let looks = stage.looks.as_ref().expect("they were asked for");
        let has_positions = self.mode != CoordinateMode::Relative;
        let mut judge = Judge {
            reports_events: self.reports_events,
            mode: CoordinateMode2 { has_positions },
            ..Judge::default()
        };
        let mut last = 0;
        for (index, (at, look)) in looks.iter().enumerate() {
            let at = *at;
            if at > last {
                judge.settled(last)?;
                last = at;
            }
            match look {
                Look::Call(method, Mark::Called) => {
                    judge.call(at, *method, looks.get(index + 1))?;
                }
                Look::Call(method, mark) => judge.end_of_call(at, *method, *mark)?,
                Look::Aimed => {}
                Look::Report(report) => {
                    if let Some(check) = &mut judge.check {
                        check.report = Some(*report);
                    }
                }
                Look::Measured(found) => {
                    let found = found.filter(|metrics| metrics.validate().is_ok());
                    if found.is_none() {
                        judge.lose_metrics();
                    }
                    judge.metrics = found;
                }
                Look::Erred(_, kind) => judge.erred = Some(*kind),
                Look::View(view) => judge.show(at, *view)?,
                Look::Test(act) => judge.test(at, *act),
            }
        }
        judge.settled(last)?;
        if judge.is_connected && judge.check.is_none() && !judge.may_end {
            judge.waited(self.rig.now())?; // One that never came.
        }
        rule!(stage.overlaps == 0, "P1: two calls at once");
        let turns = self.rig.most_turns;
        rule!(turns <= MOST_TURNS, "P15: {turns} turns in one poll");
        judge.tally.deep_polls += u64::from(turns >= 6);
        Ok(judge.tally)
    }
}
