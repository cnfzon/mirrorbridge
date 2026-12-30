//! Stream liveness and eligibility (ADR-0002).
//!
//! Three questions stay separate: whether a picture is visible, whether the
//! iPhone still answers, and whether the stream allows input. Everything here is
//! a function of events and the given time.
//!
//! # Probes
//!
//! | State | Meaning | Limit |
//! |---|---|---|
//! | Due | The next request has a time | 1, or none while one is requested |
//! | Requested | The reducer asked for it. It proves nothing, not even that it was sent. After 250 ms it counts as slow. | 1 |
//! | Sent | The receiver reported when it left. It waits for its answer. | The newest 4 are remembered |
//! | Slow | Sent 250 ms ago or more, without an answer | Still accepted, as old evidence |
//! | Timed out | Sent 1,000 ms ago or more. Its answer cannot make the transport `Alive` or `Slow` by itself. | Still accepted, as old evidence |
//! | Answered | Counted once, with the time of its sending | Only the newest one is kept |
//! | Forgotten | Older than an answered probe, or than the 4 newest ones | An answer changes nothing |
//!
//! The next request follows [`PROBE_INTERVAL_US`] after the last sending, whether or
//! not that probe was answered. There is never a second request while one is open, so
//! a late clock or an executor that hangs cannot pile them up.
//!
//! At most one probe **waits** in the sense of ADR-0002, point 6: it is requested, or
//! it was sent less than 250 ms ago and has no answer. A slow probe cannot prove
//! anything recent any more, so no command waits for it.
//!
//! A command that needs recent evidence asks for a probe before its time, unless one
//! already waits. That takes the place of the next periodic one.
//!
//! All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

use mirrorbridge_contracts::{DisplayAvailability, StreamEligibility, StreamState};
use mirrorbridge_coord::PixelSize;

/// A probe that takes this long is slow.
pub const SLOW_PROBE_US: u64 = 250_000;
/// Time between the sending of one probe and the request for the next one.
pub const PROBE_INTERVAL_US: u64 = 500_000;
/// Without evidence for this long, the transport is dead.
pub const LIVENESS_TIMEOUT_US: u64 = 1_000_000;
/// Without evidence for this long, the stream has to be rebuilt. A pipeline or a
/// picture that has been broken for this long needs a recovery too.
pub const STREAM_RECONNECT_US: u64 = 2_000_000;
/// A frame of this age is not fresh any more.
pub const FRESH_FRAME_US: u64 = 250_000;
/// An item that waits in the video pipeline for this long is stuck.
pub const PIPELINE_WAIT_US: u64 = 250_000;
/// How long the pipeline must be healthy before input can open again.
pub const HEALTHY_PIPELINE_US: u64 = 250_000;

/// A picture that has been good for this long clears the record of rebuilt parts. It is
/// the time after which ADR-0006 resets the attempts of a connection.
const STABLE_US: u64 = 30_000_000;

/// Unanswered probes that are remembered. A forgotten one is at least 2,000 ms old, so
/// that its answer could not even prevent the reconnect: periodic probes are sent at
/// least 500 ms apart. A probe for a command can come earlier, but only while input is
/// open and no probe is on its way. Then every older probe is answered, because an
/// unanswered one closes input after 250 ms. So at most the oldest of five probes in a
/// row is one for a command, and four times 500 ms lie between it and the newest one.
const PROBES: usize = 4;

/// Whether the iPhone's mirroring session still reaches us.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportEvidence {
    /// It answered recently.
    Alive,
    /// It answers late.
    Slow,
    /// It does not answer.
    Dead,
    /// Nothing proves it either way.
    Unknown,
}

/// Whether everything we received was decoded and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineHealth {
    /// Yes.
    Healthy,
    /// Something is stuck, failed or missing.
    Impaired,
    /// Not known, for example before the first frame.
    Unknown,
}

/// The input of the decision table in ADR-0002, point 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamConditions {
    /// The transport.
    pub transport: TransportEvidence,
    /// The receiver delivers answers to probes (E1) or periodic messages (E2).
    pub provides_evidence: bool,
    /// The decoder and the renderer.
    pub pipeline: PipelineHealth,
    /// Whether the last presented frame of this stream epoch is valid. `None`
    /// before the first one.
    pub frame_valid: Option<bool>,
    /// That frame arrived less than 250 ms ago.
    pub fresh: bool,
}

/// The output of the decision table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamAssessment {
    /// Whether the stream allows input. `StreamStale` can stay longer, until the
    /// reopening conditions hold.
    pub eligibility: StreamEligibility,
    /// The state of a connected stream.
    pub state: StreamState,
    /// What the user sees.
    pub display: DisplayAvailability,
}

