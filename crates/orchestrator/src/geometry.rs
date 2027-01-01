//! Geometry barrier, transform validity and the geometry snapshot (ADR-0005 and
//! D3 in the design record).
//!
//! Every change ends the snapshot that is in effect, takes a new geometry epoch
//! and starts the barrier:
//!
//! 1. Wait until 50 ms passed without another change.
//! 2. If the mode needs a transform, read the metrics and the orientation.
//! 3. Let the UI present a frame with the new layout, and wait until it did.
//! 4. If the mode needs a transform, read again. Both readings must agree.
//! 5. Commit a new snapshot.
//!
//! The frame may be one that is already there, unless a change could have altered
//! the picture. Only its pixels are used again, never an old layout or reading.

use mirrorbridge_contracts::{
    CoordinateMode, DeviceMetrics, Orientation, Reliability, StreamEligibility,
};
use mirrorbridge_coord::{aspect_fit, CoordinateTransform, Dpi, PhysicalRect, PixelSize};

use crate::event::Failure;
use crate::evidence::{OrientationRecords, Versions};
use crate::liveness::{Crop, Frame};

/// The geometry must be unchanged for this long. `[ASSUMPTION]`
pub const SETTLE_US: u64 = 50_000;
/// After this time without a snapshot, a diagnostic is reported. Input stays
/// closed. `[ASSUMPTION]`
pub const BARRIER_REPORT_US: u64 = 500_000;
/// Reads that one barrier may repeat because the answer was older than the
/// change. `[ASSUMPTION]`
const MAX_REPEATED_READS: u8 = 3;
/// New frames that a barrier needs while the eligibility is `Limited`.
const LIMITED_FRAMES: u8 = 3;

/// Where an orientation reading comes from (ADR-0005, point 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrientationSource {
    /// How the control backend says that the interface is drawn.
    Interface,
    /// How the phone is held. Never used, for example because of rotation lock.
    Device,
}

/// One orientation reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrientationReading {
    /// Where it comes from.
    pub source: OrientationSource,
    /// The value.
    pub orientation: Orientation,
    /// What it is worth.
    pub reliability: Reliability,
    /// When the backend read it, in monotonic microseconds.
    pub observed_us: u64,
}

/// The answer to [`Effect::ReadGeometry`](crate::Effect::ReadGeometry).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GeometryReading {
    /// Size of the control window. `None` if the read failed or the backend has
    /// no metrics.
    pub metrics: Option<DeviceMetrics>,
    /// Orientation readings, at most one for each source.
    pub orientations: [Option<OrientationReading>; 2],
    /// The backend gave no metrics, for a reason that is about more than the metrics.
    pub refusal: Option<ReadRefusal>,
    /// The metrics came after the limit of the read. They carry no time of their own, so they
    /// can only show that something has changed (ADR-0021).
    pub is_late: bool,
}

/// The backend said something about the phone, the connection or itself. Errors that are only about
/// the metrics are not here (ADR-0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRefusal {
    /// What the backend said.
    pub failure: Failure,
    /// When the backend was called. The answer says nothing about the time before.
    pub began_us: u64,
}

/// Whether a position on the picture can be mapped to the phone (ADR-0005,
/// point 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformValidity {
    /// Every check passed.
    Valid,
    /// Nothing contradicts the transform, but a check is missing or cannot decide.
    Ambiguous,
    /// A check failed.
    Invalid,
}

/// The confirmed geometry. Nothing can change it, and a new one replaces it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometrySnapshot {
    geometry_epoch: u64,
    stream_epoch: u64,
    control_epoch: u64,
    geometry_revision: u64,
    frame_size: PixelSize,
    crop: Crop,
    content: PhysicalRect,
    dpi: Dpi,
    metrics: Option<DeviceMetrics>,
    orientation: Option<Orientation>,
    validity: TransformValidity,
    transform: Option<CoordinateTransform>,
}

impl GeometrySnapshot {
    /// The epoch that commands for this geometry carry.
    #[must_use]
    pub const fn geometry_epoch(&self) -> u64 {
        self.geometry_epoch
    }

    /// The stream epoch of the presented frame.
    #[must_use]
    pub const fn stream_epoch(&self) -> u64 {
        self.stream_epoch
    }

    /// The control epoch of the readings.
    #[must_use]
    pub const fn control_epoch(&self) -> u64 {
        self.control_epoch
    }

    /// The geometry revision of the stream.
    #[must_use]
    pub const fn geometry_revision(&self) -> u64 {
        self.geometry_revision
    }

    /// Size of the whole frame.
    #[must_use]
    pub const fn frame_size(&self) -> PixelSize {
        self.frame_size
    }

    /// The part of the frame that shows the phone.
    #[must_use]
    pub const fn crop(&self) -> Crop {
        self.crop
    }

    /// Where the picture is drawn, in physical pixels.
    #[must_use]
    pub const fn content(&self) -> PhysicalRect {
        self.content
    }

    /// The DPI that belongs to [`content`](Self::content).
    #[must_use]
    pub const fn dpi(&self) -> Dpi {
        self.dpi
    }

