# Roadmap

The phases and exit criteria follow section 5.10 of the [specification](specification.md). There are no dates, because several phases depend on hardware results.

## Release scope

| Scope | Contents | Phases |
|---|---|---|
| **MVP** | Mirror-only application on one tested PC and iPhone: picture, sound, rotation, recovery, diagnostics | P0 to P3, and the mirror-only part of P5 |
| **Experimental** | BLE HID, WDA, multi-touch, pointer calibration. Off by default. | E1, P4A, P4B |
| **Stable release** | MVP plus every control backend that passed its device tests, with a published compatibility matrix, an 8-hour soak and a license review | P5 to P7 |
| **Future extensions** | External Bluetooth microcontroller, other receivers, recording, several devices | After P7, each with an ADR |

The MVP does not depend on BLE or WDA. If both fail, mirror-only is still a complete product.

## Control research priority

Set by the maintainer on 2026-12-26, after tests B1 and B2 passed.

| Priority | Path | State | Moves on when |
|---|---|---|---|
| 1 | Native Windows BLE HID | B1, B2 `PASS`; B3 to B6 `UNVERIFIED` | E1 ends in GO, LIMITED or NO-GO |
| 2 | WDA, as an authorized developer mode | W1 to W7 `UNVERIFIED` | A signed build and Apple's drivers are available |
| 3 | External BLE HID hardware bridge | Not started. **No hardware purchase is needed now.** | E1 ends in NO-GO, and an ADR and the purchase are approved |

The order sets where research time goes first. It does not make one path depend on another: P4B may proceed while E1 is open.

## Overview

```mermaid
flowchart LR
    P0 --> P1A[P1A: coord]
    P0 --> P05[P0.5: ADRs]
    P05 --> P1B[P1B: core]
    P1A --> P1[P1 complete]
    P1B --> P1
    P1 --> P2
    P1 --> P3
    P2 --> P3
    P1 --> E1
    E1 -->|GO or LIMITED| P4A
    P1 --> P4B
    P2 --> P5
    P3 --> P5
    P4A -.optional.-> P5
    P4B -.optional.-> P5
    P5 --> P6 --> P7
```

At most three implementation threads run at once. Only one of them may change `contracts`, `Cargo.toml`, `Cargo.lock` or shared documents.

## P0: Feasibility

| | |
|---|---|
| Objective | Learn whether each technical path is possible, and create a buildable repository |
| Dependencies | None |
| Deliverables | Specification, review, feasibility report, ADR proposals, workspace, CI, probe script, validation plan |
| Acceptance criteria | CI passes on Linux and Windows. Every open question has a test or an ADR. |
| Tests | Format, Clippy, unit tests, builds, smoke test of the probe script |
| Risks | Desk research may differ from real devices |
| Blocking conditions | None for the documents. Device results need the maintainer's PC. |
| Parallel work | Tests by the maintainer: B1, B2 and G1 passed, M1 to M6 are open |
| Exit criteria | The compatibility report is complete, with untested items marked `UNVERIFIED`, and the pull request is merged |

## P0.5: Architecture resolution

| | |
|---|---|
| Objective | Settle the contract before code depends on it |
| Dependencies | P0 documents |
| Deliverables | Rulings on ADR-0002 to ADR-0007, [amendments and baseline](spec-amendments.md), hardware evidence, E1 design |
| Acceptance criteria | Every finding SR-01 to SR-20 has an owner, a phase and a status. Every accepted record has test contracts. |
| Tests | Link check. No code changes. |
| Risks | Rules without device evidence may need another change |
| Blocking conditions | The maintainer's review of the pull request |
| Parallel work | P1A |
| Exit criteria | ADR-0002, ADR-0004 and ADR-0005 are accepted or rejected, and the pull request is merged |

## P1: Core contracts, state machine and mock

P1 has two parts, each with its own pull requests:

| Part | Contents | Needs |
|---|---|---|
| P1A | `coord`: DPI, content rectangle, rotation, device points | P0 merged. No open ADR. |
| P1B | `contracts`, `control` with the mock, `orchestrator`, `diag` | The entry conditions below |