impl StreamConditions {
    /// The decision table. The first matching row wins.
    #[must_use]
    pub fn assess(self) -> StreamAssessment {
        use DisplayAvailability::{NotShowing, Showing, ShowingOld};
        use StreamEligibility::{Closed, Full, Limited};

        let result = |eligibility, state, display| StreamAssessment {
            eligibility,
            state,
            display,
        };
        let by_age = if self.fresh { Showing } else { ShowingOld };
        match (self.transport, self.frame_valid) {
            // Row 1
            (TransportEvidence::Dead, None) => result(Closed, StreamState::Stalled, NotShowing),
            (TransportEvidence::Dead, Some(_)) => result(Closed, StreamState::Stalled, ShowingOld),
            // Row 2
            (_, None) => result(Closed, StreamState::Handshaking, NotShowing),
            // Row 3
            (_, Some(valid)) if !valid || self.pipeline != PipelineHealth::Healthy => {
                result(Closed, StreamState::Stalled, ShowingOld)
            }
            // Row 4
            (TransportEvidence::Slow, _) => result(Closed, StreamState::Stalled, ShowingOld),
            // Row 5. The frame may be old, because a static screen sends none.
            (TransportEvidence::Alive, _) => result(Full, StreamState::Live, Showing),
            // Row 6
            (TransportEvidence::Unknown, _) if self.provides_evidence => {
                result(Closed, StreamState::Stalled, by_age)
            }
            // Row 7
            (TransportEvidence::Unknown, _) if self.fresh => {
                result(Limited, StreamState::Live, Showing)
            }
            // Row 8
            (TransportEvidence::Unknown, _) => result(Closed, StreamState::Stalled, ShowingOld),
        }
    }
}

/// Which evidence the receiver delivers. It cannot change within a stream epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EvidenceSupport {
    /// E1: the iPhone answers probes that have an identifier.
    pub probe_answers: bool,
    /// E2: the iPhone sends periodic messages for this mirroring session.
    pub periodic_messages: bool,
    /// The receiver sends a probe when it is asked to. Then the reducer decides about
    /// every probe. Otherwise a receiver with E1 sends probes on its own schedule and
    /// only reports them. Without `probe_answers` this means nothing.
    pub probes_on_request: bool,
}

impl EvidenceSupport {
    const fn any(self) -> bool {
        self.probe_answers || self.periodic_messages
    }

    const fn schedules_probes(self) -> bool {
        self.probe_answers && self.probes_on_request
    }
}

/// The part of a frame that shows the phone, in pixels of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    /// Left edge.
    pub left_px: u32,
    /// Top edge.
    pub top_px: u32,
    /// Size of the visible part.
    pub size: PixelSize,
}

/// A complete frame that was decoded and presented.
///
/// An adapter reports a frame only once, when it is presented for the first time.
/// Showing it again with another layout is
/// [`UiEvent::GeometryPresented`](crate::UiEvent::GeometryPresented) and no new
/// evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Increases within a stream epoch.
    pub frame_id: u64,
    /// When its last byte arrived, in monotonic microseconds.
    pub received_us: u64,
    /// The geometry revision of the stream that it belongs to. An adapter presents no
    /// frame with a lower revision than the frame before. If one does arrive, the
    /// geometry on the screen is not the confirmed one, and input closes.
    pub geometry_revision: u64,
    /// Size of the whole frame.
    pub size: PixelSize,
    /// The part that shows the phone.
    pub crop: Crop,
    /// It can be decoded without any other frame.
    pub random_access: bool,
}

impl Frame {
    /// The visible part is not empty and lies inside the frame.
    pub(crate) fn is_plausible(&self) -> bool {
        let fits = |start: u32, extent: u32, limit: u32| {
            extent > 0 && start.checked_add(extent).is_some_and(|end| end <= limit)
        };
        fits(
            self.crop.left_px,
            self.crop.size.width_px,
            self.size.width_px,
        ) && fits(
            self.crop.top_px,
            self.crop.size.height_px,
            self.size.height_px,
        )
    }
}

/// The state of the decoder or the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PartState {
    /// It works.
    Working,
    /// It failed, or it is being replaced.
    Failed,
    /// It cannot tell.
    #[default]
    Unknown,
}