    /// The metrics of the control window, if the mode uses them.
    #[must_use]
    pub const fn metrics(&self) -> Option<DeviceMetrics> {
        self.metrics
    }

    /// The interface orientation, if a usable reading exists.
    #[must_use]
    pub const fn orientation(&self) -> Option<Orientation> {
        self.orientation
    }

    /// Whether absolute input is possible.
    #[must_use]
    pub const fn validity(&self) -> TransformValidity {
        self.validity
    }

    /// The mapping. Exists only if the validity is `Valid`.
    #[must_use]
    pub const fn transform(&self) -> Option<CoordinateTransform> {
        self.transform
    }
}

/// What the checks of ADR-0005, point 3 decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Verdict {
    validity: TransformValidity,
    /// The stream and the control disagree about the direction (`GEO-001`).
    mismatch: bool,
    rotation: Option<mirrorbridge_contracts::Rotation>,
}

/// Portrait or landscape. `None` for a square.
fn class(width: f64, height: f64) -> Option<bool> {
    (width != height).then_some(width > height)
}

/// The same for a picture.
fn direction_of(size: PixelSize) -> Option<bool> {
    class(f64::from(size.width_px), f64::from(size.height_px))
}

const fn is_landscape(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::LandscapeLeft | Orientation::LandscapeRight
    )
}

/// Runs the checks. A failed check ranks above an open one.
fn judge(
    picture: PixelSize,
    phone: PhoneGeometry,
    records: Option<&OrientationRecords>,
    versions: Option<Versions>,
) -> Verdict {
    let verdict = |validity, mismatch, rotation| Verdict {
        validity,
        mismatch,
        rotation,
    };
    let (Some(metrics), orientation) = (phone.metrics, phone.orientation) else {
        return verdict(TransformValidity::Ambiguous, false, None);
    };
    let (width, height) = (f64::from(picture.width_px), f64::from(picture.height_px));
    let picture_class = class(width, height);
    let window_class = class(metrics.width_pt, metrics.height_pt);
    let interface_class = orientation.map(is_landscape);
    let differ = |a: Option<bool>, b: Option<bool>| a.zip(b).is_some_and(|(a, b)| a != b);

    // Check 3. The reported direction must fit both, too.
    if differ(picture_class, window_class)
        || differ(picture_class, interface_class)
        || differ(window_class, interface_class)
    {
        return verdict(TransformValidity::Invalid, true, None);
    }
    // Check 4: |a - b| <= 2% of b for the ratios a and b, without a division.
    let (a, b) = (width * metrics.height_pt, height * metrics.width_pt);
    if (a - b).abs() * 50.0 > b {
        return verdict(TransformValidity::Invalid, false, None);
    }
    // Checks 1 and 2. The record tells the rotation, and the metrics must agree.
    let rotation = orientation
        .and_then(|orientation| records?.rotation(versions, orientation))
        .filter(|rotation| *rotation == metrics.rotation);
    if picture_class.is_none() || window_class.is_none() || rotation.is_none() {
        return verdict(TransformValidity::Ambiguous, false, None);
    }
    verdict(TransformValidity::Valid, false, rotation)
}

/// What the control side says about the phone.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct PhoneGeometry {
    metrics: Option<DeviceMetrics>,
    orientation: Option<Orientation>,
}

impl PhoneGeometry {
    /// Both know a value, and it is not the same. A missing value is no change.
    fn differs_from(&self, other: &Self) -> bool {
        self.metrics.zip(other.metrics).is_some_and(|(a, b)| a != b)
            || self
                .orientation
                .zip(other.orientation)
                .is_some_and(|(a, b)| a != b)
    }

    /// A missing value is taken from the older reading.
    fn or(self, older: Self) -> Self {
        Self {
            metrics: self.metrics.or(older.metrics),
            orientation: self.orientation.or(older.orientation),
        }
    }

    fn is_complete(&self) -> bool {
        self.metrics.is_some() && self.orientation.is_some()
    }

    fn is_landscape(&self) -> Option<bool> {
        self.metrics.and_then(|m| class(m.width_pt, m.height_pt))
    }
}

/// Only this source says how the interface is drawn (ADR-0005, point 2).
fn interface(readings: &[Option<OrientationReading>; 2]) -> Option<&OrientationReading> {
    let mut readings = readings.iter().flatten();
    readings.find(|reading| reading.source == OrientationSource::Interface)
}

/// The value, if it is worth anything.
fn usable(reading: &OrientationReading) -> Option<Orientation> {
    let is_reliable = matches!(
        reading.reliability,
        Reliability::Verified | Reliability::Reported
    );
    (is_reliable && reading.orientation != Orientation::Unknown).then_some(reading.orientation)
}

/// What a check says about the geometry that is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Comparison {
    Same,
    /// The phone is not the same any more, and the picture may be older than that.
    Changed,
    /// The metrics cannot be read any more. The old ones are never used again.
    Lost,
    /// Something that the snapshot does not have can be read again.
    Returned,
}

