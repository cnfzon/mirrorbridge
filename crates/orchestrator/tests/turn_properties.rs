//! Random turns of a phone against the truth (CR-67, ADR-0034, ADR-0035), on the reducer alone.
//!
//! The model knows when the phone really turned and what every picture really shows. The state
//! knows only what it hears. G1: as long as a snapshot is in use, its picture is not older than any
//! turn that the state has heard of, unless the picture arrived after that and the old rule accepts
//! it (ADR-0005). G2: a picture that arrived before a report never gives positions (CR-67A), and
//! without positions it counts only with the whole evidence, by books of its own. G3: one turn on a static screen, with its evidence, ends with open input. And
//! 4 s after the last turn, nobody operates the phone with the geometry from before. G4: after
//! all turns, one more picture opens input with the right geometry, whatever happened before.
//!
//! Assumption: the first picture that shows a turn arrives before the next turn, or not at all. If
//! it does not arrive, no other picture from between the two is on its way at the next turn.
//! Otherwise nobody can tell the two apart (ADR-0034, limits). `RETRY_CASES` and `RETRY_SEED`
//! change the number of cases and the seed.
//!
//! What it cannot exclude is counted as "readings that are newer than the picture": the phone made
//! one more turn before the barrier had read it, and the state has not heard of that one yet
//! (KI-31). G1 shows that no such turn was heard. This was possible before ADR-0034 as well, and the
//! ADR has the numbers of both.
//!
//! Not generated, and tested with fixed examples in `turn_evidence.rs`: answers that take time, a new
//! stream or connection between the two, missing metrics, square pictures and a stream that is
//! `Limited`.

#[path = "support/runner.rs"]
mod runner;
mod support;

use mirrorbridge_contracts::{BackendEventKind, CoordinateMode, Orientation};
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    next_deadline, ControlEvent, Crop, Event, Frame, StreamEvent, TransformValidity,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use runner::{check_in_parts, Counts};
use support::{landscape, portrait, Sim, LANDSCAPE_FRAME, MS, PORTRAIT_FRAME};

const S: u64 = 1_000 * MS;
/// After a turn with its evidence, input is open again within this time.
const REOPENS: u64 = 4 * S;

const fn is_landscape(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::LandscapeLeft | Orientation::LandscapeRight
    )
}

/// What the backend says about a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    Once,
    Twice,
    /// The event is lost, and the channel says that one is.
    Lost,
    Never,
}

#[derive(Debug, Clone, Copy)]
struct Turn {
    /// Since the turn before this one, and more than a picture needs.
    after_us: u64,
    to: Orientation,
    told: Told,
    /// From the turn until the backend sees it, and from there until the state reads the channel.
    seen_us: u64,
    read_us: u64,
    /// From the turn until the backend reads the new size and the new orientation.
    metrics_us: u64,
    orientation_us: u64,
    /// The program stands still from the turn on, and hears everything at once after that.
    stall_us: u64,
    /// The picture of this turn never arrives.
    is_dropped: bool,
    /// In one batch, the report is heard before the picture.
    is_first: bool,
}

#[derive(Debug, Clone)]
struct Case {
    mode: CoordinateMode,
    /// From the phone to the screen, for every picture.
    latency_us: u64,
    turns: Vec<Turn>,
    /// Pictures of something that moves, at these times.
    others: Vec<u64>,
}

fn short() -> impl Strategy<Value = u64> {
    prop_oneof![
        3 => select(vec![0, 1, 20 * MS, 49 * MS, 50 * MS, 51 * MS]),
        2 => 0..60 * MS,
        1 => 0..700 * MS,
    ]
}

fn turn() -> impl Strategy<Value = Turn> {
    let to = select(vec![
        Orientation::Portrait,
        Orientation::PortraitUpsideDown,
        Orientation::LandscapeLeft,
        Orientation::LandscapeRight,
    ]);
    let told = prop_oneof![
        6 => Just(Told::Once),
        1 => Just(Told::Twice),
        1 => Just(Told::Lost),
        2 => Just(Told::Never),
    ];
    let after = prop_oneof![1 => 0..S, 2 => 5 * S..7 * S];
    let read = prop_oneof![4 => short(), 1 => S - 2..S + 2];
    let stall = prop_oneof![1 => Just(0), 1 => 0..200 * MS];
    // Mostly, the size and the orientation change together.
    let window = prop_oneof![
        3 => short().prop_map(|us| (us, us)),
        1 => (short(), short()),
    ];
    (
        (after, to, told),
        (short(), read, window),
        (stall, prop::bool::weighted(0.1), any::<bool>()),
    )
        .prop_map(|(turn, times, heard)| Turn {
            after_us: turn.0,
            to: turn.1,
            told: turn.2,
            seen_us: times.0,
            read_us: times.1,
            metrics_us: times.2 .0,
            orientation_us: times.2 .1,
            stall_us: heard.0,
            is_dropped: heard.1,
            is_first: heard.2,
        })
}

