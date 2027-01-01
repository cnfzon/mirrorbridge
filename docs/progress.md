# Progress

Last updated: 2027-01-01

| Phase | Status | Notes |
|---|---|---|
| P0 | Done | [Pull request 1](https://github.com/cnfzon/mirrorbridge/pull/1) is merged. B1, B2 and G1 passed on the target PC. All tests with an iPhone are `UNVERIFIED`. |
| P0.5 | Done | Architecture resolution, [pull request 2](https://github.com/cnfzon/mirrorbridge/pull/2). ADR-0001 to ADR-0006 are accepted, and ADR-0007 is deferred. [Baseline CB-3](spec-amendments.md#contract-baseline-cb-3) is in force. |
| P1A | Done | Coordinate mapping, [pull request 3](https://github.com/cnfzon/mirrorbridge/pull/3). Tap accuracy on an iPhone is `UNVERIFIED`. |
| P1B-1 | Done | Control contracts, backend events and mock, [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5). Tested with the mock only. |
| P1B-2 | Done, with one accepted exception | Deterministic session logic, [pull request 6](https://github.com/cnfzon/mirrorbridge/pull/6). Tested with virtual time and the mock only. P1B2-P08-02 was `PARTIAL` until step S5 of P1B-3. Two findings of the review after the merge, CR-10 and CR-11, are [fixed](#phase-1b-2). |
| P1B-3 | All six steps merged. The [integration review](#integration-review) found 12 defects and gaps. Seven findings are [corrected](#corrections-after-the-integration-review), **in review**. | [Probes and stream deadlines](#step-s1), [pull request 8](https://github.com/cnfzon/mirrorbridge/pull/8). [Command queue and dispatch policy](#step-s2), [pull request 9](https://github.com/cnfzon/mirrorbridge/pull/9). [Actor and executor](#step-s3), [pull request 10](https://github.com/cnfzon/mirrorbridge/pull/10). [Heartbeat and recovery of the metrics](#step-s4), [pull request 11](https://github.com/cnfzon/mirrorbridge/pull/11). [Retries and reconnects](#step-s5), [pull request 13](https://github.com/cnfzon/mirrorbridge/pull/13). [Recovery from an unknown command](#step-s6), [pull request 14](https://github.com/cnfzon/mirrorbridge/pull/14). See the [plan](phase-1b3-plan.md). |
| P1B-4 | Planned, not started and not authorized | Integrated fault injection and diagnostics. See the [plan](phase-1b4-plan.md) with its entry conditions. |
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
| UT-C12, mapping part | PASS | Same. P1B-2 decides whether a transform is valid. Reading the orientation from a phone belongs to a backend adapter. |
| UT-C09, geometry epoch mismatch | PASS | Belongs to the orchestrator, [P1B-2](#phase-1b-2) |
| 163,216 fixed cases and 100,000 random cases for each property | PASS | Same |
| Dependency rules in CI | PASS | `scripts/check-dependencies.sh` |
| Tap accuracy, WDA origin, real orientation | UNVERIFIED | Needs W4 |

## Phase 1B-1

Merged with [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5). All results come from the mock and virtual time.

| Item | Status | Evidence |
|---|---|---|
| Control types, trait, event channel, validation, mock | PASS | [Crate README](../crates/control/README.md), run in CI on Linux and Windows |
| CT-01 to CT-10 | PASS with the mock | Same |
| Regression contracts | 7 PASS and 15 partly implemented at the end of this phase | [Test matrix](testing-matrix.md) |
| Findings CR-05 (deadlock with a waker that calls back) and CR-06 (virtual clock ran backwards) | Fixed | Reproduced before the fix. Tests in `reentrancy.rs` and `clock.rs`. |
| Finding CR-07 (what a sender guarantees) | Fixed in the documentation | Decided by the maintainer in [ADR-0009](adr/0009-event-sender-guarantee.md), accepted |
| Finding CR-08 (evidence of ended operations) | PASS for the channel and the mock | The recovery itself belongs to P1B-2 and P1B-3 |
| Any control of an iPhone | UNVERIFIED | Needs E1, P4A or P4B |

## Phase 1B-2

Merged with [pull request 6](https://github.com/cnfzon/mirrorbridge/pull/6) on 2026-12-26. All results come from scripted events, virtual time and the mock.

| Item | Status | Evidence |
|---|---|---|
| Reducer, session derivation, gate, cleanup, geometry barrier, admission | PASS | [Crate README](../crates/orchestrator/README.md) |
| The 51 contracts of this phase | 51 PASS | [Test matrix](testing-matrix.md#implemented-contracts-of-p1b-2). Together with P1B-1: 58 of 122. |
| Additional tests | 37 PASS, 1 PARTIAL | [Test mapping](phase-1b2-test-mapping.md#test-functions). The maintainer accepted P08-02 as `PARTIAL`. Its complete test was an [exit criterion of P1B-3](phase-1b3-plan.md#exit-criteria) and passes since [step S5](#step-s5). |
| Finding CR-10 (picture with an older geometry) | Fixed | A frame with a newer ID and an older geometry revision left the snapshot in place, and a tap was admitted. Now it ends the snapshot. Reproduced before the fix. |
| Finding CR-11 (late answers to probes) | One defect fixed, one question decided | Late answers never opened input. But a probe from an earlier closure counted for a later one, which is fixed. A late answer may move the reconnect, by [ADR-0011](adr/0011-late-probe-answers.md), accepted on 2026-12-27. |
| 13 properties with 100,000 random cases each | PASS | `crates/orchestrator/tests/properties.rs` |
| Mutation tests | PASS | [Result](testing.md#mutation-tests-of-the-orchestrator) |
| Product build without mock and test evidence | PASS | `scripts/check-production-isolation.sh` |
| CPU time and memory | Measured on a cloud VM | [Performance baseline](performance-baseline.md). Not measured on the target PC. |
| Actor, scheduler, heartbeat, retries, recovery from a doubt | Not in this phase | [P1B-3](#phase-1b-3) |
| Any behavior with a real iPhone | UNVERIFIED | Needs P2, E1, P4A or P4B |

## Phase 1B-3

All results come from virtual time, a model and a scripted backend.

### Step S1

Merged with [pull request 8](https://github.com/cnfzon/mirrorbridge/pull/8) on 2026-12-27.

| Item | Status | Evidence |
|---|---|---|
| Schedule of probes, stream deadlines, pipeline limits | PASS | [Design](phase-1b3-s1-design.md) |
| RT-02-01, -03, -04, -06, -08, -10, -11, -22, -23 | 9 PASS | [Test matrix](testing-matrix.md#contracts-of-p1b-3-step-s1). 67 of 122 at the end of this step. |
| RT-02-02 | PARTIAL | The start of a reconnect belongs to S5 |
| Boundary tests, 11 properties, long replay | PASS | [Tests](testing.md#tests-of-p1b-3-step-s1) |
| Mutation tests | PASS | [Result](testing.md#mutation-tests-of-p1b-3-step-s1) |
| Review by a second AI context | Done | It is no human review. It found two contract violations and six gaps. The defects are fixed, the rest is documented. |
| One defect found in S2 | Fixed | A probe that was due together with a stop was still requested |

### Step S2

Merged with [pull request 9](https://github.com/cnfzon/mirrorbridge/pull/9) on 2026-12-27.

| Item | Status | Evidence |
|---|---|---|
| Queue, coalescing, rate, deadlines, dispatch policy, probe on demand | PASS | [Design](phase-1b3-s2-design.md) |
| RT-02-07, -14, -16 to -21, RT-03-04, -05 | 10 PASS | [Test matrix](testing-matrix.md#contracts-of-p1b-3-step-s2). All phases together: 77 of 122. |
| P1B2-D3-13 | PASS | `dispatch.rs` |
| Boundary tests, 12 properties, long sequences, replay | PASS | [Tests](testing.md#tests-of-p1b-3-step-s2) |
| Mutation tests | PASS | [Result](testing.md#mutation-tests-of-p1b-3-step-s2) |
| Review by two other AI contexts | Done | It is no human review. It found no P0, and five defects of severity P1. All are [fixed](phase-1b3-s2-design.md#defects-found-and-fixed-in-this-step). |
| External review, Master Task 007.2.1 | Done | [CR-12, CR-13 and CR-14](phase-1b3-s2-design.md#15-external-review-of-2026-12-27) are confirmed and fixed, with 24 tests and 3 properties. A related defect in the rebuild of the decoder and renderer is fixed too. |
| KI-23 | Simulated | [Virtual time only](phase-1b3-s2-design.md#simulated-round-trips-ki-23). M4 is `UNVERIFIED`. |
| Any behavior with a real receiver, backend or iPhone | UNVERIFIED | Needs P2, E1, P4A or P4B, and test M4 |

### Step S3

Merged with [pull request 10](https://github.com/cnfzon/mirrorbridge/pull/10) on 2026-12-28. Authorized by Master Task 007.3, and hardened by Master Task 007.3.1 after an external review.

| Item | Status | Evidence |
|---|---|---|
| Batches, time limits, grace time, outgoing command, executor, actor, inbox | PASS | [Record](phase-1b3-s3-design.md) |
| RT-03-10, RT-04-03, -07, -08, -22, -23 | 6 PASS | [Test matrix](testing-matrix.md#contracts-of-p1b-3-step-s3). All phases together: 83 of 122. |
| RT-04-06 | PARTIAL in this step | "Recover" came with [S6](#step-s6) |
| Races, overflow, slots, stop, 16 properties, long sequences, replay | PASS | [Tests](testing.md#tests-of-p1b-3-step-s3) |
| Mutation tests | PASS | [Result](testing.md#mutation-tests-of-p1b-3-step-s3), and [216 mutants of the hardened code](testing.md#mutation-tests-of-the-hardening) |
| Review by nine other AI contexts | Done | It is no human review. All confirmed defects are [fixed](phase-1b3-s3-design.md#18-what-the-review-found). |
| External review, Master Task 007.3.1 | Done | [CR-15 and CR-16](phase-1b3-s3-design.md#the-external-review-of-master-task-00731) are confirmed defects and fixed. CR-17 is a defect of the documentation. Two more defects, AD-1 and AD-2, were found on the way and fixed. |
| D4 at the moment of the call, errors of a command, deferrals, bound of a poll | PASS | [Tests](testing.md#hardening-of-step-s3), 10 more properties |
| Grace time of causes that ADR-0004 does not list | PASS | Ruling of the maintainer. [ADR-0015](adr/0015-grace-time-of-unlisted-causes.md) is accepted. |
| Review of the hardening by other AI contexts, nine rounds | Done | It is no human review. All findings of severity P0 to P2 are [fixed](phase-1b3-s3-design.md#18-what-the-review-found) or open points for the maintainer. |
| Closing input within 850 ms | PASS in virtual time, up to 50 ms of lateness | [Time budget](phase-1b3-s3-design.md#14-time-budget). Windows is `UNVERIFIED`. |
| Any behavior with a real receiver, backend or iPhone | UNVERIFIED | Needs P2, E1, P4A or P4B, and test M4 |

### Step S4

Merged with [pull request 11](https://github.com/cnfzon/mirrorbridge/pull/11) on 2026-12-29. Authorized by Master Task 007.4, and hardened under Master Task 007.4.1.

| Item | Status | Evidence |
|---|---|---|
| Heartbeat, failures in a row, order of checks and commands, metrics that fail and return, evidence of an unlock | PASS | [Record](phase-1b3-s4-design.md), [ADR-0016](adr/0016-heartbeat-schedule.md), [ADR-0017](adr/0017-metrics-after-lost-events.md), [ADR-0018](adr/0018-evidence-of-an-unlock.md) |
| RT-04-01, RT-04-26, RT-05-31 | 3 PASS | [Test matrix](testing-matrix.md#contracts-of-p1b-3-step-s4). All phases together: 86 of 122. |
| P1B2-P08-02 | PARTIAL at the end of this step | The loss of a real heartbeat is tested. The one reconnect came with S5. |
| CR-18, KI-25, KI-26 | Fixed | [Section 8](phase-1b3-s4-design.md#8-cr-18-does-a-failure-of-the-metrics-hide-other-bad-news) |
| Properties, boundary tests, ten minutes of input | PASS | [Tests](testing.md#tests-of-p1b-3-step-s4) |
| Mutation tests | PASS | [Result](testing.md#mutation-tests-of-p1b-3-step-s4), and [of the hardening](testing.md#mutation-tests-of-the-hardening-of-s4) |
| Review by other AI contexts | Done | It is no human review. It found one P0 and five kinds of P1 in the new code. All are [fixed](phase-1b3-s4-design.md#9-what-the-reviews-found). |
| Hardening: errors of the metrics (CR-33), held gestures (CR-34), answers from after the limit (CR-35), cost of interrupted checks (CR-36), and seven findings of the reviews | Fixed. CR-36 is an analysis, KI-30. | [ADR-0019](adr/0019-errors-of-the-metrics-call.md) to [ADR-0021](adr/0021-evidence-after-the-limit.md), [findings](phase-1b3-s4-design.md#9-what-the-reviews-found) |
| Any behavior with a real backend or iPhone | UNVERIFIED | Needs E1, P4A or P4B |

### Preparation of step S5

Merged with [pull request 12](https://github.com/cnfzon/mirrorbridge/pull/12) on 2026-12-29. Authorized by Master Task 007.4.2. **It contains no code of S5 and changed no contract:** 86 PASS, 5 PARTIAL and 31 not implemented of 122 at its end.

| Item | Status | Evidence |
|---|---|---|
| Linux tests in three jobs | PASS | [CI](testing.md#structure-of-ci) |
| The three test runs use the same programs (CR-47) | PASS, confirmed again | [Isolation](testing.md#what-the-three-configurations-prove) |
| A connection in the product configuration | PASS | `scripts/check-production-isolation.sh`, step 4 |
| ADR-0014 | Accepted, implemented in S5 | [Record](adr/0014-first-reconnect-after-a-close.md) |
| CR-44, the path of an error to the state | Confirmed: `retry_after_ms` never arrived. Fixed in S5. | [Matrix](phase-1b3-s5-design.md#4-errors-on-their-way-to-the-state) |
| CR-45, CR-46, locked phone | Proposed in this step, accepted for S5 | [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md) to [ADR-0026](adr/0026-retry-hint-of-a-backend.md) |
| Design and test plan of S5 | Done | Now the records of S5: [design](phase-1b3-s5-design.md), [contracts](phase-1b3-s5-contracts.md) |
| Suspend, safe cancel, unreported turns | Design only | [Plan](pre-device-safety.md) |
| Review by four other AI contexts | Done | It is no human review. No P0 and no P1. It found one defect in the merged code, [KI-36](known-issues.md), and many gaps in the S5 design. A fifth review of the corrections found more, all in documents and scripts. All are corrected. |

### Step S5

Merged with [pull request 13](https://github.com/cnfzon/mirrorbridge/pull/13) on 2026-12-30. Authorized by Master Task 007.5, and corrected under Master Tasks 007.5.1 and 007.5.2. All results come from virtual time, the mock and random sequences.

| Item | Status | Evidence |
|---|---|---|
| Retry budget, schedule, random delay, window, cooldown, healthy reset, locked phone, first picture, hints | PASS | [Record](phase-1b3-s5-design.md), [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md) to [ADR-0027](adr/0027-stream-attempt-without-a-picture.md) |
| RT-02-02, RT-03-09, RT-06-03, -06, -07, -13, -14, -15 | 8 PASS | [Contracts](phase-1b3-s5-contracts.md). All phases together after this step: 94 PASS, 4 PARTIAL and 24 not implemented of 122. |
| RT-04-06 | PARTIAL in this step | "Recover" came with [S6](#step-s6) |
| P1B2-P08-02, P1B2-P08-03 | PASS | [Three levels](phase-1b3-s5-design.md#7-three-failures-at-once), and `p1b2_p08_03_…` |
| KI-36, a lost unlock | Fixed first, in a commit of its own | `ki_36.rs` fails without the correction |
| KI-34, the old link | Fixed | [The old link](phase-1b3-s5-design.md#the-old-link) |
| CR-44, the reason of a failure with its hint | Fixed | [Matrix](phase-1b3-s5-design.md#4-errors-on-their-way-to-the-state) |
| CR-48 to CR-51 | Decided by the maintainer and recorded | [Findings](spec-amendments.md) |
| Properties P1 to P20 with 100,000 cases and three seeds, long replays, hostile sequences | PASS | [Tests](testing.md#tests-of-p1b-3-step-s5) |
| CPU time and memory against `main` | Measured on a cloud VM | [Baseline](performance-baseline.md#step-s5-retries-and-reconnects). No result for Windows or an iPhone. |
| Mutation tests: 410 mutants, no unexplained survivor | PASS | [Result](testing.md#mutation-tests-of-step-s5) |
| Review by independent AI contexts, three rounds | Done | It is no human review. The last round found no P0 and no P1. Every finding is corrected or [recorded](known-issues.md): KI-37, KI-38, KI-39. **The rounds took KI-39 for harmless, and that was wrong.** |
| External review, Master Task 007.5.1: CR-52 | Fixed | A slow `disconnect()` after a connect timeout made six automatic calls of `connect()` possible within 59.7655 s, and two calls to a locked phone 29.7655 s apart. Reproduced first. The limits count from the call now, and the state closes that link itself. [Record](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52), [tests](testing.md#from-the-calls-and-not-from-the-effects-cr-52) |
| Tests of CR-52: 18 with the actor, 25 with the reducer, 3 properties with up to 100,000 cases and six seeds | PASS | [Tests](testing.md#from-the-calls-and-not-from-the-effects-cr-52) |
| Mutation tests of CR-52: 70 new and 93 older mutants, no unexplained survivor | PASS | [Result](testing.md#mutation-tests-of-the-correction-cr-52). Eight gaps in the tests, none in the product. |
| CPU time and memory after CR-52 | Measured on a cloud VM | [No change](performance-baseline.md#after-cr-52) that this machine can show |
| Review of CR-52 by independent AI contexts, three rounds | Done | It is no human review. No P0 and no P1. Three P2, each fixed after a failing test: two starts of a receiver that counted wrongly, and a `Stopped` before the backend was free. What remained was KI-40. |
| Second external review, Master Task 007.5.2: CR-54 | Fixed | An automatic `connect()` could begin 5 minutes after the first refusal by a locked phone, or later, against ADR-0024, rule 5. **KI-40 had described that and called it harmless.** Reproduced first. The actor looks at the clock right before the call now. [Record](phase-1b3-s5-design.md#the-last-look-before-the-call-cr-54) |
| Tests of CR-54 and KI-40: 11 with the actor, 4 with the reducer, 3 unit tests, 1 property with 100,000 cases and six seeds | PASS | [Tests](testing.md#the-end-of-the-five-minutes-cr-54) |
| Mutation tests of CR-54: 37 new and 99 older mutants, no unexplained survivor | PASS | [Result](testing.md#mutation-tests-of-the-end-of-the-five-minutes-cr-54). Two gaps in the tests, none in the product. |
| Review of CR-54 | Accepted by the maintainer on 2026-12-30 | After an external review by another AI and its own runs of the actor: 44 passed, 0 failed. No other independent AI context has read this correction. |
| What is left of KI-40 | Open, accepted for the mock phase | A thread that the operating system stops right before the backend, a stop that arrives after the decision, and the 5,000 ms of ADR-0027. [KI-40](known-issues.md) |
| Any behavior with a real receiver, backend or iPhone | UNVERIFIED | Needs P2, E1, P4A or P4B |

### Step S6

Merged with [pull request 14](https://github.com/cnfzon/mirrorbridge/pull/14) on 2026-12-31 (`5429b51`). Authorized by Master Task 007.6 on 2026-12-30 with the rulings D1 to D5, and corrected under Master Task 007.6.1 on 2026-12-31. All results come from virtual time, the mock and random sequences.

| Item | Status | Evidence |
|---|---|---|
| ADR-0012 and ADR-0013 accepted as a pair, ADR-0028 new | Accepted by the maintainer | [Index](adr/README.md), [contract in force](spec-amendments.md) |
| KI-18 and KI-38 on `main` (`cd7a3fa`) | Reproduced first | The six tests of `ki_18_ki_38.rs` fail there and pass here |
| Three ways out of a doubt, and three out of a pending release | PASS | [Record](phase-1b3-s6-design.md) |
| RT-04-04 to -06 and -17 to -21 | 8 PASS | [Matrix](testing-matrix.md#contracts-of-p1b-3-step-s6). All phases together at the end of this step: 102 PASS, 1 PARTIAL (RT-04-30) and 19 not implemented of 122, as counted then. The [audit](testing-matrix-audit.md) corrected that. |
| P1B2-D4-04, P1B2-D4-06, P1B2-P08-04 | PASS | All 50 entries of the [mapping](phase-1b2-test-mapping.md) pass now |
| RO-01 to RO-12, UC-01 to UC-17, A28-01 to A28-08 | PASS | [Mapping](phase-1b3-s6-design.md#6-tests) |
| Properties R1 to R7 and A1 to A3 with 100,000 cases and five seeds | PASS | [Tests](testing.md#tests-of-p1b-3-step-s6) |
| Mutation tests: 134 mutants, no unexplained survivor | PASS | [Result](testing.md#mutation-tests-of-step-s6) |
| Mutation tests of CR-55 and condition 5: 82 new and 59 older mutants, no unexplained survivor | PASS | [Result](testing.md#mutation-tests-of-the-correction-cr-55). Seven gaps in the tests, none in the product. |
| CPU time and memory against `main` | Measured on a cloud VM | [Baseline](performance-baseline.md#step-s6-the-recovery). No result for Windows or an iPhone. |
| First CI run of the step that reached the tests | Linux PASS, Windows BLOCKED | Windows reached its limit of 110 minutes on a slow runner, and no test failed. Two runs before it had failed at an old name in the isolation script. The tests are faster now, with the [same cases and limits](testing.md#with-step-s6). The [pull request](https://github.com/cnfzon/mirrorbridge/pull/14) shows the later runs. |
| Review by independent AI contexts, four rounds | Done | It is no human review. The last round found no defect in the product. [All findings](phase-1b3-s6-design.md#9-what-the-reviews-found) |
| External review of pull request 14 at `67d9c5c` | One defect, **CR-55**: the backend was asked for the limit after the last look, so a command could start with old evidence or after a stop | **Fixed under Master Task 007.6.1, accepted and closed by the maintainer** on 2026-12-31. [Cause, comparison and tests](phase-1b3-s6-design.md#cr-55-the-question-about-the-limit) |
| Condition 5 of ADR-0013 | Differed from the record, corrected | After a reconnect of either side, the user has to confirm the target again before the question can appear. [Answers of the maintainer](phase-1b3-s6-design.md#three-questions-about-the-records-and-their-answers). Points 7 to 10 of ADR-0013 are accepted (Master Task 007.6.2, A1). |
| Path C with a real backend | Not available | None may declare a limit before it was measured ([KI-19](known-issues.md)) |
| Any behavior with a real receiver, backend or iPhone | UNVERIFIED | [Measurements](hardware-validation.md#recovery-measurements-s6). Needs P2, E1, P4A or P4B. |

### Integration review

Merged with [pull request 15](https://github.com/cnfzon/mirrorbridge/pull/15) on 2027-01-01 (`36eee6d`). Authorized by Master Task 007.6.2 on 2026-12-31. **No product code changed.** All results come from virtual time, the mock and reading.

| Item | Status | Evidence |
|---|---|---|
| Windows CI in parallel jobs (A5) | PASS | [Comparison](testing.md#with-the-windows-split). Every command, test and check is the same. |
| Review of S1 to S6 by five independent AI contexts | Done | It is no human review. No P0. [12 findings](phase-1b3-integration-review.md#findings), CR-56 to CR-67. |
| Reproductions | 17 tests failed, as intended. 8 of them still do. | `open_findings.rs`, `#[ignore]`d |
| Audit of the 122 contracts by three more AI contexts | Done | [Audit](testing-matrix-audit.md): 101 PASS, 2 PARTIAL (RT-02-05, RT-04-30) and 19 not implemented. 102 had been claimed. |
| Missing tests | 11 added, PASS | [Tests](testing.md#tests-of-the-integration-review) |
| KI-44 (A3) | Proposed only | [ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md) |
| KI-17, KI-40 to KI-43 (A2, A4) | Open | [Known issues](known-issues.md) |
| Plan of P1B-4 (A6) | Done. **Not ready to start.** | [Plan](phase-1b4-plan.md) |
| Correction of the findings | Partly done | See below |

### Corrections after the integration review

**In review.** Authorized by Master Task 007.6.3 on 2027-01-01 with the rulings B1 to B6, and corrected once more before the merge under Master Task 007.6.3.1. P1B-3 is not declared finished. All results come from virtual time and the mock. The [record](phase-1b3-corrections.md) has the 17 tests one by one, the older tests that changed, the bounds, the mutants and the reviews.

| Item | Status | Evidence |
|---|---|---|
| B1: CR-57, who owes a release after a refused `Up` | PASS | `release_owner.rs` |
| B2: CR-61, an old link is really closed | PASS | [ADR-0030](adr/0030-close-the-old-control-link.md), `old_link.rs` |
| B3: CR-58, a release without an answer waits for the unlock | PASS | [ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md), `lock_wait.rs`, P21 in `retry_properties.rs` |
| B4: CR-56, the check that completes path A | PASS | [ADR-0032](adr/0032-the-check-that-completes-path-a.md), `path_a_checks.rs` |
| B5: KI-42 and CR-63, a release after a reported end | PASS | [ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md), `release_retries.rs` |
| B6: CR-67, the picture of a turn | **Withdrawn.** RT-02-05 is `PARTIAL`. | It sent a tap to the wrong end after a half turn that nobody reports. [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md) supersedes [ADR-0034](adr/0034-evidence-of-a-turn.md), and the rule of `main` holds again. `stale_picture.rs`, `mode_changes.rs`, `turn_evidence.rs`, `turn_properties.rs`, `turn_once_properties.rs` |
| CR-70, a turn that the old link reports while the user leaves it | PASS | Found on the way and older, but B3 made it reachable in one more situation. [Record](phase-1b3-corrections.md#cr-70-a-report-of-the-link-that-the-user-leaves), `stale_picture.rs`, `old_link.rs` |
| CR-71, a turn that is reported during a `connect()` that fails | **Open**, as on `main` | [KI-65](known-issues.md). Outside of the authorization, a condition for real input at a position |
| Independent reviews | Done, **AI only** | It is no human review. [Rounds](phase-1b3-corrections.md#7-reviews) |
| CR-65, CR-60, CR-62, CR-68 and the supplement of ADR-0029 | Design only | [Designs](phase-1b3-corrections.md#8-design-for-the-next-round). Nothing is implemented. |
| 8 of the 17 reproductions | FAIL, as intended | `#[ignore]`d as before. `cr_58_the_unlock_brings_control_back` was removed with the consent of the maintainer. |
| Any behavior with a real receiver, backend or iPhone | UNVERIFIED | |

## Decisions waiting for the maintainer

1. The review of the [corrections](phase-1b3-corrections.md#10-corrections-before-the-merge-master-task-007631): whether the whole rule of CR-67 stays withdrawn, and whether the correction of CR-70 stays with it. Then the authorization of Master Task 007.6.4 (CR-65, CR-68, CR-62 in this order, and whether CR-71 joins CR-68), with the [questions that are still open](phase-1b3-corrections.md#9-proposal-for-master-task-00764). Then the [questions of P1B-4](phase-1b4-plan.md#decisions-for-the-maintainer), which needs its own authorization. Before a real backend: [KI-41](known-issues.md). [ADR-0008](adr/0008-unknown-operation-persistence.md) stays proposed.
2. Before E1: approve its implementation.
3. Before P2: evaluate ADR-0007 again.
4. Before the first test with a device: [ADR-0022](adr/0022-gesture-that-never-ends.md) (a gesture that never ends), KI-30 and KI-32. Before a real backend: [ADR-0023](adr/0023-evidence-heard-late.md) together with [KI-37](known-issues.md), KI-27 to KI-29 and KI-33. The directions are set, and the [plan](pre-device-safety.md) has the designs.
5. Before a backend with continuous gestures, or before P3 sends `Touch` in general: decide [KI-15](known-issues.md).