/// The current picture and window, as the barrier sees them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Surroundings<'a> {
    /// `None` while no control connection can be used.
    pub mode: Option<CoordinateMode>,
    pub eligibility: StreamEligibility,
    pub frame: Option<&'a Frame>,
    pub stream_epoch: u64,
    pub control_epoch: u64,
    pub records: Option<&'a OrientationRecords>,
    pub versions: Option<Versions>,
}

impl Surroundings<'_> {
    fn needs_transform(&self) -> bool {
        self.mode.is_some_and(CoordinateMode::accepts_absolute)
    }

    /// The backend is known, and it takes no positions. So nothing depends on the direction.
    fn has_no_positions(&self) -> bool {
        self.mode.is_some() && !self.needs_transform()
    }
}

/// What the barrier needs from outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Request {
    Read,
    Present {
        frame_id: u64,
        geometry_revision: u64,
        content: PhysicalRect,
        dpi: Dpi,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// Waits for a quiet moment and for everything that a request needs.
    Waiting,
    /// The stream became unsafe after the barrier had begun. It starts again.
    Interrupted,
    /// Nothing more can be done before the next change.
    GivenUp,
    PresentDue,
    FirstRead {
        request_id: u64,
    },
    /// A read is needed again, or for the first time.
    ReadDue {
        second: bool,
    },
    Presenting {
        frame_id: u64,
        /// The frame that the UI showed. It may not be known to the stream yet.
        shown: Option<u64>,
    },
    SecondRead {
        request_id: u64,
    },
    /// Everything is known, but the frame or the stream does not allow it yet.
    Complete,
    Committed,
}

/// The picture turned between portrait and landscape (ADR-0034). It explains one report.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Turn {
    /// When the first picture with the new shape arrived.
    arrived_us: u64,
    /// A snapshot was committed after the backend had reported a change, so this turn belongs to
    /// that one.
    has_report: bool,
}

/// Why the picture on the screen may be older than the phone.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Doubt {
    /// Only a frame that arrives after this time shows the phone.
    Since(u64),
    /// The backend has reported one change since the last snapshot, and it said when it saw it. A
    /// picture that turned after `after_us` shows it too, which is enough without positions.
    Reported { after_us: u64, heard_us: u64 },
}

impl Doubt {
    const fn heard_us(self) -> u64 {
        let (Self::Since(heard_us) | Self::Reported { heard_us, .. }) = self;
        heard_us
    }
}

/// A value that was read from the phone, and the time that it is from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Said<T> {
    value: T,
    from_us: u64,
}

