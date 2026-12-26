# Progress

Last updated: 2026-12-26

| Phase | Status | Notes |
|---|---|---|
| P0 | In review | Desk research and bootstrap are done. The Bluetooth probe passed on the target PC. All tests with an iPhone are `UNVERIFIED`. |
| P0.5 | In progress | Architecture resolution. Hardware evidence is recorded. ADR-0002 to ADR-0007 wait for the maintainer's rulings. |
| P1 | Not started | Coordinate mapping can start after P0 merges. The rest waits for ADR-0002 to ADR-0006. |
| E1 | Designed, not started | [BLE HID prototype](experiments/ble-hid-feasibility.md). Needs P1 and the maintainer's approval. |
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
| GPU and decoder modes, G1 | PARTIAL | Same record. The DXVA modes are not confirmed. |
| GPU decoding, G2 to G4 | UNVERIFIED | Needs P2 |
| iPhone mirroring, M1 to M6 | UNVERIFIED | Needs the target PC and an iPhone |
| WDA deployment, W1 to W7 | UNVERIFIED | Needs signing material, an iPhone and Apple's device drivers, which are not installed |

`PARTIAL` is defined in [compatibility.md](compatibility.md#capabilities). It does not count as a pass.

## Decisions waiting for the maintainer

ADR-0002 to ADR-0007 are proposals. The [decision index](adr/README.md) lists what each one blocks.
