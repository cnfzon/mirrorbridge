# Specification amendments

This page says which contract is in force. The original [WIN-IOS-MIRROR-SPEC-001 v1.0](specification.md) stays unchanged as the historical text.

## Rules

1. The specification applies unless an ADR with status `Accepted` changes it.
2. A `Proposed` ADR changes nothing, even after conditional acceptance or a merged pull request.
3. Where an accepted ADR and the specification differ, the ADR wins, but only for the points listed below.
4. A change to this page needs the matching ADR status, set by the maintainer.

## Contract baseline CB-2

| | |
|---|---|
| Date | 2026-12-26 |
| In force | Specification v1.0, amended by ADR-0001, ADR-0003 and ADR-0006 |
| Not in force | ADR-0002, ADR-0004, ADR-0005 (conditionally accepted, revised, waiting for confirmation), ADR-0007 (deferred) |
| Earlier baseline | CB-1: specification v1.0 with ADR-0001, which adds nothing to it |

In short, the baseline now says:

- **Stream safety:** a frame older than 250 ms closes input, and 2 s without a frame rebuilds the stream. Known to be wrong for static screens (SR-01), but safe.
- **Input gate:** a set of closing causes. Open only when the set is empty. One cleanup request for each invalidation.
- **Session state:** always computed by the table in ADR-0006 and never assigned.
- **Retries:** 5 attempts for the stream, two cycles of 5 for control, at most 5 starts in any 60 s for each.
- **Control contract:** the trait and types of sections 2.1 to 2.6, without events.
- **Geometry:** metrics are required for `ControlReady`. A relative-only backend can therefore not become `Active` (SR-07).
- **Receiver:** open. No receiver is approved.

## Accepted amendments

| ID | Section | Finding | ADR | Original behavior | Accepted amendment, now in effect |
|---|---|---|---|---|---|
| AM-01 | 3.1, 3.2, 3.8 | SR-05 | [0003](adr/0003-input-gate-and-release.md) | `InputGate` holds one cause | The state holds a set of causes. The `InputGate` value is derived for display. |
| AM-02 | 2.3, 2.6, 3.5 | SR-06 | 0003 | Release exists as a queued command and as a method | The core uses only `release_all()`, outside the queue and the dispatch guard. `ControlCommand::ReleaseAll` stays in the type but is not sent. |
| AM-03 | 3.5, 3.7, 3.10 | SR-06 | 0003 | No rule for how many cleanups run, or when they count as done | One request for each invalidation, matched by session, epoch and ID. `ReleasePending` stays until it succeeds. |
| AM-04 | 3.2, 3.4 (T04, T06, T14, T15) | SR-02, SR-03 | [0006](adr/0006-session-derivation.md) | Transitions assign session states | Session state is a total function. T01 to T23 describe expected results. |
| AM-05 | 1.4, 3.4 | SR-15 | 0006 | First-frame timeout and stream loss during pairing have no transition | Back to `Discovering` without using a retry; `Reconnecting` |
| AM-06 | 3.4 (T18), 3.6 | SR-04 | 0006 | Cooldown and final failure contradict each other | Defined budget, window, cooldown and reset for each subsystem |

## Pending proposals

These are not in effect. The last column says what applies until they are accepted.

| ID | Section | Finding | ADR | Original behavior | Pending proposal | Effective behavior now |
|---|---|---|---|---|---|---|
| PP-01 | 1.4, 3.4 (T10 to T12), 3.5, 3.6 | SR-01 | [0002](adr/0002-static-screen-liveness.md) | Frame age decides whether input is safe | Four separate conditions with defined evidence, and a conservative fallback | Original |
| PP-02 | 3.10 (T16) | SR-01 | 0002 | Three frames over 50 ms end the barrier | One presented frame, 50 ms, and healthy conditions | Original |
| PP-03 | 2.6, 3.6 | SR-14 | [0004](adr/0004-control-contract-amendments.md) | No events; a long gesture looks like a failure | Busy rule, events with identity and bounded delivery, defined order of timeout and recovery | Original |
| PP-04 | 2.3, 2.4, 2.6 | SR-09 | 0004 | `Debug` prints sensitive values | Redaction by hand in all containing types | Original types, but section 4.4 already forbids logging the values |
| PP-05 | 2.3, 2.4 | SR-18 | 0004 | `Scroll` without position; two gesture IDs | Optional position; IDs must be equal | Original |
| PP-06 | 1.4, 3.10 | SR-08, SR-16 | [0005](adr/0005-geometry-sources.md) | Two writers of `geometry_epoch`; source of `rotation` undefined | One writer; orientation sources, reliability and transform validity | Original |
| PP-07 | 2.7, 3.4 (T06), 3.10 | SR-07 | 0005 | Metrics always required | Rules that depend on the coordinate mode | Original |
| PP-08 | Receiver, 5.8 | — | [0007](adr/0007-receiver-process-boundary.md) | Receiver left open | External process | Original |

## Tests and status of each amendment

