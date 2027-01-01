//! Random worlds for the actor, and a judge outside of it.
//!
//! A world is the user, the phone, the receiver and the clock around one real actor. The
//! judge reads the journal: calls of the backend, results, and what the test did. For a few
//! rules it also reads the counters, the size of each turn and the last state. It uses no
//! code of the reducer or the actor for a rule, and it has its own constants.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, CommandIdentity, ControlCommand, CoordinateMode, Delivery,
    ErrorKind,
};
use mirrorbridge_control::mock::{Fault, Outcome};
use mirrorbridge_orchestrator::{
    ClosingCause, Event, InputIdentity, PipelineHealth, Refusal, StreamEvent, Subsystem, UiEvent,
    UserEvent,
};
use proptest::prelude::*;
use proptest::sample::select;
use proptest::strategy::Union;

use crate::rig::{finish, Deed, Mark, Method, Note, Point, Rig, Shared, Stuck};
use crate::support::{button, capabilities, dpi, motion, scroll, tap, CENTER, MS};

/// From ADR-0004 and the ruling in ADR-0015, not from the code.
const GRACE: u64 = 500 * MS;
const STOP: u64 = 2_000 * MS;
const DRAIN: u64 = 12_000 * MS;
const SHIFT: u16 = 0xE1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Tap,
    Press,
    Release,
    Move,
    KeyDown(u16),
    KeyUp(u16),
    Scroll,
    Long(u32),
    Text,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Lock,
    Pass,
    Disconnect,
    Silent,
    Authorization,
    Capabilities,
    Geometry,
    Dpi,
    Impaired,
    Healthy,
    Closed,
    Lost,
    Stop,
    Finish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Command(What),
    /// The window sends this many commands before the actor is polled again.
    Burst(u8, What),
    News(News),
    /// The news come at the n-th place that the actor reaches from now on.
    Hidden(u8, News),
    /// Which calls hang from now on, as bits.
    Stuck(u8),
    /// Whether commands wait for `News::Finish`.
    Manual(bool),
    Wait(u64),
    /// The process sleeps.
    Stall(u64),
    /// Every timer is this much too late from now on.
    Late(u64),
    /// Events of an old connection, stream and session.
    Stale,
    /// Somebody wakes the actor for nothing.
    Poll,
    /// The user and the world repair whatever they can.
    Recover,
}

/// What a property wants to meet often. All are weights.
#[derive(Debug, Clone, Copy)]
pub struct Focus {
    pub commands: u32,
    pub bursts: u32,
    pub news: u32,
    pub hidden: u32,
    pub stuck: u32,
    pub time: u32,
    pub late: u32,
    pub stale: u32,
    pub recover: u32,
    pub stops: bool,
}

impl Focus {
    pub const ALL: Self = Self {
        commands: 8,
        bursts: 1,
        news: 4,
        hidden: 2,
        stuck: 1,
        time: 8,
        late: 1,
        stale: 1,
        recover: 2,
        stops: true,
    };
}

fn what() -> impl Strategy<Value = What> {
    prop_oneof![
        4 => Just(What::Tap),
        4 => Just(What::Press),
        4 => Just(What::Release),
        3 => Just(What::Move),
        2 => select(vec![4_u16, 5, SHIFT]).prop_map(What::KeyDown),
        2 => select(vec![4_u16, 5, SHIFT]).prop_map(What::KeyUp),
        1 => Just(What::Scroll),
        3 => select(vec![20_u32, 200, 700, 5_000]).prop_map(What::Long),
        1 => Just(What::Text),
        1 => Just(What::Cancel),
    ]
}

pub fn news(stops: bool) -> impl Strategy<Value = News> {
    let mut all = vec![
        News::Lock,
        News::Pass,
        News::Disconnect,
        News::Silent,
        News::Authorization,
        News::Capabilities,
        News::Capabilities,
        News::Geometry,
        News::Geometry,
        News::Dpi,
        News::Dpi,
        News::Impaired,
        News::Healthy,
        News::Closed,
        News::Lost,
        News::Finish,
        News::Finish,
    ];
    if stops {
        all.extend([News::Stop, News::Stop]);
    }
    select(all)
}

fn wait() -> impl Strategy<Value = u64> {
    select(vec![
        1_u64,
        400,
        MS,
        5 * MS,
        20 * MS,
        30 * MS,
        90 * MS,
        100 * MS,
        250 * MS,
        499 * MS,
        500 * MS,
        1_000 * MS,
        1_500 * MS,
        2_000 * MS,
    ])
}

