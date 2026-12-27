//! A scripted iPhone, network, receiver, decoder and renderer in virtual time.
//!
//! It exists only for tests and is no evidence about a real device or network. The
//! model decides **when** something happens. The reducer decides what it means, so no
//! rule of the liveness is repeated here.
//!
//! Each frame has four times (first byte, last byte, decoded, presented), and each
//! probe has three (requested, sent, answered). The event loop learns of all of them
//! only when it wakes up, which can be much later.
#![allow(dead_code)] // Each test binary uses only a part.

use std::collections::{BTreeMap, VecDeque};

use mirrorbridge_contracts::{InputGate, StreamEligibility, StreamState};
use mirrorbridge_orchestrator::{
    next_deadline, Effect, Event, EvidenceSupport, Frame, PartState, PipelineReport,
    SameDeviceProof, StreamConditions, StreamEvent, Subsystem,
};

use crate::support::{target, Sim, ALL_VERIFIED, MS};

/// From the first to the last byte of a frame.
pub const TRANSIT: u64 = 4 * MS;
pub const DECODE: u64 = 3 * MS;
pub const PRESENT: u64 = 5 * MS;
/// From the request of a probe until it leaves.
pub const SEND: u64 = MS;
/// Between two periodic messages of the iPhone.
pub const MESSAGES: u64 = 400 * MS;
/// From the start of the receiver until the iPhone connects.
pub const CONNECT: u64 = 100 * MS;

/// What the network does with one probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// The answer arrives this long after the probe was sent.
    Answered(u64),
    /// The answer arrives twice, after these times.
    AnsweredTwice(u64, u64),
    /// The probe or its answer is lost.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeTimes {
    pub epoch: u64,
    pub id: u64,
    pub requested_us: u64,
    pub sent_us: Option<u64>,
    pub answered_us: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTimes {
    pub id: u64,
    pub first_byte_us: u64,
    pub received_us: Option<u64>,
    pub decoded_us: Option<u64>,
    pub presented_us: Option<u64>,
    pub random_access: bool,
}

/// Something that happens at its own time, whether or not anybody looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Happening {
    ProbeLeaves { epoch: u64, id: u64 },
    ProbeAnswered { epoch: u64, id: u64 },
    Message { epoch: u64 },
    FrameBegins { epoch: u64 },
    FrameEnds { epoch: u64, id: u64 },
    FrameDecoded { epoch: u64, id: u64 },
    FramePresented { epoch: u64, id: u64 },
    SenderConnects { epoch: u64 },
    PartReplaced { epoch: u64, decoder: bool },
}

#[derive(Debug, Clone)]
pub struct Model {
    pub sim: Sim,
    /// The time of the world. `sim.now` is what the event loop has seen.
    pub now: u64,
    pub support: EvidenceSupport,

    // The network and the iPhone.
    pub connected: bool,
    pub latency: u64,
    /// Fates of the next probes, before `latency` counts again.
    pub fates: VecDeque<Fate>,
    pub messages: bool,
    /// The encoder sends nothing, although the picture changes.
    pub encoder_stopped: bool,
    /// Time between two changes of the picture, or `None` for a static one.
    pub frame_interval: Option<u64>,
    /// The picture stays static for good, so nobody has to look again.
    pub always_static: bool,

    // The PC.
    pub decoder: PartState,
    pub decoder_stuck: bool,
    pub renderer: PartState,
    pub renderer_stuck: bool,
    /// The executor performs `SendProbe`.
    pub sends_probes: bool,
    /// The event loop wakes up only at multiples of this time.
    pub wakes_every: Option<u64>,
    /// How long the scheduler of a later step waits after a failure before it starts a
    /// reconnect. `None`: nobody starts one.
    pub backoff: Option<u64>,

    queue: BTreeMap<(u64, u64), Happening>,
    order: u64,
    /// What the receiver reported and the event loop has not read yet.
    inbox: VecDeque<Event>,
    performed: usize,
    epoch: u64,
    /// The iPhone has connected in this epoch.
    receiving: bool,
    reported: Option<PipelineReport>,
    partial: Option<u64>,
    undecoded: VecDeque<u64>,
    decoding: bool,
    unpresented: Option<u64>,
    presenting: bool,
    gap: bool,
    pub probes: Vec<ProbeTimes>,
    pub frames: Vec<FrameTimes>,
    /// When the stream or the gate changed what it says.
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    pub at_us: u64,
    pub gate: InputGate,
    pub state: StreamState,
    pub eligibility: StreamEligibility,
}

