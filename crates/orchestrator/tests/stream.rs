//! Liveness and stream eligibility (ADR-0002). A scripted receiver in virtual
//! time, which is no evidence for real timing.

use mirrorbridge_contracts::{DisplayAvailability, StreamEligibility, StreamState};
use mirrorbridge_orchestrator::{
    PipelineHealth, StreamAssessment, StreamConditions, TransportEvidence,
};

const TRANSPORTS: [TransportEvidence; 4] = [
    TransportEvidence::Alive,
    TransportEvidence::Slow,
    TransportEvidence::Dead,
    TransportEvidence::Unknown,
];
const PIPELINES: [PipelineHealth; 3] = [
    PipelineHealth::Healthy,
    PipelineHealth::Impaired,
    PipelineHealth::Unknown,
];

/// The rows of ADR-0002, point 4 that hold for an input, in their order.
fn rows(c: StreamConditions) -> Vec<(u8, StreamAssessment)> {
    use DisplayAvailability::{NotShowing, Showing, ShowingOld};
    use StreamEligibility::{Closed, Full, Limited};
    use StreamState::{Handshaking, Live, Stalled};
    let unknown = c.transport == TransportEvidence::Unknown;
    let shown = c.frame_valid.is_some();
    let old_or_none = if shown { ShowingOld } else { NotShowing };
    let by_age = if c.fresh { Showing } else { ShowingOld };
    let broken = c.pipeline != PipelineHealth::Healthy || c.frame_valid == Some(false);
    [
        (
            1,
            c.transport == TransportEvidence::Dead,
            (Closed, Stalled, old_or_none),
        ),
        (2, !shown, (Closed, Handshaking, NotShowing)),
        (3, broken, (Closed, Stalled, ShowingOld)),
        (
            4,
            c.transport == TransportEvidence::Slow,
            (Closed, Stalled, ShowingOld),
        ),
        (
            5,
            c.transport == TransportEvidence::Alive,
            (Full, Live, Showing),
        ),
        (6, unknown && c.provides_evidence, (Closed, Stalled, by_age)),
        (
            7,
            unknown && !c.provides_evidence && c.fresh,
            (Limited, Live, Showing),
        ),
        (
            8,
            unknown && !c.provides_evidence && !c.fresh,
            (Closed, Stalled, ShowingOld),
        ),
    ]
    .into_iter()
    .filter(|(_, applies, _)| *applies)
    .map(|(row, _, (eligibility, state, display))| {
        (
            row,
            StreamAssessment {
                eligibility,
                state,
                display,
            },
        )
    })
    .collect()
}

#[test]
fn rt_02_12_every_combination_matches_one_row() {
    let mut used = [0; 9];
    let mut inputs = 0;
    for transport in TRANSPORTS {
        for provides_evidence in [false, true] {
            for pipeline in PIPELINES {
                for frame_valid in [None, Some(false), Some(true)] {
                    for fresh in [false, true] {
                        let conditions = StreamConditions {
                            transport,
                            provides_evidence,
                            pipeline,
                            frame_valid,
                            fresh,
                        };
                        let rows = rows(conditions);
                        let (row, expected) = *rows.first().expect("a row applies");
                        assert_eq!(conditions.assess(), expected, "row {row}: {conditions:?}");
                        used[usize::from(row)] += 1;
                        inputs += 1;
                    }
                }
            }
        }
    }
    assert_eq!(inputs, 144);
    assert!(used[1..].iter().all(|count| *count > 0), "{used:?}");
}