pub fn step(focus: Focus) -> impl Strategy<Value = Step> {
    let lateness = vec![0, MS, 20 * MS, 49 * MS, 400 * MS];
    let mut all = vec![
        (focus.commands, what().prop_map(Step::Command).boxed()),
        (
            focus.bursts,
            (1..100_u8, what())
                .prop_map(|(count, what)| Step::Burst(count, what))
                .boxed(),
        ),
        (focus.news, news(focus.stops).prop_map(Step::News).boxed()),
        (
            focus.hidden,
            (0..40_u8, news(focus.stops))
                .prop_map(|(places, news)| Step::Hidden(places, news))
                .boxed(),
        ),
        (focus.stuck, (0..64_u8).prop_map(Step::Stuck).boxed()),
        (focus.stuck, any::<bool>().prop_map(Step::Manual).boxed()),
        (focus.time, wait().prop_map(Step::Wait).boxed()),
        (focus.late, wait().prop_map(Step::Stall).boxed()),
        (focus.late, select(lateness).prop_map(Step::Late).boxed()),
        (focus.stale, Just(Step::Stale).boxed()),
        (focus.stale, Just(Step::Poll).boxed()),
        (focus.recover, Just(Step::Recover).boxed()),
    ];
    all.retain(|(weight, _)| *weight > 0);
    Union::new_weighted(all)
}

/// How often something happened that a property is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub submitted: u64,
    pub executed: u64,
    pub answered: u64,
    pub dropped: u64,
    pub unknown: u64,
    pub not_sent: u64,
    pub cleanups: u64,
    pub repeats: u64,
    /// Releases that were repeated on their connection after the unlock (ADR-0031).
    pub unlocked: u64,
    pub releases: u64,
    pub grace_ends: u64,
    pub shortened: u64,
    pub refused: u64,
    pub released: u64,
    pub stops: u64,
    pub slow_stops: u64,
    pub closings: u64,
    pub closings_while_running: u64,
    pub closings_with_waiting: u64,
    pub crowded_batches: u64,
    pub in_the_gap: u64,
    /// Lost input while something could be pressed ended a command at once.
    pub urgent: u64,
}

impl Tally {
    pub fn add(self, b: Self) -> Self {
        Self {
            submitted: self.submitted + b.submitted,
            executed: self.executed + b.executed,
            answered: self.answered + b.answered,
            dropped: self.dropped + b.dropped,
            unknown: self.unknown + b.unknown,
            not_sent: self.not_sent + b.not_sent,
            cleanups: self.cleanups + b.cleanups,
            repeats: self.repeats + b.repeats,
            unlocked: self.unlocked + b.unlocked,
            releases: self.releases + b.releases,
            grace_ends: self.grace_ends + b.grace_ends,
            shortened: self.shortened + b.shortened,
            refused: self.refused + b.refused,
            released: self.released + b.released,
            stops: self.stops + b.stops,
            slow_stops: self.slow_stops + b.slow_stops,
            closings: self.closings + b.closings,
            closings_while_running: self.closings_while_running + b.closings_while_running,
            closings_with_waiting: self.closings_with_waiting + b.closings_with_waiting,
            crowded_batches: self.crowded_batches + b.crowded_batches,
            in_the_gap: self.in_the_gap + b.in_the_gap,
            urgent: self.urgent + b.urgent,
        }
    }
}

pub struct World {
    pub rig: Rig,
    /// What the user holds in the window.
    held: BTreeSet<u16>,
    gesture: u64,
    /// The gesture of the pointer button.
    press: u64,
    /// Whether the next change of the scaling makes it smaller.
    is_large: Arc<AtomicBool>,
    /// When the process slept, and for how long.
    stalls: Arc<Mutex<Vec<(u64, u64)>>>,
    /// The greatest lateness of the timer.
    late_us: u64,
    /// `Stale` does nothing with it, for comparisons that need the same steps.
    pub ignores_stale: bool,
    /// How often something happened while the backend was asked about a command.
    pub disturbed: Arc<AtomicU64>,
}

/// What happens while the backend is asked how long a command can act (CR-55).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum During {
    Nothing,
    /// The answer takes this long.
    Time(u64),
    News(News),
    /// First the news, and then the answer still takes so long.
    Both(News, u64),
}

/// The key of the pointer button in `held`. No keyboard has it.
const BUTTON: u16 = u16::MAX;