fn case() -> impl Strategy<Value = Case> {
    let mode = select(vec![
        CoordinateMode::Absolute,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
        CoordinateMode::Relative,
    ]);
    let others = prop_oneof![3 => Just(Vec::new()), 1 => vec(0..15 * S, 1..6)];
    (mode, 1..200 * MS, vec(turn(), 1..5), others).prop_map(|(mode, latency_us, turns, others)| {
        Case {
            mode,
            latency_us,
            turns,
            others,
        }
    })
}

/// Something that the phone, the backend or the stream does at a time.
#[derive(Debug, Clone, Copy)]
enum Act {
    Metrics(Orientation),
    Interface(Orientation),
    Send(Told),
    /// The state reads the channel, before the pictures of the same moment or after them.
    Read,
    /// A picture of this moment arrives.
    Picture {
        taken_us: u64,
    },
}

/// A picture on the screen, and what it really shows.
#[derive(Debug, Clone, Copy)]
struct Shown {
    taken_us: u64,
    received_us: u64,
}

/// Books about the evidence, by the words of ADR-0034 and without a look into the state.
#[derive(Debug, Default)]
struct Books {
    /// What was read from the channel since the last snapshot, and when: the time at which the
    /// backend saw the only change, or that there is more than one, or a loss.
    reports: Vec<(u64, Option<u64>)>,
    /// When the picture turned last between portrait and landscape, until a report used it.
    turned_us: Option<u64>,
}

struct World {
    sim: Sim,
    mode: CoordinateMode,
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
    /// Every turn of the phone: when, and where to.
    truth: Vec<(u64, Orientation)>,
    /// The turns that are in the channel, and those that the state has heard of with the time.
    sent: Vec<(u64, Option<u64>)>,
    heard: Vec<(u64, u64)>,
    shown: Shown,
    books: Books,
    epoch: Option<u64>,
    next_probe: u64,
}

impl World {
    fn new(case: &Case) -> Self {
        let mut sim = Sim::active(case.mode);
        sim.wait(MS);
        let (sender, receiver) = backend_events(sim.session, sim.control_epoch());
        let received_us = sim.last_frame.expect("a picture").received_us;
        let epoch = sim.state.geometry().map(|s| s.geometry_epoch());
        Self {
            mode: case.mode,
            sender,
            receiver,
            truth: vec![(0, Orientation::Portrait)],
            sent: Vec::new(),
            heard: Vec::new(),
            shown: Shown {
                taken_us: received_us,
                received_us,
            },
            books: Books::default(),
            epoch,
            next_probe: sim.now + 200 * MS,
            sim,
        }
    }

    fn at(&self, at_us: u64) -> Orientation {
        let before = self.truth.iter().rfind(|(since, _)| *since <= at_us);
        before.expect("it began").1
    }

    fn set_metrics(&mut self, orientation: Orientation) {
        let window = if is_landscape(orientation) {
            landscape()
        } else {
            portrait()
        };
        self.sim.metrics = self.sim.metrics.map(|_| window);
    }

    fn picture(&mut self, shown: Shown) -> Vec<Event> {
        let is_wide = is_landscape(self.at(shown.taken_us));
        let was_wide = is_landscape(self.at(self.shown.taken_us));
        let sim = &mut self.sim;
        let size = if is_wide {
            LANDSCAPE_FRAME
        } else {
            PORTRAIT_FRAME
        };
        sim.revision += u64::from(is_wide != was_wide);
        sim.frame_size = size;
        sim.crop = Crop {
            left_px: 0,
            top_px: 0,
            size,
        };
        let frame = Frame {
            received_us: shown.received_us,
            ..sim.next_frame()
        };
        sim.last_frame = Some(frame);
        let (session_id, stream_epoch) = (sim.session, sim.stream_epoch());
        let event = |event| Event::Stream {
            session_id,
            stream_epoch,
            event,
        };
        if is_wide != was_wide {
            self.books.turned_us = Some(shown.received_us);
        }
        self.shown = shown;
        let revision = frame.geometry_revision;
        vec![
            event(StreamEvent::GeometryRevised { revision }),
            event(StreamEvent::FramePresented(frame)),
        ]
    }