/// What waits in the video pipeline (ADR-0002, point 3).
///
/// An adapter reports facts and their times, and the reducer decides when they mean a
/// fault. So a fault is found on time, although nothing happens in the pipeline. An
/// adapter sends a report whenever one of the values changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PipelineReport {
    /// The decoder.
    pub decoder: PartState,
    /// The renderer.
    pub renderer: PartState,
    /// The decoder has more work than its queue allows.
    pub queue_over_limit: bool,
    /// When the first byte of a frame arrived that is still incomplete.
    pub partial_since_us: Option<u64>,
    /// When the last byte of the oldest frame arrived that is not decoded yet.
    pub undecoded_since_us: Option<u64>,
    /// When the oldest frame was decoded that still waits to be shown. A frame that a
    /// newer one replaced does not wait.
    pub unpresented_since_us: Option<u64>,
}

impl PipelineReport {
    fn is_from_the_future(&self, now_us: u64) -> bool {
        [
            self.partial_since_us,
            self.undecoded_since_us,
            self.unpresented_since_us,
        ]
        .into_iter()
        .flatten()
        .any(|since_us| since_us > now_us)
    }
}

/// Why the picture cannot be trusted, although the iPhone may still answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineFault {
    /// The decoder failed or is being replaced.
    DecoderFailed,
    /// The renderer failed or is being replaced.
    RendererFailed,
    /// A decoded frame was not shown in time.
    RendererStalled,
    /// A complete frame was not decoded in time, or the queue is over its limit.
    DecoderBacklog,
    /// The rest of a frame does not arrive.
    PartialFrame,
    /// Frames are missing until the next random access point.
    MissingFrames,
    /// The adapter reported a problem without its place.
    Unspecified,
}

/// What a recovery has to rebuild (ADR-0002, point 4, row 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryTarget {
    /// Only the decoder.
    Decoder,
    /// Only the renderer.
    Renderer,
    /// The stream.
    Stream,
}

impl PipelineFault {
    /// The part that has to be rebuilt if the fault stays.
    #[must_use]
    pub const fn target(self) -> RecoveryTarget {
        match self {
            Self::DecoderFailed | Self::DecoderBacklog => RecoveryTarget::Decoder,
            Self::RendererFailed | Self::RendererStalled => RecoveryTarget::Renderer,
            Self::PartialFrame | Self::MissingFrames | Self::Unspecified => RecoveryTarget::Stream,
        }
    }
}

/// The last word of the adapter about the pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pipeline {
    /// Only a verdict.
    Summary(PipelineHealth),
    /// The facts.
    Report(PipelineReport),
}

impl Pipeline {
    /// Every fault at this time, the most certain cause first. A renderer that hangs
    /// also blocks the decoder, so it comes before the backlog.
    fn faults(&self, now_us: u64) -> impl Iterator<Item = PipelineFault> {
        let found = match self {
            Self::Summary(health) => [
                (*health == PipelineHealth::Impaired).then_some(PipelineFault::Unspecified),
                None,
                None,
                None,
                None,
            ],
            Self::Report(report) => {
                let stuck = |since: Option<u64>| {
                    since.is_some_and(|at| now_us >= at.saturating_add(PIPELINE_WAIT_US))
                };
                let backlog = report.queue_over_limit || stuck(report.undecoded_since_us);
                [
                    (report.decoder == PartState::Failed).then_some(PipelineFault::DecoderFailed),
                    (report.renderer == PartState::Failed).then_some(PipelineFault::RendererFailed),
                    stuck(report.unpresented_since_us).then_some(PipelineFault::RendererStalled),
                    backlog.then_some(PipelineFault::DecoderBacklog),
                    stuck(report.partial_since_us).then_some(PipelineFault::PartialFrame),
                ]
            }
        };
        found.into_iter().flatten()
    }

    fn health(&self, now_us: u64) -> PipelineHealth {
        if self.faults(now_us).next().is_some() {
            return PipelineHealth::Impaired;
        }
        match self {
            Self::Summary(health) => *health,
            Self::Report(report) => {
                if (report.decoder, report.renderer) == (PartState::Working, PartState::Working) {
                    PipelineHealth::Healthy
                } else {
                    PipelineHealth::Unknown
                }
            }
        }
    }

    fn deadlines(&self) -> impl Iterator<Item = u64> {
        let waits = match self {
            Self::Summary(_) => [None; 3],
            Self::Report(report) => [
                report.partial_since_us,
                report.undecoded_since_us,
                report.unpresented_since_us,
            ],
        };
        waits
            .into_iter()
            .flatten()
            .map(|since_us| since_us.saturating_add(PIPELINE_WAIT_US))
    }
}

/// The recovery of a picture that stays broken (ADR-0002, point 4, row 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Breakage {
    /// When it began.
    since_us: u64,
    /// When the time until the next recovery started: at the beginning, or with the
    /// last request.
    waiting_since_us: u64,
}