impl<T: Copy + PartialEq> Said<T> {
    /// The phone has turned more than once between the two. Either both are portrait or both are
    /// landscape, and they differ. Or the older one still was from before the turn, although the
    /// turn was known for a while (`quiet_us`).
    fn has_turned_again(
        older: Option<Self>,
        newer: Option<Self>,
        is_landscape: impl Fn(T) -> Option<bool>,
        quiet_us: impl Fn(Option<bool>) -> u64,
    ) -> bool {
        older.zip(newer).is_some_and(|(older, newer)| {
            let (before, after) = (is_landscape(older.value), is_landscape(newer.value));
            older.value != newer.value && (before == after || older.from_us >= quiet_us(after))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    content: PhysicalRect,
    dpi: Dpi,
}

/// The only writer of the geometry epoch.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Geometry {
    epoch: u64,
    area: Option<PhysicalRect>,
    dpi: Option<Dpi>,

    revision: u64,
    /// Size and crop of the newest frame of this stream epoch.
    shape: Option<(PixelSize, Crop)>,
    /// The last turn of the picture in this stream epoch.
    turn: Option<Turn>,
    /// The picture of the phone may have changed. Stays until a snapshot is committed with a current
    /// picture.
    doubt: Option<Doubt>,
    /// The backend reported something since the last snapshot, with or without a time. Or nobody
    /// listened to it for a while, so it could not.
    has_report: bool,
    /// The control side reported a change since the last snapshot with a current picture, so a
    /// different reading is no surprise.
    phone_reported: bool,
    /// The phone as it was read last. Kept over a control reconnect.
    known: PhoneGeometry,
    /// The last values that anything has read, also those that nobody could use.
    last_metrics: Option<Said<DeviceMetrics>>,
    last_orientation: Option<Said<Orientation>>,
    /// When two of them contradicted each other.
    turned_again_us: u64,
    /// Fresh values of the running barrier.
    reading: PhoneGeometry,
    /// Everything that the running barrier has heard, also too late. Two of its answers that
    /// contradict each other mean a turn between them, whatever was reported before.
    heard: PhoneGeometry,

    changed_us: u64,
    /// The running barrier began with a picture that only its turn makes count (ADR-0034), so the
    /// backend takes no positions (ADR-0035). The time is when the state heard of the change.
    by_turn: Option<u64>,
    /// A picture that arrived at this time or before is never current. It counted by its turn, or
    /// something had read a second turn.
    positions_after_us: u64,
    step: Step,
    layout: Option<Layout>,
    /// The frame that the UI showed with this layout, or a newer one.
    shown_frame: u64,
    /// When the running read was requested.
    read_since_us: u64,
    last_read: u64,
    repeated_reads: u8,
    reported: bool,
    /// New frames since the change, and the arrival of the first and last one.
    frames: u8,
    frames_span: Option<(u64, u64)>,

    snapshot: Option<GeometrySnapshot>,
}

impl Geometry {
    pub const fn new(epoch: u64, now_us: u64) -> Self {
        Self {
            epoch,
            area: None,
            dpi: None,
            revision: 0,
            shape: None,
            turn: None,
            doubt: None,
            has_report: false,
            phone_reported: false,
            known: PhoneGeometry {
                metrics: None,
                orientation: None,
            },
            last_metrics: None,
            last_orientation: None,
            turned_again_us: 0,
            reading: PhoneGeometry {
                metrics: None,
                orientation: None,
            },
            heard: PhoneGeometry {
                metrics: None,
                orientation: None,
            },
            changed_us: now_us,
            by_turn: None,
            positions_after_us: 0,
            step: Step::Waiting,
            layout: None,
            shown_frame: 0,
            read_since_us: 0,
            last_read: 0,
            repeated_reads: 0,
            reported: false,
            frames: 0,
            frames_span: None,
            snapshot: None,
        }
    }

    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub const fn snapshot(&self) -> Option<&GeometrySnapshot> {
        self.snapshot.as_ref()
    }

    /// `GeometryPending` is set.
    pub fn is_pending(&self, mode: Option<CoordinateMode>) -> bool {
        self.snapshot.is_none_or(|snapshot| {
            mode == Some(CoordinateMode::Absolute) && snapshot.validity != TransformValidity::Valid
        })
    }

    /// Ends the snapshot and starts the barrier. The caller took `epoch` from the
    /// process-wide counter.
    pub fn restart(&mut self, epoch: u64, now_us: u64) {
        self.epoch = epoch;
        self.snapshot = None;
        self.changed_us = now_us;
        self.end_turn();
        self.step = Step::Waiting;
        self.layout = None;
        self.shown_frame = 0;
        self.reading = PhoneGeometry::default();
        self.heard = PhoneGeometry::default();
        self.repeated_reads = 0;
        self.reported = false;
        self.frames = 0;
        self.frames_span = None;
    }

    /// Stops for good, because no further epoch exists.
    pub fn stop(&mut self) {
        self.snapshot = None;
        self.by_turn = None;
        self.step = Step::GivenUp;
    }

    /// The barrier ends or begins again. If it relied on the turn of a picture, that picture is never
    /// current, also not after the backend gains positions: nobody can tell whether the phone has
    /// turned again since. The next one has to be newer than the report.
    fn end_turn(&mut self) {
        if let Some(heard_us) = self.by_turn.take() {
            self.positions_after_us = self.positions_after_us.max(heard_us);
        }
    }

    /// The picture of the phone may have changed. Only a frame that arrives after
    /// this moment shows it.
    pub fn require_new_frame(&mut self, now_us: u64) {
        self.doubt = Some(Doubt::Since(now_us));
    }

    /// The control side reported that the size or the orientation changed. If the backend saw one
    /// change, at `seen_us`, and this is the first report since the last snapshot, a picture that
    /// turned after that time shows it as well (ADR-0034). Only relative input may use that (ADR-0035).
    pub fn phone_changed(&mut self, now_us: u64, seen_us: Option<u64>) {
        self.phone_reported = true;
        // Something may have read a second turn already. Or the running barrier has an answer that
        // gives no direction, so this picture had its chance.
        let is_in_vain = self.has_first_answer() && !self.reading.is_complete();
        if is_in_vain || seen_us.is_some_and(|seen_us| self.turned_again_us > seen_us) {
            self.positions_after_us = now_us;
        }
        let is_first = !std::mem::replace(&mut self.has_report, true);
        self.doubt = Some(match seen_us.filter(|_| is_first) {
            // A reading can have shown a change before, and the picture has to be newer than that.
            Some(seen_us) => Doubt::Reported {
                after_us: self.doubt.map_or(0, Doubt::heard_us).max(seen_us),
                heard_us: now_us,
            },
            None => Doubt::Since(now_us),
        });
    }

    /// Nobody reported it, but what was read is not the same any more.
    pub fn reading_changed(&mut self, now_us: u64) {
        self.phone_reported = true;
        self.require_new_frame(now_us);
    }

    /// A new connection begins. The time of a report counts only on the one that brought it. And
    /// nobody heard of what happened in between, so the next report may not be the first change.
    pub fn forget_report(&mut self) {
        if let Some(Doubt::Reported { heard_us, .. }) = self.doubt {
            self.require_new_frame(heard_us);
        }
        self.has_report = true;
    }

    /// A new stream epoch has its own frames and revisions.
    pub fn forget_stream(&mut self) {
        self.revision = 0;
        self.shape = None;
        self.turn = None;
    }

    /// A heartbeat or a proof read the phone. Says what follows (ADR-0017).
    ///
    /// Without a snapshot, a barrier runs. It reads the phone itself, twice, and knows which
    /// change the picture already shows. A restart from here would only ask for one more new
    /// frame, and a static screen does not send one. Without positions, nothing depends on it.
    pub fn compare(
        &mut self,
        has_positions: bool,
        metrics: Option<DeviceMetrics>,
        orientations: &[Option<OrientationReading>; 2],
        asked_us: u64,
        now_us: u64,
    ) -> Comparison {
        let orientation = interface(orientations)
            .filter(|reading| reading.observed_us >= asked_us && reading.observed_us <= now_us)
            .and_then(usable);
        let fresh = PhoneGeometry {
            metrics,
            orientation,
        };
        let Some(snapshot) = self.snapshot.as_ref().filter(|_| has_positions) else {
            return Comparison::Same;
        };
        // An orientation without metrics gives no transform, so it is no reason to close input.
        let returns = metrics.is_some()
            && (snapshot.metrics.is_none()
                || (snapshot.orientation.is_none() && orientation.is_some()));
        // The barrier reads again and finds out whether the phone turned meanwhile.
        if returns {
            Comparison::Returned
        } else if snapshot.metrics.is_some() && metrics.is_none() {
            Comparison::Lost
        } else if fresh.differs_from(&self.known) {
            self.known = fresh.or(self.known);
            Comparison::Changed
        } else {
            Comparison::Same
        }
    }

    /// Every answer that the state waited for is heard here first, also if nobody can use it: a check
    /// while the window is minimized, a value that is too old, or an answer that brings new
    /// abilities. If it contradicts what was heard before, the phone has turned again, and the turn
    /// of the picture shows only the first one (ADR-0034). `asked_us` is `None` for the barrier.
    ///
    /// Since ADR-0035 no barrier with positions relies on a turn, so what is found here closes nothing
    /// that is not closed anyway. It stays as the memory that CR-68 (KI-62) needs: a contradiction does
    /// not yet end positions that rest on a newer picture.
    ///
    /// Returns whether a barrier runs with such a picture.
    pub fn listen(
        &mut self,
        metrics: Option<DeviceMetrics>,
        orientations: &[Option<OrientationReading>; 2],
        asked_us: Option<u64>,
        now_us: u64,
    ) -> bool {
        let metrics = metrics.and_then(|metrics| metrics.validate().ok());
        let metrics = metrics.map(|value| Said {
            value,
            from_us: asked_us.unwrap_or(self.read_since_us),
        });
        // Also a value from a clock that runs ahead. It opens nothing, but it tells a direction.
        let orientation = interface(orientations).and_then(|reading| {
            usable(reading).map(|value| Said {
                value,
                from_us: reading.observed_us,
            })
        });
        let heard_us = match self.doubt {
            Some(Doubt::Reported { heard_us, .. }) => Some(heard_us),
            _ => None,
        };
        let picture = self.shape.and_then(|(_, crop)| direction_of(crop.size));
        let quiet_us = |after: Option<bool>| {
            let turn = self
                .turn
                .filter(|turn| !turn.has_report && picture == after);
            let known_us = turn.map(|turn| turn.arrived_us).into_iter().chain(heard_us);
            known_us
                .min()
                .map_or(u64::MAX, |us| us.saturating_add(SETTLE_US))
        };
        let window = |metrics: DeviceMetrics| class(metrics.width_pt, metrics.height_pt);
        let direction = |orientation| Some(is_landscape(orientation));
        let has_turned = Said::has_turned_again(self.last_metrics, metrics, window, quiet_us)
            || Said::has_turned_again(self.last_orientation, orientation, direction, quiet_us);
        self.last_metrics = metrics.or(self.last_metrics);
        self.last_orientation = orientation.or(self.last_orientation);
        if has_turned {
            self.turned_again_us = now_us;
            self.positions_after_us = self.positions_after_us.max(heard_us.unwrap_or(0));
        }
        has_turned && self.by_turn.is_some()
    }

    /// Metrics that came too late open nothing, because nobody knows when they were read. Returns
    /// whether they show a change that nothing else has shown yet, neither a report nor the
    /// picture. It is remembered, so the same value does not ask for a new picture twice.
    pub fn read_too_late(
        &mut self,
        metrics: Option<DeviceMetrics>,
        around: &Surroundings,
        now_us: u64,
    ) -> bool {
        let late = PhoneGeometry {
            metrics: metrics.and_then(|metrics| metrics.validate().ok()),
            orientation: None,
        };
        self.hear(late, around, now_us)
    }

    /// Another backend starts without metrics and readings.
    pub fn forget_phone(&mut self) {
        self.known = PhoneGeometry::default();
        (self.last_metrics, self.last_orientation) = (None, None);
    }

    /// Returns whether the window changed. `area` is `None` for a window that
    /// cannot show a picture, for example a minimized one.
    pub fn set_area(&mut self, area: Option<PhysicalRect>) -> bool {
        std::mem::replace(&mut self.area, area) != area
    }

    /// Returns whether the scaling changed.
    pub fn set_dpi(&mut self, dpi: Dpi) -> bool {
        self.dpi.replace(dpi) != Some(dpi)
    }

    /// Returns whether the stream announced a newer geometry.
    pub fn revise(&mut self, revision: u64) -> bool {
        let newer = revision > self.revision;
        if newer {
            self.revision = revision;
        }
        newer
    }

    /// Returns whether the picture on the screen no longer has the geometry that is
    /// in effect.
    pub fn frame_changes_geometry(&mut self, frame: &Frame) -> bool {
        if frame.geometry_revision < self.revision {
            // An old picture came back. The snapshot does not describe it. While a
            // barrier runs, there is nothing to end, and the frame cannot complete it.
            return self.snapshot.is_some();
        }
        let shape = Some((frame.size, frame.crop));
        let before = std::mem::replace(&mut self.shape, shape);
        self.see_turn(before, frame);
        self.revise(frame.geometry_revision) || before != shape
    }

    /// Remembers that the picture turned between portrait and landscape. Anything between the two,
    /// such as a square, leaves nothing that a report could be compared with.
    fn see_turn(&mut self, before: Option<(PixelSize, Crop)>, frame: &Frame) {
        let before = before.and_then(|(_, crop)| direction_of(crop.size));
        let after = direction_of(frame.crop.size);
        if before.is_some() && before == after {
            return;
        }
        self.turn = before.and(after).map(|_| Turn {
            arrived_us: frame.received_us,
            has_report: false,
        });
    }

    /// Counts frames for the rule of `Limited`. Call it after a restart that the
    /// frame caused, because that frame already shows the new geometry.
    pub fn count_frame(&mut self, frame: &Frame) {
        if self.is_current(frame) {
            self.frames = self.frames.saturating_add(1);
            let first = self
                .frames_span
                .map_or(frame.received_us, |(first, _)| first);
            self.frames_span = Some((first, frame.received_us));
        }
    }

    /// The frame shows the current geometry (conditions 2 and 3 of D3): it arrived after the state had
    /// heard of every change.
    ///
    /// Its turn is not enough for that. After one more half turn that nobody reports, the picture, the
    /// report and every later reading are the same as after a single turn (ADR-0035).
    fn is_current(&self, frame: &Frame) -> bool {
        frame.geometry_revision == self.revision
            && self.is_newer_than_all(frame)
            && frame.received_us > self.positions_after_us
    }

    /// Without positions, nothing depends on the direction. So relative input may open with the picture
    /// of the turn already, while the barrier goes on waiting for a current one (ADR-0035). That needs
    /// a stream that proves by itself that it lives, and it does not replace a snapshot.
    fn is_enough_for_now(&self, frame: &Frame, around: &Surroundings) -> bool {
        self.snapshot.is_none()
            && around.has_no_positions()
            && around.eligibility == StreamEligibility::Full
            && frame.geometry_revision == self.revision
            && self.shows_the_change(frame)
    }

    /// It arrived after the state had heard of every change.
    fn is_newer_than_all(&self, frame: &Frame) -> bool {
        self.doubt
            .is_none_or(|doubt| frame.received_us > doubt.heard_us())
    }

    /// After the backend had seen the change, the picture turned between portrait and landscape, and
    /// no other report belongs to that turn. So the picture shows this change, also if the
    /// state heard of it only later (ADR-0034). It does not show whether the phone turned again, so
    /// this is enough only without positions (ADR-0035).
    fn shows_the_change(&self, frame: &Frame) -> bool {
        let (Some(Doubt::Reported { after_us, .. }), Some(turn)) = (self.doubt, self.turn) else {
            return false;
        };
        let is_shown = frame.received_us >= turn.arrived_us;
        !turn.has_report && turn.arrived_us > after_us && is_shown
    }

    /// The frame, if the stream and the picture allow the barrier to go on.
    fn usable_frame<'a>(&self, around: &Surroundings<'a>) -> Option<&'a Frame> {
        let enough = match around.eligibility {
            StreamEligibility::Full => true,
            StreamEligibility::Limited => {
                self.frames >= LIMITED_FRAMES
                    && self
                        .frames_span
                        .is_some_and(|(first, last)| last.saturating_sub(first) >= SETTLE_US)
            }
            StreamEligibility::Closed => false,
        };
        around.frame.filter(|frame| {
            (enough && self.is_current(frame)) || self.is_enough_for_now(frame, around)
        })
    }

