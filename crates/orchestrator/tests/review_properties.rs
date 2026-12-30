//! Property tests for the external review of P1B-3 S2 (CR-12 to CR-14): 100,000 random
//! cases each, with a fixed seed.
//!
//! Unlike the other random tests, these put events at the very moment of a deadline, let
//! the loop stand still, go through several sessions, and repeat old commands. The
//! support module judges every transition: the purpose of each request, the identity of
//! each result, and the memory of the variable data.
//!
//! `REVIEW_SEED` and `REVIEW_CASES` choose other seeds and counts.

#[path = "support/runner.rs"]
mod runner;
mod support;

use std::cell::RefCell;
use std::collections::BTreeMap;

use mirrorbridge_contracts::{
    CommandEnvelope, Contact, ControlCommand, CoordinateMode, Delivery, Phase, SessionLifecycle,
};
use mirrorbridge_orchestrator::{
    next_deadline, reduce, CommandOutcome, ControlEvent, Effect, Event, EvidenceSupport,
    InputIdentity, PipelineHealth, StreamEvent, Subsystem, UiEvent, UserEvent, MAX_QUEUED_BYTES,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use runner::{check, Met};
use support::{dpi, motion, tap, target, Auto, Sim, ALL_VERIFIED, BOTH, CENTER, E1_ON_REQUEST, MS};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B33;

fn setting<T: std::str::FromStr>(name: &str, normal: T) -> T {
    std::env::var(name).map_or(normal, |value| {
        value.parse().ok().expect("a decimal number")
    })
}

/// When the next event is processed.
#[derive(Debug, Clone, Copy)]
enum When {
    Now,
    /// The first deadline after this many others, and this much later. No earlier
    /// transition serves it, so it is processed together with the event.
    Due(u8, u64),
    /// The loop served every deadline until then.
    After(u64),
}

#[derive(Debug, Clone, Copy)]
enum What {
    Tick,
    Tap,
    Move,
    /// Text of this size in an allocation of that size.
    Text(usize, usize),
    Clipboard(usize, usize),
    Pinch(usize),
    /// A command from this many commands ago, with its original numbers.
    Repeat(usize),
    /// A command of an earlier session that arrives for the first time.
    Late(usize),
    Answer(Delivery),
    /// The requested probe was sent, or also answered.
    Probe(bool),
    TransportClosed,
    Fatal,
    Pipeline(PipelineHealth),
    Frame,
    Dpi(u32),
    Reconnect,
    Stop,
    /// Ends the session at once and starts the next one, with open input.
    Restart,
}

type Step = (When, What);

fn when() -> impl Strategy<Value = When> {
    let later = select(vec![
        0,
        0,
        0,
        1,
        100 * MS,
        1_500 * MS,
        2_000 * MS,
        5_000 * MS,
    ]);
    prop_oneof![
        3 => Just(When::Now),
        4 => (0..4_u8, later).prop_map(|(skip, later)| When::Due(skip, later)),
        2 => (0..700 * MS).prop_map(When::After),
        1 => select(vec![10 * MS, 500 * MS, 2_000 * MS]).prop_map(When::After),
    ]
}

fn sizes() -> impl Strategy<Value = (usize, usize)> {
    prop_oneof![
        4 => (0..40_usize, 0..4_096_usize),
        1 => (0..40_usize, Just(1 << 20)),
        2 => (0..=MAX_QUEUED_BYTES + 1, 0..64_usize),
    ]
}

fn command() -> impl Strategy<Value = What> {
    prop_oneof![
        3 => Just(What::Tap),
        1 => Just(What::Move),
        3 => sizes().prop_map(|(size, spare)| What::Text(size, spare)),
        1 => sizes().prop_map(|(size, spare)| What::Clipboard(size, spare)),
        1 => (0..4_096_usize).prop_map(What::Pinch),
    ]
}

fn answer() -> impl Strategy<Value = What> {
    let ends = vec![
        Delivery::BackendAcknowledged,
        Delivery::Submitted,
        Delivery::NotSent,
    ];
    select(ends).prop_map(What::Answer)
}

fn stream() -> impl Strategy<Value = What> {
    prop_oneof![
        4 => any::<bool>().prop_map(What::Probe),
        3 => Just(What::TransportClosed),
        1 => Just(What::Fatal),
        1 => select(vec![PipelineHealth::Healthy, PipelineHealth::Impaired]).prop_map(What::Pipeline),
        2 => Just(What::Frame),
        5 => Just(What::Reconnect),
    ]
}

fn session() -> impl Strategy<Value = What> {
    prop_oneof![
        2 => (0..8_usize).prop_map(What::Repeat),
        2 => (0..4_usize).prop_map(What::Late),
        1 => Just(What::Stop),
        2 => Just(What::Restart),
    ]
}

fn window() -> impl Strategy<Value = What> {
    prop_oneof![
        2 => Just(What::Tick),
        1 => select(vec![96, 120, 144]).prop_map(What::Dpi),
    ]
}

/// How often each kind of step is chosen.
struct Focus {
    commands: u32,
    answers: u32,
    stream: u32,
    sessions: u32,
    window: u32,
}

fn case(focus: &Focus) -> impl Strategy<Value = (u8, Vec<Step>)> {
    let what = prop_oneof![
        focus.commands => command(),
        focus.answers => answer(),
        focus.stream => stream(),
        focus.sessions => session(),
        focus.window => window(),
    ];
    (any::<u8>(), vec((when(), what), 4..=20))
}

/// The window, the phone and the caller's own books.
#[derive(Clone)]
struct World {
    sim: Sim,
    /// Every command that was really submitted, in its original form.
    submitted: Vec<(u64, u64, CommandEnvelope)>,
    outcomes: BTreeMap<InputIdentity, CommandOutcome>,
    /// The session that ended last.
    ended: Option<u128>,
    /// The highest number that the window used in the session that ended.
    next_late: u64,
    late: u32,
    repeated: u32,
    crossed: u32,
    /// Requests that became pointless within their own transition.
    prevented: u32,
    kept: u32,
    largest: usize,
}

impl World {
    fn new(support: EvidenceSupport) -> Self {
        let mut sim = Sim::new(CoordinateMode::Both);
        sim.support = support;
        sim.verify(ALL_VERIFIED);
        let mut world = Self {
            sim,
            submitted: Vec::new(),
            outcomes: BTreeMap::new(),
            ended: None,
            next_late: 0,
            late: 0,
            repeated: 0,
            crossed: 0,
            prevented: 0,
            kept: 0,
            largest: 0,
        };
        world.open();
        world
    }

    /// Opens input in the current session.
    fn open(&mut self) {
        self.sim.start(Some(target()));
        self.sim.connect_sender(None);
        self.sim.pipeline(PipelineHealth::Healthy);
        self.sim.frame();
        for _ in 0..2 {
            self.serve_probe(true);
            self.sim.wait(500 * MS);
        }
        self.serve_probe(true);
        self.sim.confirm();
        self.sim.wait(1);
        // A doubt belongs to the process and keeps input closed for good.
        let doubt = self.sim.state.doubt().is_some();
        assert!(self.sim.is_open() || doubt, "{:?}", self.sim.causes());
        self.sim.clear();
    }

    fn serve_probe(&mut self, answered: bool) {
        let view = self.sim.state.evidence_view();
        let Some(probe_id) = view.and_then(|view| view.requested_probe) else {
            return;
        };
        let sent_us = self.sim.now;
        self.send(self.of_stream(StreamEvent::ProbeSent { probe_id, sent_us }));
        if answered {
            self.send(self.of_stream(StreamEvent::ProbeAnswered { probe_id }));
        }
    }

    fn of_stream(&self, event: StreamEvent) -> Event {
        Event::Stream {
            session_id: self.sim.session,
            stream_epoch: self.sim.stream_epoch(),
            event,
        }
    }

    /// Every transition is checked in the support module. This counts what it met.
    fn send(&mut self, event: Event) {
        let before = self.sim.state.clone();
        let requests = |effects: &[Effect]| {
            let one = |e: &&Effect| {
                matches!(
                    e,
                    Effect::SendProbe { .. }
                        | Effect::RebuildDecoder { .. }
                        | Effect::RebuildRenderer { .. }
                )
            };
            effects.iter().filter(one).count()
        };
        let ends = !matches!(event, Event::Tick);
        self.sim.log.clear();
        let effects = self.sim.send(event);
        if ends {
            let alone = reduce(&before, Event::Tick, self.sim.now).effects;
            let (alone, kept) = (requests(&alone), requests(&effects));
            self.prevented += u32::from(alone > kept);
            self.kept += u32::from(kept > 0);
        }
        let queued = self.sim.state.queued().map(|w| &w.envelope.command);
        let owned = queued.map(|command| support::variable_data(command).1);
        self.largest = self.largest.max(owned.sum());
        self.note_results();
    }

    /// One result for each command, for ever, and none for a command of nobody.
    fn note_results(&mut self) {
        for (_, result) in std::mem::take(&mut self.sim.results) {
            let session = result.input.session_id;
            assert!(session <= self.sim.session, "no such session");
            let old = self.outcomes.insert(result.input, result.outcome);
            assert_eq!(old, None, "a second result for {:?}", result.input);
        }
    }

    fn submit(&mut self, gesture_id: Option<u64>, command: ControlCommand) {
        let mut envelope = CommandEnvelope {
            sequence: 0,
            deadline_us: u64::MAX,
            ..self.sim.envelope(gesture_id, ControlCommand::ClipboardRead)
        };
        envelope.command = command; // Moved, because a clone loses the spare memory.
        self.sim.input_id += 1;
        let (stream_epoch, input_id) = (self.sim.stream_epoch(), self.sim.input_id);
        self.submitted
            .push((stream_epoch, input_id, envelope.clone()));
        self.send(Event::Command {
            stream_epoch,
            input_id,
            envelope: Box::new(envelope),
        });
    }

    fn answer(&mut self, delivery: Delivery) {
        if let Some((_, control_epoch, sequence)) = self.sim.answers_at.take() {
            let session_id = self.sim.session;
            self.send(Event::Control {
                session_id,
                control_epoch,
                event: ControlEvent::CommandFinished {
                    sequence,
                    delivery,
                    error: None,
                    longest_us: None,
                },
            });
        }
    }

    fn repeat(&mut self, age: usize) {
        if self.submitted.is_empty() {
            return;
        }
        let index = self.submitted.len() - 1 - age % self.submitted.len();
        let (stream_epoch, input_id, envelope) = self.submitted[index].clone();
        self.repeated += 1;
        self.crossed += u32::from(envelope.session_id != self.sim.session);
        let known = self.outcomes.len();
        self.send(Event::Command {
            stream_epoch,
            input_id,
            envelope: Box::new(envelope),
        });
        // It can end others, because time passed, but it says nothing about itself: the
        // map would have found a second result. A command without one still waits.
        assert!(self.outcomes.len() >= known);
    }

    /// The window sent a command before it knew that the session had ended.
    fn late(&mut self) {
        let Some(session_id) = self.ended else { return };
        self.next_late += 1;
        let input = InputIdentity {
            session_id,
            input_id: self.next_late,
        };
        let envelope = CommandEnvelope {
            session_id,
            sequence: 0,
            ..self.sim.envelope(None, tap())
        };
        let stream_epoch = self.sim.stream_epoch();
        self.submitted
            .push((stream_epoch, input.input_id, envelope.clone()));
        let before = self.sim.state.clone();
        self.send(Event::Command {
            stream_epoch,
            input_id: input.input_id,
            envelope: Box::new(envelope),
        });
        self.late += 1;
        let refused = matches!(self.outcomes.get(&input), Some(CommandOutcome::NotSent(_)));
        assert!(refused, "{input:?} has no result");
        let queue = |state: &mirrorbridge_orchestrator::State| state.queued().count();
        assert_eq!(queue(&before), queue(&self.sim.state));
        assert_eq!(before.now_us(), self.sim.state.now_us());
    }

    /// Ends the session and checks that no command of it is left without a result.
    fn stop(&mut self) {
        if self.sim.state.session_inputs().is_none() {
            return;
        }
        self.sim.auto = Auto::ALL;
        self.send(Event::User {
            session_id: self.sim.session,
            event: UserEvent::Stop,
        });
        while self.sim.view().lifecycle != SessionLifecycle::Stopped {
            self.sim.now += 1_000 * MS;
            self.send(Event::Tick);
        }
        for (_, input_id, envelope) in &self.submitted {
            let input = InputIdentity {
                session_id: envelope.session_id,
                input_id: *input_id,
            };
            assert!(self.outcomes.contains_key(&input), "{input:?} is forgotten");
        }
        self.ended = Some(self.sim.session);
        self.next_late = self.sim.input_id;
    }

    fn restart(&mut self) {
        // Otherwise the running command would leave a doubt.
        self.answer(Delivery::BackendAcknowledged);
        self.stop();
        self.sim.session += 1;
        self.sim.input_id = 0;
        self.sim.answers_at = None;
        self.sim.now += 1;
        // Old frames and epochs mean nothing here.
        self.open();
    }

    fn go(&mut self, when: When) {
        match when {
            When::Now => {}
            When::Due(skip, later) => {
                for _ in 0..skip {
                    if let Some(at) = next_deadline(&self.sim.state) {
                        self.sim.now = self.sim.now.max(at);
                        self.send(Event::Tick);
                    }
                }
                if let Some(at) = next_deadline(&self.sim.state) {
                    self.sim.now = self.sim.now.max(at) + later;
                }
            }
            When::After(duration) => {
                let end = self.sim.now + duration;
                while let Some(at) = next_deadline(&self.sim.state).filter(|at| *at <= end) {
                    self.sim.now = self.sim.now.max(at);
                    self.send(Event::Tick);
                }
                self.sim.now = end;
            }
        }
    }

    fn apply(&mut self, (when, what): Step) {
        self.go(when);
        let text = |size: usize, spare: usize| {
            let mut text = String::with_capacity(size + spare);
            text.extend(std::iter::repeat_n('x', size));
            text
        };
        match what {
            What::Tick => self.send(Event::Tick),
            What::Tap => self.submit(None, tap()),
            What::Move => self.submit(None, motion()),
            What::Text(size, spare) => {
                let text = text(size, spare);
                self.submit(None, ControlCommand::Text { text });
            }
            What::Clipboard(size, spare) => {
                let text = text(size, spare);
                self.submit(None, ControlCommand::ClipboardWrite { text });
            }
            What::Pinch(spare) => {
                let mut contacts = Vec::with_capacity(2 + spare);
                for (phase, offset_ms) in [(Phase::Down, 0), (Phase::Up, 50)] {
                    contacts.push(Contact {
                        id: 0,
                        point: CENTER,
                        phase,
                        offset_ms,
                    });
                }
                self.submit(Some(1), ControlCommand::MultiTouch { contacts });
            }
            What::Repeat(age) => self.repeat(age),
            What::Late(count) => (0..count).for_each(|_| self.late()),
            What::Answer(delivery) => self.answer(delivery),
            What::Probe(answered) => self.serve_probe(answered),
            What::TransportClosed => self.send(self.of_stream(StreamEvent::TransportClosed)),
            What::Fatal => self.send(self.of_stream(StreamEvent::Fatal)),
            What::Pipeline(health) => {
                self.send(self.of_stream(StreamEvent::PipelineChanged(health)));
            }
            What::Frame => {
                let frame = self.sim.next_frame();
                self.send(self.of_stream(StreamEvent::FramePresented(frame)));
            }
            What::Dpi(value) => self.send(Event::Ui {
                session_id: self.sim.session,
                event: UiEvent::DpiChanged(dpi(value)),
            }),
            What::Reconnect => {
                if let Some(attempt_id) = self.sim.state.needed_attempt(Subsystem::Stream) {
                    self.send(Event::AttemptDue {
                        session_id: self.sim.session,
                        subsystem: Subsystem::Stream,
                        attempt_id,
                    });
                }
                // The receiver may also have started by itself. Then the phone comes back too.
                self.send(self.of_stream(StreamEvent::SenderConnected {
                    support: self.sim.support,
                    same_device: None,
                    appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
                }));
            }
            What::Stop => self.stop(),
            What::Restart => self.restart(),
        }
    }
}

thread_local! {
    /// The start of the first session is the same for every case.
    static OPENED: RefCell<Vec<World>> = const { RefCell::new(Vec::new()) };
}

fn world(choice: u8) -> World {
    OPENED.with_borrow_mut(|opened| {
        if opened.is_empty() {
            opened.extend([E1_ON_REQUEST, BOTH].map(World::new));
        }
        let mut world = opened[usize::from(choice & 1)].clone();
        let bit = |n: u8| choice & (1 << n) == 0;
        world.sim.auto = Auto {
            release: bit(1),
            read_geometry: bit(2),
            present: bit(3),
            stop_receiver: bit(4),
            ..Auto::ALL
        };
        world
    })
}

fn play(name: &str, focus: &Focus, judge: impl Fn(&World)) {
    let cases = setting("REVIEW_CASES", CASES);
    let seed = setting("REVIEW_SEED", SEED);
    check(
        file!(),
        seed,
        name,
        cases,
        case(focus),
        |(choice, steps)| {
            let mut world = world(choice);
            for step in steps {
                world.apply(step);
            }
            world.stop();
            judge(&world);
            Ok(())
        },
    );
}

/// The number belongs to 100,000 cases.
fn often(met: &Met, least: u32) {
    let cases = u64::from(setting("REVIEW_CASES", CASES));
    let least = u64::from(least) * cases / u64::from(CASES);
    met.at_least(u32::try_from(least).unwrap_or(u32::MAX));
}

/// CR-12. Over several sessions with the same numbers, every submitted command gets one
/// result under its own identity, however often it is repeated.
#[test]
fn p13_every_command_has_one_result_in_every_session() {
    let repeated = Met::new("a command was repeated");
    let crossed = Met::new("a command of an older session was repeated");
    let late = Met::new("a new command of an ended session arrived");
    let shared = Met::new("two sessions used the same number");
    let focus = Focus {
        commands: 6,
        answers: 3,
        stream: 1,
        sessions: 8,
        window: 1,
    };
    play("P13", &focus, |world| {
        repeated.count(world.repeated > 0);
        crossed.count(world.crossed > 0);
        late.count(world.late > 0);
        let first = |session_id| InputIdentity {
            session_id,
            input_id: 1,
        };
        let sessions = support::SESSION..=world.sim.session;
        let both = sessions.filter(|id| world.outcomes.contains_key(&first(*id)));
        shared.count(both.count() > 1);
    });
    often(&repeated, 40_000);
    often(&crossed, 15_000);
    often(&late, 25_000);
    often(&shared, 30_000);
}

/// CR-13. Whatever the window allocated, the state owns exactly the contents, and at most
/// 64 KiB of them.
#[test]
fn p14_the_queue_owns_no_spare_memory() {
    let large = Met::new("more than half of the limit waited");
    let filled = Met::new("something with contents waited");
    let focus = Focus {
        commands: 16,
        answers: 2,
        stream: 1,
        sessions: 1,
        window: 1,
    };
    play("P14", &focus, |world| {
        large.count(world.largest > MAX_QUEUED_BYTES / 2);
        filled.count(world.largest > 0);
    });
    often(&large, 3_000);
    often(&filled, 18_000);
}

/// CR-14. At the end of every transition, the stream of each request to the receiver still
/// exists, and the reducer waits for the report of each probe.
#[test]
fn p15_the_receiver_needs_every_request() {
    let prevented = Met::new("an event made a request pointless");
    let kept = Met::new("a request stayed next to an event");
    let focus = Focus {
        commands: 2,
        answers: 2,
        stream: 8,
        sessions: 1,
        window: 3,
    };
    play("P15", &focus, |world| {
        prevented.count(world.prevented > 0);
        kept.count(world.kept > 0);
    });
    often(&prevented, 1_500);
    often(&kept, 40_000);
}