/// The parts that were rebuilt already. A part gets one rebuild. If that does not help,
/// or not for long, the stream follows, whose attempts have a budget (ADR-0006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Rebuilt {
    decoder: bool,
    renderer: bool,
    /// Since when the picture has been good.
    good_since_us: Option<u64>,
}

/// When the next probe is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Schedule {
    /// Never. The receiver takes no requests, or the session ends.
    Off,
    /// At this time.
    Due(u64),
    /// This probe was requested, and nobody reported yet that it was sent.
    Requested { id: u64, at_us: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Probe {
    id: u64,
    sent_us: u64,
    /// Sent after the stream closed input the last time, and before it opened again.
    after_closure: bool,
}

/// The newest answered probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Answered {
    id: u64,
    sent_us: u64,
    slow: bool,
}

/// What has been seen since the stream closed input (ADR-0002, point 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Reopening {
    /// When the stream closed input, or the start of the epoch.
    closed_us: u64,
    /// A new epoch, or a problem of the pipeline or the frame.
    needs_frame: bool,
    /// Fast answers in a row, to probes sent after the closure.
    fast_probes: u8,
    /// Periodic messages in a row.
    messages: u8,
    /// Complete frames in a row.
    frames: u8,
}

/// Evidence of one stream epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Liveness {
    support: EvidenceSupport,
    /// The newest evidence, or the start of the epoch.
    evidence_us: u64,
    /// E1 or E2 arrived in this epoch.
    proven: bool,
    transport_closed: bool,
    probes: [Option<Probe>; PROBES],
    last_probe_id: u64,
    answered: Option<Answered>,
    schedule: Schedule,

    pipeline: Pipeline,
    healthy_since_us: Option<u64>,
    frame: Option<Frame>,
    /// Frames are missing until the next random access point.
    damaged: bool,
    /// Present as long as the shown picture is damaged or the pipeline is not healthy.
    breakage: Option<Breakage>,
    rebuilt: Rebuilt,
    /// The arrival of the last periodic message that counted.
    last_message_us: Option<u64>,
    /// Present as long as the stream keeps input closed.
    reopening: Option<Reopening>,
}

impl Liveness {
    pub fn new(support: EvidenceSupport, now_us: u64) -> Self {
        Self {
            support,
            evidence_us: now_us,
            proven: false,
            transport_closed: false,
            probes: [None; PROBES],
            last_probe_id: 0,
            answered: None,
            // The first probe leaves at once, because input needs its answer.
            schedule: if support.schedules_probes() {
                Schedule::Due(now_us)
            } else {
                Schedule::Off
            },
            pipeline: Pipeline::Summary(PipelineHealth::Unknown),
            healthy_since_us: None,
            frame: None,
            damaged: false,
            breakage: None,
            rebuilt: Rebuilt::default(),
            last_message_us: None,
            reopening: Some(Reopening {
                closed_us: now_us,
                needs_frame: true,
                ..Reopening::default()
            }),
        }
    }

    pub const fn frame(&self) -> Option<&Frame> {
        self.frame.as_ref()
    }

    /// The stream keeps input closed.
    pub const fn is_stale(&self) -> bool {
        self.reopening.is_some()
    }

    pub fn close_transport(&mut self) {
        self.transport_closed = true;
    }

    /// The transport reported its end.
    pub const fn is_closed(&self) -> bool {
        self.transport_closed
    }

    /// It is time to request a probe.
    pub fn probe_is_due(&self, now_us: u64) -> bool {
        matches!(self.schedule, Schedule::Due(at_us) if at_us <= now_us)
    }

    /// The reducer decides when a probe is sent.
    pub const fn takes_requests(&self) -> bool {
        self.support.schedules_probes()
    }

    /// A probe is on its way whose answer would still be recent evidence: it is
    /// requested, or it was sent less than 250 ms ago and has no answer.
    pub fn awaits_answer(&self, now_us: u64) -> bool {
        let recent = |probe: &Probe| now_us < probe.sent_us.saturating_add(SLOW_PROBE_US);
        matches!(self.schedule, Schedule::Requested { .. })
            || self.probes.iter().flatten().any(recent)
    }

    /// The effect for this probe was created. Nothing was sent yet.
    pub fn probe_requested(&mut self, id: u64, now_us: u64) {
        self.schedule = Schedule::Requested { id, at_us: now_us };
    }

    /// This probe was requested, and nobody has reported its sending.
    pub fn awaits_sending(&self, id: u64) -> bool {
        matches!(self.schedule, Schedule::Requested { id: open, .. } if open == id)
    }

    /// The session ends. No more requests.
    pub fn stop_probes(&mut self) {
        self.schedule = Schedule::Off;
    }