    fn read_channel(&mut self) -> Event {
        let now = self.sim.now;
        let sent = std::mem::take(&mut self.sent);
        if let Some((first_us, _)) = sent.first() {
            let times: Vec<_> = sent.iter().filter_map(|(_, seen_us)| *seen_us).collect();
            // A loss, or an event that waited for a second.
            let is_whole = times.len() == sent.len() && now < first_us.max(&times[0]) + S;
            let report = (is_whole && times.len() == 1).then(|| times[0]);
            self.books.reports.push((now, report));
        }
        self.heard.extend(sent.iter().map(|(turn, _)| (*turn, now)));
        Event::Control {
            session_id: self.sim.session,
            control_epoch: self.sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(self.receiver.read())),
        }
    }

    /// Everything that happens in one turn of the program.
    fn acts(&mut self, acts: &[(u64, u64, Act)], is_first: bool) {
        let (mut pictures, mut reads) = (Vec::new(), Vec::new());
        for (at_us, turned_us, act) in acts {
            match *act {
                Act::Metrics(to) => self.set_metrics(to),
                Act::Interface(to) => self.sim.orientation = self.sim.orientation.map(|_| to),
                Act::Send(told) => {
                    for _ in 0..if told == Told::Twice { 2 } else { 1 } {
                        if told == Told::Lost {
                            self.sender.report_lost(1);
                            self.sent.push((*turned_us, None));
                        } else {
                            self.sender.send(BackendEventKind::GeometryChanged, *at_us);
                            self.sent.push((*turned_us, Some(*at_us)));
                        }
                    }
                }
                Act::Read => reads.push(()),
                Act::Picture { taken_us } => {
                    let received_us = *at_us;
                    pictures.extend(self.picture(Shown {
                        taken_us,
                        received_us,
                    }));
                }
            }
        }
        let mut reads: Vec<_> = reads.iter().map(|()| self.read_channel()).collect();
        let events = if is_first {
            reads.extend(pictures);
            reads
        } else {
            pictures.extend(reads);
            pictures
        };
        if !events.is_empty() {
            self.sim.send_batch(events);
        }
    }

    /// Time passes, with a healthy sender and a heartbeat every second.
    fn run_until(&mut self, end: u64, counts: &Counts) -> Result<(), TestCaseError> {
        while self.sim.now < end {
            let deadline = next_deadline(&self.sim.state).unwrap_or(end);
            let next = end.min(self.next_probe).min(deadline);
            self.sim.wait(next.saturating_sub(self.sim.now));
            if self.sim.now >= self.next_probe {
                self.sim.probe(0);
                self.next_probe = self.sim.now + 200 * MS;
            }
            self.check(counts)?;
        }
        Ok(())
    }

    /// Looks at a snapshot that is new.
    fn check(&mut self, counts: &Counts) -> Result<(), TestCaseError> {
        let Some(snapshot) = self.sim.state.geometry().copied() else {
            return Ok(());
        };
        let Shown {
            taken_us,
            received_us,
        } = self.shown;
        let wide = snapshot.frame_size() == LANDSCAPE_FRAME;
        prop_assert_eq!(wide, is_landscape(self.at(taken_us)));
        // G1.
        for (turned_us, heard_us) in &self.heard {
            let is_new = taken_us >= *turned_us;
            prop_assert!(
                is_new || received_us > *heard_us,
                "the turn of {turned_us} was heard at {heard_us}, and the picture is from {taken_us}"
            );
        }
        if self.epoch.replace(snapshot.geometry_epoch()) == Some(snapshot.geometry_epoch()) {
            return Ok(());
        }
        // G2.
        let books = std::mem::take(&mut self.books);
        let report = books.reports.iter().find(|(at, _)| received_us <= *at);
        let is_older = report.is_some();
        if let Some((_, seen_us)) = report {
            // Also a report from before the picture makes two changes.
            prop_assert_eq!(books.reports.len(), 1, "{:?}", books.reports);
            let turned_us = books.turned_us.filter(|_| seen_us.is_some());
            prop_assert!(turned_us > *seen_us, "{:?}", books.reports);
            // The phone could have turned again without a report, and nothing would show it.
            prop_assert_eq!(self.mode, CoordinateMode::Relative, "before the report");
        }
        if books.reports.is_empty() {
            self.books.turned_us = books.turned_us;
        }
        let is_valid = snapshot.validity() == TransformValidity::Valid;
        if is_valid {
            prop_assert_eq!(wide, snapshot.orientation().is_some_and(is_landscape));
        }
        let (shown, now) = (self.at(taken_us), self.at(self.sim.now));
        let is_newer = is_valid && shown != now && snapshot.orientation() == Some(now);
        counts.count("readings that are newer than the picture", is_newer);
        counts.count("snapshots", true);
        counts.count("with the picture from before the report", is_older);
        let has_positions = self.mode != CoordinateMode::Relative;
        counts.count("snapshots with positions", has_positions && is_valid);
        Ok(())
    }
}

