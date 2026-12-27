# Testing

## Commands

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
./scripts/check-dependencies.sh
./scripts/check-production-isolation.sh
```

CI runs all six on Linux. The scripts need `bash` and `jq`. On Windows it runs Clippy, the tests, the release build, the isolation check and a smoke test of the probe script.

The specification also lists test runs with `--no-default-features` and `--features test-fixtures`. CI runs both on Linux and Windows. The feature `test-fixtures` contains the mock backend in `mirrorbridge-control`, and the constructors of test evidence in `mirrorbridge-orchestrator`. The tests of each crate turn it on by themselves. A further Clippy run checks the libraries without it, as a product uses them.

## Levels

| Level | Type | Where | Status |
|---|---|---|---|
| L0 | Format, lint, build | CI | PASS |
| L1 | Unit tests | CI | PASS for `contracts`, `control`, `coord` and `orchestrator`. All levels together: 557 test functions. |
| L2 | Property-based tests | CI | PASS: 5 properties for `coord`, 11 for `control` and 39 for `orchestrator` (13 of P1B-2, 11 of P1B-3 S1, 15 of P1B-3 S2), 100,000 cases each. One fixed grid of 163,216 cases, and two groups of 16 traces with 20,000 steps. |
| L3 | Backend contract tests | CI, mock backend | PASS for CT-01 to CT-10 with the mock. No real backend exists. |
| L4 | Fault injection | CI, virtual clock | PASS for the faults of the mock and [combined failures](../crates/orchestrator/tests/scenarios.rs) of the reducer. Complete in P3. |
| L5 | Windows integration | Windows PC | From P2 |
| L6 | Physical device smoke tests | Windows PC and iPhone | From P2, see the [plan](hardware-validation.md) |
| L7 | Performance and soak | Fixed test bench | P6 |

The full test matrices (UT, CT, IT and the device checklist) are in [part five of the specification](specification.md#交付物五fable-52-max-驗收契約與測試矩陣). Use those IDs in test names or comments, so that coverage can be traced.

## Coordinate tests of the specification

| Tests | Implemented | Passing | Device-verified |
|---|---|---|---|
| UT-C01 to UT-C08, UT-C10, UT-C11 | Yes, in `coord` | Yes | No, needs W4 |
| UT-C12 | Mapping part only | Mapping part only | No, needs W4 |
| UT-C09 | Yes, in `orchestrator` | Yes | Not needed |

The [crate README](../crates/coord/README.md) maps each ID to its test.

## Regression test contracts

The ADRs define additional tests with the prefix `RT`, followed by the ADR number. The ADR has the situation and the expected result. A contract is a promise to write the test and never evidence that it passed.

| Tests | Record | Subject | Phase | Defined | Implemented | Executed | Passing | Device-verified |
|---|---|---|---|---|---|---|---|---|
| RT-02-01 to -23 | [ADR-0002](adr/0002-static-screen-liveness.md#required-regression-tests) | Stream liveness and dispatch | P1B, P2, P3 | 23 | 22 (1 partly) | 22 | 22 | 0 |
| RT-03-01 to -11 | [ADR-0003](adr/0003-input-gate-and-release.md#required-regression-tests) | Input gate and cleanup | P1B, P3 | 11 | 9 | 9 | 9 | 0 |
| RT-04-01 to -30 | [ADR-0004](adr/0004-control-contract-amendments.md#required-regression-tests) | Control contract | P1B | 30 | 14 (7 partly) | 14 | 14 | 0 |
| RT-05-01 to -34 | [ADR-0005](adr/0005-geometry-sources.md#required-regression-tests) | Geometry and validation mode | P1B, P4B | 34 | 23 | 23 | 23 | 0 |
| RT-06-01 to -15 | [ADR-0006](adr/0006-session-derivation.md#required-regression-tests) | Session and retries | P1B, P3 | 15 | 9 | 9 | 9 | 0 |
| RT-X-01 to -09 | [Rules across records](spec-amendments.md#rules-across-several-records) | Combined situations | P1B, P3 | 9 | 0 | 0 | 0 | 0 |
| **Total** | | | | **122** | **77** (8 partly) | **77** | **77** | **0** |

The [test matrix](testing-matrix.md) has the owner, phase and state of each contract. A partly implemented contract is not counted as implemented, executed or passing. All others are `UNVERIFIED`. ADR-0002 splits IT-06 into three cases and keeps the criterion of IT-03.

The [test mapping](phase-1b2-test-mapping.md) defines 42 further tests with the prefix `P1B2`, and 8 cases that existing contracts already cover. They are counted separately. Of the 38 that belong to P1B-2, 37 pass and one is partly implemented. D3-13 of P1B-3 passes since step S2.

## Tests of P1B-3, step S1

| Kind | Count | Where |
|---|---|---|
| Regression contracts | 9 PASS, 1 PARTIAL | [Matrix](testing-matrix.md#contracts-of-p1b-3-step-s1), 12 test functions |
| Boundary and adversarial tests | 44 test functions | `probes.rs` |
| Properties | 11, with 100,000 cases each | `probe_properties.rs` |
| Long replay | 75 minutes of virtual time, twice | `probe_properties.rs` |

The properties use the seed `0x4D420B31` and up to 40 steps (P7 has 30 more). No property fails, so there is no smallest failing case. The failures during development were errors of the tests' own observers and not of the reducer. To run them again: `cargo test -p mirrorbridge-orchestrator --test probe_properties -- --nocapture`.

## Tests of P1B-3, step S2

| Kind | Count | Where |
|---|---|---|
| Regression contracts | 10 PASS | [Matrix](testing-matrix.md#contracts-of-p1b-3-step-s2), 10 test functions in `dispatch.rs` |
| Additional test P1B2-D3-13 | PASS | 1 test function in `dispatch.rs` |
| Boundary and adversarial tests | 41 test functions | `queue.rs` |
| Tests of the review findings | 27 test functions | `queue_review.rs` |
| Consequences and simultaneous events | 16 test functions | `dispatch.rs`, `simultaneous.rs` |
| Properties | 12, with 100,000 cases each | `queue_properties.rs` |
| Long sequences | 16 with 20,000 steps each | `queue_properties.rs` |
| Long replay | 76 minutes of virtual time, twice | `queue_properties.rs` |
| Fast mouse with faults | 60,000 movements | `queue_properties.rs` |

The properties use the seed `0x4D420B32` and 1 to 16 steps, where one step can be a burst of up to 79 commands. The [design record](phase-1b3-s2-design.md#generator-and-judge) describes the generator and the judge. CI runs only the fixed seed.

The twelve properties also ran once with 100,000 cases for each of eight other seeds. The seed 987654321 found CR2-16, which the fixed seed had missed. After the fix, all eight pass: 1, 7, 20261227, 42424242, 987654321, 1311768467, 3735928559 and 18446744073709551615.

### Tests of the external review

| Kind | Count | Where |
|---|---|---|
| CR-12, identity and number of results | 11 test functions | `external_review.rs`, `cr12_…` |
| CR-13, memory of the queue | 5 test functions | `external_review.rs`, `cr13_…` |
| CR-14, requests to a stream that is gone | 8 test functions | `external_review.rs`, `cr14_…` |
| Properties P13 to P15 | 3, with 100,000 cases each | `review_properties.rs`, seed `0x4D420B33` |
| Simulation of KI-23 | 2 test functions | `simulated_round_trips.rs` |

P13 to P15 also pass with the seed 987654321. Every transition of every other test now checks the same three rules, because they are part of the test support.

Two tests recorded a defect and now expect the opposite, and one hash is new. Neither change hides a failure: the old expectations fail with the new code, and the new ones with the old code.

| Test | Before | Now | Reason |
|---|---|---|---|
| `queue.rs`: `a_foreign_command_changes_nothing` | A command of an unknown session gets `StaleSession` | No result, only counted | CR-12 |
| `probes.rs`: `a_long_jump_requests_one_probe` | A pause of 2,000 ms or more leaves one request | None, and one after 1,900 ms | CR-14: the stream is `Recovering` |
| `queue_properties.rs`: `an_hour_replays_to_the_same_trace` | Old hash | New hash | The printed results contain the session, and a command of an unknown session uses no number of the test's books |

The new hash was not taken on trust. Both versions printed all 997,438 transitions of the replay. After removing the session and mapping the numbers, 997,288 are identical. The other 150 differ only in the result of an unknown session, which is missing now (CR-12).

In `dispatch.rs`, `queue.rs` and the test support, the results are read by session and number instead of the number alone.

### Older tests that changed in step S2

Three older tests changed, none became weaker:

| Test | Change | Reason |
|---|---|---|
| `probes.rs`: a stop that arrives late | Now expects no request for a probe | It had recorded the defect of S1 that this step fixes |
| `scenarios.rs`: `a_recorded_trace_…` | New hash | The printed state has new fields. The effects are the same as before. |
| `redaction.rs` | Covers the queue too | New types |

## Mutation tests of the orchestrator

Run once on 2026-12-26, in copies outside the repository. Each mutant changes one rule of the code by hand, and a mutant is killed if a test fails. The mutants are not in the repository, and CI does not run them.

| Round | Mutants | Killed at first | Survived at first | Killed after new tests |
|---|---|---|---|---|
| 1 | 45 | 41 | 4 | 45 |
| 2 | 11 | 7 | 4 | 11 |
| 3 | 22 | 12 | 10 | 22 |
| **Total** | **78** | **60** | **18** | **78** |

They cover identities, attempts, the set of causes, the lifecycle, transform validity, the acknowledgement, new frames, liveness, doubts, failed releases, scrolling, deadlines, stops, counters, the order of effects, and the constructors of test evidence. None timed out, and none was invalid or equivalent.

- Three survivors of round 1 removed a check from the dispatch guard (session, control epoch, deadline). `admit()` still refused these commands, because the validation of `control` checks them again. `ut_c09_…` now tests the guard alone.
- The other 15 survivors showed real gaps in the tests, and no defect in the code. They concerned a lock whose end nobody reported, the time and the new frame after a repaired pipeline, a later failure after a lost authorization, new metrics in a state reading, missing, `Unknown`, contradicting or future orientation readings, reports of an ended operation among lost events, and counters of repeated reads. Each has a test now.
- Round 3 ran without the property tests, which might have killed some of its 10 survivors.
- One mutant, a release after every event, made the tests crash in an endless exchange with the test support. It counts as killed.
- After the fixes of CR-10 and CR-11, 16 of these mutants and 12 new ones ran again. 27 were killed. The other one is equivalent: without the line that resets the count after a slow answer, the evaluation after the same event resets it.
- Mutants chosen by hand show that these rules are tested. They are no measure of the coverage of all code.

### Mutation tests of P1B-3, step S1

Run on 2026-12-27 in copies outside the repository: 49 mutants chosen by hand, first against the seven fast test files and, if they survived, against all tests of the crate.

| Result | Mutants |
|---|---|
| Killed | 46. For 5 of them a test also ran into an endless loop. They count as killed because other tests had failed before the time limit. |
| Equivalent | 3 |
| Survived, invalid, not executed | 0 |

- They cover the age of an answer, epochs, repeated answers and messages, earlier closures, every limit by one microsecond, the timeout and the reconnect, E2 as recent evidence, a frame that is shown again, the pipeline, static pictures, stops, repeated and unbounded requests, missing frames, unanswered probes, the second proof, overflow, times in the future, and rebuilds.
- Five of the killed ones survived at first and showed gaps in the tests: the count after a lost probe, the count of messages after a silence, the timer after a stop, and two overflows at the end of the clock. Each has a test now. No defect in the code was behind them.
- Equivalent: counting a slow answer (the same evaluation resets the count), an overflow in the timeout (the reconnect threshold ends at the same moment and closes input), and an overflow for a slow probe (`Dead` comes first there).

### Mutation tests of P1B-3, step S2

Run on 2026-12-27 in copies outside the repository: 96 mutants chosen by hand. They ran first against the unit tests and all example tests of the crate, and then, if they survived, against `queue_properties.rs` with 5,000 cases for each property. The replay hashes were left out, because a different hash alone is no real detection.

| Result | First run | At the end |
|---|---|---|
| Killed | 88 | 95 |
| Survived | 5 | 0 |
| Equivalent | 0 | 1 |
| Timeout | 1 | 0 |
| Invalid | 1 | 0 |
| Not executed | 1 | 0 |

- They cover the limits, every part of the dispatch guard and of the check at submission, one microsecond around each deadline, D4, the wait for a probe, merging, lost movements and ends, eviction, overtaking, modifiers, the sequence, the rate, simultaneous events and cleanup.
- Three survivors showed gaps in the tests, and no defect in the code: a command from the exact moment of the opening, the gesture as a border of merging, and the end of a finger behind the end of a finger whose press still waits. Each has a test now.
- One survivor did not change the behavior because of a mistake in its text. The corrected one is killed.
- Equivalent: without the check of the capability revision at submission, the validator of `control` compares the same numbers and gives the same refusal. Only if a command also has a second mistake can the other reason be reported.
- The timeout came from an endless loop in a test. Four other tests fail for this mutant without it, so it counts as killed. Some other mutants also caused an endless loop, but another test had failed for each of them.
- The invalid one had an outdated text. It ran again with the text of today. The one that was not executed is new, and covers the last fix (CR2-16).
- The mutants ran after the last change of the code. Since then, only tests were added.

### Mutation tests of the external review

Run on 2026-12-27 in copies outside the repository, in the same way: first all example tests, then `review_properties.rs` with 20,000 and `queue_properties.rs` with 3,000 cases for each property.

| Result | CR-12 | CR-13 | CR-14 | All |
|---|---|---|---|---|
| Killed | 14 | 9 | 15 | 38 |
| Equivalent | 0 | 0 | 1 | 1 |
| Survived, timeout, invalid, not executed | 0 | 0 | 0 | 0 |
| **Mutants** | **14** | **9** | **16** | **39** |

- They cover the session in every kind of result, repeated and late numbers, the target of a merge, spare capacity of texts and contacts, both limits of the variable data, lost contents, the phase, the probe ID, `Fatal`, `TransportClosed`, a stop, rebuilds, and a filter that removes too much: a release, `StopReceiver`, a disconnect, `DropCommand`, or a probe that is needed while input is closed.
- One mutant survived at first: a release that is removed when the connection ends in the same transition. The test had used an event that means nothing there. It now uses a real disconnect and kills the mutant.
- Equivalent: without the comparison of the stream epoch, a request of an old epoch still finds no connected stream, because a new epoch begins without one.
- In the first run, `queue_properties.rs` failed also without a mutant. Its judge expected no result for a command of the session before, which is wrong for a new number. The judge was wrong and not the code. It is corrected, and every mutant that had been killed only by the property tests ran again.
- The 96 mutants of step S2 ran again on the new code: 94 killed, 1 equivalent as before, and 1 not applicable, because its line was replaced. The new mutants cover the line that took its place.

## GPU benchmark plan for P2

This is a plan. Nothing here is implemented, and every result is `UNVERIFIED`. It extends tests G2 to G4 in the [validation plan](hardware-validation.md#g-gpu-and-decoding).

| ID | Decode | Render | Cross-adapter copy | Status |
|---|---|---|---|---|
| GB-1 | Intel | Intel | No | UNVERIFIED |
| GB-2 | NVIDIA | NVIDIA | No | UNVERIFIED |
| GB-3 | NVIDIA | Intel | Yes | UNVERIFIED |
| GB-4 | Intel | NVIDIA | Yes | UNVERIFIED |
| GB-5 | CPU | Intel, and NVIDIA as a second run | Upload from memory | UNVERIFIED |

- A combination that cannot be built or that the driver refuses is recorded as `NOT_APPLICABLE` or `BLOCKED`, with the reason. It is not replaced by another one.
- Record which GPU drives the display. On a laptop, Windows may add a copy of its own when the renderer runs on the other GPU.
- Use the same recorded H.264 and HEVC clips for every combination, at 996 × 2160 and 1170 × 2532. Use three runs of at least 1,000 frames.

| Measurement | Method `[ASSUMPTION]` |
|---|---|
| Decode latency | From handing over the compressed frame to the finished texture, confirmed by the GPU |
| Presentation latency | From the finished texture to the presentation time that the swap chain reports |
| Cross-adapter transfer cost | Time and bytes of the copy, measured separately |
| GPU utilization | For each GPU, video engine and 3D engine separately |
| CPU utilization | Of the process, and of the whole system |
| Frame drops | By cause: decoder, latest-frame-wins, presentation |
| Power | Only where the driver or battery reports it. Otherwise `NOT_APPLICABLE`. |

Report P50, P95, P99 and the maximum. Also record that hardware decoding was really in use, because a listed mode (G1) does not prove it. The results decide the default GPU for decoding, and whether the user needs a setting.

## Evidence rules

- `PASS` needs a command, or a manual procedure, and its actual output.
- `UNVERIFIED` means that nobody has run the test. It is not a soft pass.
- A mock proves the logic of the core. It proves nothing about iOS, Bluetooth or WDA.
- The hosted Windows runner proves that code builds and scripts start. Its hardware results are meaningless.
- Report P50, P95, P99 and the maximum for performance, never only an average. Pipeline latency inside Windows is not end-to-end latency.
- Save the failing seed or the smallest failing case as a regression test.