impl Model {
    /// A session with an iPhone that shows a static picture. Input is open.
    pub fn open(mut sim: Sim, support: EvidenceSupport) -> Self {
        sim.verify(ALL_VERIFIED);
        let mut model = Self::new(sim, support);
        model.sim.start(Some(target()));
        // Without evidence of its own, input needs a moving picture.
        let moving = !support.probe_answers && !support.periodic_messages;
        model.frame_interval = moving.then_some(50 * MS);
        model.settle();
        model.run(2_000 * MS);
        model.sim.confirm();
        model.settle();
        assert!(model.sim.is_open(), "{:?}", model.sim.causes());
        model
    }

    pub fn new(mut sim: Sim, support: EvidenceSupport) -> Self {
        sim.support = support;
        Self {
            now: sim.now,
            sim,
            support,
            connected: true,
            latency: 20 * MS,
            fates: VecDeque::new(),
            messages: true,
            encoder_stopped: false,
            frame_interval: None,
            always_static: false,
            decoder: PartState::Working,
            decoder_stuck: false,
            renderer: PartState::Working,
            renderer_stuck: false,
            sends_probes: true,
            wakes_every: None,
            backoff: None,
            queue: BTreeMap::new(),
            order: 0,
            inbox: VecDeque::new(),
            performed: 0,
            epoch: 0,
            receiving: false,
            reported: None,
            partial: None,
            undecoded: VecDeque::new(),
            decoding: false,
            unpresented: None,
            presenting: false,
            gap: false,
            probes: Vec::new(),
            frames: Vec::new(),
            changes: Vec::new(),
        }
    }

    // --- Results ------------------------------------------------------------

    pub fn conditions(&self) -> StreamConditions {
        self.sim
            .state
            .stream_conditions()
            .expect("an iPhone is connected")
    }

    pub fn evidence_us(&self) -> u64 {
        let view = self.sim.state.evidence_view();
        view.expect("an iPhone is connected").evidence_us
    }

    /// When the reducer asked for a reconnect of the stream, and when one started.
    pub fn stream_starts(&self) -> Vec<u64> {
        self.times(|e| matches!(e, Effect::StartReceiver { .. }))
    }

    pub fn times(&self, matches: impl Fn(&Effect) -> bool) -> Vec<u64> {
        let log = self.sim.log.iter();
        log.filter(|(_, e)| matches(e)).map(|(at, _)| *at).collect()
    }

    /// The first change to closed input at or after this time.
    pub fn closed_after(&self, at_us: u64) -> Option<u64> {
        let mut later = self.changes.iter().filter(|c| c.at_us >= at_us);
        later
            .find(|c| c.eligibility == StreamEligibility::Closed)
            .map(|c| c.at_us)
    }

    pub fn opened_after(&self, at_us: u64) -> Option<u64> {
        let mut later = self.changes.iter().filter(|c| c.at_us > at_us);
        later.find(|c| c.gate == InputGate::Open).map(|c| c.at_us)
    }

    /// Forgets the effects and changes so far.
    pub fn clear(&mut self) {
        self.sim.clear();
        self.performed = 0;
        self.changes.clear();
        self.probes.clear();
    }

    // --- Faults -------------------------------------------------------------

    /// Nothing arrives any more, and nobody notices the end of the connection.
    pub fn cut(&mut self) {
        self.connected = false;
    }

    /// The iPhone shows something new.
    pub fn send_frame(&mut self) {
        self.begin_frame(self.now);
        self.settle();
    }

    /// Frames are lost on the way. The receiver sees the gap with the next one.
    pub fn lose_frames(&mut self) {
        self.gap = true;
        self.send(StreamEvent::FramesMissing);
        self.settle();
    }

    /// The rest of a frame that has begun never arrives. Nobody reports a gap.
    pub fn lose_the_rest(&mut self) {
        self.queue
            .retain(|_, happening| !matches!(happening, Happening::FrameEnds { .. }));
    }

    pub fn fail_decoder(&mut self) {
        self.decoder = PartState::Failed;
        self.report();
        self.settle();
    }

    pub fn fail_renderer(&mut self) {
        self.renderer = PartState::Failed;
        self.report();
        self.settle();
    }

