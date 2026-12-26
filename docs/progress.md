# Progress

Last updated: 2026-12-26

| Phase | Status | Notes |
|---|---|---|
| P0 | Done | [Pull request 1](https://github.com/cnfzon/mirrorbridge/pull/1) is merged. B1, B2 and G1 passed on the target PC. All tests with an iPhone are `UNVERIFIED`. |
| P0.5 | Done | Architecture resolution, [pull request 2](https://github.com/cnfzon/mirrorbridge/pull/2). ADR-0001 to ADR-0006 are accepted, and ADR-0007 is deferred. [Baseline CB-3](spec-amendments.md#contract-baseline-cb-3) is in force. |
| P1A | Done | Coordinate mapping, [pull request 3](https://github.com/cnfzon/mirrorbridge/pull/3). Tap accuracy on an iPhone is `UNVERIFIED`. |
| P1B-1 | In review, not merged | Control contracts, backend events and mock, [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5). Tested with the mock only. |
| P1B-2 to P1B-4 | Not started | Session logic, recovery and integration. See the [steps](roadmap.md#p1-core-contracts-state-machine-and-mock). P1B-2 needs the merge of pull request 5 and the maintainer's approval. |
| E1 | Scheduled, not started | [BLE HID prototype](experiments/ble-hid-feasibility.md). The plan and its place after P1 are approved. The implementation is not. |
| P2 to P7 | Not started | See the [roadmap](roadmap.md). |

## Phase 0

| Item | Status | Evidence |
|---|---|---|
| Repository audit | PASS | [Audit](feasibility-report.md#repository-audit) |
| Specification stored in the repository | PASS | [specification.md](specification.md), unchanged except for line endings |
| Specification review | PASS | [spec-review.md](spec-review.md) |
| Open-source and license research | PASS | [Feasibility report](feasibility-report.md) |
| Rust workspace, tests, lints | PASS | [Commands](testing.md#commands), run locally on Linux |
| CI on Linux and Windows | PASS | [Pull request 1](https://github.com/cnfzon/mirrorbridge/pull/1). The probe script runs on the hosted Windows machine, which has no Bluetooth radio. |
| Hardware validation plan | PASS | [hardware-validation.md](hardware-validation.md) |
| Bluetooth role, B1 | PASS | [Record of 2026-12-26](compatibility.md#evidence-record-2026-12-26), reported by the maintainer |
| HID service creation, B2 | PASS | Same record. Creation only, not HID control. |
| BLE HID with an iPhone, B3 to B6 | UNVERIFIED | Needs E1 |
| GPU and decoder modes, G1 | PASS | Same record. The drivers list the modes, which does not show that decoding works. |
| GPU decoding, G2 to G4, and the GPU benchmark | UNVERIFIED | Needs P2. [Plan](testing.md#gpu-benchmark-plan-for-p2) |
| iPhone mirroring, M1 to M6 | UNVERIFIED | Needs the target PC and an iPhone |
| WDA deployment, W1 to W7 | UNVERIFIED | Needs signing material, an iPhone and Apple's device drivers, which are not installed |

## Phase 0.5

| Item | Status | Evidence |
|---|---|---|
| Rulings recorded in the ADRs | PASS | [Decision index](adr/README.md) |
| Amendments, baseline and SR-01 to SR-20 traceability | PASS | [spec-amendments.md](spec-amendments.md) |
| Regression test contracts | PASS, defined only | [testing.md](testing.md#regression-test-contracts). No test is implemented. |
| Review of experiment E1 | PASS, on paper only | [Design](experiments/ble-hid-feasibility.md) |
| Final revision of ADR-0002, ADR-0004, ADR-0005 | PASS, accepted | [Decision index](adr/README.md). Contracts on paper, without code. |
| Conflicts between records | PASS, on paper only | [Rules across several records](spec-amendments.md#rules-across-several-records) |

## Phase 1A

| Item | Status | Evidence |
|---|---|---|
| UT-C01 to UT-C08, UT-C10, UT-C11 | PASS | [Test mapping](../crates/coord/README.md), run in CI on Linux and Windows |
| UT-C12, mapping part | PASS | Same. The detection of the orientation is not implemented and belongs to the orchestrator and the backend adapter. |
| UT-C09, geometry epoch mismatch | Not implemented | Belongs to the orchestrator, P1B |
| 163,216 fixed cases and 100,000 random cases for each property | PASS | Same |
| Dependency rules in CI | PASS | `scripts/check-dependencies.sh` |
| Tap accuracy, WDA origin, real orientation | UNVERIFIED | Needs W4 |

## Phase 1B-1

State of [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5). All results come from the mock and virtual time.

| Item | Status | Evidence |
|---|---|---|
| Control types, trait, event channel, validation, mock | PASS | [Crate README](../crates/control/README.md), run in CI on Linux and Windows |
| CT-01 to CT-10 | PASS with the mock | Same |
| Regression contracts | 7 PASS, 15 partly implemented, 100 not started | [Test matrix](testing-matrix.md) |
| Findings CR-05 (deadlock with a waker that calls back) and CR-06 (virtual clock ran backwards) | Fixed | Reproduced before the fix. Tests in `reentrancy.rs` and `clock.rs`. |
| Finding CR-07 (what a sender guarantees) | Fixed in the documentation | Decided by the maintainer in [ADR-0009](adr/0009-event-sender-guarantee.md), accepted |
| Finding CR-08 (evidence of ended operations) | PASS for the channel and the mock | The recovery itself belongs to P1B-2 and P1B-3 |
| Session state, input gate, cleanup, recovery | Not started | P1B-2 to P1B-4. P1B-2 has only a [design](phase-1b2-design.md) and a [test mapping](phase-1b2-test-mapping.md). |
| Any control of an iPhone | UNVERIFIED | Needs E1, P4A or P4B |

## Decisions waiting for the maintainer

1. Review and merge pull request 5, then approve the start of P1B-2.
2. Before P1B-2: accept or reject [ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md) about the scroll position.
3. Before P1B-3, before a second real backend, and before any real backend: the other [open questions](phase-1b2-design.md#open-questions-for-the-maintainer) of the design record. [ADR-0008](adr/0008-unknown-operation-persistence.md) stays proposed until then.
4. Before E1: approve its implementation.
5. Before P2: evaluate ADR-0007 again.
6. Before a backend with continuous gestures, or before P3 sends `Touch` in general: decide [KI-15](known-issues.md).