    /// The barrier began with a picture from before the report, and that leads to no transform. The
    /// readings are too old, do not fit the picture or are not complete, for example because the
    /// window of the phone turns later. Then the next picture has to count.
    ///
    /// Only readings can mislead, and a barrier that reads never begins with such a picture any more
    /// (ADR-0035). So this is a second line of defence, like the same check in the reducer.
    fn is_misled(&self, around: &Surroundings) -> bool {
        let is_useless =
            |frame: &Frame| self.judge(frame, around).validity != TransformValidity::Valid;
        self.by_turn.is_some()
            && match self.step {
                Step::GivenUp => true,
                Step::Complete => self.usable_frame(around).is_some_and(is_useless),
                _ => false,
            }
    }

    /// What the two readings of the barrier say about this picture.
    fn judge(&self, frame: &Frame, around: &Surroundings) -> Verdict {
        judge(
            frame.crop.size,
            self.reading,
            around.records,
            around.versions,
        )
    }

    /// Whether the barrier has to begin again, because it began with the wrong picture, or because
    /// the stream was unsafe after it had begun and is safe again.
    pub fn must_begin_again(&mut self, around: &Surroundings) -> bool {
        if self.is_misled(around) {
            return true;
        }
        match self.step {
            Step::Waiting | Step::Committed | Step::GivenUp => false,
            Step::Interrupted => around.eligibility != StreamEligibility::Closed,
            _ => {
                if around.eligibility == StreamEligibility::Closed {
                    self.step = Step::Interrupted;
                }
                false
            }
        }
    }

