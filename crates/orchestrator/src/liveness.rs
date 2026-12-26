//! Stream liveness and eligibility (ADR-0002).
//!
//! Three questions stay separate: whether a picture is visible, whether the
//! iPhone still answers, and whether the stream allows input. Everything here is
//! a function of events and the given time. Sending probes on a schedule, and the
//! check directly before a dispatch (ADR-0002, D4), belong to P1B-3.
//!
//! All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

use mirrorbridge_contracts::{DisplayAvailability, StreamEligibility, StreamState};
use mirrorbridge_coord::PixelSize;

/// A probe that takes this long is slow.
pub const SLOW_PROBE_US: u64 = 250_000;
/// Without evidence for this long, the transport is dead.
pub const LIVENESS_TIMEOUT_US: u64 = 1_000_000;
/// Without evidence for this long, the stream has to be rebuilt.
pub const STREAM_RECONNECT_US: u64 = 2_000_000;
/// A frame of this age is not fresh any more.
pub const FRESH_FRAME_US: u64 = 250_000;
/// How long the pipeline must be healthy before input can open again.
pub const HEALTHY_PIPELINE_US: u64 = 250_000;

/// Unanswered probes that are remembered. With one probe every 500 ms, older ones
/// are past the liveness timeout.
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
}

impl EvidenceSupport {
    const fn any(self) -> bool {
        self.probe_answers || self.periodic_messages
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Probe {
    id: u64,
    sent_us: u64,
    /// Sent after the stream closed input the last time, and before it opened again.
    after_closure: bool,
}

/// What has been seen since the stream closed input (ADR-0002, point 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Reopening {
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
    /// ID of the newest answered probe, and whether it was slow.
    answered: Option<(u64, bool)>,

    pipeline: PipelineHealth,
    healthy_since_us: Option<u64>,
    frame: Option<Frame>,
    /// Frames are missing until the next random access point.
    damaged: bool,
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
            pipeline: PipelineHealth::Unknown,
            healthy_since_us: None,
            frame: None,
            damaged: false,
            reopening: Some(Reopening {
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

    /// Returns `false` for a probe that is not newer than the last one, or that
    /// the receiver did not declare.
    pub fn probe_sent(&mut self, id: u64, sent_us: u64) -> bool {
        if !self.support.probe_answers || id <= self.last_probe_id {
            return false;
        }
        self.last_probe_id = id;
        self.probes.rotate_left(1);
        self.probes[PROBES - 1] = Some(Probe {
            id,
            sent_us,
            after_closure: self.reopening.is_some(),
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
        self.answered = Some((id, slow));
        self.add_evidence(probe.sent_us);
        self.proven = true;
        if let Some(reopening) = &mut self.reopening {
            if slow {
                reopening.fast_probes = 0;
            } else if probe.after_closure {
                reopening.fast_probes = reopening.fast_probes.saturating_add(1);
            }
        }
        true
    }

    /// Returns `false` if the receiver did not declare periodic messages.
    pub fn periodic_message(&mut self, now_us: u64) -> bool {
        if !self.support.periodic_messages {
            return false;
        }
        self.add_evidence(now_us);
        self.proven = true;
        if let Some(reopening) = &mut self.reopening {
            reopening.messages = reopening.messages.saturating_add(1);
        }
        true
    }

    pub fn report_pipeline(&mut self, health: PipelineHealth, now_us: u64) {
        self.pipeline = health;
        self.healthy_since_us = match health {
            PipelineHealth::Healthy => self.healthy_since_us.or(Some(now_us)),
            PipelineHealth::Impaired | PipelineHealth::Unknown => None,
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
            pipeline: self.pipeline,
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
    /// so it cannot hide the one before.
    fn is_slow(&self, now_us: u64) -> bool {
        let overdue = self
            .probes
            .iter()
            .flatten()
            .filter(|p| now_us >= p.sent_us.saturating_add(SLOW_PROBE_US))
            .map(|p| (p.id, true))
            .max();
        overdue.max(self.answered).is_some_and(|(_, slow)| slow)
    }

    /// Updates the reopening conditions. Call it after every event and at every
    /// deadline.
    pub fn evaluate(&mut self, now_us: u64) -> StreamAssessment {
        let conditions = self.conditions(now_us);
        let assessment = conditions.assess();
        if assessment.eligibility == StreamEligibility::Closed {
            if self.reopening.is_none() {
                // Probes that are on their way were sent before this closure, also if
                // they were sent after an earlier one.
                for probe in self.probes.iter_mut().flatten() {
                    probe.after_closure = false;
                }
            }
            let reopening = self.reopening.get_or_insert_default();
            // Whatever is broken now must be proven again from the start.
            if matches!(
                conditions.transport,
                TransportEvidence::Dead | TransportEvidence::Slow
            ) {
                reopening.fast_probes = 0;
                reopening.messages = 0;
            }
            if conditions.pipeline != PipelineHealth::Healthy
                || conditions.frame_valid != Some(true)
            {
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
        timeouts.chain(probes).chain(frame).chain(pipeline)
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
        };
        let mut liveness = Liveness::new(support, 0);
        liveness.probe_sent(1, 0);
        liveness.probe_answered(1, 0);
        liveness.reopening = None;
        liveness.probe_sent(2, 500 * MS);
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
            liveness.probe_sent(id, sent_us);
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
