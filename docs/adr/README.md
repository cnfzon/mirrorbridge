# Architecture decision records

| ADR | Title | Status | Needed before |
|---|---|---|---|
| [0001](0001-architecture.md) | Modular Rust core with replaceable adapters | Accepted (frozen in the specification) | — |
| [0002](0002-static-screen-liveness.md) | Separate stream liveness from frame age | Proposed | P1 state machine |
| [0003](0003-input-gate-and-release.md) | Input gate causes and one release path | Proposed | P1 state machine |
| [0004](0004-control-contract-amendments.md) | Amendments to the control contract | Proposed | P1 control crate |
| [0005](0005-geometry-sources.md) | Geometry sources and relative-only backends | Proposed | P1 state machine |
| [0006](0006-session-derivation.md) | One complete session derivation | Proposed | P1 state machine |
| [0007](0007-receiver-process-boundary.md) | AirPlay receiver as an external process | Proposed | P2 |

## Process

1. Copy the structure of an existing proposal and take the next number.
2. Include every part that the specification requires: original requirement, evidence of the conflict, proposed change, compatibility impact, alternatives considered, and required regression tests.
3. Open a pull request with status `Proposed`.
4. Only the maintainer changes the status to `Accepted` or `Rejected`. Merging a proposal does not accept it.
5. Do not rewrite an accepted record. Add a new one that supersedes it.
