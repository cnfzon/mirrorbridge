# Regression test matrix

Who has to write each of the 122 regression test contracts of [baseline CB-3](spec-amendments.md#contract-baseline-cb-3), and when. The ADRs define the situations and the expected results. This page does not repeat them.

| State | Contracts | Meaning |
|---|---|---|
| Implemented | 7 | The complete contract is tested |
| Partly implemented | 15 | The backend's part is tested. The part of a later phase is missing, so the contract counts as **not** implemented. |
| Not implemented | 100 | No test exists |

- "Phase" is the phase that completes the contract. The phases are in the [roadmap](roadmap.md#p1-core-contracts-state-machine-and-mock).
- "Device check" names the [hardware test](hardware-validation.md) that must confirm the assumption behind the contract. All of them are `UNVERIFIED`. "No" means that the contract is pure logic.
- `PASS` refers to a run in CI on Linux and Windows with the mock and virtual time. It is no evidence about a real device.
- The implemented tests are in [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5) and reach `main` when it is merged.

## Implemented contracts

File names without a path are in `crates/control/tests/`.

| Contract | Tests |
|---|---|
| RT-04-02 | `mock.rs`: `rt_04_02_…` |
| RT-04-13 | `events.rs`: `rt_04_13_…` (2), `mock.rs`: `every_connection_has_one_receiver_of_its_own` |
| RT-04-15 | `validation.rs`: `rt_04_15_…` |
| RT-04-16 | `contracts/tests/validation.rs` and `validation.rs`: `rt_04_16_…` |
| RT-04-25 | `events.rs` and `src/events.rs`: `rt_04_25_…` |
| RT-04-28 | `events.rs`: `rt_04_28_…` |
| RT-04-29 | `validation.rs`: `rt_04_29_…` (2) |

## Partly implemented contracts

| Contract | Tests of the backend's part | Missing |
|---|---|---|
| RT-03-06 | `contract_mock.rs`: `ct_04_…`, `validation.rs`: `a_release_ends_all_gestures` | State of the gate |
| RT-04-03 | `mock.rs`: `rt_04_03_…` | What the actor records |
| RT-04-07 | `mock.rs`: `events_arrive_while_a_command_runs` | Grace time, dropping, one cleanup request |
| RT-04-09 | `mock.rs`: `events_arrive_while_a_command_runs` | Closing the input |
| RT-04-10 | `events.rs`: `rt_04_10_…` | Effect of both events |
| RT-04-11 | `events.rs`: `rt_04_11_…` | Cleanup and health check |
| RT-04-12 | `events.rs`: `rt_04_12_…`, `mock.rs`: `callbacks_of_an_old_epoch_or_session_can_be_injected`, `properties.rs`: `events_of_other_connections_…` | Discarding and counting |
| RT-04-14 | `contracts/tests/redaction.rs`, `mock.rs`: `nothing_of_the_mock_prints_a_secret` | The real queue entry, event, effect and transition log |
| RT-04-17 | `mock.rs`: `a_late_answer_…` (3), `events.rs`: `an_end_counts_only_…`, `a_stale_end_…`, `properties.rs`: `only_the_latest_new_end_is_evidence` | Ending the doubt |
| RT-04-18 | `mock.rs`: `an_old_operation_never_reports_to_the_new_connection` | Paths B and C |
| RT-04-22 | `mock.rs`: `an_answer_at_the_same_moment_…` | All other subsets and orders |
| RT-04-24 | `events.rs`: `rt_04_24_…` | That the reducer derives nothing |
| RT-04-26 | `events.rs`: `rt_04_26_…` | Closing the gate, reading the state again |
| RT-04-27 | `events.rs`: `rt_04_27_…` | Processing of both |
| RT-04-30 | `contracts/tests/redaction.rs`, `mock.rs`: `nothing_of_the_mock_prints_a_secret` | Real adapters, diagnostics and logs |

## ADR-0002: stream liveness and dispatch

Situations and expected results: [source](adr/0002-static-screen-liveness.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-02-01 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | M4 |
| RT-02-02 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | M4 |
| RT-02-03 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | M4 |
| RT-02-04 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | M4 |
| RT-02-05 | orchestrator | P1B-2 | Rotation barrier | No | UNVERIFIED | No |
| RT-02-06 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | No |
| RT-02-07 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-08 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | No |
| RT-02-09 | orchestrator | P1B-2 | Stream model | No | UNVERIFIED | No |
| RT-02-10 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | No |
| RT-02-11 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | M4 |
| RT-02-12 | orchestrator | P1B-2 | Stream model | No | UNVERIFIED | No |
| RT-02-13 | orchestrator | P1B-2 | Stream model | No | UNVERIFIED | No |
| RT-02-14 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-15 | orchestrator | P1B-2 | Stream model | No | UNVERIFIED | No |
| RT-02-16 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-17 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | M4 |
| RT-02-18 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-19 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-20 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-21 | orchestrator | P1B-3 | Dispatch policy | No | UNVERIFIED | No |
| RT-02-22 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | No |
| RT-02-23 | orchestrator | P1B-3 | Reducer, stream model | No | UNVERIFIED | M4 |

## ADR-0003: input gate and cleanup

Situations and expected results: [source](adr/0003-input-gate-and-release.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-03-01 | orchestrator | P1B-2 | Input gate, cleanup | No | UNVERIFIED | No |
| RT-03-02 | orchestrator | P1B-2 | Input gate, cleanup | No | UNVERIFIED | No |
| RT-03-03 | orchestrator | P1B-2 | Input gate, cleanup | No | UNVERIFIED | No |
| RT-03-04 | orchestrator | P1B-3 | Scheduler | No | UNVERIFIED | No |
| RT-03-05 | orchestrator | P1B-3 | Scheduler | No | UNVERIFIED | No |
| RT-03-06 | orchestrator | P1B-2 | Input gate, cleanup | Partly | PASS for the part | No |
| RT-03-07 | orchestrator | P1B-2 | Input gate, cleanup | No | UNVERIFIED | No |
| RT-03-08 | orchestrator | P1B-2 | Input gate, cleanup | No | UNVERIFIED | No |
| RT-03-09 | orchestrator | P1B-3 | Actor, recovery | No | UNVERIFIED | No |
| RT-03-10 | orchestrator | P1B-3 | Actor, recovery | No | UNVERIFIED | No |
| RT-03-11 | orchestrator | P1B-2 | Input gate, cleanup | No | UNVERIFIED | No |

## ADR-0004: control contract

Situations and expected results: [source](adr/0004-control-contract-amendments.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-04-01 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-02 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-03 | `control`, orchestrator | P1B-3 | Actor | Partly | PASS for the part | No |
| RT-04-04 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-05 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-06 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-07 | `control`, orchestrator | P1B-3 | Actor | Partly | PASS for the part | No |
| RT-04-08 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-09 | `control`, orchestrator | P1B-2 | Reducer | Partly | PASS for the part | No |
| RT-04-10 | `control`, orchestrator | P1B-2 | Reducer | Partly | PASS for the part | No |
| RT-04-11 | `control`, orchestrator | P1B-2 | Reducer | Partly | PASS for the part | No |
| RT-04-12 | `control`, orchestrator | P1B-2 | Reducer | Partly | PASS for the part | No |
| RT-04-13 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-14 | `contracts`, orchestrator | P1B-2 | Queue entry, reducer events, effects | Partly | PASS for the part | No |
| RT-04-15 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-16 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-17 | `control`, orchestrator | P1B-3 | Actor | Partly | PASS for the part | W tests, P4B |
| RT-04-18 | `control`, orchestrator | P1B-3 | Actor | Partly | PASS for the part | W tests, P4B |
| RT-04-19 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-20 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-21 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-22 | `control`, orchestrator | P1B-3 | Actor | Partly | PASS for the part | No |
| RT-04-23 | orchestrator | P1B-3 | Actor | No | UNVERIFIED | No |
| RT-04-24 | `control`, orchestrator | P1B-2 | Reducer | Partly | PASS for the part | No |
| RT-04-25 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-26 | `control`, orchestrator | P1B-3 | Actor | Partly | PASS for the part | No |
| RT-04-27 | `control`, orchestrator | P1B-2 | Reducer | Partly | PASS for the part | No |
| RT-04-28 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-29 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-30 | `contracts`, adapters, diag | P1B-4 | Diagnostics. Each adapter repeats it. | Partly | PASS for the part | No |

## ADR-0005: geometry and validation mode

Situations and expected results: [source](adr/0005-geometry-sources.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-05-01 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-02 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-03 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-04 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-05 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-06 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-07 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-08 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-09 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-10 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-11 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-12 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-13 | orchestrator | P1B-4 | Snapshot, scheduler | No | UNVERIFIED | No |
| RT-05-14 | orchestrator | P1B-4 | Snapshot, scheduler | No | UNVERIFIED | No |
| RT-05-15 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-16 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-17 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-18 | orchestrator | P1B-2 | Transform validity | No | UNVERIFIED | W4 |
| RT-05-19 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-20 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-21 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-22 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-23 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-24 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-25 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-26 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-27 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-28 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-29 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-30 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-31 | orchestrator | P1B-3 | Heartbeat | No | UNVERIFIED | No |
| RT-05-32 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-33 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |
| RT-05-34 | orchestrator | P1B-2 | Geometry snapshot | No | UNVERIFIED | No |

## ADR-0006: session and retries

Situations and expected results: [source](adr/0006-session-derivation.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-06-01 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-02 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-03 | orchestrator | P1B-3 | Retry policy | No | UNVERIFIED | No |
| RT-06-04 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-05 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-06 | orchestrator | P1B-3 | Retry policy | No | UNVERIFIED | No |
| RT-06-07 | orchestrator | P1B-3 | Retry policy | No | UNVERIFIED | No |
| RT-06-08 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-09 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-10 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-11 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-12 | orchestrator | P1B-2 | Session derivation | No | UNVERIFIED | No |
| RT-06-13 | orchestrator | P1B-3 | Retry policy | No | UNVERIFIED | No |
| RT-06-14 | orchestrator | P1B-3 | Retry policy | No | UNVERIFIED | No |
| RT-06-15 | orchestrator | P1B-3 | Retry policy | No | UNVERIFIED | No |

## Rules across records

Situations and expected results: [source](spec-amendments.md#rules-across-several-records).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-X-01 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-02 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-03 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-04 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-05 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-06 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-07 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-08 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-X-09 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