    /// Everything works again, and the iPhone sends a complete picture.
    pub fn repair(&mut self) {
        self.connected = true;
        self.messages = true;
        self.sends_probes = true;
        self.latency = 20 * MS;
        self.fates.clear();
        (self.decoder, self.decoder_stuck) = (PartState::Working, false);
        (self.renderer, self.renderer_stuck) = (PartState::Working, false);
        self.reported = None;
        self.report();
        self.send_frame();
    }

    /// The transport reports its end.
    pub fn close(&mut self) {
        self.connected = false;
        self.send(StreamEvent::TransportClosed);
        self.settle();
    }

    // --- Time ---------------------------------------------------------------

    pub fn run(&mut self, duration: u64) {
        self.run_until(self.now + duration);
    }

    pub fn run_until(&mut self, end: u64) {
        loop {
            let happens = self.queue.first_key_value().map(|((at, _), _)| *at);
            let wakes = self.wakes_at();
            let next = [happens, wakes].into_iter().flatten().min();
            let Some(at) = next.filter(|at| *at <= end) else {
                break;
            };
            self.now = at.max(self.now);
            while let Some(entry) = self.queue.first_entry().filter(|e| e.key().0 <= self.now) {
                let happening = entry.remove();
                self.happen(happening);
            }
            if self
                .wakes_every
                .is_none_or(|every| self.now.is_multiple_of(every))
            {
                self.settle();
            }
        }
        self.now = end;
        if self.wakes_every.is_none() {
            self.settle();
        }
    }

    /// The event loop hangs, while the world goes on. Then it reads everything.
    pub fn stall(&mut self, duration: u64) {
        let every = self.wakes_every.replace(u64::MAX);
        self.run(duration);
        self.wakes_every = every;
        self.settle();
    }

    /// When the event loop has something to do.
    fn wakes_at(&self) -> Option<u64> {
        match self.wakes_every {
            // The loop does not know its deadlines any better than its next turn.
            Some(u64::MAX) => None,
            Some(every) => Some((self.now / every + 1) * every),
            None => {
                let deadline = next_deadline(&self.sim.state);
                let reconnect = self.reconnect_at().filter(|at| *at > self.now);
                deadline.into_iter().chain(reconnect).min()
            }
        }
    }

    /// The event loop reads its inbox, looks at the clock and performs the effects.
    pub fn settle(&mut self) {
        self.sim.now = self.now;
        loop {
            while let Some(event) = self.inbox.pop_front() {
                self.sim.send(event);
                self.note();
            }
            self.sim.send(Event::Tick);
            self.note();
            self.start_reconnect();
            let Some((_, effect)) = self.sim.log.get(self.performed).copied() else {
                if self.inbox.is_empty() {
                    return;
                }
                continue;
            };
            self.performed += 1;
            self.perform(effect);
        }
    }

    fn note(&mut self) {
        let view = self.sim.view();
        let change = Change {
            at_us: self.now,
            gate: view.control.gate,
            state: view.presentation.stream,
            eligibility: view.control.stream_eligibility,
        };
        let same = self.changes.last().is_some_and(|last| {
            Change {
                at_us: change.at_us,
                ..*last
            } == change
        });
        if !same {
            self.changes.push(change);
        }
    }

    /// Stands for the scheduler of a later step. It takes the delay of ADR-0006 as
    /// time since the failure, and never starts before the reconnect is needed.
    fn start_reconnect(&mut self) {
        if self.reconnect_at().is_some_and(|start| self.now >= start) {
            self.sim.attempt(Subsystem::Stream);
            self.note();
        }
    }

    fn reconnect_at(&self) -> Option<u64> {
        let needed = self.sim.state.stream_reconnect()?;
        Some(needed.requested_us.max(needed.failed_us + self.backoff?))
    }

    fn later(&mut self, at: u64, happening: Happening) {
        self.order += 1;
        self.queue.insert((at, self.order), happening);
    }

    fn send(&mut self, event: StreamEvent) {
        self.send_for(self.epoch, event);
    }

    fn send_for(&mut self, stream_epoch: u64, event: StreamEvent) {
        self.inbox.push_back(Event::Stream {
            session_id: self.sim.session,
            stream_epoch,
            event,
        });
    }