impl World {
    pub fn new() -> Self {
        let rig = Rig::active(CoordinateMode::Both, |script| {
            // Some cleanups are slow. Each of them is within its limit.
            script.cleanups = [0, 0, 300, 0, 900, 0, 0]
                .map(|ms| Outcome::SucceedAfterUs(MS + ms * MS))
                .into();
            script.longest_operation = Some(Duration::from_secs(10));
        });
        rig.stage().forget_journal();
        rig.stage().turns.clear();
        let mut world = Self {
            rig,
            held: BTreeSet::new(),
            gesture: 0,
            press: 0,
            is_large: Arc::default(),
            stalls: Arc::default(),
            late_us: 0,
            ignores_stale: false,
            disturbed: Arc::default(),
        };
        world.rig.is_strict = true;
        world.rig.run(1);
        world
    }

    pub fn play(&mut self, steps: &[Step]) {
        for step in steps {
            self.apply(*step);
        }
    }

    pub fn apply(&mut self, step: Step) {
        match step {
            Step::Command(what) => self.submit(what),
            Step::Burst(count, what) => (0..count).for_each(|_| self.submit(what)),
            Step::News(news) => {
                happen(
                    &self.rig.shared,
                    news,
                    &self.is_large,
                    self.rig.now(),
                    When::Between,
                );
            }
            Step::Hidden(places, news) => {
                let (mut left, clock) = (Some(places), self.rig.clock.clone());
                let is_large = Arc::clone(&self.is_large);
                self.rig.stage().hook = Some(Box::new(move |point, shared| match left {
                    // They came later than the steps that the regressions name.
                    _ if matches!(point, Point::Preparing | Point::Asked) => {}
                    Some(0) => {
                        left = None;
                        let now = mirrorbridge_contracts::Clock::now_us(&clock);
                        // Before the backend was asked, another look follows.
                        let is_asked = shared.lock().expect("no panic").has_asked();
                        let when = match point {
                            Point::Clock if is_asked => When::InTheGap,
                            Point::Called(Method::Execute(_)) => When::InTheGap,
                            _ => When::Within,
                        };
                        happen(shared, news, &is_large, now, when);
                    }
                    Some(places) => left = Some(places - 1),
                    None => {}
                }));
            }
            Step::Stuck(bits) => {
                let has = |bit: u8| bits & (1 << bit) != 0;
                self.rig.stage().stuck = Stuck {
                    connect: has(0),
                    health: has(1),
                    metrics: has(2),
                    execute: has(3),
                    release: has(4),
                    disconnect: has(5),
                };
            }
            Step::Manual(is_manual) => self.rig.stage().is_manual = is_manual,
            Step::Wait(time) => self.rig.run(time),
            Step::Stall(time) => {
                let stall = (self.rig.now(), time);
                self.stalls.lock().expect("no panic").push(stall);
                self.rig.stall(time);
            }
            Step::Late(late) => {
                self.late_us = self.late_us.max(late);
                self.set_late(late);
            }
            Step::Stale => {
                if !self.ignores_stale {
                    self.stale();
                }
            }
            Step::Poll => self.rig.poll_once(),
            Step::Recover => self.recover(),
        }
    }

    /// How late something can be that should happen between the two moments: every sleep
    /// of the process that touches them, and up to three timers one after another.
    fn slack(&self, from_us: u64, to_us: u64) -> u64 {
        let stalls = self.stalls.lock().expect("no panic");
        let own = stalls
            .iter()
            .filter(|(start, time)| *start <= to_us && start + time >= from_us);
        own.map(|(_, time)| time).sum::<u64>() + 3 * self.late_us
    }

    /// The process sleeps at the n-th place that the actor reaches from now on. Never between
    /// the last look at the clock and the call of the backend: nobody can notice that.
    pub fn sleep_inside(&mut self, places: u8, time: u64) {
        let (mut left, clock) = (Some(places), self.rig.clock.clone());
        let stalls = Arc::clone(&self.stalls);
        self.rig.stage().hook = Some(Box::new(move |point, _| match left {
            _ if matches!(point, Point::Preparing | Point::Asked) => {}
            Some(0) if !matches!(point, Point::Called(_)) => {
                left = None;
                let now = mirrorbridge_contracts::Clock::now_us(&clock);
                stalls.lock().expect("no panic").push((now, time));
                clock.advance_by(time);
            }
            Some(places) => left = Some(places.saturating_sub(1)),
            None => {}
        }));
    }

    /// This happens while the backend is asked about the next command. It replaces what was
    /// planned before.
    pub fn during_the_question(&mut self, during: During) {
        let (clock, stalls) = (self.rig.clock.clone(), Arc::clone(&self.stalls));
        let is_large = Arc::clone(&self.is_large);
        let disturbed = Arc::clone(&self.disturbed);
        let mut left = Some(during);
        self.rig.stage().on_question = Some(Box::new(move |_, shared| {
            let (news, time) = match left.take() {
                None | Some(During::Nothing) => return,
                Some(During::Time(time)) => (None, time),
                Some(During::News(news)) => (Some(news), 0),
                Some(During::Both(news, time)) => (Some(news), time),
            };
            disturbed.fetch_add(1, Ordering::Relaxed);
            let now = mirrorbridge_contracts::Clock::now_us(&clock);
            if let Some(news) = news {
                happen(shared, news, &is_large, now, When::Within);
            }
            if time > 0 {
                stalls.lock().expect("no panic").push((now, time));
                clock.advance_by(time);
            }
        }));
    }