P1B rests on [contract baseline CB-3](spec-amendments.md#contract-baseline-cb-3). It starts with P1B-1, the control contracts: types, trait, events, redaction and the mock. All of these must hold first:

1. Pull request 1 is merged.
2. CB-3 is complete.
3. ADR-0002, ADR-0004 and ADR-0005 are accepted.
4. The maintainer merged the P0.5 pull request.
5. The maintainer merged the P1A pull request, or confirmed that P1B-1 does not depend on it.
6. CI passes on the latest `main`.

P1B has four steps. Each is one pull request and needs the one before it:

| Step | Contents |
|---|---|
| P1B-1 | Control contracts, backend events, mock backend |
| P1B-2 | Session derivation, reducer, input gate, cleanup lifecycle, geometry validation |
| P1B-3 | Heartbeat, timeout, retry, coalescing, dispatch policy, recovery |
| P1B-4 | Integrated fault injection, diagnostics, verification across the ADRs |

The [readiness assessment](phase-1b2-readiness.md) has the module plan and the entry conditions of P1B-2, the [design record](phase-1b2-design.md) its decisions, policies and public types, and the [test mapping](phase-1b2-test-mapping.md) its additional tests. P1B-2 was merged with [pull request 6](https://github.com/cnfzon/mirrorbridge/pull/6). The [plan of P1B-3](phase-1b3-plan.md) has its scope, architecture and exit criteria. It has six steps. S1 (probes and stream deadlines) is done and [described here](phase-1b3-s1-design.md). S2 (command queue and dispatch policy) is done and [described here](phase-1b3-s2-design.md). S3 (actor and executor) is done and [described here](phase-1b3-s3-design.md). S4 (heartbeat and recovery of the metrics) is done and [described here](phase-1b3-s4-design.md). S5 (retries and reconnects) is done and [described here](phase-1b3-s5-design.md). S6 (every way out of an unknown result, and who owes a release) is done and [described here](phase-1b3-s6-design.md). The [integration review](phase-1b3-integration-review.md) of all six found defects that should be corrected first. The [corrections](phase-1b3-corrections.md) did that for seven findings, and propose the next round. P1B-4 has a [plan](phase-1b4-plan.md). Its implementation has not begun and needs the maintainer's approval.

P1B-3 builds this logic for the mock and virtual time. P3 completes it with real stream events. The [test matrix](testing-matrix.md) assigns every regression test contract to a step.

| | |
|---|---|
| Objective | A deterministic core that runs without any device |
| Dependencies | See the parts above |
| Deliverables | Complete `contracts`, `coord`, `control` with the mock, reducer and session derivation in `orchestrator`, `diag` codes and redaction |
| Acceptance criteria | T01 to T23 are covered, with rejection cases for guarded ones. No text or key appears in debug output. |
| Tests | UT-S01 to S12, UT-C01 to C12, CT-01 to CT-10 on the mock, the [RT tests](testing.md#regression-test-contracts) that belong to P1B, at least 100,000 property cases with a fixed seed, dependency rule check in CI |
| Risks | Contract changes after this phase are expensive |
| Blocking conditions | An open entry condition blocks P1B |
| Parallel work | First finish `contracts`. Then `coord`, `control` with the mock, and the reducer in three threads. |
| Exit criteria | All core unit, property and contract tests pass on Linux and Windows |

## E1: BLE HID feasibility prototype

| | |
|---|---|
| Objective | Learn whether the target iPhone accepts the target PC as a mouse and keyboard, before a backend is built |
| Dependencies | P1 complete, B1 and B2 passed, and the maintainer's approval to start |
| Deliverables | A throwaway command-line program outside the core workspace, results for B3 to B6, a GO, LIMITED or NO-GO decision |
| Acceptance criteria | Every stage of the [experiment design](experiments/ble-hid-feasibility.md) has a status with evidence. A documented NO-GO also completes E1. |
| Tests | S0 to S8 in the design, which cover B3 to B6 |
| Risks | iOS ignores the input without an error. Results from one iPhone are taken as general. Prototype code drifts into the product. |
| Blocking conditions | No iPhone available, or the adapter or driver changed since B1 and B2 |
| Parallel work | P2, P3, P4B |
| Exit criteria | The decision is recorded in [compatibility.md](compatibility.md) |

**Why it moved ahead of P4A.** We assessed three positions:

| Position | For | Against |
|---|---|---|
| Inside P4A, as before | One phase, no throwaway code | The backend would be designed before we know that iOS accepts the service. A NO-GO would come late. |
| **After P1, as its own experiment** | The largest unknown of the standard control mode is settled before backend work. It is small, needs no UI and blocks nothing. | Some throwaway code |
| Before or during P1 | Earliest answer. The prototype needs no P1 code. | Takes attention from the contracts, on which everything else depends |

The maintainer approved the second position on 2026-12-26. This covers the plan and the schedule. **Starting the implementation needs a separate approval.** The specification does not freeze the order of phases, and P4A keeps its exit criteria, so no ADR is needed.

## P2: Streaming and rendering

| | |
|---|---|
| Objective | Show the mirrored iPhone in a window, without control |
| Dependencies | P1 contracts, a new evaluation of ADR-0007 with the evidence it lists, tests M1 to M4 |
| Deliverables | Receiver and decoder traits, UxPlay adapter, Media Foundation decoder, software fallback, Direct3D 11 renderer, jitter buffer, audio clock |
| Acceptance criteria | 30 minutes of mirroring without a crash. 20 rotations. Correct picture at 125% and 150% scaling. Bounded queues. |
| Tests | IT-01, IT-02, IT-06, IT-08, IT-09, G2 to G4, [GPU benchmark plan](testing.md#gpu-benchmark-plan-for-p2), streaming checklist, frame pipeline benchmark |
| Risks | iOS updates break the receiver. RTP output lacks connection state. HEVC support varies. |
| Blocking conditions | No receiver works with the target iOS version, or licensing is unresolved |
| Parallel work | Receiver adapter, decoder and renderer, and clock logic with recorded test data |
| Exit criteria | Mirror-only is stable on one recorded device combination |

## P3: Input scheduling and recovery

| | |
|---|---|
| Objective | Safe input and bounded recovery under faults |
| Dependencies | P1 for the logic, P2 for real stream events |
| Deliverables | Scheduler, coalescer, heartbeat, backoff, circuit breaker, rotation barrier, device binding by user confirmation |
| Acceptance criteria | No duplicate, stale or unauthorized dispatch. At most five reconnects per subsystem in 60 s. |
| Tests | UT-I01 to I12, IT-03 to IT-07, IT-10 to IT-17, all with a virtual clock |
| Risks | A static screen is mistaken for a stall, or the reverse |
| Blocking conditions | M4 shows that stalls cannot be detected in time |
| Parallel work | Scheduler and coalescer, recovery, fault fixtures |
| Exit criteria | The fault injection suite passes repeatedly with fixed seeds |

## P4A: BLE HID experiment

| | |
|---|---|
| Objective | Turn the result of E1 into a replaceable control backend |
| Dependencies | P1 trait, and E1 ended in GO or LIMITED |
| Deliverables | `control-ble-hid` adapter behind a feature flag, device results |
| Acceptance criteria | Same contract tests as the mock. Off by default. Only tested abilities are marked `Supported`. |
| Tests | B3 to B6 again with the backend, BLE checklist, CT-01 to CT-10, IT-04 |
| Risks | Other iPhones or iOS versions behave differently from the one in E1. Pointer acceleration makes positions imprecise. |
| Blocking conditions | E1 ended in NO-GO. Record it, stop, and continue with P4B. An ADR may propose the external bridge. |
| Parallel work | P4B, P2, P3 |
| Exit criteria | The device matrix is complete, including negative results |

## P4B: WDA experiment

| | |
|---|---|
| Objective | Precise control for users with a signed WDA build |
| Dependencies | P1 trait, and W1 and W2 passed |
| Deliverables | `control-wda` adapter behind a feature flag, setup guide, device results |
| Acceptance criteria | Same contract tests as the mock. Absolute input only in orientations that passed W4 in the [validation mode](adr/0005-geometry-sources.md#6-validation-mode). Refuses an openly reachable WDA port. Never installs WDA for mirror-only users. |
| Tests | W3 to W7, WDA checklist, CT-01 to CT-10, IT-05, IT-14, IT-15 |
| Risks | Signing expires. Wi-Fi control from Windows may not work. iOS updates break WDA. |
| Blocking conditions | No signed build, or iOS older than 18 |
| Parallel work | P4A, P2, P3 |
| Exit criteria | The device matrix is complete, including negative results |

## P5: Desktop integration

| | |
|---|---|
| Objective | One application that a user can operate |
| Dependencies | P2 and P3. P4A and P4B are optional. |
| Deliverables | UI framework ADR, window, settings, backend selection, status display, `diagnostic-cli`, report export |
| Acceptance criteria | The picture survives control failures. The UI shows only available abilities. Experimental ones need consent. |
| Tests | IT-12, IT-13, IT-17, rotation and recovery checklist, mixed display scaling |
| Risks | The UI framework complicates zero-copy display. UI code bypasses the core. |
| Blocking conditions | P2 or P3 is not stable |
| Parallel work | Shell, diagnostics, settings |
| Exit criteria | Asymmetric failure tests pass on a real device. This completes the MVP. |

## P6: Performance and validation

| | |
|---|---|
| Objective | Replace assumed limits with measured ones |
| Dependencies | P5 and a fixed test bench |
| Deliverables | Benchmarks, latency report, soak report, compatibility matrix |
| Acceptance criteria | The hard limits in section 5.5 are met, or changed with evidence |
| Tests | Three runs per condition, at least 1,000 frames each, at least 100 control actions per backend, 240 fps camera measurements, 8-hour soak |
| Risks | Wi-Fi and the iPhone set a latency floor that the PC cannot lower |
| Blocking conditions | Missing test devices. Untested combinations stay `UNVERIFIED`. |
| Parallel work | Decoder tuning, input tuning, device testing |
| Exit criteria | Performance report and 8-hour soak are published with raw numbers |

## P7: Release preparation

| | |
|---|---|
| Objective | A release that others can build, check and trust |
| Dependencies | P6 |
| Deliverables | Installer, user guide, third-party notices, dependency audit, upstream pull requests, release notes |
| Acceptance criteria | No release blocker from section 5.10. License review done. Reproducible build steps. |
| Tests | Clean install and removal on two Windows builds, full regression run |
| Risks | Unsigned installers cause warnings. License questions about the receiver stay open. |
| Blocking conditions | Any open release blocker, or no approval from the maintainer |
| Parallel work | Documentation, packaging, upstream pull requests |
| Exit criteria | The maintainer approves the release |