    fn perform(&mut self, effect: Effect) {
        match effect {
            Effect::StartReceiver { stream_epoch, .. } => {
                (self.epoch, self.receiving) = (stream_epoch, false);
                let at = self.now + CONNECT;
                self.later(at, Happening::SenderConnects { epoch: self.epoch });
            }
            Effect::SendProbe {
                stream_epoch,
                probe_id,
                ..
            } => {
                self.probes.push(ProbeTimes {
                    epoch: stream_epoch,
                    id: probe_id,
                    requested_us: self.now,
                    sent_us: None,
                    answered_us: None,
                });
                if self.sends_probes {
                    let happening = Happening::ProbeLeaves {
                        epoch: stream_epoch,
                        id: probe_id,
                    };
                    self.later(self.now + SEND, happening);
                }
            }
            Effect::RebuildDecoder { stream_epoch, .. } => {
                self.decoder = PartState::Failed;
                self.report();
                let (epoch, decoder) = (stream_epoch, true);
                let replaced = Happening::PartReplaced { epoch, decoder };
                self.later(self.now + 80 * MS, replaced);
            }
            Effect::RebuildRenderer { stream_epoch, .. } => {
                self.renderer = PartState::Failed;
                self.report();
                let (epoch, decoder) = (stream_epoch, false);
                let replaced = Happening::PartReplaced { epoch, decoder };
                self.later(self.now + 80 * MS, replaced);
            }
            _ => {}
        }
    }

    // --- The world ----------------------------------------------------------

    fn happen(&mut self, happening: Happening) {
        let now = self.now;
        match happening {
            Happening::SenderConnects { epoch } => self.connect(epoch),
            Happening::ProbeLeaves { epoch, id } => {
                let fate = self.fates.pop_front();
                let fate = fate.unwrap_or(Fate::Answered(self.latency));
                let (first, second) = match fate {
                    _ if !self.connected => (None, None),
                    Fate::Lost => (None, None),
                    Fate::Answered(after) => (Some(after), None),
                    Fate::AnsweredTwice(after, again) => (Some(after), Some(again)),
                };
                for after in [first, second].into_iter().flatten() {
                    self.later(now + after, Happening::ProbeAnswered { epoch, id });
                }
                if let Some(probe) = self.probe(id) {
                    probe.sent_us = Some(now);
                }
                let sent = StreamEvent::ProbeSent {
                    probe_id: id,
                    sent_us: now,
                };
                self.send_for(epoch, sent);
            }
            Happening::ProbeAnswered { epoch, id } => {
                if self.connected {
                    if let Some(probe) = self.probe(id) {
                        probe.answered_us.get_or_insert(now);
                    }
                    self.send_for(epoch, StreamEvent::ProbeAnswered { probe_id: id });
                }
            }
            // The rest belongs to the current connection only.
            Happening::Message { epoch } if epoch == self.epoch => {
                if self.connected && self.messages {
                    self.send(StreamEvent::PeriodicMessage { received_us: now });
                }
                self.later(now + MESSAGES, happening);
            }
            Happening::FrameBegins { epoch } if epoch == self.epoch => {
                if let Some(interval) = self.frame_interval {
                    if !self.encoder_stopped {
                        self.begin_frame(now);
                    }
                    self.later(now + interval, happening);
                } else if !self.always_static {
                    // Look again whether the picture moves.
                    self.later(now + 10 * MS, happening);
                }
            }
            Happening::FrameEnds { epoch, id } if epoch == self.epoch => {
                if self.connected {
                    self.frame(id).received_us = Some(now);
                    self.partial = None;
                    self.undecoded.push_back(id);
                    self.decode();
                    self.report();
                }
            }
            Happening::FrameDecoded { epoch, id } if epoch == self.epoch => {
                self.decoding = false;
                if self.decoder == PartState::Working && !self.decoder_stuck {
                    self.frame(id).decoded_us = Some(now);
                    self.undecoded.pop_front();
                    self.unpresented = Some(id); // The latest frame wins.
                    self.present();
                    self.decode();
                    self.report();
                }
            }
            Happening::FramePresented { epoch, .. } if epoch == self.epoch => {
                self.presenting = false;
                if self.renderer == PartState::Working && !self.renderer_stuck {
                    if let Some(id) = self.unpresented.take() {
                        self.show(id);
                    }
                    self.report();
                }
            }
            Happening::PartReplaced { epoch, decoder } if epoch == self.epoch => {
                if decoder {
                    (self.decoder, self.decoder_stuck) = (PartState::Working, false);
                    // A new decoder needs a random access point.
                    self.undecoded.clear();
                    self.gap = true;
                    self.send(StreamEvent::FramesMissing);
                } else {
                    (self.renderer, self.renderer_stuck) = (PartState::Working, false);
                    self.present();
                }
                self.report();
            }
            _ => {}
        }
    }