/// Whether one turn has to end with open input, without another picture.
fn has_evidence(turn: &Turn, mode: CoordinateMode, latency_us: u64, before: Orientation) -> bool {
    // The first reading comes 50 ms after the picture. If it is still the old one, the picture is
    // not enough. Neither is it if a heartbeat finds only one half of the change before.
    let is_whole = turn.metrics_us == turn.orientation_us;
    let is_in_time = is_whole && turn.metrics_us < latency_us + 50 * MS;
    let is_read = mode == CoordinateMode::Relative || is_in_time;
    let changes_shape = is_landscape(before) != is_landscape(turn.to);
    let heard_us = turn.seen_us + turn.read_us;
    let is_after_the_report = heard_us.max(turn.stall_us) < latency_us;
    let is_proven = match turn.told {
        // Without positions, it is enough that the picture comes after the change.
        Told::Once if mode == CoordinateMode::Relative => {
            turn.seen_us < latency_us && turn.read_us.max(turn.stall_us) < S
        }
        Told::Never => true,
        Told::Once | Told::Twice | Told::Lost => is_after_the_report,
    };
    changes_shape && !turn.is_dropped && is_proven && is_read
}

fn run(case: &Case, counts: &Counts) -> Result<(), TestCaseError> {
    let mut world = World::new(case);
    let start = world.sim.now;
    // What happens: when, for which turn, and what. And when the state can hear of it.
    let mut acts: Vec<(u64, u64, Act)> = Vec::new();
    let mut stalls = Vec::new();
    let mut ends = Vec::new();
    let mut now = start;
    let mut before = Orientation::Portrait;
    let mut window = (now, now);
    for turn in &case.turns {
        now += turn.after_us + case.latency_us + 1;
        if turn.to == before {
            continue;
        }
        world.truth.push((now, turn.to));
        // The values never go back to an older turn.
        window.0 = window.0.max(now + turn.metrics_us);
        window.1 = window.1.max(now + turn.orientation_us);
        acts.push((window.0, now, Act::Metrics(turn.to)));
        acts.push((window.1, now, Act::Interface(turn.to)));
        if turn.told != Told::Never {
            let seen_us = now + turn.seen_us;
            acts.push((seen_us, now, Act::Send(turn.told)));
            acts.push((seen_us + turn.read_us, now, Act::Read));
        }
        if !turn.is_dropped {
            acts.push((now + case.latency_us, now, Act::Picture { taken_us: now }));
        }
        stalls.push((now, now + turn.stall_us, turn.is_first));
        ends.push((now, has_evidence(turn, case.mode, case.latency_us, before)));
        before = turn.to;
    }
    let loses_pictures = case.turns.iter().any(|turn| turn.is_dropped);
    for other in &case.others {
        let taken_us = start + other;
        let is_on_its_way = |(turned_us, _): &(u64, bool)| {
            taken_us < *turned_us && *turned_us <= taken_us + case.latency_us
        };
        // With both, the first picture of one turn could look like the picture of the next one.
        if loses_pictures && ends.iter().any(is_on_its_way) {
            continue;
        }
        acts.push((taken_us + case.latency_us, 0, Act::Picture { taken_us }));
    }
    acts.sort_by_key(|(at_us, ..)| *at_us);
    // Every turn of the program hears what happened since the one before.
    let hears = |at_us: u64| {
        let stall = stalls
            .iter()
            .rfind(|(from, until, _)| (*from..*until).contains(&at_us));
        stall.map_or(at_us, |(_, until, _)| *until)
    };
    let order = |at_us: u64| {
        stalls
            .iter()
            .rfind(|(from, ..)| *from <= at_us)
            .is_some_and(|s| s.2)
    };
    let mut marks: Vec<u64> = acts.iter().map(|(at_us, ..)| hears(*at_us)).collect();
    marks.extend(ends.iter().map(|(at_us, _)| *at_us));
    marks.extend(ends.iter().map(|(at_us, _)| at_us + REOPENS));
    marks.sort_unstable();
    marks.dedup();
    // If nobody reports a turn and its picture is lost as well, nobody can know of it (KI-31).
    let is_lost = |turn: &Turn| turn.is_dropped && turn.told == Told::Never;
    let is_blind = case.turns.iter().any(is_lost);
    let mut acts = acts.as_slice();
    let mut was_open = vec![false; ends.len()];
    for mark in marks {
        let stall = stalls.iter().find(|(_, until, _)| *until == mark);
        if let Some((from, ..)) = stall.filter(|(from, until, _)| from < until) {
            world.run_until(*from, counts)?;
            world.sim.now = world.sim.now.max(mark);
        } else {
            world.run_until(mark, counts)?;
        }
        for (index, (at_us, _)) in ends.iter().enumerate() {
            if *at_us == mark {
                // Nothing is left of the turn before, neither news nor an old reading.
                let is_quiet = index == 0 || at_us - ends[index - 1].0 >= REOPENS;
                // And the picture of that one is on the screen.
                let (shown_us, truth_us) = (world.shown.taken_us, at_us - 1);
                let is_shown = world.at(shown_us) == world.at(truth_us);
                was_open[index] = world.sim.is_open() && is_quiet && is_shown;
            }
        }
        let count = acts
            .iter()
            .take_while(|(at_us, ..)| hears(*at_us) <= mark)
            .count();
        let (due, later) = acts.split_at(count);
        acts = later;
        world.acts(due, order(mark));
        world.check(counts)?;
        // G3.
        for (index, (at_us, is_proven)) in ends.iter().enumerate() {
            let next_us = ends
                .get(index + 1)
                .map_or(u64::MAX, |(next_us, _)| *next_us);
            if mark != at_us + REOPENS || next_us < mark {
                continue;
            }
            // Whatever happened before: nobody can tap at the wrong place any more.
            let is_open = world.sim.is_open();
            if is_open && world.mode != CoordinateMode::Relative {
                let snapshot = world.sim.state.geometry().expect("open");
                let shown = world.at(world.shown.taken_us);
                prop_assert_eq!(snapshot.orientation(), Some(world.at(mark)));
                prop_assert!(is_blind || shown == world.at(mark), "shows {shown:?}");
            }
            if case.others.is_empty() && was_open[index] {
                counts.count("turns on a static screen", true);
                counts.count("turns that need another picture", !is_open);
                counts.count("turns with their evidence", *is_proven);
                let causes = world.sim.causes();
                prop_assert!(is_open || !is_proven, "{:?}", causes);
            }
        }
    }
    // G4.
    let (now, was_open) = (world.sim.now, world.sim.is_open());
    world.acts(&[(now, 0, Act::Picture { taken_us: now })], true);
    world.run_until(now + 300 * MS, counts)?;
    prop_assert!(world.sim.is_open(), "{:?}", world.sim.causes());
    if world.mode != CoordinateMode::Relative {
        let snapshot = world.sim.state.geometry().expect("open");
        prop_assert_eq!(snapshot.orientation(), Some(world.at(now)));
        prop_assert_eq!(snapshot.validity(), TransformValidity::Valid);
    }
    counts.count("stories that one more picture opens", !was_open);
    Ok(())
}

#[test]
fn g1_to_g4_the_picture_is_never_older_than_what_was_heard() {
    check_in_parts(
        file!(),
        "G1 to G4",
        0,
        case,
        |case, counts| run(&case, counts),
        &[
            ("snapshots", 110_000),
            ("with the picture from before the report", 3_500),
            ("snapshots with positions", 110_000),
            ("turns on a static screen", 55_000),
            ("turns with their evidence", 16_000),
            ("turns that need another picture", 38_000),
            ("stories that one more picture opens", 1),
        ],
    );
}