Nothing on this page is implemented yet. "RT" tests are defined in the ADRs and listed in [testing.md](testing.md#regression-test-contracts).

| ID | Affected tests of the specification | New tests | Implementation | Verification |
|---|---|---|---|---|
| AM-01 | UT-S04, UT-I12 | RT-03-01, -02, -11 | Not started, P1B | UNVERIFIED |
| AM-02 | UT-I04, CT-04, IT-16 | RT-03-03 to -06 | Not started, P1B | UNVERIFIED |
| AM-03 | UT-I08, UT-S11, IT-15 | RT-03-07 to -10 | Not started, P1B and P3 | UNVERIFIED |
| AM-04 | UT-S01 to UT-S12 | RT-06-01, -02, -08 to -12 | Not started, P1B | UNVERIFIED |
| AM-05 | UT-S04, UT-S12 | RT-06-03 to -05 | Not started, P1B | UNVERIFIED |
| AM-06 | UT-S05 to UT-S07, IT-10 | RT-06-06, -07, -13 to -15 | Not started, P1B and P3 | UNVERIFIED |
| PP-01 | UT-I12, IT-03, IT-06 | RT-02-01 to -04, -06 to -11 | Blocked by the ADR | UNVERIFIED, also needs M4 |
| PP-02 | IT-07 | RT-02-05 | Blocked by the ADR | UNVERIFIED, also needs M3 and M4 |
| PP-03 | CT-06, CT-07, IT-05, IT-11, IT-12, IT-15 | RT-04-01 to -13 | Blocked by the ADR | UNVERIFIED |
| PP-04 | — | RT-04-14 | Blocked by the ADR | UNVERIFIED |
| PP-05 | CT-05 | RT-04-15, -16 | Blocked by the ADR | UNVERIFIED |
| PP-06 | UT-C09, UT-C12, CT-08, IT-07 | RT-05-01 to -10, -13 to -16 | Blocked by the ADR | UNVERIFIED, also needs W4 |
| PP-07 | UT-S01 to UT-S03 with a relative mock | RT-05-11, -12 | Blocked by the ADR | UNVERIFIED |
| PP-08 | IT-01, IT-02 | Listed in ADR-0007 | Deferred to P2 | UNVERIFIED, needs M1 to M4 |

## Traceability of findings

The findings are described in the [specification review](spec-review.md). Severity uses the scale of section 4.1, from S1 (cosmetic) to S5 (wrong input or a privacy risk). It rates what would happen if the original text were implemented literally.

Status: **Accepted** means that the contract is settled but not implemented. **Pending** means that a proposal waits for the maintainer. **Planned** means that no contract change is needed and the work belongs to a later phase.

| Finding | Subject | Severity | Resolution | Owner module | Target phase | ADR | Tests | Status |
|---|---|---|---|---|---|---|---|---|
| SR-01 | Static screen counts as a stall | S4 | Separate liveness, pipeline, frame and geometry | `stream`, `orchestrator` | P1B logic, P2 evidence | 0002 | RT-02-01 to -11, IT-03, IT-06, M4 | Pending |
| SR-02 | Recovery waits for an event that never comes | S3 | Derived session state | `orchestrator` | P1B | 0006 | RT-06-02, UT-S12 | Accepted |
| SR-03 | Session state derived and also assigned | S2 | Derived only | `orchestrator` | P1B | 0006 | RT-06-01, -11 | Accepted |
| SR-04 | Cooldown contradicts final failure | S4 | Retry rules | `orchestrator` | P1B, P3 | 0006 | RT-06-06, -07, -13, -14, IT-10 | Accepted |
| SR-05 | Gate stores one cause | S5 | Set of causes | `orchestrator` | P1B | 0003 | RT-03-01, -02, -08, -11 | Accepted |
| SR-06 | Release can be blocked by the guard | S5 | One cleanup path | `orchestrator`, `control` | P1B, P3 | 0003 | RT-03-03 to -10, UT-I04 | Accepted |
| SR-07 | BLE can never become active | S3 | Rules by coordinate mode | `orchestrator` | P1B | 0005 | RT-05-11, -12 | Pending |
| SR-08 | Two writers of the geometry epoch | S5 | One writer, stream revision | `orchestrator`, `stream` | P1B | 0005 | RT-05-13, -16 | Pending |
| SR-09 | Debug output contains typed text | S5 | Redacted `Debug` | `contracts`, `control` | P1B | 0004 | RT-04-14 | Pending |
| SR-10 | Types in the wrong crates | S1 | Shared types move to `contracts` | `contracts` | P1B | None needed | Dependency check in CI | Planned |
| SR-11 | Latency target impossible at 60 Hz | S2 | Target for each dispatch rate | `orchestrator` | P4A, P6 | None yet | Input benchmark | Planned |
| SR-12 | No receiver or decoder contract | S3 | Define it at the start of P2 | `stream` | P2 | 0002, 0007 | IT-01, IT-02, IT-08 | Planned, waits for both ADRs |
| SR-13 | Mirrored and controlled phone may differ | S5 | Confirmation by the user | `orchestrator`, desktop | P3 | New ADR in P3 | IT-17 | Planned |
| SR-14 | Backend cannot report events or be interrupted | S5 | Busy rule, events, recovery order | `control`, `orchestrator` | P1B | 0004 | RT-04-01 to -13 | Pending |
| SR-15 | Missing transitions | S3 | Total function | `orchestrator` | P1B | 0006 | RT-06-01, -03, -05 | Accepted |
| SR-16 | Source of `rotation` undefined | S5 | Orientation sources and validity | `orchestrator`, adapters | P1B logic, P2, P4B | 0005 | RT-05-01 to -10, -15, M3, W4 | Pending |
| SR-17 | Six error kinds without a strategy | S2 | Documented defaults; the command is never resent | `contracts`, `orchestrator` | P1B | None needed | One reducer test for each kind | Planned |
| SR-18 | Scroll position, two gesture IDs | S5 | Optional position, equal IDs | `control` | P1B | 0004 | RT-04-15, -16 | Pending |
| SR-19 | First sequence number undefined | S2 | Starts at 1 | `orchestrator` | P1B | None needed | Test of the first command | Planned |
| SR-20 | Audio drift from 80 to 200 ms, shorter than 500 ms | S2 | Keep adjusting the presentation time | `stream` | P2 | None needed | IT-09 | Planned |

Totals: 6 accepted, 7 pending, 7 planned.