    fn set_late(&mut self, late: u64) {
        *self.rig.late_us.lock().expect("no panic") = late;
        // The timer that is already set belongs to the lateness before.
        self.rig.poll_once();
        while self.rig.take_wakes() > 0 {
            self.rig.poll_once();
        }
    }

    fn submit(&mut self, what: What) {
        let key = |usage_id, pressed| ControlCommand::Key { usage_id, pressed };
        // A button that is down cannot go down.
        let is_held = self.held.contains(&BUTTON);
        let before = self.held.clone();
        let what = if what == What::Press && is_held {
            What::Tap
        } else {
            what
        };
        let gesture = Some(self.press);
        let (gesture, command) = match what {
            What::Tap => (None, tap()),
            What::Press => {
                self.gesture += 1;
                self.press = self.gesture;
                self.held.insert(BUTTON);
                (Some(self.gesture), button(true))
            }
            What::Release => {
                self.held.remove(&BUTTON);
                (gesture, button(false))
            }
            What::Move => (gesture.filter(|_| is_held), motion()),
            What::KeyDown(usage) => {
                self.held.insert(usage);
                (None, key(usage, true))
            }
            What::KeyUp(usage) => {
                self.held.remove(&usage);
                (None, key(usage, false))
            }
            What::Scroll => (None, scroll(Some(CENTER))),
            What::Long(duration_ms) => {
                self.gesture += 1;
                let at = CENTER;
                (
                    Some(self.gesture),
                    ControlCommand::LongPress { at, duration_ms },
                )
            }
            What::Text => (None, ControlCommand::Text { text: "abc".into() }),
            What::Cancel => {
                self.held.remove(&BUTTON);
                let gesture_id = self.press;
                (gesture, ControlCommand::CancelGesture { gesture_id })
            }
        };
        let is_down = matches!(what, What::Press | What::KeyDown(_));
        match self.rig.submit(gesture, command) {
            Ok(input_id) => {
                let session_id = self.rig.session;
                self.rig.note(Deed::Submitted(InputIdentity {
                    session_id,
                    input_id,
                }));
            }
            Err(refusal) => {
                let state = self.rig.state();
                let live = state.session_inputs().and(state.snapshot());
                if live.is_some_and(|live| live.session_id == self.rig.session) {
                    assert_eq!(refusal, Refusal::QueueFull);
                } else {
                    // The new session waits for its start or for the end of the old one.
                    assert_eq!(refusal, Refusal::Rejected(ErrorKind::StaleSession));
                }
                if is_down {
                    self.held = before; // The phone never hears of it.
                }
            }
        }
    }

    /// Nothing of this may change anything.
    fn stale(&mut self) {
        let old_session = self.rig.session - 1;
        let now = self.rig.now();
        let kinds = [
            BackendEventKind::DeviceLocked,
            BackendEventKind::Disconnected,
        ];
        for (epoch, kind) in [(0, kinds[0]), (0, kinds[1])] {
            self.rig.fault(Fault::StaleCallback(BackendEvent {
                session_id: old_session,
                control_epoch: epoch,
                sequence: 1,
                observed_us: now,
                kind,
            }));
        }
        self.rig.send(Event::Stream {
            session_id: self.rig.session,
            stream_epoch: 0,
            event: StreamEvent::Fatal,
        });
        self.rig.send(Event::User {
            session_id: old_session,
            event: UserEvent::Stop,
        });
        // Old evidence of the current stream: a layout, an answer and a picture.
        self.rig.ui(UiEvent::GeometryPresented {
            stream_epoch: 1,
            control_epoch: 1,
            geometry_epoch: 1,
            geometry_revision: 1,
            frame_id: 1,
        });
        self.rig.stream(StreamEvent::ProbeAnswered { probe_id: 0 });
        let mut frame = self.rig.next_frame();
        frame.frame_id = 0;
        self.rig.stream(StreamEvent::FramePresented(frame));
        self.rig.send(Event::AttemptDue {
            session_id: self.rig.session,
            subsystem: Subsystem::Control,
            attempt_id: u64::MAX,
        });
    }