    /// Goes on as far as possible and returns at most one request. The caller
    /// reports the ID of a read with [`read_started`](Self::read_started).
    pub fn advance(&mut self, around: &Surroundings, now_us: u64) -> Option<Request> {
        around.mode?;
        if self.step == Step::Waiting && now_us >= self.changed_us.saturating_add(SETTLE_US) {
            let frame = self.usable_frame(around)?;
            let (area, dpi) = (self.area?, self.dpi?);
            // Fails only if the picture would be thinner than a pixel.
            let content = aspect_fit(&area, frame.crop.size).ok()?;
            self.by_turn = self
                .doubt
                .map(Doubt::heard_us)
                .filter(|_| !self.is_newer_than_all(frame));
            self.layout = Some(Layout { content, dpi });
            if around.needs_transform() {
                self.step = Step::ReadDue { second: false };
            } else {
                self.step = Step::PresentDue;
            }
        }
        match self.step {
            Step::ReadDue { .. } => Some(Request::Read),
            Step::PresentDue => self.present(around),
            Step::Presenting {
                shown: Some(shown), ..
            } => {
                let frame = self.usable_frame(around)?;
                if frame.frame_id < shown {
                    return None; // The stream has not reported this frame yet.
                }
                self.shown_frame = shown;
                if around.needs_transform() {
                    self.step = Step::ReadDue { second: true };
                    return Some(Request::Read);
                }
                self.step = Step::Complete;
                None
            }
            _ => None,
        }
    }

