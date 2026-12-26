# Progress

Last updated: 2026-12-26

| Phase | Status | Notes |
|---|---|---|
| P0 | In review | Desk research and bootstrap are done. The on-device probes are `UNVERIFIED`. |
| P1 | Not started | Coordinate mapping can start after P0 merges. The rest waits for ADR-0002 to ADR-0006. |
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
| Windows Bluetooth and GATT probe | UNVERIFIED | Needs the target PC |
| GPU decoding | UNVERIFIED | Needs the target PC |
| iPhone mirroring | UNVERIFIED | Needs the target PC and an iPhone |
| WDA deployment | UNVERIFIED | Needs signing material and an iPhone |

## Decisions waiting for the maintainer

ADR-0002 to ADR-0007 are proposals. The [decision index](adr/README.md) lists what each one blocks.