    fn recover(&mut self) {
        self.set_late(0);
        {
            let mut stage = self.rig.stage();
            stage.stuck = Stuck::default();
            stage.is_manual = false;
            stage.hook = None;
        }
        finish(&self.rig.shared);
        self.rig.run(3_000 * MS);
        for held in std::mem::take(&mut self.held) {
            self.submit(if held == BUTTON {
                What::Release
            } else {
                What::KeyUp(held)
            });
        }
        self.rig.run(300 * MS);
        if !self.rig.is_live() {
            self.rig.session += 1;
            self.rig.input_id = 0;
            self.rig.start(); // With the first scaling.
            self.is_large.store(false, Ordering::SeqCst);
            self.rig.go_live();
        }
        self.rig.fault(Fault::DeviceUnlocked);
        self.rig.fault(Fault::Reauthorized);
        self.rig.user(UserEvent::Reauthorized);
        self.rig.run(500 * MS);
        for subsystem in [Subsystem::Stream, Subsystem::Control] {
            if let Some(attempt_id) = self.rig.state().needed_attempt(subsystem) {
                self.rig.send(Event::AttemptDue {
                    session_id: self.rig.session,
                    subsystem,
                    attempt_id,
                });
                self.rig.settle();
            }
        }
        self.rig.go_live();
        self.rig.run(1_200 * MS);
        self.rig.frame();
        self.rig.run(200 * MS);
        if self.rig.state().stream_epoch().is_some() && self.rig.state().control_epoch().is_some() {
            self.rig.confirm();
        }
        self.rig.run(50 * MS);
        if self.rig.state().recovery().is_some() {
            self.confirm_recovery();
        }
    }

    /// The user waits until nothing can still act, looks at the phone and answers.
    fn confirm_recovery(&mut self) {
        for _ in 0..12 {
            self.rig.run(1_000 * MS);
            if self.rig.question().is_some() {
                self.rig.confirm_recovery();
                return self.rig.run(1_500 * MS);
            }
        }
    }

    /// Lets everything end that can end.
    pub fn drain(&mut self) {
        self.rig.stage().hook = None;
        finish(&self.rig.shared);
        self.rig.stage().is_manual = false;
        let slack = self.slack(0, u64::MAX);
        let end = self.rig.now() + DRAIN + slack;
        let is_busy = |rig: &Rig| rig.stage().is_calling() || rig.state().queued().count() > 0;
        self.rig.run(STOP + 200 * MS + slack);
        while is_busy(&self.rig) && self.rig.now() < end {
            self.rig.run(250 * MS);
        }
        self.rig.run(20 * MS);
    }

    /// What the phone and the window saw, without the deeds of the test.
    pub fn behavior(&self) -> Vec<(u64, Note)> {
        let stage = self.rig.stage();
        let seen = stage.journal.iter();
        let seen = seen.filter(|(_, note)| !matches!(note, Note::Test(_)));
        seen.copied().collect()
    }

    pub fn last_lines(&self, count: usize) -> String {
        let story = self.story();
        let is_quiet = |line: &&str| !line.contains("Submitted") && !line.contains("None)");
        let lines: Vec<&str> = story.lines().filter(is_quiet).collect();
        lines[lines.len().saturating_sub(count)..].join("\n")
    }

    /// The whole story, for a failure.
    pub fn story(&self) -> String {
        let stage = self.rig.stage();
        let lines = stage
            .journal
            .iter()
            .map(|(at, note)| format!("{at}: {note:?}\n"));
        lines.collect()
    }
}

/// Where the actor is while something happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// It does not run, so its next poll has to find this.
    Between,
    /// It runs, and it can have looked already.
    Within,
    /// It runs, and it can have looked for the last time before it calls the backend.
    InTheGap,
}