    /// Returns `false` for a time in the future, for a probe that nobody requested
    /// from a receiver that takes requests, for one that is not newer than the last
    /// one, and if the receiver did not declare probes.
    pub fn probe_sent(&mut self, id: u64, sent_us: u64, now_us: u64) -> bool {
        if !self.support.probe_answers || id <= self.last_probe_id || sent_us > now_us {
            return false;
        }
        if self.support.probes_on_request {
            match self.schedule {
                Schedule::Requested { id: open, at_us } if open == id && sent_us >= at_us => {}
                _ => return false,
            }
            self.schedule = sent_us
                .checked_add(PROBE_INTERVAL_US)
                .map_or(Schedule::Off, Schedule::Due);
        }
        self.last_probe_id = id;
        self.probes.rotate_left(1);
        self.probes[PROBES - 1] = Some(Probe {
            id,
            sent_us,
            after_closure: self.reopening.is_some_and(|r| sent_us >= r.closed_us),
        });
        true
    }

    /// Returns `false` if no such probe is waiting.
    pub fn probe_answered(&mut self, id: u64, now_us: u64) -> bool {
        let Some(probe) = self.probes.iter().flatten().find(|p| p.id == id).copied() else {
            return false;
        };
        for waiting in &mut self.probes {
            waiting.take_if(|waiting| waiting.id <= id);
        }
        let slow = now_us.saturating_sub(probe.sent_us) >= SLOW_PROBE_US;
        self.answered = Some(Answered {
            id,
            sent_us: probe.sent_us,
            slow,
        });
        self.add_evidence(probe.sent_us);
        self.proven = true;
        if let Some(reopening) = &mut self.reopening {
            // A slow answer makes the transport `Slow`, and that resets the count.
            if !slow && probe.after_closure {
                reopening.fast_probes = reopening.fast_probes.saturating_add(1);
            }
        }
        true
    }

    /// Returns `false` for a time in the future, or if the receiver did not declare
    /// periodic messages.
    pub fn periodic_message(&mut self, received_us: u64, now_us: u64) -> bool {
        if !self.support.periodic_messages || received_us > now_us {
            return false;
        }
        self.add_evidence(received_us);
        self.proven = true;
        // Messages have no ID. One that is not newer can be the same one again.
        let newer = self.last_message_us.is_none_or(|last| received_us > last);
        if newer {
            self.last_message_us = Some(received_us);
        }
        if let Some(reopening) = &mut self.reopening {
            if newer && received_us >= reopening.closed_us {
                reopening.messages = reopening.messages.saturating_add(1);
            }
        }
        true
    }

    pub fn pipeline_changed(&mut self, health: PipelineHealth) {
        self.pipeline = Pipeline::Summary(health);
    }

    /// A report with a time in the future says nothing, so the state is unknown then.
    pub fn pipeline_reported(&mut self, report: PipelineReport, now_us: u64) {
        self.pipeline = if report.is_from_the_future(now_us) {
            Pipeline::Summary(PipelineHealth::Unknown)
        } else {
            Pipeline::Report(report)
        };
    }

    pub fn frames_missing(&mut self) {
        self.damaged = true;
    }

    /// Returns `false` for a frame that is not newer than the last one or that
    /// cannot be a picture.
    pub fn frame_presented(&mut self, frame: Frame) -> bool {
        let newer = self
            .frame
            .as_ref()
            .is_none_or(|last| frame.frame_id > last.frame_id);
        if !newer || !frame.is_plausible() {
            return false;
        }
        self.damaged &= !frame.random_access;
        self.add_evidence(frame.received_us);
        self.frame = Some(frame);
        if let Some(reopening) = &mut self.reopening {
            reopening.frames = if self.damaged {
                0
            } else {
                reopening.frames.saturating_add(1)
            };
        }
        true
    }

    /// The newest evidence decides, and it never gets older.
    fn add_evidence(&mut self, at_us: u64) {
        self.evidence_us = self.evidence_us.max(at_us);
    }

    pub fn conditions(&self, now_us: u64) -> StreamConditions {
        StreamConditions {
            transport: self.transport(now_us),
            provides_evidence: self.support.any(),
            pipeline: self.pipeline.health(now_us),
            frame_valid: self.frame.as_ref().map(|_| !self.damaged),
            fresh: self
                .frame
                .as_ref()
                .is_some_and(|f| now_us < f.received_us.saturating_add(FRESH_FRAME_US)),
        }
    }

    fn transport(&self, now_us: u64) -> TransportEvidence {
        let supported = self.support.any();
        let timed_out = now_us >= self.evidence_us.saturating_add(LIVENESS_TIMEOUT_US);
        if self.transport_closed || (supported && timed_out) {
            TransportEvidence::Dead
        } else if !supported || !self.proven {
            TransportEvidence::Unknown
        } else if self.is_slow(now_us) {
            TransportEvidence::Slow
        } else {
            TransportEvidence::Alive
        }
    }