    pub fn read_started(&mut self, request_id: u64, now_us: u64) {
        if let Step::ReadDue { second } = self.step {
            self.read_since_us = now_us;
            self.last_read = request_id;
            self.step = if second {
                Step::SecondRead { request_id }
            } else {
                Step::FirstRead { request_id }
            };
        }
    }

    fn present(&mut self, around: &Surroundings) -> Option<Request> {
        let frame = self.usable_frame(around)?;
        let layout = self.layout?;
        self.step = Step::Presenting {
            frame_id: frame.frame_id,
            shown: None,
        };
        Some(Request::Present {
            frame_id: frame.frame_id,
            geometry_revision: self.revision,
            content: layout.content,
            dpi: layout.dpi,
        })
    }

    /// Whether an acknowledgement of the current epoch fits: it names the requested
    /// frame or a newer one, and the current revision.
    pub fn awaits_presentation(&self, frame_id: u64, revision: u64) -> bool {
        revision == self.revision
            && matches!(self.step, Step::Presenting { frame_id: requested, shown: None }
                if frame_id >= requested)
    }

    /// The UI showed a frame with the requested layout.
    pub fn presented(&mut self, frame_id: u64) {
        if let Step::Presenting { shown, .. } = &mut self.step {
            *shown = Some(frame_id);
        }
    }

    /// The barrier waits for an answer of the backend.
    pub const fn is_reading(&self) -> bool {
        matches!(self.step, Step::FirstRead { .. } | Step::SecondRead { .. })
    }

    /// The running barrier has its first answer.
    const fn has_first_answer(&self) -> bool {
        matches!(
            self.step,
            Step::PresentDue
                | Step::Presenting { .. }
                | Step::ReadDue { second: true }
                | Step::SecondRead { .. }
                | Step::Complete
        )
    }

    /// This read was requested. A newer one may have taken its place.
    pub const fn was_read(&self, id: u64) -> bool {
        id <= self.last_read
    }

    /// Whether the read with this ID is running.
    pub fn awaits_read(&self, id: u64) -> bool {
        matches!(self.step, Step::FirstRead { request_id } | Step::SecondRead { request_id }
            if request_id == id)
    }