fn happen(shared: &Shared, news: News, is_large: &AtomicBool, now: u64, when: When) {
    let (outbox, phone, session, epoch) = {
        let stage = shared.lock().expect("no panic");
        let phone = stage.phones.last().expect("a backend").clone();
        let view = stage.state.snapshot().expect("a session");
        let epoch = stage.state.stream_epoch().unwrap_or(0);
        (
            stage.outbox.clone().expect("a sender"),
            phone,
            view.session_id,
            epoch,
        )
    };
    let is_live = || {
        let stage = shared.lock().expect("no panic");
        stage.state.stream_epoch().is_some()
    };
    let note = |deed| {
        let mut stage = shared.lock().expect("no panic");
        stage.journal.push((now, Note::Test(deed)));
    };
    let closing = |at_once| Deed::Closing {
        at_once,
        in_the_gap: when == When::InTheGap,
    };
    let send = |event| outbox.send(event).expect("there is room");
    let stream = |event| {
        send(Event::Stream {
            session_id: session,
            stream_epoch: epoch,
            event,
        });
    };
    if !is_live() && news != News::Finish {
        return;
    }
    // Noted first, because the waker can only wake, and the actor runs later.
    match news {
        News::Finish => {
            if when == When::Between && shared.lock().expect("no panic").awaits_finish() {
                note(Deed::Ready);
            }
            finish(shared);
        }
        News::Lock => {
            note(closing(true));
            phone.inject(Fault::DeviceLocked);
        }
        News::Pass => {
            note(closing(true));
            phone.inject(Fault::DeviceLocked);
            phone.inject(Fault::DeviceUnlocked);
        }
        News::Disconnect => {
            note(Deed::Gone);
            note(closing(true));
            phone.inject(Fault::Disconnect);
        }
        News::Silent => {
            note(Deed::Gone);
            note(closing(true));
            phone.inject(Fault::SilentDisconnect);
        }
        News::Authorization => {
            note(closing(true));
            phone.inject(Fault::AuthenticationExpired);
        }
        News::Capabilities => {
            note(closing(false));
            let new = Box::new(capabilities(CoordinateMode::Both));
            phone.inject(Fault::CapabilitiesChanged(new));
        }
        News::Geometry => {
            note(closing(false));
            phone.inject(Fault::GeometryChanged(None));
        }
        News::Dpi => {
            note(closing(false));
            let was_large = is_large.fetch_xor(true, Ordering::SeqCst);
            send(Event::Ui {
                session_id: session,
                event: UiEvent::DpiChanged(dpi(if was_large { 96 } else { 144 })),
            });
        }
        News::Impaired => {
            note(closing(false));
            stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired));
        }
        News::Healthy => stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy)),
        News::Closed => {
            note(closing(false));
            stream(StreamEvent::TransportClosed);
        }
        News::Lost => {
            note(closing(false));
            send(Event::InputLost {
                session_id: session,
            });
        }
        News::Stop => {
            note(Deed::Stop(session));
            note(closing(true));
            send(Event::User {
                session_id: session,
                event: UserEvent::Stop,
            });
        }
    }
}

// --- The judge ----------------------------------------------------------------------

macro_rules! rule {
    ($holds:expr, $($text:tt)+) => {
        if !$holds {
            return Err(format!($($text)+));
        }
    };
}

/// A command between its call and its end.
struct Running {
    identity: CommandIdentity,
    since_us: u64,
    /// The moment at which it has to be given up.
    limit_us: u64,
    /// Before this one, nobody may give up on it. The same, except for a cause that the
    /// journal does not show exactly.
    earliest_us: u64,
    /// The phone may hold something while it runs.
    may_hold: bool,
    /// A reason came that did not shorten the time, or that did.
    reasons: u32,
}

impl Running {
    fn end_by(&mut self, at_us: u64) {
        self.limit_us = self.limit_us.min(at_us);
        self.earliest_us = self.earliest_us.min(at_us);
        self.reasons += 1;
    }
}