    /// Whether the newest probe with a result was slow. A probe that has waited
    /// for 250 ms has a result: it is slow. A probe that was just sent has none,
    /// so it cannot hide the one before. A request that nobody has carried out for that
    /// long counts too, or a stuck sender would hide a lost connection.
    fn is_slow(&self, now_us: u64) -> bool {
        let overdue = self
            .probes
            .iter()
            .flatten()
            .filter(|p| now_us >= p.sent_us.saturating_add(SLOW_PROBE_US))
            .map(|p| (p.id, true))
            .max()
            .max(self.unserved(now_us).map(|id| (id, true)));
        let answered = self.answered.map(|a| (a.id, a.slow));
        overdue.max(answered).is_some_and(|(_, slow)| slow)
    }

    /// The request that nobody has reported as sent for 250 ms.
    fn unserved(&self, now_us: u64) -> Option<u64> {
        match self.schedule {
            Schedule::Requested { id, at_us } => {
                (now_us >= at_us.saturating_add(SLOW_PROBE_US)).then_some(id)
            }
            Schedule::Off | Schedule::Due(_) => None,
        }
    }

    /// The most certain cause of a broken picture.
    pub fn fault(&self, now_us: u64) -> Option<PipelineFault> {
        self.faults(now_us).next()
    }

    fn faults(&self, now_us: u64) -> impl Iterator<Item = PipelineFault> {
        let damaged = self.damaged.then_some(PipelineFault::MissingFrames);
        self.pipeline.faults(now_us).chain(damaged)
    }

    /// Recent evidence for a command that starts something new (ADR-0002, point 6, D4):
    /// a fresh and valid frame, or an answered probe that was sent less than 250 ms ago.
    /// The newest evidence of any kind is not enough, because it can be a periodic
    /// message.
    pub fn has_recent_evidence(&self, now_us: u64) -> bool {
        let conditions = self.conditions(now_us);
        let frame = conditions.fresh && conditions.frame_valid == Some(true);
        let probe = self
            .answered
            .is_some_and(|a| now_us < a.sent_us.saturating_add(SLOW_PROBE_US));
        !self.transport_closed && (frame || probe)
    }

    /// Updates the reopening conditions. Call it after every event and at every
    /// deadline.
    pub fn evaluate(&mut self, now_us: u64) -> StreamAssessment {
        let conditions = self.conditions(now_us);
        let assessment = conditions.assess();
        let healthy = conditions.pipeline == PipelineHealth::Healthy;
        self.healthy_since_us = healthy.then(|| self.healthy_since_us.unwrap_or(now_us));
        let broken =
            conditions.frame_valid == Some(false) || (conditions.frame_valid.is_some() && !healthy);
        self.breakage = broken.then(|| {
            self.breakage.unwrap_or(Breakage {
                since_us: now_us,
                waiting_since_us: now_us,
            })
        });
        let good_since_us = self.rebuilt.good_since_us;
        if !broken {
            self.rebuilt.good_since_us = Some(good_since_us.unwrap_or(now_us));
        } else if good_since_us.is_some_and(|at| now_us >= at.saturating_add(STABLE_US)) {
            self.rebuilt = Rebuilt::default();
        } else {
            self.rebuilt.good_since_us = None;
        }
        if assessment.eligibility == StreamEligibility::Closed {
            if self.reopening.is_none() {
                // Probes that are on their way were sent before this closure, also if
                // they were sent after an earlier one.
                for probe in self.probes.iter_mut().flatten() {
                    probe.after_closure = false;
                }
            }
            let reopening = self.reopening.get_or_insert(Reopening {
                closed_us: now_us,
                ..Reopening::default()
            });
            // Whatever is broken now must be proven again from the start.
            if matches!(
                conditions.transport,
                TransportEvidence::Dead | TransportEvidence::Slow
            ) {
                reopening.fast_probes = 0;
                reopening.messages = 0;
            }
            if !healthy || conditions.frame_valid != Some(true) {
                reopening.needs_frame = true;
            }
            // `Unknown` is no fault. A first frame that arrives before the first
            // report of the pipeline still counts.
            if conditions.pipeline == PipelineHealth::Impaired
                || conditions.frame_valid == Some(false)
            {
                reopening.frames = 0;
            }
            if !conditions.provides_evidence && !conditions.fresh {
                reopening.frames = 0;
            }
        } else if self.may_reopen(now_us) {
            self.reopening = None;
        }
        assessment
    }

