# Progress

Last updated: 2026-12-26

| Phase | Status | Notes |
|---|---|---|
| P0 | Done | [Pull request 1](https://github.com/cnfzon/mirrorbridge/pull/1) is merged. B1, B2 and G1 passed on the target PC. All tests with an iPhone are `UNVERIFIED`. |
| P0.5 | In review | Architecture resolution. ADR-0001 to ADR-0006 are accepted, and ADR-0007 is deferred. [Baseline CB-3](spec-amendments.md#contract-baseline-cb-3) is complete. Ends when the pull request is merged. |
| P1A | In review | Coordinate mapping, in [pull request 3](https://github.com/cnfzon/mirrorbridge/pull/3), not merged |
| P1B | Not started | Contracts, state machine and mock. No ADR blocks it. Starts with P1B-1 when its [entry conditions](roadmap.md#p1-core-contracts-state-machine-and-mock) hold. |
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

## Decisions waiting for the maintainer

1. Merge the pull request for P0.5, and the one for P1A.
2. Before E1: approve its implementation.
3. Before P2: evaluate ADR-0007 again.