impl World {
    /// The rules P1 to P8 and P11 to P15 over the whole journal. Call `drain` first.
    #[allow(clippy::too_many_lines)] // One pass over one list.
    pub fn judge(&self) -> Result<Tally, String> {
        let stage = self.rig.stage();
        let mut tally = Tally::default();
        let mut running: Option<Running> = None;
        let mut active: Option<Method> = None;
        let mut executed = BTreeSet::new();
        let mut answers = HashMap::new();
        let mut dropped = BTreeSet::new();
        let mut dispatched = BTreeSet::new();
        let mut heard = BTreeSet::new();
        let mut waiting = BTreeSet::new();
        let mut open_stops: BTreeMap<u128, u64> = BTreeMap::new();
        let mut is_open = true;
        // No command may start before input opens again.
        let mut is_blocked = false;
        let mut is_useless = false; // The reason leaves no grace time.
        let mut is_gap = false;
        let past = stage
            .judge_past()
            .map_err(|broken| format!("P3/P8: {broken}"))?;
        let mut last_cleanup: Option<(u64, u32)> = None;
        let mut is_new_request = true;
        let mut is_clean = false;
        let mut lost_end = None;
        // The backend was done with this command before the actor looked again.
        let mut done = None;
        // The last command that the state sent, and when.
        let mut decided = None;
        let mut has_operation_ended = false;
        for (index, (at, note)) in stage.journal.iter().enumerate() {
            let at = *at;
            let was_gap = std::mem::take(&mut is_gap);
            match note {
                Note::Call(method, Mark::Called) => {
                    rule!(active.is_none(), "P1/P7: {method:?} during {active:?}");
                    active = Some(*method);
                    if let Method::Execute(identity) = method {
                        rule!(executed.insert(*identity), "P2: {identity:?} runs again");
                        rule!(!past.is_in_doubt(index), "P3: a command in doubt");
                        rule!(
                            !is_blocked || was_gap,
                            "P11: {identity:?} starts at {at} although input has to close"
                        );
                        tally.in_the_gap += u64::from(is_blocked);
                        tally.executed += 1;
                    }
                    tally.releases += u64::from(*method == Method::Release);
                    if *method == Method::Connect {
                        is_new_request = true;
                    }
                }
                Note::Call(method, mark) => {
                    rule!(active == Some(*method), "{method:?} ends during {active:?}");
                    active = None;
                    if let (Method::Execute(identity), Mark::Dropped) = (method, mark) {
                        rule!(
                            done != Some(*identity),
                            "P4: {identity:?} had finished, and was given up at {at}"
                        );
                        dropped.insert(*identity);
                        tally.dropped += 1;
                        if let Some(running) = running.take() {
                            let limit = running.limit_us;
                            // A late turn finds out that input closed in the past, so the
                            // grace time began before the note of it.
                            let slack = self.slack(running.since_us, at);
                            rule!(
                                at + slack >= running.earliest_us
                                    && at <= limit.saturating_add(slack),
                                "P6: given up at {at} instead of {limit} ({:?})",
                                running.identity
                            );
                            tally.shortened += u64::from(running.reasons > 1);
                        }
                    }
                    if let (Method::Execute(_), Mark::Returned) = (method, mark) {
                        if let Some(running) = running.take() {
                            let latest = running.limit_us + self.slack(running.since_us, at);
                            rule!(
                                at <= latest,
                                "P6: {:?} still ran at {at}, after {latest}",
                                running.identity
                            );
                        }
                    }
                }
                Note::Began(identity, own_us, may_hold) => {
                    // Its time runs since the decision, and not since the call.
                    let own = decided.filter(|(own, _)| own == identity);
                    let (_, decided_us) = own.ok_or("P6: nobody decided to send it")?;
                    let mut limit_us: u64 = decided_us + own_us;
                    if is_blocked || !is_open {
                        // It started in the gap, so its reason is already here.
                        limit_us = limit_us.min(if is_useless { at } else { at + GRACE });
                    }
                    running = Some(Running {
                        identity: *identity,
                        since_us: at,
                        limit_us,
                        earliest_us: limit_us,
                        may_hold: *may_hold,
                        reasons: 0,
                    });
                }
                // Nobody can let go of what is pressed, so the release comes at once.
                Note::InputLost => {
                    if let Some(running) = running.as_mut().filter(|running| running.may_hold) {
                        tally.urgent += 1;
                        running.end_by(at);
                    }
                }
                Note::LostEnd => lost_end = Some(at),
                Note::Answer(identity, delivery, kind) => {
                    answers.insert(*identity, (*delivery, *kind));
                    tally.answered += 1;
                }
                Note::Gate(opens) => {
                    is_open = *opens;
                    if *opens {
                        rule!(is_clean, "P8: input opens at {at} without a release");
                        (is_blocked, is_useless) = (false, false);
                        is_new_request = true;
                        is_clean = false;
                    } else if let Some(running) = &mut running {
                        tally.grace_ends += u64::from(at + GRACE < running.limit_us);
                        running.end_by(at + GRACE);
                        if lost_end == Some(at) && running.may_hold {
                            // Either this closed input, and then the command ends now, or
                            // something else did in the same turn.
                            running.earliest_us = running.earliest_us.min(at);
                        }
                    }
                }
                Note::Ended(session) => {
                    if let Some(start) = open_stops.remove(session) {
                        let time = at - start;
                        rule!(
                            time <= STOP + self.slack(start, at),
                            "P15: a stop took {time}"
                        );
                        tally.slow_stops += u64::from(time > 500 * MS);
                    }
                }
                Note::Heard(identity, delivery, kind) => {
                    rule!(heard.insert(*identity), "P12: {identity:?} ends twice");
                    let expected = if !executed.contains(identity) {
                        (Delivery::NotSent, None)
                    } else if dropped.contains(identity) {
                        (Delivery::Unknown, None)
                    } else {
                        *answers
                            .get(identity)
                            .ok_or("P12: an end without an answer")?
                    };
                    rule!(
                        (*delivery, *kind) == expected,
                        "P4/P5: {delivery:?} {kind:?} instead of {expected:?} for {identity:?}"
                    );
                    tally.unknown += u64::from(*delivery == Delivery::Unknown);
                    tally.not_sent += u64::from(*delivery == Delivery::NotSent);
                }
                Note::Cleaned(id, attempt, has_worked) => {
                    is_clean |= *has_worked;
                    match last_cleanup {
                        Some((last, tries)) if last == *id => {
                            rule!(*attempt == tries + 1, "P8: attempt {attempt} after {tries}");
                            let is_needed = std::mem::take(&mut has_operation_ended);
                            let is_unlocked = stage.again.reasons.contains(&(*id, *attempt));
                            rule!(
                                is_needed || is_unlocked,
                                "P8: request {id} is repeated without a reason"
                            );
                            tally.repeats += u64::from(is_needed);
                            tally.unlocked += u64::from(is_unlocked);
                        }
                        Some((last, _)) => {
                            rule!(*id > last, "P8: request {id} after {last}");
                            rule!(is_new_request, "P8: request {id} for the same reason");
                            rule!(*attempt == 1, "P8: a request begins with {attempt}");
                        }
                        None => rule!(*attempt == 1, "P8: a request begins with {attempt}"),
                    }
                    is_new_request = false;
                    last_cleanup = Some((*id, *attempt));
                    tally.cleanups += 1;
                }
                Note::Result(input, sent) => {
                    rule!(waiting.remove(input), "P12: a second result for {input:?}");
                    if let Some(identity) = sent {
                        rule!(dispatched.insert(*identity), "P2: {identity:?} twice");
                        decided = Some((*identity, at));
                        rule!(!past.is_in_doubt(index), "P3: a dispatch in doubt");
                    }
                }
                Note::Test(Deed::Submitted(input)) => {
                    waiting.insert(*input);
                    tally.submitted += 1;
                    is_gap = was_gap;
                }
                Note::Test(Deed::Closing {
                    at_once,
                    in_the_gap,
                }) => {
                    is_blocked = true;
                    is_useless |= at_once;
                    is_gap = *in_the_gap;
                    tally.closings += 1;
                    tally.closings_with_waiting += u64::from(!waiting.is_empty() && is_open);
                    if let Some(running) = &mut running {
                        tally.closings_while_running += 1;
                        if *at_once {
                            running.end_by(at);
                        }
                    }
                }
                Note::Failed(_) | Note::Locked(_) => is_gap = was_gap,
                Note::OperationEnded => has_operation_ended = true,
                Note::Test(Deed::Ready) => {
                    is_gap = was_gap;
                    done = running.as_ref().map(|running| running.identity);
                }
                Note::Test(Deed::Gone) => is_gap = was_gap,
                Note::Test(Deed::Answered) => {
                    is_gap = was_gap;
                    is_new_request = true;
                }
                Note::Test(Deed::Stop(session)) => {
                    is_gap = was_gap;
                    let is_new = !open_stops.contains_key(session);
                    tally.stops += u64::from(is_new);
                    open_stops.entry(*session).or_insert(at);
                }
            }
        }
        if let Some(broken) = &stage.again.broken {
            return Err(format!("P8: {broken}"));
        }
        rule!(open_stops.is_empty(), "P15: a stop never ended");
        rule!(
            waiting.is_empty(),
            "P12: inputs without a result: {waiting:?}"
        );
        rule!(heard == dispatched, "P12: a dispatch without an end");
        rule!(stage.overlaps == 0, "P1: two calls at once");
        for turn in &stage.turns {
            rule!(turn.events <= 92, "P13: {} events", turn.events);
            rule!(turn.effects <= 96, "P13: {} effects", turn.effects);
            tally.crowded_batches += u64::from(turn.events >= 3);
        }
        rule!(stage.state.queued().count() <= 64, "P13: the queue");
        let counters = self.rig.outbox.counters();
        tally.refused += counters.refused;
        tally.released += counters.released;
        for phone in &stage.phones {
            let counters = phone.counters();
            rule!(
                counters.duplicate_dispatches == 0,
                "P2: the phone saw it twice"
            );
            rule!(counters.expired_dispatches == 0, "an expired command");
        }
        // P14: a phone with open input holds only what the user holds.
        let is_connected = stage.state.control_epoch().is_some()
            && !stage.state.is_closed_by(ClosingCause::ReleasePending)
            && !stage.state.is_closed_by(ClosingCause::ControlUnavailable);
        if is_connected {
            let pressed = stage.phones.last().map_or(0, |phone| phone.pressed());
            let held = if is_open { self.held.len() } else { 0 };
            rule!(
                pressed <= held,
                "P14: {pressed} pressed, and the user holds {held}"
            );
        }
        Ok(tally)
    }
}