    /// The conditions of ADR-0002, point 7.
    fn may_reopen(&self, now_us: u64) -> bool {
        let Some(reopening) = &self.reopening else {
            return true;
        };
        let proven = if self.support.probe_answers {
            reopening.fast_probes >= 2 && self.pipeline_settled(now_us)
        } else if self.support.periodic_messages {
            reopening.messages >= 2 && self.pipeline_settled(now_us)
        } else {
            reopening.frames >= 3
        };
        proven && (!reopening.needs_frame || reopening.frames >= 1)
    }

    fn pipeline_settled(&self, now_us: u64) -> bool {
        self.healthy_since_us
            .is_some_and(|since| now_us >= since.saturating_add(HEALTHY_PIPELINE_US))
    }

    /// The transport has been without evidence for so long that the stream has to
    /// be rebuilt.
    pub fn needs_reconnect(&self, now_us: u64) -> bool {
        self.transport_closed
            || (self.support.any()
                && now_us >= self.evidence_us.saturating_add(STREAM_RECONNECT_US))
    }

    /// The transport does not answer any more. The picture may still look fine for a moment.
    pub fn is_dead(&self, now_us: u64) -> bool {
        self.transport(now_us) == TransportEvidence::Dead
    }

    /// When the failure behind [`needs_reconnect`](Self::needs_reconnect) was found:
    /// the transport became `Dead`.
    pub fn dead_since_us(&self, now_us: u64) -> u64 {
        if self.support.any() {
            now_us.min(self.evidence_us.saturating_add(LIVENESS_TIMEOUT_US))
        } else {
            now_us
        }
    }

    /// The part that has to be rebuilt now, and since when the picture is broken. Row 3
    /// of the table applies only while the transport is not `Dead`. Asking for the
    /// decoder or the renderer counts as the request.
    pub fn take_recovery(&mut self, now_us: u64) -> Option<(RecoveryTarget, u64)> {
        if self.is_dead(now_us) {
            return None;
        }
        let breakage = self.breakage?;
        if now_us
            < breakage
                .waiting_since_us
                .saturating_add(STREAM_RECONNECT_US)
        {
            return None;
        }
        // Without a known fault, or if no rebuild of a part is left, it is the stream.
        let target = self
            .faults(now_us)
            .map(PipelineFault::target)
            .find(|target| match target {
                RecoveryTarget::Decoder => !self.rebuilt.decoder,
                RecoveryTarget::Renderer => !self.rebuilt.renderer,
                RecoveryTarget::Stream => true,
            })
            .unwrap_or(RecoveryTarget::Stream);
        match target {
            RecoveryTarget::Decoder => self.rebuilt.decoder = true,
            RecoveryTarget::Renderer => self.rebuilt.renderer = true,
            RecoveryTarget::Stream => {}
        }
        self.breakage = Some(Breakage {
            waiting_since_us: now_us,
            ..breakage
        });
        Some((target, breakage.since_us))
    }

    /// The newest evidence, or the start of the epoch.
    pub const fn evidence_us(&self) -> u64 {
        self.evidence_us
    }

    pub const fn is_broken(&self) -> bool {
        self.breakage.is_some()
    }

    /// Every time at which the result can change without an event. Some may
    /// already have passed.
    pub fn deadlines(&self) -> impl Iterator<Item = u64> + '_ {
        let supported = self.support.any();
        let timeouts = [LIVENESS_TIMEOUT_US, STREAM_RECONNECT_US]
            .into_iter()
            .filter(move |_| supported)
            .map(|limit| self.evidence_us.saturating_add(limit));
        let probes = self
            .probes
            .iter()
            .flatten()
            .map(|probe| probe.sent_us.saturating_add(SLOW_PROBE_US));
        let frame = self
            .frame
            .iter()
            .map(|frame| frame.received_us.saturating_add(FRESH_FRAME_US));
        let pipeline = self
            .healthy_since_us
            .into_iter()
            .map(|since| since.saturating_add(HEALTHY_PIPELINE_US));
        let schedule = match self.schedule {
            Schedule::Due(at_us) => Some(at_us),
            Schedule::Requested { at_us, .. } => Some(at_us.saturating_add(SLOW_PROBE_US)),
            Schedule::Off => None,
        };
        let recovery = self.breakage.map(|breakage| {
            breakage
                .waiting_since_us
                .saturating_add(STREAM_RECONNECT_US)
        });
        timeouts
            .chain(probes)
            .chain(frame)
            .chain(pipeline)
            .chain(self.pipeline.deadlines())
            .chain(schedule)
            .chain(recovery)
    }
}

