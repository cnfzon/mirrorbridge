//! Properties of the probe schedule (P1B-3, step S1): 100,000 random cases each, with a
//! fixed seed, and one long replay.
//!
//! A case is a receiver and up to 40 steps. A step moves the clock, delivers something
//! that a receiver, a user or an iPhone can cause, or delivers something wrong: an
//! answer from an old epoch, an answer twice, a time in the future. `Observer` keeps its
//! own simple record of what happened, and never asks the reducer for it.
//!
//! `Sim::step` also checks the invariants of the state after every transition.

#[path = "support/runner.rs"]
mod runner;
#[path = "support/stream_model.rs"]
mod stream_model;
mod support;

use std::collections::BTreeSet;
use std::time::Instant;

use mirrorbridge_contracts::{
    CoordinateMode, ErrorKind, SessionLifecycle, StreamEligibility, StreamState,
};
use mirrorbridge_orchestrator::{
    next_deadline, Effect, Event, EvidenceSupport, EvidenceView, PartState, PipelineHealth,
    PipelineReport, Refusal, StreamEvent, Subsystem, UiEvent, UserEvent, MAX_EFFECTS,
    PROBE_INTERVAL_US, SLOW_PROBE_US,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use runner::Met;
use stream_model::{Fate, Model};
use support::{dpi, motion, Sim, BOTH, E1, E1_ON_REQUEST, E2, MS};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B31;
const MAX_STEPS: usize = 40;

fn check<S: Strategy>(name: &str, strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: std::fmt::Debug,
{
    runner::check(file!(), SEED, name, CASES, strategy, test);
}

#[derive(Debug, Clone, Copy)]
enum Step {
    /// The loop wakes up at every deadline.
    Wait(u64),
    /// The loop sleeps and wakes up once.
    Jump(u64),
    /// The requested probe left this long ago, but not before its request.
    Leave(u64),
    /// The next probe is requested, leaves at once and is answered after this time.
    Serve(u64),
    /// The next probe leaves, and the pipeline has a short problem after the first
    /// time. The answer comes after the second time.
    Cross(u64, u64),
    /// A probe that this epoch sent is answered. 0 is the newest one.
    Answer(usize),
    /// An answer, a sending or a message of an earlier epoch.
    OldEpoch(usize),
    /// A message that arrived this long ago.
    Message(u64),
    /// A complete frame whose last byte arrived this long ago.
    Frame(u64),
    FramesMissing,
    Pipeline(PipelineHealth),
    /// An item that has waited for this long, in one of the three places.
    Waiting(u8, u64),
    /// Something with a time in the future.
    Future(u64),
    Dpi(u32),
    /// The reconnect starts, if one is needed, and an iPhone connects.
    Reconnect,
    TransportClosed,
}

fn time() -> impl Strategy<Value = u64> {
    prop_oneof![
        4 => 0..=300 * MS,
        2 => select(vec![
            1,
            MS,
            SLOW_PROBE_US - 1,
            SLOW_PROBE_US,
            SLOW_PROBE_US + 1,
            PROBE_INTERVAL_US - 1,
            PROBE_INTERVAL_US,
            PROBE_INTERVAL_US + 1,
            999_999,
            1_000_000,
            1_999_999,
            2_000_000,
        ]),
        1 => 0..=2_500 * MS,
    ]
}

fn a_step() -> impl Strategy<Value = Step> {
    use PipelineHealth::{Healthy, Impaired, Unknown};
    prop_oneof![
        6 => time().prop_map(Step::Wait),
        2 => time().prop_map(Step::Jump),
        4 => (0..=400 * MS).prop_map(Step::Leave),
        9 => (0..=80 * MS).prop_map(Step::Serve),
        2 => time().prop_map(Step::Serve),
        2 => (0..=90 * MS, 0..=90 * MS).prop_map(|(before, after)| Step::Cross(before, after)),
        5 => (0..5_usize).prop_map(Step::Answer),
        2 => (0..8_usize).prop_map(Step::OldEpoch),
        3 => (0..=300 * MS).prop_map(Step::Message),
        4 => (0..=300 * MS).prop_map(Step::Frame),
        1 => Just(Step::FramesMissing),
        3 => select(vec![Healthy, Healthy, Healthy, Impaired, Unknown]).prop_map(Step::Pipeline),
        1 => (0..3_u8, 0..=300 * MS).prop_map(|(place, ago)| Step::Waiting(place, ago)),
        1 => (1..=u64::MAX / 2).prop_map(Step::Future),
        2 => select(vec![96, 120, 144]).prop_map(Step::Dpi),
        3 => Just(Step::Reconnect),
        1 => Just(Step::TransportClosed),
    ]
}

type Case = (EvidenceSupport, bool, Vec<Step>);

fn case() -> impl Strategy<Value = Case> {
    // `open`: input is open at the beginning.
    let support = prop_oneof![4 => Just(E1_ON_REQUEST), 2 => Just(BOTH), 1 => Just(E2)];
    let steps = vec(a_step(), 1..=MAX_STEPS);
    (support, prop::bool::weighted(0.7), steps)
}

/// What really happened to a probe, as the receiver knows it.
#[derive(Debug, Clone, Copy)]
struct Sent {
    epoch: u64,
    id: u64,
    sent_us: u64,
    answered: bool,
    /// Answered in less than 250 ms.
    fast: bool,
}

/// Plays a case and keeps its own record.
#[derive(Clone)]
struct Observer {
    sim: Sim,
    support: EvidenceSupport,
    sent: Vec<Sent>,
    /// Every request: its time, epoch and ID.
    requests: Vec<(u64, u64, u64)>,
    /// The newest evidence of the epoch that the receiver delivered.
    evidence_us: u64,
    /// When the stream closed input the last time.
    closed_us: u64,
    was_closed: bool,
    seen: usize,
}

impl Observer {
    fn new(support: EvidenceSupport, open: bool) -> Self {
        let mut sim = Sim::new(CoordinateMode::Relative);
        sim.support = support;
        sim.verify(support::ALL_VERIFIED);
        sim.start(Some(support::target()));
        sim.connect_sender(None);
        let mut observer = Self {
            evidence_us: sim.now,
            closed_us: sim.now,
            sim,
            support,
            sent: Vec::new(),
            requests: Vec::new(),
            was_closed: true,
            seen: 0,
        };
        observer.look();
        if open {
            observer.play(Step::Pipeline(PipelineHealth::Healthy));
            observer.play(Step::Frame(0));
            for _ in 0..3 {
                observer.play(Step::Serve(0));
                observer.play(Step::Message(0));
                observer.play(Step::Wait(PROBE_INTERVAL_US));
            }
            observer.play(Step::Serve(0));
            observer.play(Step::Message(0));
            observer.sim.confirm();
            observer.look();
            assert!(observer.sim.is_open(), "{:?}", observer.sim.causes());
        }
        observer
    }

    fn view(&self) -> Option<EvidenceView> {
        self.sim.state.evidence_view()
    }

    fn requested(&self) -> Option<u64> {
        self.view().and_then(|view| view.requested_probe)
    }

    /// Notes the requests and the closures since the last look.
    fn look(&mut self) {
        for (at, effect) in &self.sim.log[self.seen..] {
            if let Effect::SendProbe {
                stream_epoch,
                probe_id,
                ..
            } = effect
            {
                self.requests.push((*at, *stream_epoch, *probe_id));
            }
        }
        self.seen = self.sim.log.len();
        let closed = self
            .sim
            .state
            .stream_conditions()
            .is_none_or(|c| c.assess().eligibility == StreamEligibility::Closed);
        let gate_closed = self
            .sim
            .has(mirrorbridge_orchestrator::ClosingCause::StreamStale);
        if (closed || gate_closed) && !self.was_closed {
            self.closed_us = self.sim.now;
        }
        self.was_closed = closed || gate_closed;
    }

    fn step(&mut self, event: Event) {
        self.sim.send(event);
        self.look();
    }

    fn stream(&mut self, event: StreamEvent) {
        self.stream_of(self.sim.stream_epoch(), event);
    }

    fn stream_of(&mut self, stream_epoch: u64, event: StreamEvent) {
        self.step(Event::Stream {
            session_id: self.sim.session,
            stream_epoch,
            event,
        });
    }

    /// Lets the time pass. A closure is seen at its own time.
    fn wait(&mut self, duration: u64) {
        let end = self.sim.now + duration;
        while let Some(at) = next_deadline(&self.sim.state).filter(|at| *at <= end) {
            self.sim.now = at.max(self.sim.now);
            self.step(Event::Tick);
        }
        self.sim.now = end;
        self.step(Event::Tick);
    }

    fn leave(&mut self, ago: u64) -> Option<u64> {
        let id = self.requested()?;
        let requested_us = self.requests.iter().rev().find(|r| r.2 == id)?.0;
        let sent_us = self.sim.now.saturating_sub(ago).max(requested_us);
        self.stream(StreamEvent::ProbeSent {
            probe_id: id,
            sent_us,
        });
        self.sent.push(Sent {
            epoch: self.sim.stream_epoch(),
            id,
            sent_us,
            answered: false,
            fast: false,
        });
        Some(id)
    }

    fn answer(&mut self, id: u64) {
        // An answer counts if its probe is one of the 4 newest ones, and no newer one
        // was answered before.
        let epoch = self.sim.stream_epoch();
        let connected = self.view().is_some();
        let of_epoch: Vec<usize> = (0..self.sent.len())
            .filter(|i| self.sent[*i].epoch == epoch)
            .collect();
        let newest = &of_epoch[of_epoch.len().saturating_sub(4)..];
        let answered = of_epoch.iter().rev().find(|i| self.sent[**i].answered);
        let counts = connected
            && newest
                .iter()
                .any(|i| self.sent[*i].id == id && answered.is_none_or(|last| i > last));
        self.stream(StreamEvent::ProbeAnswered { probe_id: id });
        if let Some(probe) = self.sent.iter_mut().find(|p| p.id == id) {
            if counts {
                probe.answered = true;
                probe.fast = self.sim.now - probe.sent_us < SLOW_PROBE_US;
                self.evidence_us = self.evidence_us.max(probe.sent_us);
            }
        }
    }

    /// Everything of a `Serve` or a `Cross` before the answer. Waits for the next request.
    fn serve(&mut self, step: Step) -> Option<u64> {
        if self.support.probe_answers && self.requested().is_none() {
            self.wait(PROBE_INTERVAL_US);
        }
        let id = self.leave(0)?;
        match step {
            Step::Serve(latency) => self.wait(latency),
            Step::Cross(before, after) => {
                self.wait(before);
                self.stream(StreamEvent::PipelineChanged(PipelineHealth::Impaired));
                self.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
                self.wait(after);
            }
            _ => {}
        }
        Some(id)
    }

    fn play(&mut self, step: Step) {
        let now = self.sim.now;
        match step {
            Step::Wait(duration) => self.wait(duration),
            Step::Jump(duration) => {
                // The closure counts from its deadline, although nobody looked then.
                let mut punctual = self.clone();
                punctual.wait(duration);
                self.sim.now += duration;
                self.step(Event::Tick);
                self.closed_us = punctual.closed_us;
            }
            Step::Leave(ago) => {
                self.leave(ago);
            }
            Step::Serve(_) | Step::Cross(..) => {
                if let Some(id) = self.serve(step) {
                    self.answer(id);
                }
            }
            Step::Answer(back) => {
                let epoch = self.sim.stream_epoch();
                let mut ids = self.sent.iter().rev().filter(|p| p.epoch == epoch);
                if let Some(id) = ids.nth(back).map(|p| p.id) {
                    self.answer(id);
                }
            }
            Step::OldEpoch(back) => {
                for (stream_epoch, event) in self.old_events(back) {
                    self.stream_of(stream_epoch, event);
                }
            }
            Step::Message(ago) => {
                let received_us = (now - ago).max(self.evidence_us);
                let connected = self.view().is_some();
                self.stream(StreamEvent::PeriodicMessage { received_us });
                if connected && self.support.periodic_messages {
                    self.evidence_us = received_us;
                }
            }
            Step::Frame(ago) => {
                let mut frame = self.sim.next_frame();
                frame.received_us = now - ago;
                let connected = self.view().is_some();
                self.sim.present_frame(frame);
                self.look();
                if connected {
                    self.evidence_us = self.evidence_us.max(now - ago);
                }
            }
            Step::FramesMissing => self.stream(StreamEvent::FramesMissing),
            Step::Pipeline(health) => self.stream(StreamEvent::PipelineChanged(health)),
            Step::Waiting(place, ago) => {
                let since = |wanted| (place == wanted).then_some(now - ago);
                self.stream(StreamEvent::PipelineReported(PipelineReport {
                    decoder: PartState::Working,
                    renderer: PartState::Working,
                    queue_over_limit: false,
                    partial_since_us: since(0),
                    undecoded_since_us: since(1),
                    unpresented_since_us: since(2),
                }));
            }
            Step::Future(ahead) => {
                let later = now.saturating_add(ahead);
                self.stream(StreamEvent::PeriodicMessage { received_us: later });
                if let Some(probe_id) = self.requested() {
                    self.stream(StreamEvent::ProbeSent {
                        probe_id,
                        sent_us: later,
                    });
                }
            }
            Step::Dpi(value) => {
                self.sim.ui(UiEvent::DpiChanged(dpi(value)));
                self.look();
            }
            Step::Reconnect => {
                if self.view().is_none() {
                    if self.sim.state.needed_attempt(Subsystem::Stream).is_some() {
                        self.sim.attempt(Subsystem::Stream);
                    }
                    self.look();
                    self.sim.connect_sender(None);
                    if self.view().is_none() {
                        return; // The stream has failed for good.
                    }
                    self.evidence_us = self.sim.now;
                    self.closed_us = self.sim.now;
                    self.was_closed = true;
                    self.look();
                    self.stream(StreamEvent::PipelineChanged(PipelineHealth::Healthy));
                }
            }
            Step::TransportClosed => self.stream(StreamEvent::TransportClosed),
        }
    }

    /// Events about a probe of an earlier epoch, in its own epoch and with the current
    /// one by mistake.
    fn old_events(&self, back: usize) -> Vec<(u64, StreamEvent)> {
        let epoch = self.sim.stream_epoch();
        let mut old = self.requests.iter().rev().filter(|r| r.1 != epoch);
        let Some((_, old_epoch, probe_id)) = old.nth(back).copied() else {
            return Vec::new();
        };
        let now = self.sim.now;
        let answer = StreamEvent::ProbeAnswered { probe_id };
        let sent = StreamEvent::ProbeSent {
            probe_id,
            sent_us: now,
        };
        let message = StreamEvent::PeriodicMessage { received_us: now };
        let healthy = StreamEvent::PipelineChanged(PipelineHealth::Healthy);
        vec![
            (old_epoch, sent),
            (old_epoch, answer),
            (old_epoch, message),
            (old_epoch, healthy),
            (old_epoch, StreamEvent::FramesMissing),
            (epoch, sent),
            (epoch, answer),
        ]
    }
}

#[test]
fn p1_evidence_never_gets_older_or_newer_than_what_arrived() {
    let moved = Met::new("evidence moved forward");
    let late = Met::new("an answer was older than the newest evidence");
    check("S1-P1 evidence time", case(), |(support, open, steps)| {
        let mut o = Observer::new(support, open);
        for step in steps {
            let (epoch, before) = (o.sim.stream_epoch(), o.view());
            let answered = o.sent.iter().filter(|p| p.answered).count();
            o.play(step);
            let Some(after) = o.view() else { continue };
            if let Some(before) = before.filter(|_| epoch == o.sim.stream_epoch()) {
                prop_assert!(after.evidence_us >= before.evidence_us);
                moved.count(after.evidence_us > before.evidence_us);
                let more = o.sent.iter().filter(|p| p.answered).count() > answered;
                late.count(more && after.evidence_us == before.evidence_us);
            }
            prop_assert_eq!(after.evidence_us, o.evidence_us, "the time of the sending");
            prop_assert!(after.evidence_us <= o.sim.now);
        }
        Ok(())
    });
    moved.at_least(100_000);
    late.at_least(1_000);
}

#[test]
fn p2_an_old_epoch_changes_nothing() {
    let injected = Met::new("an event of an old epoch arrived");
    check("S1-P2 old epochs", case(), |(support, open, steps)| {
        let mut o = Observer::new(support, open);
        for step in steps {
            o.play(step);
            for (stream_epoch, event) in o.old_events(0) {
                let before = o.sim.state.clone();
                let log = o.sim.log.len();
                o.stream_of(stream_epoch, event);
                injected.count(true);
                prop_assert!(o.sim.state.same_core(&before), "{:?}", event);
                prop_assert_eq!(o.sim.log.len(), log);
            }
        }
        Ok(())
    });
    injected.at_least(100_000);
}

#[test]
fn p3_a_second_answer_does_not_count() {
    let twice = Met::new("an answer arrived twice");
    let useful = Met::new("the first one had counted for the reopening");
    check("S1-P3 duplicates", case(), |(support, open, steps)| {
        let mut o = Observer::new(support, open);
        for step in steps {
            let before = o.view().and_then(|view| view.fast_probes);
            o.play(step);
            let epoch = o.sim.stream_epoch();
            let after = o.view().and_then(|view| view.fast_probes);
            let answered = o.sent.iter().filter(|p| p.epoch == epoch && p.answered);
            let ids: Vec<u64> = answered.map(|p| p.id).collect();
            for probe_id in ids.into_iter().rev().take(3) {
                let state = o.sim.state.clone();
                o.stream(StreamEvent::ProbeAnswered { probe_id });
                twice.count(true);
                prop_assert!(o.sim.state.same_core(&state));
            }
            useful.count(after > before && before.is_some());
        }
        Ok(())
    });
    twice.at_least(100_000);
    useful.at_least(10_000);
}

#[test]
fn p4_only_probes_from_after_the_closure_open_input_again() {
    let crossed = Met::new("a fast answer to a probe from before the closure");
    let reopened = Met::new("the stream allowed input again");
    // Without E1, no probe counts, so these cases always have it.
    let support = prop_oneof![2 => Just(E1_ON_REQUEST), 1 => Just(BOTH)];
    let open = prop::bool::weighted(0.7);
    let strategy = (support, open, vec(a_step(), 1..=MAX_STEPS));
    check("S1-P4 closures", strategy, |(support, open, steps)| {
        let mut o = Observer::new(support, open);
        for step in steps {
            let closed_before = o.was_closed;
            let answered = o.sent.iter().filter(|p| p.answered).count();
            let progress = o.view().and_then(|view| view.fast_probes);
            // Only the time at which an answer arrives matters, so look at it alone.
            if matches!(step, Step::Serve(_) | Step::Cross(..)) {
                if let Some(id) = o.serve(step) {
                    let before = o.view().and_then(|view| view.fast_probes);
                    o.answer(id);
                    check_answer(&o, id, before, &crossed)?;
                }
            } else {
                o.play(step);
                let id = o.sent.iter().filter(|p| p.answered).max_by_key(|p| p.id);
                let more = o.sent.iter().filter(|p| p.answered).count() > answered;
                if let Some(id) = id.filter(|_| more).map(|p| p.id) {
                    check_answer(&o, id, progress, &crossed)?;
                }
            }
            if closed_before && !o.was_closed {
                reopened.count(true);
                let epoch = o.sim.stream_epoch();
                let after = |p: &Sent| p.epoch == epoch && p.fast && p.sent_us >= o.closed_us;
                // Two in a row, without a lost or slow one between them.
                let pair = o.sent.windows(2).any(|w| after(&w[0]) && after(&w[1]));
                prop_assert!(pair);
            }
        }
        Ok(())
    });
    crossed.at_least(1_000);
    reopened.at_least(10_000);
}

/// The answer to this probe arrived just now.
fn check_answer(
    o: &Observer,
    id: u64,
    before: Option<u8>,
    crossed: &Met,
) -> Result<(), TestCaseError> {
    let Some(probe) = o.sent.iter().find(|p| p.id == id && p.answered) else {
        return Ok(());
    };
    let after = o.view().and_then(|view| view.fast_probes);
    if !o.was_closed || after.is_none() {
        return Ok(()); // Without a valid picture in time, the receiver has begun again.
    }
    let fast = o.sim.now - probe.sent_us < SLOW_PROBE_US;
    if probe.sent_us < o.closed_us {
        crossed.count(fast);
        prop_assert!(after <= before, "a probe from before the closure counted");
    } else if !fast {
        prop_assert_eq!(after, Some(0));
    }
    Ok(())
}

#[test]
fn p5_the_same_events_give_the_same_result() {
    let requested = Met::new("probes were requested");
    check("S1-P5 determinism", case(), |(support, open, steps)| {
        let mut first = Observer::new(support, open);
        let mut second = Observer::new(support, open);
        for step in &steps {
            first.play(*step);
        }
        for step in &steps {
            second.play(*step);
            // More ticks at the same time add nothing.
            second.step(Event::Tick);
        }
        first.step(Event::Tick);
        prop_assert_eq!(&first.sim.state, &second.sim.state);
        prop_assert_eq!(&first.sim.log, &second.sim.log);
        requested.count(first.requests.len() > 1);
        Ok(())
    });
    requested.at_least(50_000);
}

/// However late the ticks are, one transition requests one probe at most, and two
/// requests of an epoch are at least 500 ms apart.
#[test]
fn p6_late_ticks_request_no_more_probes() {
    let strategy = (case(), vec(1..=20_000 * MS, 1..=10));
    let late = Met::new("a tick was later than two intervals");
    check(
        "S1-P6 late ticks",
        strategy,
        |((support, open, steps), jumps)| {
            let mut o = Observer::new(support, open);
            for (index, step) in steps.into_iter().enumerate() {
                o.play(step);
                let count = o.requests.len();
                let log = o.sim.log.len();
                let jump = jumps[index % jumps.len()];
                if index % 4 == 3 {
                    o.play(Step::Jump(jump));
                    late.count(jump > 2 * PROBE_INTERVAL_US);
                    prop_assert!(o.requests.len() <= count + 1);
                    prop_assert!(o.sim.log.len() <= log + MAX_EFFECTS);
                }
            }
            for pair in o.requests.windows(2) {
                let ((first, epoch, id), (second, next_epoch, next_id)) = (pair[0], pair[1]);
                prop_assert!(next_id > id, "no ID twice");
                prop_assert!(epoch != next_epoch || second - first >= PROBE_INTERVAL_US);
            }
            Ok(())
        },
    );
    late.at_least(100_000);
}

#[test]
fn p7_a_silent_iphone_leaves_a_bounded_number_of_probes() {
    let four = Met::new("the memory was full");
    let strategy = (case(), vec(0..=600 * MS, 10..=30));
    check(
        "S1-P7 silence",
        strategy,
        |((support, open, steps), waits)| {
            let mut o = Observer::new(support, open);
            let bounded = |o: &Observer| {
                let Some(view) = o.view() else { return Ok(()) };
                let open = usize::from(view.requested_probe.is_some());
                prop_assert!(view.waiting_probes + open <= 1);
                prop_assert!(view.remembered_probes <= 4);
                four.count(view.remembered_probes == 4);
                Ok(())
            };
            for step in steps {
                o.play(step);
                bounded(&o)?;
            }
            // From now on, every probe leaves and none is answered. A frame now and then
            // keeps the connection.
            for (index, wait) in waits.iter().enumerate() {
                o.play(Step::Leave(0));
                bounded(&o)?;
                o.play(Step::Wait(*wait));
                bounded(&o)?;
                if index % 2 == 0 {
                    o.play(Step::Frame(0));
                }
            }
            Ok(())
        },
    );
    four.at_least(10_000);
}

#[test]
fn p8_a_stopped_session_requests_nothing() {
    let open_request = Met::new("a request was open at the stop");
    let strategy = (case(), 0..=MAX_STEPS);
    check(
        "S1-P8 stop",
        strategy,
        |((support, open, steps), stop_at)| {
            let mut o = Observer::new(support, open);
            let stop_at = stop_at.min(steps.len());
            for step in &steps[..stop_at] {
                o.play(*step);
            }
            open_request.count(o.requested().is_some());
            o.sim.auto.stop_receiver = stop_at % 2 == 0;
            o.sim.user(UserEvent::Stop);
            o.look();
            let count = o.requests.len();
            for step in &steps[stop_at..] {
                o.play(*step);
            }
            o.wait(20_000 * MS);
            prop_assert_eq!(o.requests.len(), count);
            prop_assert_eq!(o.sim.view().lifecycle, SessionLifecycle::Stopped);
            prop_assert_eq!(next_deadline(&o.sim.state), None);
            Ok(())
        },
    );
    open_request.at_least(10_000);
}

#[test]
fn p9_showing_a_frame_again_is_no_evidence() {
    let shown = Met::new("a frame was shown again for a new layout");
    check("S1-P9 shown again", case(), |(support, open, steps)| {
        let mut o = Observer::new(support, open);
        o.sim.auto.present = false;
        let evidence = |o: &Observer| {
            let state = &o.sim.state;
            let recent = state.has_recent_evidence(o.sim.now);
            (o.view(), state.stream_conditions(), recent)
        };
        for (index, step) in steps.into_iter().enumerate() {
            o.play(step);
            let log = o.sim.log.len();
            o.play(Step::Dpi(if index % 2 == 0 { 110 } else { 130 }));
            o.play(Step::Wait(60 * MS)); // The layout settles first.
            let asked = |(_, e): &(u64, Effect)| matches!(e, Effect::PresentGeometry(_));
            if o.sim.log[log..].iter().any(asked) {
                shown.count(true);
                let before = evidence(&o);
                let request = o.sim.presentation();
                o.sim.acknowledge(&request);
                o.look();
                prop_assert_eq!(evidence(&o), before);
            }
        }
        Ok(())
    });
    shown.at_least(100_000);
}

#[test]
fn p10_no_probe_extends_the_deadline_of_a_command() {
    let accepted = Met::new("the command was accepted before its deadline");
    let expired = Met::new("the command was refused after its deadline only for its age");
    check("S1-P10 command deadlines", case(), |(support, _, steps)| {
        let mut o = Observer::new(support, true);
        o.wait(1);
        let envelope = o.sim.envelope(None, motion());
        for step in steps {
            o.play(step);
            let result = o.sim.admit(&envelope);
            if o.sim.now < envelope.deadline_us {
                accepted.count(result.is_ok());
            } else {
                prop_assert!(result.is_err());
                expired.count(result == Err(Refusal::Rejected(ErrorKind::Timeout)));
            }
            // One microsecond before the deadline and at it, in the same state.
            let state = &o.sim.state;
            let at = envelope.deadline_us.max(o.sim.now);
            prop_assert!(mirrorbridge_orchestrator::admit(state, &envelope, at).is_err());
        }
        Ok(())
    });
    accepted.at_least(10_000);
    expired.at_least(10_000);
}

/// More than one hour of virtual time with faults of every kind. Two runs are equal to
/// the last bit, every ID is used once, and every reconnect has a reason.
#[test]
fn a_long_replay_stays_bounded_and_repeats_exactly() {
    const MINUTES: u64 = 75;
    fn run() -> (Model, Vec<(u64, u64)>, usize, usize) {
        let mut model = Model::open(Sim::new(CoordinateMode::Relative), BOTH);
        let mut state = 0x4D42_0B32_u64;
        let mut random = move |limit: u64| {
            // SplitMix64, so that no crate and no clock is needed.
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % limit
        };
        let end = model.now + MINUTES * 60_000 * MS;
        let mut most_effects = 0;
        let mut openings = 0;
        let mut sessions = 0_usize;
        let mut epochs = BTreeSet::new();
        while model.now < end {
            let was_open = model.sim.is_open();
            match random(24) {
                0 => model.cut(),
                1 => model.close(),
                2 => model.lose_frames(),
                3 => model.fates = [Fate::Lost, Fate::Lost].into(),
                4 => model.fates = [Fate::AnsweredTwice(900 * MS, 1_300 * MS)].into(),
                5 => model.stall(random(1_500) * MS),
                6 => model.fail_decoder(),
                7 => model.fail_renderer(),
                8 => model.latency = random(400) * MS,
                9 => model.frame_interval = Some((16 + random(400)) * MS),
                10 => model.frame_interval = None,
                11 => model.messages = false,
                12 => model.sends_probes = false,
                13 => model.sim.pipeline(PipelineHealth::Impaired),
                _ => model.repair(),
            }
            model.settle();
            if model.sim.view().presentation.stream == StreamState::Failed {
                // Five attempts in a row did not work. Only the user can begin again.
                sessions += 1;
                model.begin_again();
            }
            let log = model.sim.log.len();
            model.run(random(3_000) * MS);
            most_effects = most_effects.max(model.sim.log.len() - log);
            openings += usize::from(!was_open && model.sim.is_open());
            epochs.insert(model.sim.stream_epoch());
            if let Some(view) = model.sim.state.evidence_view() {
                let open = usize::from(view.requested_probe.is_some());
                assert!(view.waiting_probes + open <= 1);
                assert!(view.remembered_probes <= 4);
            }
            let starts = model
                .sim
                .count(|e| matches!(e, Effect::StartReceiver { .. }));
            assert!(starts <= epochs.len() + 1 + sessions);
        }
        let requests = model
            .sim
            .log
            .iter()
            .filter_map(|(at, effect)| match effect {
                Effect::SendProbe { probe_id, .. } => Some((*at, *probe_id)),
                _ => None,
            });
        let requests: Vec<(u64, u64)> = requests.collect();
        (model, requests, openings, epochs.len())
    }

    let started = Instant::now(); // Only for the report.
    let (first, requests, openings, epochs) = run();
    let (second, ..) = run();
    assert_eq!(first.sim.state, second.sim.state);
    assert_eq!(first.sim.log, second.sim.log);
    assert_eq!(first.probes, second.probes);
    assert_eq!(first.changes, second.changes);
    assert!(requests.windows(2).all(|w| w[0].1 < w[1].1));
    let most = MINUTES * 60 * 2 + epochs as u64;
    assert!(requests.len() as u64 <= most);
    println!(
        "{MINUTES} virtual minutes twice in {:.1} s: {} probes, {} epochs, {openings} openings, {} effects",
        started.elapsed().as_secs_f64(),
        requests.len(),
        epochs,
        first.sim.log.len(),
    );
    assert!(requests.len() > 3_000 && openings > 100 && epochs > 50);
}

#[test]
fn a_receiver_with_its_own_schedule_gets_no_request_in_any_case() {
    check("S1 own schedule", case(), |(_, _, steps)| {
        let mut o = Observer::new(E1, false);
        for step in steps {
            o.play(step);
        }
        prop_assert!(o.requests.is_empty());
        Ok(())
    });
}
