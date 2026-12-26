# Progress

Last updated: 2026-12-26

| Phase | Status | Notes |
|---|---|---|
| P0 | In review | Desk research and bootstrap are done. The Bluetooth probe passed on the target PC. All tests with an iPhone are `UNVERIFIED`. |
| P0.5 | In review | Architecture resolution. The maintainer ruled on ADR-0002 to ADR-0007 on 2026-12-26. Three revised records wait for confirmation. |
| P1A | In progress | Coordinate mapping, in its own pull request |
| P1B | Not started | Contracts, state machine and mock. Needs ADR-0002, ADR-0004 and ADR-0005, and the maintainer's approval to start. |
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
| GPU and decoder modes, G1 | PARTIAL | Same record. Both GPUs list H.264 and HEVC modes. The maintainer has not yet confirmed a change to `PASS`. |
| GPU decoding, G2 to G4 | UNVERIFIED | Needs P2 |
| iPhone mirroring, M1 to M6 | UNVERIFIED | Needs the target PC and an iPhone |
| WDA deployment, W1 to W7 | UNVERIFIED | Needs signing material, an iPhone and Apple's device drivers, which are not installed |

`PARTIAL` is defined in [compatibility.md](compatibility.md#capabilities). It does not count as a pass.

## Phase 0.5

| Item | Status | Evidence |
|---|---|---|
| Rulings recorded in the ADRs | PASS | [Decision index](adr/README.md) |
| Amendments, baseline and SR-01 to SR-20 traceability | PASS | [spec-amendments.md](spec-amendments.md) |
| Regression test contracts | PASS, defined only | [testing.md](testing.md#regression-test-contracts). No test is implemented. |
| Review of experiment E1 | PASS, on paper only | [Design](experiments/ble-hid-feasibility.md) |
| Confirmation of ADR-0002, ADR-0004, ADR-0005 | BLOCKED | Waits for the maintainer |

## Decisions waiting for the maintainer

1. Confirm or change the revised ADR-0002, ADR-0004 and ADR-0005.
2. Confirm the status of test G1.
3. Before P2: evaluate ADR-0007 again.

ADR-0003 and ADR-0006 are accepted. The [contract baseline](spec-amendments.md#contract-baseline-cb-2) says what is in force.