/// What the reducer knows about the evidence, for the tests of its rules.
#[cfg(feature = "test-fixtures")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvidenceView {
    /// Time of the newest evidence, or the start of the epoch.
    pub evidence_us: u64,
    /// Fast answers since the last closure. `None` while the stream allows input.
    pub fast_probes: Option<u8>,
    /// The probe that was requested and not reported as sent.
    pub requested_probe: Option<u64>,
    /// Probes that were sent and whose answer would still be accepted.
    pub remembered_probes: usize,
    /// Those of them that were sent less than 250 ms ago.
    pub waiting_probes: usize,
}

#[cfg(feature = "test-fixtures")]
impl Liveness {
    pub fn view(&self, now_us: u64) -> EvidenceView {
        let probes = || self.probes.iter().flatten();
        EvidenceView {
            evidence_us: self.evidence_us,
            fast_probes: self.reopening.map(|r| r.fast_probes),
            requested_probe: match self.schedule {
                Schedule::Requested { id, .. } => Some(id),
                Schedule::Off | Schedule::Due(_) => None,
            },
            remembered_probes: probes().count(),
            waiting_probes: probes()
                .filter(|p| now_us < p.sent_us.saturating_add(SLOW_PROBE_US))
                .count(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000;

    /// Evidence at 0 ms, and a closure because probe 2, sent at 500 ms, is slow.
    fn slow_link() -> Liveness {
        let support = EvidenceSupport {
            probe_answers: true,
            periodic_messages: false,
            probes_on_request: false,
        };
        let mut liveness = Liveness::new(support, 0);
        liveness.probe_sent(1, 0, 0);
        liveness.probe_answered(1, 0);
        liveness.reopening = None;
        liveness.probe_sent(2, 500 * MS, 500 * MS);
        liveness.evaluate(750 * MS);
        assert!(liveness.is_stale());
        assert_eq!(liveness.transport(750 * MS), TransportEvidence::Slow);
        liveness
    }

    /// CR-11: every value that a late answer can and cannot change. ADR-0002, point 2
    /// accepts the answer and dates it to its sending. Point 7 keeps input closed.
    #[test]
    fn a_late_answer_is_old_evidence_and_no_step_towards_the_reopening() {
        let mut liveness = slow_link();
        assert_eq!(liveness.transport(1_000 * MS), TransportEvidence::Dead);
        assert!(liveness.probe_answered(2, 1_200 * MS));
        liveness.evaluate(1_200 * MS);

        assert_eq!(liveness.evidence_us, 500 * MS, "the time of the sending");
        assert_eq!(liveness.transport(1_200 * MS), TransportEvidence::Slow);
        assert_eq!(liveness.transport(1_500 * MS), TransportEvidence::Dead);
        assert!(!liveness.needs_reconnect(2_500 * MS - 1));
        assert!(liveness.needs_reconnect(2_500 * MS));
        assert!(liveness.is_stale());
        assert_eq!(liveness.reopening.map(|r| r.fast_probes), Some(0));
        // It is at least 250 ms old when it arrives, so it is never recent evidence
        // for a command (point 6, D4).
        assert!(1_200 * MS - liveness.evidence_us >= SLOW_PROBE_US);
    }

    /// An answer that takes longer than the liveness timeout revives nothing.
    #[test]
    fn an_answer_after_the_liveness_timeout_leaves_the_transport_dead() {
        for at_us in [1_500 * MS, 1_999 * MS] {
            let mut liveness = slow_link();
            liveness.probe_answered(2, at_us);
            assert_eq!(liveness.transport(at_us), TransportEvidence::Dead);
        }
    }

    /// RT-02-11 expects `Slow` and no reconnect on a link with 300 ms of latency.
    /// That needs the evidence of the first late answer: without it, the link would be
    /// `Dead` until the answer to the next probe.
    #[test]
    fn a_link_with_a_constant_latency_stays_slow() {
        let mut liveness = slow_link();
        liveness.probe_answered(2, 800 * MS);
        for id in 3..=8 {
            let sent_us = (id - 1) * 500 * MS;
            for at_us in (sent_us - 200 * MS..sent_us).step_by(50_000) {
                assert_eq!(
                    liveness.transport(at_us),
                    TransportEvidence::Slow,
                    "{at_us}"
                );
            }
            liveness.probe_sent(id, sent_us, sent_us);
            for at_us in (sent_us..sent_us + 300 * MS).step_by(50_000) {
                assert_eq!(
                    liveness.transport(at_us),
                    TransportEvidence::Slow,
                    "{at_us}"
                );
            }
            liveness.probe_answered(id, sent_us + 300 * MS);
            assert!(!liveness.needs_reconnect(sent_us + 500 * MS));
        }
    }
}