    /// The answer to the running read. `false` if the phone is not what the current
    /// frame shows.
    pub fn read_finished(
        &mut self,
        reading: &GeometryReading,
        around: &Surroundings,
        now_us: u64,
    ) -> bool {
        let second = matches!(self.step, Step::SecondRead { .. });
        self.by_turn = self.by_turn.map(|_| now_us);
        let interface = interface(&reading.orientations);
        if interface.is_some_and(|r| r.observed_us < self.read_since_us || r.observed_us > now_us) {
            // An old value says nothing about the last change or presentation.
            if self.repeated_reads == MAX_REPEATED_READS {
                self.step = Step::GivenUp;
                return true;
            }
            self.repeated_reads += 1;
            self.step = Step::ReadDue { second };
            return true;
        }
        let fresh = PhoneGeometry {
            metrics: reading.metrics.and_then(|metrics| metrics.validate().ok()),
            orientation: interface.and_then(usable),
        };
        if self.hear(fresh, around, now_us) {
            return false;
        }
        if second {
            // Both readings must know a value. One alone proves nothing.
            self.reading = PhoneGeometry {
                metrics: self.reading.metrics.and(fresh.metrics),
                orientation: self.reading.orientation.and(fresh.orientation),
            };
            self.step = Step::Complete;
        } else {
            self.reading = fresh;
            self.step = Step::PresentDue;
        }
        true
    }

    /// Remembers an answer. Returns whether it shows a change that the picture may not show.
    ///
    /// An answer is compared with the other one of the same barrier, which is what is known by
    /// then. What that one could not tell is compared with what was known before. Otherwise a turn
    /// between them would become the known state, and nothing would ever notice it.
    fn hear(&mut self, fresh: PhoneGeometry, around: &Surroundings, now_us: u64) -> bool {
        self.by_turn = self.by_turn.map(|_| now_us);
        let turned = fresh.differs_from(&self.heard)
            || (fresh.differs_from(&self.known) && !self.is_explained(&fresh, around));
        self.heard = fresh.or(self.heard);
        self.known = fresh.or(self.known);
        turned
    }

    /// Whether the frame on the screen certainly shows the change that a reading
    /// reveals: the control side reported a change, so the frame had to be newer, or
    /// the picture turned between portrait and landscape together with the phone.
    fn is_explained(&self, fresh: &PhoneGeometry, around: &Surroundings) -> bool {
        let picture = around.frame.and_then(|frame| direction_of(frame.crop.size));
        let turned_to_picture = |before: Option<bool>, after: Option<bool>| {
            after.is_some() && picture == after && before.is_some() && before != after
        };
        // This barrier has already heard metrics that fit the picture. The orientation that comes
        // with its next answer is the same turn then.
        let follows = self.heard.is_landscape() == picture;
        let direction = |phone: &PhoneGeometry| phone.orientation.map(is_landscape);
        let is_newer = |frame: &Frame| self.is_newer_than_all(frame);
        (self.phone_reported && around.frame.is_some_and(is_newer))
            || turned_to_picture(self.known.is_landscape(), fresh.is_landscape())
            || (follows && turned_to_picture(direction(&self.known), direction(fresh)))
    }

    /// Commits the snapshot if everything holds at this moment. Returns whether
    /// the picture and the control window disagree about the direction.
    ///
    /// A snapshot with a picture that is enough for now is replaced by an equal one as soon as a
    /// current picture comes. Input stays open then.
    pub fn commit(&mut self, around: &Surroundings) -> Option<bool> {
        if self.step != Step::Complete {
            return None;
        }
        let frame = self.usable_frame(around)?;
        let layout = self.layout?;
        if frame.frame_id < self.shown_frame {
            return None;
        }
        let verdict = self.judge(frame, around);
        self.snapshot = Some(GeometrySnapshot {
            geometry_epoch: self.epoch,
            stream_epoch: around.stream_epoch,
            control_epoch: around.control_epoch,
            geometry_revision: self.revision,
            frame_size: frame.size,
            crop: frame.crop,
            content: layout.content,
            dpi: layout.dpi,
            metrics: self.reading.metrics,
            orientation: self.reading.orientation,
            validity: verdict.validity,
            transform: verdict
                .rotation
                .map(|rotation| CoordinateTransform::new(layout.dpi, layout.content, rotation)),
        });
        if !self.is_current(frame) {
            // Relative input opens for now. The barrier goes on and waits for a current picture, and
            // nothing that the state has heard is settled before that one comes.
            self.end_turn();
            self.has_report = false;
            self.step = Step::Waiting;
            return Some(verdict.mismatch);
        }
        // The readings gave no direction, so a later report finds no proof in this turn.
        let is_in_vain = around.needs_transform() && verdict.validity != TransformValidity::Valid;
        if let Some(turn) = self.turn.as_mut().filter(|_| self.has_report || is_in_vain) {
            turn.has_report = true;
        }
        self.end_turn();
        self.doubt = None;
        self.has_report = false;
        self.phone_reported = false;
        self.step = Step::Committed;
        Some(verdict.mismatch)
    }

    /// Whether the barrier has taken too long. `true` once for each barrier.
    pub fn report_delay(&mut self, around: &Surroundings, now_us: u64) -> bool {
        let late = around.mode.is_some()
            && self.snapshot.is_none()
            && !self.reported
            && now_us >= self.changed_us.saturating_add(BARRIER_REPORT_US);
        self.reported |= late;
        late
    }

    pub fn deadlines(&self) -> impl Iterator<Item = u64> {
        let running = self.snapshot.is_none();
        [SETTLE_US, BARRIER_REPORT_US]
            .map(|limit| self.changed_us.saturating_add(limit))
            .into_iter()
            .filter(move |_| running)
    }
}
