//! Merging of input that arrives faster than it is sent (spec section 3.7).
//!
//! Pure functions of two commands. The queue decides which two may meet: only
//! neighbors, so that nothing is merged across another command.

use mirrorbridge_contracts::{
    CommandEnvelope, ControlCommand, CoordinateMode, NormalizedPoint, Phase, RelativeMotion,
};

/// Adds two movements. `None` if the sum does not fit. Nothing is ever cut off.
#[must_use]
pub fn merge_relative(a: RelativeMotion, b: RelativeMotion) -> Option<RelativeMotion> {
    Some(RelativeMotion {
        dx_counts: a.dx_counts.checked_add(b.dx_counts)?,
        dy_counts: a.dy_counts.checked_add(b.dy_counts)?,
    })
}

/// What two commands become.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Merge {
    /// One command with the effect of both. It keeps the earlier deadline.
    Sum(ControlCommand),
    /// The newer command says everything. The older one is not needed any more.
    Newest,
}

/// Merges `newer` into `older`, which is directly before it. `None` keeps both.
pub(crate) fn merge(
    older: &CommandEnvelope,
    newer: &CommandEnvelope,
    mode: CoordinateMode,
) -> Option<Merge> {
    if !same_origin(older, newer) {
        return None;
    }
    match (&older.command, &newer.command) {
        (
            ControlCommand::MoveRelative { motion: a },
            ControlCommand::MoveRelative { motion: b },
        ) => {
            let motion = merge_relative(*a, *b)?;
            Some(Merge::Sum(ControlCommand::MoveRelative { motion }))
        }
        (
            ControlCommand::Scroll {
                horizontal_detents: h1,
                vertical_detents: v1,
                at: at1,
            },
            ControlCommand::Scroll {
                horizontal_detents: h2,
                vertical_detents: v2,
                at: at2,
            },
        ) => {
            if !same_place(*at1, *at2, mode) {
                return None;
            }
            Some(Merge::Sum(ControlCommand::Scroll {
                horizontal_detents: add_same_direction(*h1, *h2)?,
                vertical_detents: add_same_direction(*v1, *v2)?,
                at: *at1,
            }))
        }
        (ControlCommand::Touch { contact: a, .. }, ControlCommand::Touch { contact: b, .. }) => {
            let moves = (a.phase, b.phase) == (Phase::Move, Phase::Move);
            (moves && a.id == b.id).then_some(Merge::Newest)
        }
        _ => None,
    }
}

/// Session, epochs, revision and gesture. The epoch of the stream is not part of a
/// command. A queue never outlives it, because its end closes the gate.
fn same_origin(a: &CommandEnvelope, b: &CommandEnvelope) -> bool {
    let origin = |e: &CommandEnvelope| {
        (
            e.session_id,
            e.control_epoch,
            e.geometry_epoch,
            e.capability_revision,
            e.gesture_id,
        )
    };
    origin(a) == origin(b)
}

/// ADR-0010: a relative backend ignores the position. For every other one, a scroll
/// with and one without a position are different things.
fn same_place(
    a: Option<NormalizedPoint>,
    b: Option<NormalizedPoint>,
    mode: CoordinateMode,
) -> bool {
    !mode.accepts_absolute() || a == b
}

/// Zero has no direction and fits both.
fn add_same_direction(a: i32, b: i32) -> Option<i32> {
    if i64::from(a) * i64::from(b) < 0 {
        return None;
    }
    a.checked_add(b)
}