    fn connect(&mut self, epoch: u64) {
        if epoch != self.epoch {
            return;
        }
        if !self.connected {
            // The iPhone comes when it can.
            self.later(self.now + CONNECT, Happening::SenderConnects { epoch });
            return;
        }
        self.receiving = true;
        self.reported = None;
        self.partial = None;
        self.undecoded.clear();
        self.unpresented = None;
        (self.decoding, self.presenting, self.gap) = (false, false, false);
        (self.decoder, self.decoder_stuck) = (PartState::Working, false);
        (self.renderer, self.renderer_stuck) = (PartState::Working, false);
        self.sim.frame_id = 0;
        self.frames.clear();
        self.send(StreamEvent::SenderConnected {
            support: self.support,
            same_device: Some(SameDeviceProof::for_test()),
            appearance: mirrorbridge_orchestrator::SenderAppearance::default(),
        });
        self.report();
        if self.support.periodic_messages {
            self.later(self.now + MESSAGES, Happening::Message { epoch });
        }
        self.begin_frame(self.now); // The first picture always comes.
        self.later(self.now + 10 * MS, Happening::FrameBegins { epoch });
    }

    fn begin_frame(&mut self, now: u64) {
        if !self.connected || !self.receiving {
            return;
        }
        self.sim.frame_id += 1;
        let id = self.sim.frame_id;
        self.partial = Some(now);
        self.frames.push(FrameTimes {
            id,
            first_byte_us: now,
            received_us: None,
            decoded_us: None,
            presented_us: None,
            random_access: true,
        });
        let epoch = self.epoch;
        self.later(now + TRANSIT, Happening::FrameEnds { epoch, id });
        self.report();
    }

    fn decode(&mut self) {
        let works = self.decoder == PartState::Working && !self.decoder_stuck;
        if let Some(id) = self.undecoded.front().copied() {
            if works && !self.decoding {
                self.decoding = true;
                let epoch = self.epoch;
                self.later(self.now + DECODE, Happening::FrameDecoded { epoch, id });
            }
        }
    }

    fn present(&mut self) {
        let works = self.renderer == PartState::Working && !self.renderer_stuck;
        if let Some(id) = self.unpresented {
            if works && !self.presenting {
                self.presenting = true;
                let epoch = self.epoch;
                self.later(self.now + PRESENT, Happening::FramePresented { epoch, id });
            }
        }
    }

    fn show(&mut self, id: u64) {
        let now = self.now;
        let frame = self.frame(id);
        frame.presented_us = Some(now);
        let shown = Frame {
            frame_id: id,
            received_us: frame.received_us.expect("a complete frame"),
            geometry_revision: self.sim.revision,
            size: self.sim.frame_size,
            crop: self.sim.crop,
            random_access: self.frame(id).random_access,
        };
        self.gap = false;
        self.sim.last_frame = Some(shown);
        self.send(StreamEvent::FramePresented(shown));
    }

    /// The adapter reports each change of what waits.
    fn report(&mut self) {
        let received = |id: Option<&u64>| self.frames_by(id.copied()).and_then(|f| f.received_us);
        let report = PipelineReport {
            decoder: self.decoder,
            renderer: self.renderer,
            queue_over_limit: self.undecoded.len() > 8,
            partial_since_us: self.partial,
            undecoded_since_us: received(self.undecoded.front()),
            unpresented_since_us: self.frames_by(self.unpresented).and_then(|f| f.decoded_us),
        };
        if self.reported != Some(report) {
            self.reported = Some(report);
            self.send(StreamEvent::PipelineReported(report));
        }
    }

    fn frames_by(&self, id: Option<u64>) -> Option<&FrameTimes> {
        self.frames.iter().rev().find(|f| Some(f.id) == id)
    }

    fn frame(&mut self, id: u64) -> &mut FrameTimes {
        let mut frames = self.frames.iter_mut().rev();
        frames.find(|f| f.id == id).expect("a frame of this epoch")
    }

    fn probe(&mut self, id: u64) -> Option<&mut ProbeTimes> {
        self.probes.iter_mut().rev().find(|p| p.id == id)
    }
}
