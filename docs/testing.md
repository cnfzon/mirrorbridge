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

CI runs all six on Linux and most of them on Windows, in [several jobs](#structure-of-ci). The scripts need `bash` and `jq`. On Windows it runs Clippy, the tests, the release build, the isolation check and a smoke test of the probe script.

**Time limits of CI.** 50 minutes for each test job on Linux, 80 for each on Windows, 15 for the checks of each system and 5 for the summaries. Reasons and measurements are [below](#structure-of-ci). A run that reaches a limit is `BLOCKED` and never `PASS`.

The specification also lists test runs with `--no-default-features` and `--features test-fixtures`. CI runs both on Linux and Windows. The feature `test-fixtures` contains the mock backend in `mirrorbridge-control`, and the constructors of test evidence in `mirrorbridge-orchestrator`. The tests of each crate turn it on by themselves, so the three runs [use the same programs](#what-the-three-configurations-prove). A further Clippy run checks the libraries without it, as a product uses them.

## Levels

| Level | Type | Where | Status |
|---|---|---|---|
| L0 | Format, lint, build | CI | PASS |
| L1 | Unit tests | CI | PASS for `contracts`, `control`, `coord` and `orchestrator`. All levels together: 1,681 test functions that pass. A run shows 2,003, because 7 tests of a judge in `tests/support/again.rs` are part of 47 programs. 8 more are [ignored](#tests-of-the-integration-review), because they fail until a finding is corrected or decided. |
| L2 | Property-based tests | CI | PASS: 5 properties for `coord`, 11 for `control` and 93 for `orchestrator` (13 of P1B-2, 11 of P1B-3 S1, 15 of S2, 16 of S3, 11 of its hardening, 5 of S4 for 16 rules, 4 of its hardening, 6 of S5 for 20 rules and for three failures at once, 3 of its first correction, 1 of its [second one](#the-end-of-the-five-minutes-cr-54), 8 of [S6](#properties-of-the-recovery) for 10 rules), 100,000 cases each, only [one of the first correction](#from-the-calls-and-not-from-the-effects-cr-52) has 25,000. One fixed grid of 163,216 cases, and four groups of 16 traces with 20,000 steps. |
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
| RT-03-01 to -11 | [ADR-0003](adr/0003-input-gate-and-release.md#required-regression-tests) | Input gate and cleanup | P1B, P3 | 11 | 11 | 11 | 11 | 0 |
| RT-04-01 to -30 | [ADR-0004](adr/0004-control-contract-amendments.md#required-regression-tests) | Control contract | P1B | 30 | 29 (1 partly) | 29 | 29 | 0 |
| RT-05-01 to -34 | [ADR-0005](adr/0005-geometry-sources.md#required-regression-tests) | Geometry and validation mode | P1B, P4B | 34 | 24 | 24 | 24 | 0 |
| RT-06-01 to -15 | [ADR-0006](adr/0006-session-derivation.md#required-regression-tests) | Session and retries | P1B, P3 | 15 | 15 | 15 | 15 | 0 |
| RT-X-01 to -09 | [Rules across records](spec-amendments.md#rules-across-several-records) | Combined situations | P1B, P3 | 9 | 0 | 0 | 0 | 0 |
| **Total** | | | | **122** | **101** (2 partly) | **101** | **101** | **0** |

The [test matrix](testing-matrix.md) has the owner, phase and state of each contract, and the [audit](testing-matrix-audit.md) the events, the result and the judge of each test. 102 was claimed before the audit, and 101 are right. RT-02-05 followed with the [corrections](phase-1b3-corrections.md) for a day and is partly implemented again, because a tap could go to the wrong end of the phone ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). A partly implemented contract is not counted as implemented, executed or passing. All others are `UNVERIFIED`. ADR-0002 splits IT-06 into three cases and keeps the criterion of IT-03.

The [test mapping](phase-1b2-test-mapping.md) defines 42 further tests with the prefix `P1B2`, and 8 cases that existing contracts already cover. They are counted separately. The 38 that belong to P1B-2 pass, P08-02 since step S5 of P1B-3. Of the four of P1B-3, D3-13 passes since step S2, P08-03 since step S5, and D4-06 and P08-04 since step S6. So does D4-04, a case of RT-04-04.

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

## Tests of P1B-3, step S3

Every test of this step polls the real actor by hand, with a virtual clock and the mock. No test sleeps. **The times prove the logic and no property of Windows.**

| Kind | Count | Where |
|---|---|---|
| Regression contracts | 6 PASS, 1 PARTIAL | [Matrix](testing-matrix.md#contracts-of-p1b-3-step-s3) |
| Batches and grace time without the actor | 20 test functions | `batch.rs`, `grace.rs` |
| Number of effects and deadlines | 4 | `bounds.rs`, an adversarial search |
| The rules of the actor, one by one | 52 | `actor.rs`, `actor_defects.rs`, `actor_grace.rs`, `actor_simultaneous.rs`, `actor_slots.rs`, `actor_stop.rs` |
| Races: every event at every point, and two events at any two points | 2 | `actor_races.rs` |
| Overflow of the inbox | 10 | `actor_overflow.rs` |
| Late timers | 7 | `actor_timing.rs` |
| Findings of the review | 21, and 2 in `events.rs` | `actor_review.rs` |
| One batch against single events | 107,811 sequences, and 50,000 random ones | `actor_together.rs` |
| Properties | 16, with 100,000 cases each | `actor_properties.rs` |
| Long sequences | 16 with 20,000 steps each | `actor_properties.rs` |
| Long replay with every kind of fault | More than one hour of virtual time, twice, with a fixed hash | `actor_properties.rs` |
| Inbox, places and wakers | Unit tests | `src/inbox.rs`, `src/actor.rs`, `src/executor.rs` |

### Properties of the actor

- **Generator.** 1 to 30 steps for each case: commands and bursts, news of the phone, the receiver and the window, news hidden at any point of a turn, stuck calls, stops, late timers, old events, and time. Each property gives more weight to the steps that matter for it.
- **Judge.** `support/world.rs` reads the journal of the calls, the results and what the test did. It has its own constants and uses no code of the actor or the reducer for a rule. It checks **all** rules in every case, so each property is also tested by the cases of the others.
- **Not vacuous.** Each property counts how often its situation occurred and fails below the number in the table.
- **Preconditions.** None. No case is filtered out.
- **Shrinking.** `proptest` shrinks the list of steps. Failing cases stay in `actor_properties.regressions` and run first.

| Property | What the judge compares | Must occur at least |
|---|---|---|
| P1, one call with a side effect at a time | Begin and end of every call in the journal | 50,000 commands, 50,000 releases, 2,000 closures during a command |
| P2, a command is executed at most once | Identities that reached the phone | 80,000 commands |
| P3, nothing after `Unknown` | Calls after the first `Unknown` | 10,000 unknown results |
| P4, a finished command keeps the word of the backend | The result and what the phone returned | 50,000 answers, 2,000 closures during a command |
| P5, a dropped future is `Unknown` | Dropped calls and their results | 10,000 drops, 300 `NotSent` |
| P6, a later cause never extends the grace time | The judge's own time for each cause | 1,000 ends, 500 shortened |
| P7, no release next to a command | The journal | 3,000 closures during a command, 50,000 releases |
| P8, one obligation has one request | Closures and cleanup IDs | 50,000 requests, 100 second attempts |
| P9, old results change nothing | The same world without the old events | 50,000 worlds with old events |
| P10, the order within a batch does not matter | The same news in another order | 100,000 closures during a command, 20,000 full batches |
| P11, no command starts between ready events | What was ready before each start | 20,000 closures with waiting commands, 100 in the last look |
| P12, every command has one end | Submissions and results | 100,000 commands, 5,000 drops |
| P13, everything has its limit | Events, effects, results, turns, inbox | 50,000 full batches, 100,000 refusals |
| P14, an overflow loses no release | Lost ends and the releases after them | 50,000 lost ends |
| P15, a stop ends within 2,000 ms | Time from the stop to the end | 10,000 stops, 2,000 with stuck calls |
| P16, the same input replays to the same result | The whole journal, and the reducer alone with the recorded batches | Every case |

The fixed seed is `0x4D420B34`. All of it also passes with the seeds 1001 and 20261227. To run it again:

```sh
cargo test -p mirrorbridge-orchestrator --test actor_properties -- --nocapture
ACTOR_SEED=1001 ACTOR_CASES=100000 cargo test -p mirrorbridge-orchestrator --test actor_properties
```

### Hardening of step S3

Tests of Master Task 007.3.1. Each confirmed defect has tests that failed on the code before its fix.

| Topic | Test functions | Where |
|---|---|---|
| CR-15: evidence at the moment of the call | 10 | `actor_authorization.rs`, which also has the 10 tests of CR-55 since. 77 cases around the limit of 250 ms: 50 of them started something with old evidence before the fix. |
| CR-16: errors of a command | 16 | `actor_errors.rs`. All 16 kinds with all 4 deliveries, with and without events, also in one batch with other causes. |
| CR-17: deferrals | 10 | `actor_looks.rs`, with 9 kinds of news |
| Bound of a poll | 5 | `actor_poll.rs`. 1,003 turns in one poll before the fix. |
| Grace time of each cause | 9 | `grace_causes.rs`. The table of the ruling, every pair of causes, and which time counts. |
| Limits of the calls, lateness, a slow stop | 12 | `actor_lateness.rs` |
| Bounds of one batch for each kind of effect | 2 more | `bounds.rs` |
| Findings of the nine reviews | 51 | `fix_review.rs` |
| Records of KI-25 and KI-26, which expect the correct behavior since step S4 | 2 | `actor_errors.rs` (counted above), `geometry.rs` |

**Ten more properties**, 100,000 cases each, seed `0x4D420B35`, in `hardening_properties.rs`. They use the world of `actor_properties.rs`, and add errors of every kind, lost events, sleeps inside the actor, and news while a command waits for its start. **All rules of both files are checked in every case.**

| Property | Must occur at least |
|---|---|
| H1, at the call of `execute`, an admissible proof is younger than 250 ms if the command starts something | 50,000 starts, 500 late ones, 100 refused as too old |
| H2, after an error that forbids it, no command goes out before a new proof | 50,000 errors that forbid, 2,000 commands after a proof |
| H3, an error never changes the delivery | 50,000 failures, 10,000 of them unknown, each of the 64 pairs 200 times |
| H4, no error ends a doubt. Also on the reducer alone, with old answers, new backends and new sessions. | 10,000 unknown failures, 20,000 doubts, 1,000 new sessions |
| H5, the end of the grace time only ever comes earlier | 500 times earlier, 20,000 times the same |
| H6, a loss that cannot wait drops the command and asks for the release in the same microsecond | 20,000 losses |
| H7, news hold back a command four times at most | 20,000 deferrals, 5,000 commands taken back |
| H8, every poll ends within 8 turns | 20,000 long polls |
| H9, an error never asks for a second cleanup | 1,000 second attempts, 10,000 failures while input is closed |
| H10, the end of a command with an error is never lost in a batch | 30,000 failures, 5,000 next to other causes |
| H11, what happens while the backend is asked for a limit comes before the start (CR-55, added in S6) | 40,000 questions in which something happened, 15,000 commands started, 15,000 refused, 200 of them for old evidence |

They also pass with the seeds 1001 and 20261227. To run them again:

```sh
HARDENING_SEED=1001 cargo test -p mirrorbridge-orchestrator --test hardening_properties -- --nocapture
```

**Older tests that changed.** The 727 tests of the state before the hardening are all still there. No assertion was removed without a stricter one in its place.

| Test | Before | Now | Reason |
|---|---|---|---|
| `grace.rs`: `rt_04_07_…`, row "lost input" | 500 ms | 0 ms, because the gesture touches the screen | Ruling on the grace time |
| `dispatch.rs`: `rt_03_05_…` | The command under an expired `Up` got 500 ms, and input opened again | It is dropped at once. Its result is `Unknown`, so input stays closed. | The same |
| `actor_overflow.rs`: `an_overflow_while_the_press_is_running` | The press ended by itself after 100 ms, then the release | The press is dropped at once, then the release. The order of the calls is still checked. | The same |
| `external_review.rs`: `cr12_11_…` | The old session ended without a word about its running command | The end of the command comes first, as the actor always reports it | A new connection waits for this word (IR-2) |
| `queue_properties.rs`, the long run | — | Must see more than 10 causes that cannot wait | Stricter |
| `bounds.rs`, the search for a large batch | Had to find one with more than 16 effects | Has to find one with 3 effects more than its largest single event. A new test checks a bound for each kind of effect. | The large batches came from several targets in one batch, which all connected. Now only the last one does, so 13 effects is the highest number that was found. |
| `actor_properties.rs`, P7 and P8 | With the seed 1001, P7 met its case 2,995 times and needs 3,000. The margin was as thin before the hardening: 3,015, and 103 of 100 for P8. | Commands and time are more frequent among the random events. P7 meets its case at least 3,415 times and P8 at least 133 times, with each of the three seeds. **No minimum changed.** | A property must not depend on the luck of a seed |
| `mock_backend.rs`, `support/` | The error kind was dropped, and answers had no time | Both are passed on, and the rig checks the time of every answer | New fields |
| Hashes in `scenarios.rs`, `queue_properties.rs`, `actor_properties.rs` | — | New | New fields in the state and new rules. For `scenarios.rs`, the 47 effects and their times are the same as before. |

Other lines changed only because `CommandFinished` has the error, and `StateRead` and `CleanupFinished` have the time of the call.

### Properties of P1B-2 with the actor

The invariants of the [crate](../crates/orchestrator/README.md#invariants) are checked after every transition of the actor. For the rest:

| Property of P1B-2 | With the actor | Waits for |
|---|---|---|
| P1, P2, the gate and the invariants | After every transition of every test here | — |
| P3, old identities | P9 | — |
| P4, replay | P16 | — |
| P5, limits | P13 | — |
| P6, one cleanup | P8 | — |
| P7, P11, geometry and late evidence | P9 with old layouts, answers and pictures | — |
| P8, doubts | P3, and A1 to A3 of [step S6](#properties-of-the-recovery) for their end | — |
| P9, order of closing causes | `actor_together.rs`, P10 | — |
| P10, repeated events | P9 and the inbox, and `three_failures.rs` for repeated reconnects since S5 | — |
| RT-06-09, a stop | P15 | — |
| Long traces | The long sequences. Heartbeats run in all of them since S4, and reconnects after a delay since S5. | — |

### Older tests that changed in step S3

| Test | Before | Now | Reason |
|---|---|---|---|
| `dispatch.rs`: `rt_03_05_…` | The backend hung for 2 s, and a release ended while the command still ran | The release waits until the command is given up, exactly after the grace time of 500 ms. Also checks one `DropCommand`, one release, and that input opens again. | The actor never runs two calls at once. The old order was impossible. |
| `support/desk.rs`, the judge of S2 | Knew no time limit of a running command | Checks it with constants of its own, and counts the ends | Stricter, new rule |
| `queue_properties.rs` | Old hash | New hash, and the long run must see more than 10 limits and 10 grace times | A command that never ends is given up now |

No other test changed, and none lost an assertion. The 557 tests of `main` are all still there.

## Tests of P1B-3, step S4

The same rig, clock and mock as in step S3. **Virtual time proves the logic. It is no measurement on Windows and none of an iPhone.**

| Kind | Count | Where |
|---|---|---|
| Regression contracts | 3 PASS: RT-04-01, RT-04-26, RT-05-31 | [Matrix](testing-matrix.md#contracts-of-p1b-3-step-s4) |
| Schedule, limits, order, starvation, continuous input, drags, slow and hanging backends | 40 test functions | `actor_heartbeat.rs` |
| The rules without the actor, and P1B2-P08-02 in six orders | 34 | `heartbeat.rs` |
| Metrics that fail and return | 11 | `actor_metrics.rs` |
| Lost events | 10 | `actor_lost_events.rs` |
| CR-18, twelve cases | 8 | `actor_health.rs` |
| The numbers of the schedule | 5 unit tests | `src/heartbeat.rs` |
| Properties P1 to P16 | 5 test functions | `heartbeat_properties.rs`, below |

### Properties of the heartbeat

**Generator.** A case is a mode, a backend with or without events, and 1 to 14 steps around the real actor: waiting, commands, movements at up to 1,000 Hz, slow, failing and hanging parts of a check, contradicting reports, events of the phone, changes by the user, pauses of the process and late timers. For P16, forged answers go into the reducer.

**Judge.** `support/pulse.rs` sees only the calls of the backend, their results and what the state shows. It counts failures and due times by itself and uses nothing of the product. **It checks P1 to P15 in every case.** The four groups differ in what they send most. Each input also runs a second time and has to give the same trace.

| Test function | Must occur at least, in 100,000 cases |
|---|---|
| `p1_p4_p5_p11_p12_…`: one call at a time, interruptions count for nothing, a command changes no count, the longest wait, cleanup goes first | 50,000 interruptions, 5,000 overdue checks, 10,000 commands and 1,000 interruptions after a failure, 1,000 releases instead of a check |
| `p2_p3_p8_p9_…`: nothing caught up, three failures, metrics never end a connection, old ones are never used | 50,000 failures, 5,000 third ones, 100,000 good checks, 10,000 lost and 20,000 returned metrics, 20,000 commands at a position |
| `p6_p7_p10_…`: bad news count, old good news open nothing, revisions only grow | 10,000 locks from checks, 5,000 from the first part, 50,000 proofs, 1,000 useless and 5,000 untimely answers, 5,000 new revisions |
| `p13_p15_…`: no check ends a doubt, every poll ends | 5,000 doubts, 10,000 good checks in doubt |
| `p16_…`: only the check that was asked for can answer | 500,000 forged answers, 5,000 real ones |

P14, the same result from the same input, is checked by the second run of every case.

- **Seeds:** CI uses 1295977280 (`0x4D420B40`). The final code also passed with 20261228 and 7004004, 100,000 cases each, and the two groups with the most locks and pauses with three more each: 1, 2, 3 and 4, 5, 6.
- **Shrinking:** `proptest` makes a failing case smaller and writes its seed next to the test. The failures that were left after the first round of the review were errors of the judge: a check from before a pause, and three rare orders of a lock and an unlock. The product code was right.
- **To run one again:** `PULSE_SEED=20261228 PULSE_CASES=100000 cargo test -p mirrorbridge-orchestrator --test heartbeat_properties p6 -- --nocapture`. It prints how often each situation occurred.

### Hardening of step S4

Master Task 007.4.1 added 60 test functions, all of them in virtual time.

| Kind | Count | Where |
|---|---|---|
| Every error kind from every place that asks for metrics | 13 | `actor_metrics_errors.rs` |
| Held gestures with other input, for 30 s, 60 s and ten minutes | 24 | `actor_gestures.rs` |
| Answers around and after the limit, turns during the barrier | 19 | `actor_deadline.rs` |
| Properties S1 to S4 | 4 test functions, 100,000 cases each | `safety_properties.rs` |

| Property | Must occur in 100,000 cases, and occurred with the seed of CI |
|---|---|
| S1: an error that is about the phone stops input, whoever asked. One about the metrics does not. | 40,891 connections that ended, 58,941 missing metrics, 11,582 relative commands without metrics, 50,266 doubts that stayed |
| S2: only a report from within the limit speaks for the connection, and every one can speak against it | 13,296 good reports from after the limit, 11,090 from within it and heard late, 26,054 late bad ones, 13,491 third failures |
| S3: only the held gesture and what ends something go before an overdue check | 79,410 movements and 84,694 ends before the check, 27,061 refused commands, 42,620 ends with others in front |
| S4: only a new check opens input after a lock, whatever an old connection says | 12,172 locks that ended, 79,544 answers of an old connection, 48,555 repeated locks |

Each has a small model of its own and minimum counts. CI uses the seed 1296172865 (`0x4D420741`). The final code also passed with 20261229 and 7004104. To run one again: `SAFETY_SEED=7004104 SAFETY_CASES=100000 cargo test -p mirrorbridge-orchestrator --test safety_properties s3 -- --nocapture`.

The tests that had to change are listed in the [record of the step](phase-1b3-s4-design.md#11-tests-that-had-to-change).

## Tests of P1B-3, step S5

The clock is virtual, the phone and the receiver are models, and the backend is the mock. **Nothing here is a measurement of a real reconnect.**

| Kind | Count | Where |
|---|---|---|
| Regression contracts | 8 PASS, and P1B2-P08-02 and P08-03 | [Page of the contracts](phase-1b3-s5-contracts.md) |
| The arithmetic: vectors of the delay, budget, window, cooldown, hints, lock, span | 12 unit tests | `src/retry.rs` |
| The schedules of both sides with the reducer, ADR-0014, ADR-0025, ADR-0027 | 34 test functions | `retry.rs` |
| The locked phone and the hints, ADR-0024 and ADR-0026, the bound of 110 starts | 32 | `retry_locks.rs` |
| KI-36, before and after | 4 | `ki_36.rs` |
| Three failures at once, levels 1 to 3 | 2 and 3 | `three_failures.rs`, `actor_three_failures.rs` |
| The same with the actor, the executor and the mock; CR-44, KI-34 | 25 | `actor_retry.rs` |
| Findings of the reviews, and gaps that mutation tests found | 21 and 38 | `retry_review.rs`, `retry_second_review.rs` |
| Properties P1 to P20 | 5 test functions, below | `retry_properties.rs` |
| Long replays | 6 test functions | `retry_properties.rs` |

### Properties of the retries

**Generator** (`support/line.rs`). A case is a whole session with a plan for each connection and each receiver: how it begins, how long it lasts and how it ends. Errors have any kind and any hint. In between, the phone locks and unlocks, events are lost, the user retries, authorizes, selects another target or stops, commands get lost, and the computer sleeps. A quarter of the cases has an actor that wakes up late and finds several events in one batch.

**Judge** (`support/judge.rs`). It knows the inputs and the effects, and no number of the product. In every transition it calculates again when the next start of each side is allowed, from the text of the records. It also checks that a user action is refused exactly when a record says so. The properties are a second look, each at one rule.

| Test function | Must occur at least, in 100,000 cases |
|---|---|
| `p2_p3_p4_p7_p8_p10_to_p18_control_keeps_its_budget` | 1,000 tenth attempts, 5,000 starts that the window held back, 10,000 cooldowns that ended with a start, 5,000 final errors, 3,000 stops, 15,000 hints that decided a time, 3,000 above the limit, 20,000 renewed budgets, 50,000 that a lock held back, 10,000 free refusals, 1,000 eleventh ones, 10,000 commands with a reconnect, 5,000 reconnects in doubt, 50,000 after a release |
| `p1_p3_p7_p8_p10_p13_p18_the_stream_keeps_its_budget` | 1,000 fifth attempts, 1,000 starts that the window held back, 20,000 renewed budgets, 4,000 long stalls |
| `p5_p6_the_jitter_is_deterministic_and_belongs_to_one_side` | 200,000 delays, 5,000 of them near each end, 30,000 cases in which both sides failed |
| `p9_what_is_old_starts_nothing` | 50,000 old events that met a plan, 1,000 that met an attempt |
| `p19_p20_the_sides_are_independent_and_a_replay_is_exact` | 30,000 cases in which both sides reconnected, 50,000 replays with a reconnect |

| Property | Rule |
|---|---|
| P1, P2 | The stream never has a sixth charged start and control never an eleventh one without proven health |
| P3 | Never more than five automatic starts in 60 s for one side |
| P4 | Cycle 2 begins 30 s after the last failure of cycle 1 at the earliest |
| P5, P6 | The delay follows from seed, side and number alone, between 0.8 and 1.2 of its base |
| P7, P8 | One failure has one request, and one request has one start |
| P9 | Nothing of an older connection moves or starts anything |
| P10, P11 | No start after a final error or a stop |
| P12 | No start before a hint, and none after one above the limit |
| P13 | Only proofs fill the budget again |
| P14 | A refusal by the lock is not charged, and the retries end |
| P15, P16, P17 | A reconnect sends no command again, ends no doubt and forgets no release |
| P18 | After every transition the next deadline is in the future |
| P19, P20 | The sides do not touch each other, and the same input gives the same result |

- **Long replays, each twice and compared:** an hour of mixed faults with a fixed hash, eight hours of a phone that locks again and again, a day, four hours in which every connection fails, twelve hours with sleep, and 16 hostile sequences with 20,000 transitions each.
- **Seeds:** CI uses `0x4D420B35`. The final code also passed with 20261229 and 1592590965, 100,000 cases for every property.
- **What the other seeds found:** at first, each of the two failed once, in the properties of control. Both were errors of the test world, and the product stayed as it was:
  - *20261229:* a heartbeat was due in the same batch that brought a loss. The state rightly takes that check for void, but the judge believed its "not locked" and expected a start after 0.5 s instead of 30 s. The world now marks such a check, and `a_check_that_a_loss_made_void_is_no_unlock` shows both sides of the rule without the judge.
  - *1592590965:* the actor was 2 s late and found six clicks. That made 14 transitions at one time, and P18 allows 12 without a crowd. They were clicks and ticks without any effect. The world now counts late clicks like those after sleep, and `p18_a_late_actor_finds_many_clicks` repeats the case.
- **Shrinking:** `proptest` makes a failing case smaller and writes its seed into `retry_properties.regressions`. The three that are there are errors of the judge or the world (O-1 and the two above), and they run first.
- **To run one again:** `RETRY_SEED=20261229 RETRY_CASES=100000 cargo test -p mirrorbridge-orchestrator --test retry_properties p19 -- --nocapture`. It prints how often each situation occurred.

### From the calls and not from the effects (CR-52)

Added on 2026-12-30 under Master Task 007.5.1, after an external review had found two runs that broke RT-06-13 and ADR-0024 ([cause and correction](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52)). The two tests of that review came first. They failed on `7eb4061` with the numbers of the review, and so did 11 of the first 15 tests of `actor_starts.rs` and the first two properties.

| Kind | Count | Where |
|---|---|---|
| The real actor, the executor and the mock. Every time comes from the record of the calls, and nothing from the state. | 18 | `actor_starts.rs` |
| The same rules with the reducer: a late, repeated, old or impossible time, all 16 kinds of errors, a counter that is used up, the events around a stop, and `ReceiverStarted` | 25 | `retry_calls.rs` |
| Random runs with the actor, 100,000 cases for each of two properties and 25,000 for the third | 3 | `actor_start_properties.rs` |
| `disconnect` without a link, and the report of a late receiver | 3 unit tests | `src/actor.rs` |

**The tests of `actor_starts.rs`** use three seeds and ten durations of `disconnect()`: 1 ms, the first delay and 1 µs less and more, 750 ms, 800 ms and 1 µs less and more, an hour, and for ever. They cover the first connection, the attempt of the user, a refused first release, a real unlock, an unlock before the call, a check that a loss made void, a thread that sleeps before a connection or a receiver, a stop, another target or a lost authorization while the link closes, a backend that says during a stop that the link is gone, the next session right after a stop, and a stream that does not wait.

**The first property, `every_call_comes_when_the_text_says`,** is a model of the records in 60 lines. It reads the calls and the answers of the backend, and says for each automatic `connect()` when it has to come, to the microsecond. A copy of the run without control shows that the stream starts at the same times.

**The second one, `the_limits_hold_whatever_happens`,** has a user, locks, losses, new sessions and a late thread, and checks only what must never happen: six calls within 60 s, two refused calls less than 30 s apart without a reported unlock, a connection after a stop, two calls of `disconnect()` for one connection, a session that ends before the backend is free.

**The third one, `every_receiver_comes_when_the_text_says`,** is the first one for the stream, with a thread that sleeps before the application starts the receiver, and with senders that show nothing. Each case needs evidence for many seconds of a healthy stream, so there are only 25,000.

What must occur at least, and what the seed of CI showed:

| Situation | At least | Seen |
|---|---|---|
| First: a fast, a slow, and a `disconnect()` that is given up | 45,000, 55,000, 50,000 | 92,279, 114,207, 101,205 |
| First: a start that waited for the end of `disconnect()` | 25,000 | 54,382 |
| First: a start that the window decided, that the pace decided | 85,000, 90,000 | 178,987, 183,110 |
| First: a thread that slept before the call | 40,000 | 85,505 |
| Second: a fast, a slow, and a `disconnect()` that is given up | 45,000, 55,000, 50,000 | 88,285, 108,919, 96,852 |
| Second: a stop while a link closes, and one while its `disconnect()` runs out of time | 2,500, 2,000 | 5,602, 4,788 |
| Second: an unlock that ended the wait of 30 s | 1,000 | 2,517 |
| Third: a start that the window decided, counted from a late receiver | 10,000 | 11,141 |
| Third: only the receiver that waits for the user again was late | 2,000 | 3,453 |

**Seeds:** CI uses `0x4D420B35`. The code of the product as it is now also passed with 20261229, 1592590965, 1, `0xDEADBEEF` and `0x20261230`: these three properties, P1 to P20 and the three failures at once, each with all its cases. With the six seeds, the numbers above differ by at most 6 percent. To run one again: `RETRY_SEED=1 cargo test -p mirrorbridge-orchestrator --test actor_start_properties -- --nocapture`.

**In the older properties,** the thread between the decision and the call can now be late too, for both sides, and the judge of control knows that a link stays after a timeout.

**Recorded hashes that changed, and why.** Both traces were compared line by line with those of the version before.

| Test | First correction | Second correction |
|---|---|---|
| `scenarios.rs` | The same | The state has one more field. Without it, the trace is identical. |
| `retry_properties.rs`: one long replay | The state asks for the `Disconnect` that the actor used to make alone | The same |
| `actor_properties.rs` | The actor looks at the clock once more for each connection. Its calls and their times are the same. | A stop waits for the end of `disconnect()`. The first difference is a session that ends 1 ms later, and what the test does next follows from that. |

**Errors of the test world that came out.** The product was right in each case, `7eb4061` or the version before does the same, and a test without the judge now shows the rule:

| Found by | Error | Test |
|---|---|---|
| Seed 1 | If the message that completes 30 s of health and the close of the stream came in one batch, the judge of the stream did not count the message. ADR-0025 resets the budget at that proof. | `a_proof_and_a_close_in_one_batch_count_in_their_order`, `p13_a_late_actor_finds_the_last_proof_and_the_close` |
| Another seed | The judge of control took the final error of an attempt that the user had already replaced for the end of the new one | `the_choice_of_the_user_survives_the_final_error_of_the_old_target`, `p10_the_choice_stands_against_the_final_error_of_the_old_target` |
| The seed of CI, after the generator had changed | P4 counted the cooldown after a refused release from the unlock. ADR-0024 counts from the failure. | `p4_the_cooldown_counts_from_the_refused_release` |
| `hardening_properties.rs` | The rig wanted the exact time of a call although the thread had slept during the first look at it. Now it accepts the later time only in that case. | The case is in the file of the regressions |

### The end of the five minutes (CR-54)

Added on 2026-12-30 under Master Task 007.5.2, after an external review had found two runs in which an automatic `connect()` began 5 minutes after the first refusal or later, against ADR-0024, rule 5 ([cause and correction](phase-1b3-s5-design.md#the-last-look-before-the-call-cr-54)). The two tests of that review ran first, unchanged, on `e4c729b`. All ten rows had the numbers of the review, and both tests failed.

| Test | Shows |
|---|---|
| `actor_starts.rs`: `cr_54_no_call_begins_at_the_end_of_the_five_minutes` | The 11th start, the one after a hint of 299,999 ms, and one after a failure of the transport, three seeds, three places where the thread sleeps, seven durations from 0 to a day. The number of calls and the time of each one come from the record of the mock. |
| `cr_54_no_look_at_the_clock_comes_between_the_last_one_and_the_call` | If the time passes before the first look at the clock, there is no call. Before the second or third look, the call has begun already. |
| `cr_54_the_last_look_cannot_see_what_comes_after_it` | The gap that stays. The late call happens, once, and nothing follows. |
| `cr_54_a_call_that_began_in_time_may_end` | A call that begins in the last microsecond may work, fail, be refused or run out of time after the end |
| `cr_54_the_user_is_never_too_late` | The first connection, `RetryControl` and another target are called however long the thread sleeps |
| `cr_54_the_user_acts_while_the_thread_sleeps` | A stop, a retry, another target and an unlock in the turn of the missing call |
| `cr_54_a_start_that_is_not_made_settles_no_obligation` | `Unknown` and `ReleasePending` stay, no command is sent, and the stream stays live |
| `ki_40_a_stop_in_the_batch_of_the_decision`, `ki_40_a_stop_after_the_decision`, `ki_40_a_lost_authorization_after_the_decision` | The three cases of [KI-40](known-issues.md). At most one call, no input, and the end of the session after the clean-up. |
| `ki_40_the_five_minutes_begin_when_the_refusal_is_heard` | The other end of the 5 minutes: a thread that sleeps before it hears the first refusal |
| `retry_calls.rs`: `cr_54_…` (4) | The same with the reducer: what is taken back, old, repeated and foreign events, the order in a batch, a missing call before the end |
| `src/retry.rs`: 3 unit tests | The limit to the microsecond, the window and the number of starts |
| `actor_start_properties.rs`: `no_call_begins_at_the_end_or_later` | 100,000 random cases, each played twice. The first run finds the calls and the end of the 5 minutes. In the second one the thread sleeps before one call and wakes up from 2 µs before the end to 2 µs after it, or up to an hour later. |

With the seed of CI:

| Situation | At least | Seen |
|---|---|---|
| A call in the last microsecond, which has to happen | 1,000 | 7,068 |
| No call exactly at the end | 1,000 | 7,163 |
| No call after the end | 1,000 | 32,055 |
| The call that was not made was the 11th one | 1,000 | 2,600 |
| The thread slept after the last look, so the call happened | 1,000 | 19,715 |
| `every_call_comes_when_the_text_says`: a start came too late, and nobody called | 25 | 58 |
| The same, and nobody could see it | 25 | 61 |
| `the_limits_hold_whatever_happens`: a call in the second half of the 5 minutes | 1,000 | 8,434 |

**Seeds:** the new property, the three of CR-52, P1 to P20 and the three failures at once passed with `0x4D420B35`, 20261229, 1592590965, 1, `0xDEADBEEF` and `0x20261230`, each with all its cases.

**Expectations of older tests that changed.** No limit became wider, and no recorded hash changed.

| Test | Before | Now | Reason |
|---|---|---|---|
| `actor_start_properties.rs`: `every_call_comes_when_the_text_says` | A start whose thread sleeps past the 5 minutes still calls | It must not call, if the sleep comes before the last look | The rule of CR-54. The old expectation had the defect in it. |
| The same | A call belongs to the start with the next time | With the next place in the record | Two calls can have the same time |
| The same | A call that is given up counts as one that hangs only if it would have failed | For every outcome | After a long sleep, the limit of 5,000 ms can be over when the call begins |
| `the_limits_hold_whatever_happens` | Did not look at the 5 minutes | No automatic call at their end or later, except for a sleep after the last look | Stricter |
| `retry_properties.rs`: P2, P3, P7 | Each decision is a start | A start without a call takes no place in the window, and its number is given back | ADR-0024 counts calls |
| `retry_properties.rs`: P14 | — | After a start without a call, control waits for the user, and nothing is charged | Stricter |

### Older tests that changed in step S5

Until S5, nothing connected again by itself. A test that waited for a request now waits for the start, and checks its time. The 1,031 tests of `main` are all still there.

| Test | Before | Now | Reason |
|---|---|---|---|
| `probes.rs`, `heartbeat.rs`, `events.rs`, `lifecycle.rs`, `cleanup.rs`, `actor_deadline.rs`, `actor_errors.rs`, `actor_lost_events.rs`, `actor_metrics_errors.rs`, `actor_review.rs`, `fix_review.rs` | "A reconnect is needed" | One start, at its exact time or not before 400 ms, and no second one | The scheduler exists |
| `stream_model.rs`: `rt_02_02_…` | A stand-in started the reconnect | The reducer does, and the stand-in is gone | RT-02-02 is complete |
| `probes.rs`: `a_recovered_picture_cancels_the_reconnect` | Any time before the stand-in | In the microsecond in which the start is due, and while a longer delay runs | A start at 2,000 ms no longer waits |
| `properties.rs`: P4, late deadlines | The whole trace is the same | The same up to the first start. A late actor starts late. | A start happens when somebody looks |
| `properties.rs`: P11, old pictures | Went on after a reconnect | Ends with the first new receiver | After it, everything is of an older epoch |
| `safety_properties.rs`: S1 | No `connect` after an error that ends the link | None before 400 ms, never one after a final error, and at least 5,000 cases with one | Stricter |
| `cleanup.rs`, `heartbeat.rs`, `scenarios.rs`: no effect after a loss | An empty log | One `Disconnect` if the old link was still open, and nothing else | KI-34 |
| `probe_properties.rs`: the long replay | A stand-in with a fixed delay | The real one. After five failures the user begins a new session. | The budget ends |
| Hashes in `scenarios.rs`, `queue_properties.rs`, `actor_properties.rs` | — | New | New fields in the state, and the old link closes at once |
| Many lines | `Err(kind)` | `Err(kind.into())` | CR-44 |

## Tests of P1B-3, step S6

The clock is virtual, the phone is a model, and the backend is the mock. **Nothing here says how a real phone or backend behaves.** The contracts and the entries of ADR-0012, ADR-0013 and ADR-0028 are mapped to these tests in the [record of the step](phase-1b3-s6-design.md#6-tests).

| Kind | Count | Where |
|---|---|---|
| Regression contracts | 8 PASS: RT-04-04 to -06 and -17 to -21. Also P1B2-D4-04, D4-06 and P08-04. | [Matrix](testing-matrix.md#contracts-of-p1b-3-step-s6) |
| KI-18 and KI-38, before and after | 6 | `ki_18_ki_38.rs` |
| The rules with the reducer | 95 | `recovery.rs` |
| The same with the actor, the executor and the mock | 49 | `actor_recovery.rs` |
| CR-55: whatever happens while the backend is asked how long a command can act | 10, 1 | `actor_authorization.rs`, `actor_recovery.rs`. Up to 48 cases in one test. |
| Random runs with news and times during that question, H11 | 1 test function | `hardening_properties.rs` |
| Random runs with the reducer, R1 to R7 | 5 test functions | `recovery_properties.rs` |
| Random runs with the actor, A1 to A3 | 3 test functions | `actor_recovery_properties.rs` |
| The default of `longest_operation`, and what the mock declares | 2 | `crates/control/tests` |
| The place of the answer in the inbox (added to the older tests), and the limit in microseconds | 1 new unit test | `src/inbox.rs`, `src/actor.rs` |

**Times around each limit.** 2,000,000 µs, the declared limit, and one microsecond less and more, with the reducer and with the actor. The evidence, the limit and the answer of the user also come at the same microsecond, in one batch and in two. Limits: none, zero, 1 µs, 500 ms, 5 s, one hour, the largest number, and one that makes the sum overflow.

**Two judges that read no state of the product:**

- **The books** (`support/ledger.rs`) watch every transition of every test in this crate that uses `Sim`, not only those of S6. They note what was sent, reported, released and checked, and on which connection. A doubt or an obligation may end only if its path is complete in the books. And if a path has been complete for three good checks, the doubt must have ended.
- **The past** (`support/past.rs`) does the same for the actor. It knows when each call of the backend began and ended, what the user said, and what the phone really did.

### Properties of the recovery

| Property | Rule |
|---|---|
| R1 | Nothing opens input before the whole path of every doubt and every pending release is complete (UC-13, RO-05) |
| R2 | No command is sent twice, and none that was offered in doubt is sent later |
| R3 | An event or an answer that is wrong in one field changes nothing but a counter |
| R4 | One release at a time, one end for each doubt, one rebuild for each doubt with isolation and none without. The question comes exactly at its time. |
| R5 | From everywhere there is a way back as soon as everything works. If not, the state says why. |
| R6 | The user is asked only when ADR-0013 allows it |
| R7 | A release or a check that fails after the answer of the user uses it up, also a check that another one has replaced |
| A1 | Whatever happens and in which order, the judge agrees. No command is sent twice, and no call overlaps another one. |
| A2 | A model of a few lines foretells the path of every doubt, and how many connections it costs, from the times of the evidence alone |
| A3 | A report that counts is never ignored, whenever it comes and however late the thread hears it |

What must occur at least in 100,000 cases, and what the seed of CI showed:

| Property | Situation | At least | Seen |
|---|---|---|---|
| R1, R2, R6 | Turns in which something was left | 800,000 | 1,112,144 |
| R1, R2, R6 | Turns in which input was open | 100,000 | 209,683 |
| R1, R2, R6 | Ends by path A, B and C | 5,000, 7,000 and 4,000 | 14,750, 9,690 and 5,129 |
| R1, R2, R6 | Releases ended by their origin, and by the user | 50,000 and 2,000 | 83,661 and 3,522 |
| R1, R2, R6 | Commands offered in doubt, and sent after it | 14,000 and 1,500 | 18,850 and 2,513 |
| R1, R2, R6 | Questions about an operation, a release, and both | 30,000, 40,000 and 3,000 | 34,570, 75,690 and 4,975 |
| R3 | Wrong events, and wrong reports of an end | 50,000 each | 107,226 and 194,352 |
| R3 | Wrong answers, answers to an old question, half answers | 5,000, 2,500 and 2,000 | 6,480, 4,774 and 3,252 |
| R4 | Rebuilds, and cases that never rebuild | 20,000 and 30,000 | 30,344 and 47,489 |
| R4 | Several doubts in one case | 10,000 | 31,576 |
| R5 | Ways out of a doubt, and of a pending release | 30,000 and 5,000 | 44,343 and 35,142 |
| R5 | Ways out through a report that had come before | 4,000 | 7,544 |
| R5 | No way out, and the state says why | 1,000 | 4,497 |
| R7 | Answers, and bad reports that came without the rest of their check | 50,000 and 10,000 | 111,387 and 13,472 |
| R7 | Checks that another one has replaced: they failed, or their answer was no good one | 10,000 each | 25,003 and 24,799 |
| R7 | Doubts and releases that the user ended | 20,000 and 6,000 | 45,512 and 13,101 |
| A1 | Ends by path A, B and C | 8,500, 12,000 and 9,500 | 16,209, 22,698 and 17,798 |
| A1 | Doubts and releases that are left at the end | 7,000 and 900 | 18,435 and 3,055 |
| A1 | Releases ended by their origin, and by the user | 50,000 and 2,000 | 102,264 and 4,815 |
| A1 | Reports before the result, and wrong reports | 750 and 12,000 | 1,510 and 25,842 |
| A1 | Commands offered in doubt, and sent after it | 13,000 and 6,500 | 23,556 and 12,989 |
| A2 | Path A, B, C, and no way out | 28,000, 14,000, 2,700 and 4,300 | 57,727, 27,937, 5,569 and 8,771 |
| A2 | An end within 1 µs of a limit | 7,500 | 15,856 |
| A2 | The end and an answer at the same time | 1,600 | 3,297 |
| A3 | Path A, and path B | 30,000 and 6,000 | 52,644 and 17,183 |
| A3 | One release is enough, because it began after the report | 3,600 | 7,268 |
| A3 | The release after the report fails | 6,000 | 12,172 |
| A3 | Reports before the result, and in the turn of the rebuild | 10,000 and 3,700 | 21,504 and 7,957 |
| A3 | Reports that nobody read for 1 s, and reports among lost events | 3,300 and 4,000 | 6,856 and 8,332 |
| A3 | The thread sleeps through the 2,000 ms | 6,000 | 13,175 |

- **Seeds:** CI uses `0x4D420B35`. The final code also passed with the seeds `1`, `20261230`, `3735928559` and `1592590965`, each with 100,000 cases for every property of both files and for H11.
- **Not counted:** A2 leaves out 407 cases in which two results are possible, because the evidence and the limit are too close for a model that does not know the order of the turns. A3 leaves the times out in 18,777 cases in which the thread slept in the middle of a step, and still checks the result. Nothing is filtered before a case runs.
- **Shrinking:** no failing case is left. The line in `recovery_properties.regressions` comes from seed `20261230` under Master Task 007.6.1 and is an error of the books: they counted checks that nobody waited for any more ([L1](phase-1b3-s6-design.md#what-the-reviews-of-the-correction-found)).  The two lines that S6 added to `properties.regressions` are errors of the books and not of the product: a good report that the books forgot after a report about something else, and a check on a locked phone that they took for a good one. The line in `actor_recovery_properties.regressions` comes from seed `1592590965` and is an error of A3: its model did not know that a sleep in the first check of a new connection costs that connection too. The line in `actor_start_properties.regressions` comes from seed `20261230` and is an error of a test of S5, which fails on `main` with the same case. The five minutes of a locked phone begin when the phone refuses. The test counted them from the end of the call to connect, but the first release was refused 1 ms later.
- **To run one again:** `RETRY_SEED=1 RETRY_CASES=100000 cargo test -p mirrorbridge-orchestrator --test actor_recovery_properties a1 -- --nocapture`.

**What S6 added to the older properties.** The long replays go on after a doubt, because it can end now. H4, P3 and P8 of the older files accept the end of a doubt only with a proof that a judge has found. The world of S5 with an hour of mixed faults, and the worlds of the actor, answer the questions of the state.

### Older tests that changed in step S6

The 1,286 tests of `main` are all still there, one with a new name. No limit became wider. A test that said "nothing ends a doubt" now says what ends it.

| Test | Before | Now | Reason |
|---|---|---|---|
| `cleanup.rs`: `ki_18_the_new_backend_ends_the_request_of_the_old_one`, now `ro_01_the_new_backend_does_not_end_what_the_old_one_owes` | The success of B ends what A owed | It does not, and neither does an hour | ADR-0012. The old name said itself that the maintainer had to decide. |
| `cleanup.rs`: `p1b2_cl_02_…` | "The doubt stays" at the end | The release that counts and the check after it end the doubt | Path A |
| `lifecycle.rs`: `a_reported_end_alone_does_not_remove_the_doubt` (was without "alone"), `events.rs`: `an_end_among_lost_events_…` | The end was reported, and nothing followed | The release after it is held back, and the doubt stays | Path A would end it otherwise |
| `actor_slots.rs`: `case_08_an_overwritten_end_does_not_end_the_doubt` | The report was noted, input stayed closed | Input opens if the last report is about this command, and only then | Path A |
| `actor_lost_events.rs`: `rt_04_26_busy_…` | The doubt stays for all commands | It ends for the long press, which reports its end later. Two releases then. | Path A, KI-38 |
| `actor_overflow.rs`: `an_overflow_while_the_press_is_running`, `actor_gestures.rs`: `news_during_the_gesture_count_at_once` | Exactly one release | One more if the end was reported | KI-38 |
| `retry_second_review.rs`: `in_doubt_a_final_error_of_the_release_keeps_the_link` | The link closes when the end is reported | After one more release | KI-38 |
| `actor_looks.rs`: `a_stop_and_another_target_take_the_command_back_at_once`, `fix_review.rs` (3) | Input opens with the new target | First the user has to answer for the release that the old backend owes | ADR-0012 |
| `properties.rs`: P8, P10; `hardening_properties.rs`: H4; the worlds of `actor_properties.rs` and `heartbeat_properties.rs` | A doubt never ends | Never without a proof in the books of a judge. The case ends then, and enough cases must have none. P10 also repeats answers and forbids a second question. | S6 |
| `actor_properties.rs`: the long runs | A new process after every doubt | Only if the user cannot end it | S6 |
| Hashes in `scenarios.rs`, `actor_properties.rs`, `retry_properties.rs` | — | New | New fields in the state, a second release after a reported end, and the answers of the user. For `scenarios.rs`, the effects and their times are the same as before. |
| Many lines | — | `longest_us: None`, `isolation: NotGuaranteed` | New fields of two events of the actor |
| `actor_start_properties.rs`: `the_limits_hold_whatever_happens` | Five minutes from the end of the call to connect | From the refusal, if the first release was refused | An error of the test, see "Shrinking" above. The limit is the same. |
| `support/rig.rs`, `support/mod.rs` | Each turn looked through all ends that were ever submitted, and the state was copied more often than needed | A count for each gesture, and no needless copy | [Time of CI](#with-step-s6). The assertions are the same. |

**Under Master Task 007.6.1** (CR-55 and the reviews after it). No case, seed, limit or test was removed.

| Test | Before | Now | Reason |
|---|---|---|---|
| `actor_races.rs`: `rt_04_03_every_event_at_every_point_of_the_actor` | 7 kinds of places | 8 | The question about the limit is a place of its own, and it was the one with the defect |
| `scenarios.rs`: `a_recorded_trace_…` | Old hash | New hash | The text of the state shows two epochs for the confirmed target, and no longer `true`. With the old text for this field the hash is the old one. |
| `actor_properties.rs`: `an_hour_of_faults_replays_to_the_same_trace` | Old hash | New hash | The first look reads the clock once more for each command, and the test counts these reads as places. The old code with one unused read has the new hash too. |
| `recovery.rs`, one test about both parts | A closure that built its situation | A function for several tests | The new tests need the same situation |
| The books, the past and the world (`support/`) | Accepted more than ADR-0013 allows | Stricter | [Findings](phase-1b3-s6-design.md#what-the-reviews-of-the-correction-found) B1 to B5, G3, J2, K1, K2, L1 |

## Tests of the integration review

Master Task 007.6.2 added tests and changed no product code. They are counted apart from the 122 contracts.

| File | Tests | What they are |
|---|---|---|
| `contract_gaps.rs` | 10, PASS | Parts of a contract that no test, or no direct test, covered: RT-02-15, RT-03-02, RT-05-01, RT-05-05 (2), RT-05-07, RT-05-30, RT-05-34, RT-06-06 and RT-06-09 |
| `events.rs` | 1 new, 2 extended, PASS | The lists of old and foreign events were not complete (RT-06-08, RT-06-10). A new kind of event does not compile now until it has an entry. |
| `cleanup.rs`, `redaction.rs` | 2 extended, PASS | The release of an older session (RT-03-07), and the length of a text (RT-04-14). In `actor_grace.rs`, only an outdated comment and message changed. |
| `open_findings.rs` | 17, all of them failed. Since the corrections, 7 `PASS`, 1 states that it is not met (CR-67), 1 was removed (CR-58), and **8 FAIL today, as intended**. | One or two for each finding: CR-56 to CR-62, CR-64 to CR-67, KI-42 and KI-44. They assert the contract or, where two rules disagree, the recommendation of the [review](phase-1b3-integration-review.md#findings). |

The tests of open findings carry `#[ignore]`, so the three test runs list them as ignored and never as passed. A correction removes that line. To run them:

```sh
cargo test -p mirrorbridge-orchestrator --test open_findings --locked -- --ignored
```

No test, case, seed, limit or assertion was removed or made weaker. Each new test of a contract fails with the change to the product that it is for, see the [audit](testing-matrix-audit.md#changes-that-the-tests-let-through).

## Tests of the corrections after the review

Master Tasks 007.6.3 and 007.6.3.1. They are counted apart from the 122 contracts. The [record](phase-1b3-corrections.md) has the older tests that changed, the mutants and the reviews.

| File | Tests | What they are |
|---|---|---|
| `release_owner.rs` | 9, PASS | CR-57: whoever pressed something stays responsible for it, on every way on which input closes |
| `old_link.rs` | 14, PASS | CR-61: an old link is really closed, and a backend object that could not close it is never used again. CR-70: the next connection gets its number after that, and what the old link still says counts. |
| `lock_wait.rs` | 37, PASS | CR-58: a release that fails while the phone is locked waits for the unlock and costs nothing. A fault during the lock and a fault that lasts after it are kept apart. |
| `path_a_checks.rs` | 17, PASS | CR-56: the check that completes path A may fail twice in a row, and every other proof still may not |
| `release_retries.rs` | 29, PASS | KI-42, CR-63: at most two repetitions after a reported end, each after new evidence |
| `stale_picture.rs` | 21, PASS | CR-67, CR-70: no position is sent with a picture from before the report of a turn. Snapshot, gate, answer to the command and calls of the backend, in the reducer and the actor, after 300 ms to 60 s, for taps, drags and scrolls. The next picture opens the right end. |
| `mode_changes.rs` | 5, PASS | CR-67B: a backend that gets positions later, after a time with relative input only |
| `turn_evidence.rs` | 46, PASS | CR-67, RT-02-05: every order of the picture, the report and the reading. Until ADR-0035 they asked for input with one picture, and now they ask for none without the next one. |
| `turn_properties.rs` | 1, PASS | 100,000 random stories with turns, against the truth about the phone and its pictures |
| `turn_once_properties.rs` | 1, PASS | 25,000 random stories with a half turn that nobody reports, behind lost links, missing and old values, and windows that change. No snapshot comes from a picture that is older than the report. |
| `corrections_together.rs` | 7, PASS | Two or three corrections in one story |
| `retry_properties.rs` | 1 new, PASS | P21: a release that waits for the unlock keeps the budget of the retries |
| `open_findings.rs` | 8 run with all tests now | 7 findings that were corrected. Nothing but the `#[ignore]` changed in them. The body of the 8th, `cr_67_…`, is unchanged too, and it carries `#[should_panic(expected = …)]`: it passes as long as RT-02-05 is not met for a picture from before the report. |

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

### Mutation tests of P1B-3, step S3

Run on 2026-12-27 in copies outside the repository: 85 mutants chosen by hand. The copy without a mutation passed with the same settings, before the first and after the last round. Each mutant ran against the unit tests and the example tests, then the races, batches and sequences, and then, if it survived, `actor_properties.rs` with 6,000 cases for each property.

| Result | First run | At the end |
|---|---|---|
| Killed | 70 | 80 |
| Survived | 13 | 0 |
| Equivalent | 0 | 5 |
| Timeout, invalid, not executed | 0 | 0 |
| **Mutants** | **83** | **85** |

- They cover the order of a batch, the end of the running command, every grace time, dispatches in the middle of a batch, the session, epochs and sequence, `NotSent` and `Unknown`, ownership of the outgoing command, calls side by side, the inbox with its limits and merging, wakeups, the timer, the last look, every time limit, clearing up after half a connection, answers of the user, and the end of the last sender.
- Eight survivors showed gaps in the tests, and no defect in the code: the sequence of a completion, a wakeup between looking and registering, four looks instead of one, the last check of the deadline, calls that wait at a stop, the first event of a new receiver, the channel of an old connection, and an old snapshot that comes twice. Each has a test now, and each of these mutants is killed.
- Some mutants made a test use memory without limit, and the system ended two test processes. Those mutants count as killed because another test had failed by itself.

| Equivalent mutant | Why nothing can show it |
|---|---|
| The deadline of a command that has ended is still visited | The visit itself knows that the command ended, and does nothing. The mutant without that second check is killed. |
| A confirmation counts while the target changes | The change of the target removes it again |
| The change of the target does not remove a confirmation | None can be accepted meanwhile. Mutant 84 removes both guards and is killed. Mutant 85 covers finding I-1. |
| The end of a call without an answer is no reason to look for the next one | `gives_up()` also says so when no call runs |
| A read that was interrupted for a command is forgotten | Could not happen before the heartbeat. Since S4 it can, and [the mutant is killed](#mutation-tests-of-p1b-3-step-s4). |

### Mutation tests of the hardening

Run on 2026-12-28 in copies outside the repository, on the final code of the hardening (`aa9f055`). 135 mutants are new, and 81 of the 85 above ran again. The other four no longer apply: the lines with the grace time and with the last check before `execute` were replaced, and new mutants cover the lines that took their place. The copy without a mutation passed with the same settings.

Each mutant ran against the unit and example tests, then the races, batches and sequences, and then, if it survived, all properties, with 20,000 cases for the hardening and 6,000 for the actor. A mutant counts as killed only if a test failed. The run had a time limit, and a mutant that reached it would have its own row.

| Result | In the run | At the end |
|---|---|---|
| Killed | 208 | 210 |
| Survived | 1 | 0 |
| Equivalent | 6 | 6 |
| Timeout | 0 | 0 |
| Invalid | 1 | 0 |
| Not executed | 0 | 0 |
| **Mutants** | **216** | **216** |

- They cover the checks right before `execute` and their limits, every error of a command and its delivery, every grace time, the deferrals, the turns of one poll, one cleanup, the order of the causes, and every rule about a lock, an unlock and their times.
- **Survived:** "look first, register the waker later". The older test for it could notice the mutant only at its first event, so it depended on luck: it failed in 1 of 8 runs. A new test uses up the waker in each of 20,000 rounds, and failed in 8 of 8. The product code was right and did not change.
- **Invalid:** one older mutant no longer compiled, because its patch did not know a new caller. It was corrected and is killed.
- Earlier runs on earlier versions had survivors too. Two showed gaps in the tests: the place of a locked answer in the order of a batch, and the time of the latest unlock. A comparison of both versions with random batches found that the first of them could open input on a locked phone. Both have tests now. Two others were redundant lines, which are gone.
- In the first runs, the tool did not apply some mutants that need more than one replacement, so they looked like survivors. That was a defect of the tool and it was corrected. Every number above comes from the last run.

| Equivalent mutant | Why nothing can show it |
|---|---|
| A command of an old connection starts, with only one of its guards removed | `State::may_start()` checks the same. The mutant without both guards is killed. |
| The five of the section above | As before |

### Mutation tests of P1B-3, step S4

Run on 2026-12-28 in copies outside the repository, on the final code of the step (`fdb9d76`). 68 mutants are new. The other 216 are those of the hardening. Where S4 had moved or replaced a line, the mutant was carried over to the line that has the rule now. The copy without a mutation passed with the same settings.

Each mutant ran against the unit and example tests, then the races, batches and sequences, and then, if it survived, all properties, with 20,000 cases for the heartbeat and the hardening and 6,000 for the others.

| Result | In the run | At the end |
|---|---|---|
| Killed | 274 | 277 |
| Survived | 10 | 0 |
| Equivalent | | 7 |
| Timeout, invalid, not executed | 0 | 0 |
| **Mutants** | **284** | **284** |

- The new ones cover the interval, the patience, the count and what resets it, the order of a check and a command, a release, the barrier and the end of a key, second gestures, both parts of a check, metrics that fail and return, revisions, evidence of a lock and an unlock, replaced checks, proofs, and answers of old connections.
- **Three survivors showed gaps in the tests, and no defect in the code.** The new tests kill all three:
  - A refused read of the barrier used the time of its answer and not the time of its call, so an unlock in between was taken for an older one. `an_unlock_during_a_read_of_the_barrier_may_be_the_newer_news` covers it.
  - An `Absolute` backend without metrics stayed `Ready`. Input was closed all the same. `metrics_that_fail_are_no_failed_check` now looks at the state too.
  - The user could not retry in the first second after a failed release. The test for it waited so long that a heartbeat had already changed the situation. `a_failed_release_in_doubt_leaves_a_way_out` now also tries early.
- **"A read that was interrupted for a command is forgotten" is killed now.** It was equivalent in S3, because nothing could interrupt a read. `rt_05_31_metrics_that_hang_leave_room_for_relative_input` failed first, and `a_check_that_a_command_interrupted_begins_again` covers the rule itself.

| Equivalent mutant | Why nothing can show it |
|---|---|
| A connection without authorization is checked | New in S4: the place that starts a check asks for the authorization again. Without both guards, three tests fail. |
| A late lock asks for a check without authorization | The same. Without both guards, `a_late_lock_does_not_hide_a_lost_authorization` fails. |
| A command of an old connection starts, with only one of its guards removed | As before |
| The deadline of a command that has ended is still visited, both mutants of a confirmation, and the end of a call without an answer | As [in S3](#mutation-tests-of-p1b-3-step-s3) |

### Mutation tests of the hardening of S4

Run on 2026-12-28 in copies outside the repository. Each mutant ran against the unit and example tests, then the races, batches and sequences, and then, if it survived, all properties, with 20,000 cases for S1 to S4, the heartbeat and the hardening, and 6,000 for the others. The code without a mutation passed with the same settings.

| Group | Mutants | Killed | Equivalent |
|---|---|---|---|
| New, for ADR-0019 to ADR-0021 and the findings of the reviews | 51 | 48 | 3 |
| The 68 of S4, carried over to the lines that have the rules now | 68 | 68 | 0 |
| Older ones in a function that this task changed (29), and all that need more than one replacement (23) | 52 | 51 | 1 |

- **Eleven mutants survived at first and showed gaps in the tests, and no defect in the code.** The new tests kill all of them: an error of the link after a disconnect, other abilities in a proof of an unlock, three about what may pass a command that waits for the picture, two about late metrics while a barrier runs or for a relative backend, two about a turn that only one answer of the barrier shows, and two about the press of another gesture while a check is overdue. The last two are mutants of S4: the new order in front of an overdue check hid them from the older test.
- The tests were added while the mutants ran. A mutant that was killed before that did not run again. The product code changed once in between: a filter in `Geometry::hear` was redundant, as two of the equivalent mutants had shown, and it is gone. The seven mutants of that place ran again.
- **The other 164 older mutants did not run again.** Their rules, their lines and the functions around them are the same as in the run of S4, and no test was removed or made weaker. The [result of S4](#mutation-tests-of-p1b-3-step-s4) stays valid for them.

| Equivalent mutant | Why nothing can show it |
|---|---|
| An error of the link is news during a teardown | `late_news` asks again whether the session still runs. Only the counter of ignored events differs. |
| Two about values that the barrier has already heard | What it has heard is also what it knows, so the first comparison finds every difference. The line is gone. |
| A connection without authorization is checked | As [in S4](#mutation-tests-of-p1b-3-step-s4) |

### Mutation tests of step S5

Run on 2026-12-29 in copies outside the repository. 227 mutants are new, and 183 are those of the earlier steps, carried over to the lines that have the rules now. The copy without a mutation passed with the same settings.

Each new mutant ran against the suites of S5, then `retry_properties` with 4,000 cases, then all other example suites, and then, if it survived, `actor_three_failures` and the properties of the actor, the heartbeat, the hardening and the reviews, with 6,000 to 10,000 cases. It did not run against the four oldest property suites with their 100,000 cases and against one test of two minutes. An older mutant first met the suites that had killed it before.

| Group | Mutants | Killed at first | Killed by a new test | Equivalent |
|---|---|---|---|---|
| The 40 that Master Task 007.5 lists (L01 to L40), in 68 variants | 68 | 67 | 1 | 0 |
| From the first review | 37 | 34 | 1 | 2 |
| From the second review | 71 | 59 | 6 | 6 |
| From the third review | 46 | 34 | 2 | 10 |
| Others | 5 | 2 | 0 | 3 |
| **New** | **227** | **196** | **10** | **21** |
| Of the earlier steps | 183 | 177 | 3 | 3 |

All of them ran, and none is invalid or without a result. Two older ones did not compile at first and ran again after a correction. One older mutant hit the time limit of its suite, with three others running beside it. It is not counted as killed by that: alone and with 4,000 cases it survived, and it is one of the three that needed a new test.

**Thirteen survivors showed gaps in the tests, and no defect in the code.** A test was added for each, and it fails with the mutant. For nine of them, a reviewer had read the code and seen no effect. So reading alone is weak evidence for "equivalent", and each reason below was checked against the code again.

| Survivor | Test that covers it now |
|---|---|
| A reconnect that is planned and withdrawn is charged (L17) | `a_recovered_picture_cancels_the_reconnect`, a new assertion |
| The limit of a late hint counts from the unlock and not from the refusal | `the_limit_of_a_late_hint_counts_from_the_refusal` |
| A refusal on a link that failed before costs nothing | `a_refusal_on_a_link_that_failed_before_is_charged` |
| A second answer of a check brings its hint again | `a_second_answer_of_a_check_brings_no_hint` |
| The final error of a lost release undoes the new choice of the user | `the_choice_of_the_user_survives_the_final_error_of_a_lost_release` |
| The same error counts while the session stops | `a_stopping_session_ignores_the_final_error_of_a_lost_release` |
| The end of the old link hides the choice of the user | `the_end_of_the_old_link_does_not_hide_the_choice` |
| In doubt, an old check leaves `Failed` after a final error of the release | `in_doubt_an_old_check_does_not_undo_a_final_error_of_the_release` |
| A planned reconnect keeps the healthy span of the stream | `a_planned_reconnect_breaks_the_span_of_the_stream` |
| A failed release in doubt keeps a span that is complete | `a_release_that_fails_during_a_lock_breaks_the_complete_span` |
| Older: bad news of a check count only after the user action of the same batch | `bad_news_count_before_a_retry_of_the_same_batch` |
| Older: a confirmation counts while the connection changes. It was equivalent before S5, when a retry connected at once. | `a_confirmation_of_the_old_connection_ends_with_a_retry` |
| Older: the barrier reads the phone although only the user can go on. Only a recorded trace had noticed it. | `in_doubt_a_kept_link_is_not_asked_for_its_metrics` |

| Equivalent mutant | Why nothing can show it |
|---|---|
| `begin` keeps the pace, or the cooldown (3) | An automatic start comes after both, and an action of the user has cleared both before |
| `cancel` keeps the span | Only the user goes on after it, with a new budget, or the session ends |
| A new sender keeps the span of the stream | Every way to a new sender begins with a start, which ended the span |
| The time of a stall stays over a reconnect | The next `Live` clears it, and no span exists before that |
| A close removes the rest of the first delay | Nothing is left of it when the request is made ([ADR-0014](adr/0014-first-reconnect-after-a-close.md)). The unit test of the rule kills the same change in `Retry`. |
| The reason is not set again when an attempt in doubt starts | It was set when the doubt began |
| `UserStop` keeps the limit for the first picture (2) | Nothing looks at it while the session stops |
| The end of a counter keeps the plan | The state that needs the user cancels it too |
| A plan is made although the user leaves | Each caller has asked before |
| A click keeps a running proof, or asks for a check, or only `RetryControl` ends the check (3) | A click is refused while a proof runs, the waiting start goes before a check, and without authorization no check runs |
| The time of an unlock from the future is not limited to now | The refused call began in the past, so the comparison is the same |
| The pace compares with the newest known unlock | It is the maximum, and a newer one would have ended the pace before |
| The pace of a later refusal replaces no older one | No plan exists while the link still works |
| Three about a final error of a release in doubt: on a dying link, in the first release of an attempt, while the session stops | The link ends in the same transition in any case. While the session stops, the snapshot, the effects and the counters are the same. |
| Older: a dying link waits for an unlock | New in S5: a refusal on such a link never leads to a wait. Without both guards, `a_dead_connection_waits_for_no_unlock` fails. |
| Older: a connection without authorization is checked, and a teardown takes late errors | As [in S4](#mutation-tests-of-p1b-3-step-s4) and [in its hardening](#mutation-tests-of-the-hardening-of-s4) |

### Mutation tests of the correction (CR-52)

Run on 2026-12-30 in copies outside the repository, with the stages of step S5: first the unit tests, `actor_starts` and `retry_calls`, then `actor_start_properties` and `retry_properties` with 4,000 cases, then the other suites and properties, and for a survivor every test file of the crate. The copy without a mutation passed with the same settings. 50 of them first ran on the first version of the correction, and all of them ran on the last one.

| Group | Mutants | Killed at first | Killed by a new test | Equivalent |
|---|---|---|---|---|
| Accounting too early, among them the state of KI-39 before | 8 | 8 | 0 | 0 |
| Accounting too late | 6 | 6 | 0 | 0 |
| Impossible times | 4 | 3 | 1 | 0 |
| Charged or entered twice, or not at all | 11 | 11 | 0 | 0 |
| Old, repeated and unexpected answers | 5 | 3 | 2 | 0 |
| The closing link | 8 | 7 | 1 | 0 |
| An end that nobody reports, or that is reported twice | 5 | 5 | 0 | 0 |
| The start of a receiver | 10 | 9 | 1 | 0 |
| A stop | 4 | 2 | 2 | 0 |
| The actor closes | 9 | 8 | 0 | 1 |
| **New** | **70** | **62** | **7** | **1** |
| Of step S5 and before, if they touch a line or a function that the correction changed | 93 | 89 | 1 | 3 |

- They include the five that Master Task 007.5.1 names: accounting before the call (E1 to E8), an old answer (O1 to O5), an end that nobody reports (N1 to N5), a second charge (D4 to D6), and the pace from the schedule (E5).
- **Seven survived at first and showed gaps in the tests, and no defect in the code:**

| Survivor | Test that covers it now |
|---|---|
| A connection that works and claims a time in the future | `cr_52_an_impossible_time_of_a_connection_that_works` |
| An end counts although nothing closes | `ki_39_an_end_that_nobody_asked_for_changes_nothing` |
| An answer of `connect()` counts after the stop | `ki_39_an_answer_after_the_stop_changes_nothing` |
| A stop closes a link that closes already | `ki_39_a_stop_waits_for_the_link_that_closes_already` |
| The end of a stopped connection only closes the link, so a late release still counts | `cr_52_a_release_says_nothing_after_the_end_of_its_link` |
| Every end is one of a connection that worked, so the window announces a reconnect during a stop | `cr_52_a_stop_during_a_lock_announces_no_reconnect` |
| The report of a receiver is read after everything else of its batch, so it can come after the end of its session and count as stale | `cr_52_the_report_beside_other_events_shows_nothing` |

- For the last two, reading the code had shown no effect. Copies that ran both ways side by side in the random tests found the differences within seconds.
- **Of the older ones,** one survived at first: a `Disconnect` that no backend can take stays in its place. The correction had changed its unit test, `a_call_without_a_backend_ends`, and the new form no longer noticed a second answer. It does now. The three equivalent ones are in the table of step S5: `cancel` keeps the span, and `begin` keeps the pace, or the cooldown.
- **Equivalent among the new ones:** the actor asks for the `Disconnect` after a timeout as well, as it did before. The state asks for the same one in the same turn, and the actor has one place for it. So one call goes out.
- One more was equivalent in the first version: an attempt that is not automatic enters the window. The line that made it so is gone, and the mutant is killed now.

### Mutation tests of the end of the five minutes (CR-54)

Run on 2026-12-30 in copies outside the repository, with the stages of the correction before. The copy without a mutation passed with the same settings. After the last mutants, only a unit test of the inbox was added.

| Group | Mutants | Killed at first | Killed by a new test | Equivalent |
|---|---|---|---|---|
| Named by Master Task 007.5.2: `>=` becomes `>` (everywhere, or only at the call), no look before the call, the time of the decision instead of the one of the call, a start without a call still counts | 5 | 5 | 0 | 0 |
| Where the look is, and what it asks | 8 | 8 | 0 | 0 |
| What the actor does with a call that is not made | 6 | 4 | 1 | 1 |
| What the state takes back | 9 | 9 | 0 | 0 |
| What follows, and who may report it | 9 | 8 | 1 | 0 |
| **New** | **37** | **34** | **2** | **1** |
| Of the correction of CR-52, all of them again | 74 | 73 | 0 | 1 |
| Of step S5 and before, if they touch a function or a rule that this correction changed | 25 | 25 | 0 | 0 |

- **Two survived at first,** and showed gaps in the tests and no defect in the code. The actor reports the missing call twice: the state ignores the second report, so only a counter shows it, and `cr_54_no_call_begins_at_the_end_of_the_five_minutes` compares the counters now. The inbox takes the report from anybody: `only_the_actor_creates_some_events` had never tried an answer of the backend, and does now.
- **One was killed only by a recorded trace:** the actor reads the clock again to begin the call. A second look that finds the end would then not prevent the call. `cr_54_no_look_at_the_clock_comes_between_the_last_one_and_the_call` kills it directly.
- **Equivalent among the new ones:** after a call that was not made, the actor believes that a link may be open. That matters only for a later `Disconnect`. Until the next `connect()` the state asks for none, and that call sets the same flag. A copy that kept both values and compared them at each `Disconnect` found no difference in the tests with the actor and in the random runs.
- **Equivalent among the older ones:** the one of the section before.
- Two mutants did not compile at first. They were corrected and then killed.

### Mutation tests of step S6

Run on 2026-12-30 and 2026-12-31 in copies outside the repository. The first stage has the tests of S6 and the cleanup. A mutant that lives on meets every test of the crate. The copy without a mutation passed with the same settings.

| Group | Mutants | Killed at first | Killed by a new test | Equivalent |
|---|---|---|---|---|
| Wrong origin of a release | 5 | 5 | 0 | 0 |
| A doubt or a pending release ends too early | 8 | 8 | 0 | 0 |
| The second release is missing, or is a wrong one | 5 | 5 | 0 | 0 |
| The answer of an older attempt counts | 2 | 2 | 0 | 0 |
| One microsecond around each time | 7 | 7 | 0 | 0 |
| A question or an answer that is over | 5 | 4 | 1 | 0 |
| One statement is missing | 5 | 5 | 0 | 0 |
| No limit is zero, or an overflow is a time | 8 | 6 | 2 | 0 |
| Isolation that nobody has proved | 6 | 5 | 0 | 1 |
| Path B costs nothing, or twice | 7 | 3 | 3 | 1 |
| Input opens for a wrong reason | 4 | 3 | 1 | 0 |
| The fixes from the four reviews | 36 | 23 | 5 | 8 |
| Other lines of the three paths and the public status | 36 | 29 | 6 | 1 |
| **All** | **134** | **105** | **18** | **11** |

**The 18 gaps.** None hid a defect in the code. The tests did not ask for: the end of a question after its answer, a limit that is too large for the clock, the limit of a command that never got an answer, a rebuild without an attempt that is left, its one place in the window and its one charge, the target after the end of a doubt, the public status on a link that ends or has no events and while a session stops (3), the newest of two answers in the inbox, a new question right after missing metrics, an answer that outlives a lock or the picture, a question in the middle of a turn, a question while a check is owed, the number of a choice before the first connection, and the report when a session ends with the release of an older one.

**The 11 equivalent ones.** Reading the code was wrong once in each direction, so it is no evidence. Each reason below stood as an assertion in a copy of the code, which ran through every test of the crate (random runs with 3,000 cases) and through both recovery properties with 30,000 cases and another seed. No assertion failed. The same method showed that "an empty answer stays" is not equivalent. It is one of the 18.

| Equivalent mutant | Why nothing can show it |
|---|---|
| The isolation of the last connection stays | It is read only while a connection stands, and `Connected` has replaced it then |
| The rebuild is charged twice | `charge()` counts only an attempt that is under way, and none is at that moment. Three new mutants change the numbers themselves and are killed. |
| An early end from another session begins path A | While a connection stands and the session runs, the end of a command belongs to that connection. Older reports do not get so far. |
| A release that this turn asks for does not count | Without an unknown result in the same turn, that release needs an open gate, and input is closed in doubt |
| Only a good report stops the call | A report beside losses is no good one. The losses close input in the same turn, and the last look refuses the call for that reason. |
| The proof counts in a session that ends, or on a connection without checks (2) | The end of the same turn removes it again, and no check begins there |
| The confirmed release stays after its answer is used, and path A forgets it (2) | A proof of the backend and an answer about a release never exist together: the doubt and the release have the same origin, and nobody is asked about a release that its own backend can make |
| Path A counts a release from before | A check begins only after the newest release, and a failed release removes everything |
| The question stays open beside path A | The end of the same turn takes it back, because the state does not want it any more |

**Run again after the new tests were written:** the 18 are killed. The copy without a mutation and the equivalent mutants also meet every test of the crate as it is at the end. The [pull request](https://github.com/cnfzon/mirrorbridge/pull/14) has the result, because that run is longer than CI.

### Mutation tests of the correction (CR-55)

Run on 2026-12-31 for Master Task 007.6.1 with the same runner, in copies outside the repository. 82 mutants are new. 59 mutants of step S6 ran again, because their lines or their tests have changed. The copy without a mutation passed with the same settings.

| Group | Mutants | Killed at first | Killed by a new test | Equivalent |
|---|---|---|---|---|
| CR-55: when the backend is asked, what counts as the answer, and what the last look sees | 27 | 25 | 0 | 2 |
| Condition 5: for which connection and picture the target is confirmed | 21 | 16 | 2 | 3 |
| A confirmed release ends without its check, or with an older one | 6 | 5 | 0 | 1 |
| A bad check uses the answer up, and only the right one | 23 | 19 | 4 | 0 |
| A reported end outlives a failed release only on its connection and for its command | 5 | 5 | 0 | 0 |
| Mutants of step S6, again | 59 | 52 | 1 | 6 |
| **All** | **141** | **122** | **7** | **12** |

The first mutant is the defect of the external review itself: the question after the last look.

**The seven gaps.** None hid a defect in the code. The tests did not ask:

- whether the choice of another target ends the confirmation at once,
- which obstacle the state names for its own release,
- whether abilities from before a change use the answer up,
- whether a replaced check without an answer counts as stale,
- whether a check from before a running release uses the answer up,
- whether the counter shows a replaced check,
- whether an answer ends with the picture if no new receiver starts. A test of step S6 had covered this. Since the correction, the number of the new receiver alone ends the answer there, so that test no longer noticed.

**The six new equivalent ones.** Each reason stood as an assertion in a copy of the code, and the tests ran through it. The other six are in the table of step S6, and their reasons went through the same run.

| Equivalent mutant | Why nothing can show it |
|---|---|
| The last answer about the limit counts, whatever is called | A command starts only after a question about itself |
| Any call takes the answer about the limit away | No other call begins while a command waits whose limit is known |
| The check after the answer needs any confirmation, or none (2) | Whatever ends the confirmation of the target also ends the answer for another reason |
| The replaced target keeps the confirmation | The choice has ended it already, and nobody can confirm while the old target leaves |
| A check from before the release is enough for the release | A release takes the running check away, and none begins before the release has ended |

**Run again at the end.** The last of the seven gaps came from a mutant whose own lines had not changed, only the behavior around its test. So the other 73 mutants of step S6 run again too. The equivalent ones and the copy without a mutation also meet every test of the crate, as in step S6. The [pull request](https://github.com/cnfzon/mirrorbridge/pull/14) has both results, because these runs are longer than CI.

## Structure of CI

Linux changed on 2026-12-29 (Master Task 007.4.2), and Windows on 2026-12-31 (Master Task 007.6.2, A5), both after a decision of the maintainer. No command, test, case, seed or check was removed.

| Job | Commands | Limit |
|---|---|---|
| `Format and Clippy` | Format, dependency rules, isolation script, both Clippy runs, release build | 15 min |
| `Linux tests (default)`, `(no default features)`, `(test-fixtures)` | One of the three test runs each. A failure of one does not stop the others. | 50 min |
| `Portable core (Linux)` | Nothing of its own. It passes only if the four Linux jobs above report `success`. | 5 min |
| `Windows checks` | Clippy, release build, isolation script, smoke test of the probe script | 15 min |
| `Windows tests (default)`, `(no default features)`, `(test-fixtures)` | One of the three test runs each, as on Linux | 80 min |
| `Windows` | Nothing of its own. It passes only if the four Windows jobs above report `success`. | 5 min |

- **A result that is missing is a failure.** Both summaries run with `if: always()` and compare each result with `success`. All 25 combinations of `success`, `failure`, `cancelled`, `skipped` and an empty value were given to the script of each: only two times `success` passes. A job that reaches its limit counts as `failure` or `cancelled`.
- **The names `Portable core (Linux)` and `Windows` stayed,** so a rule that requires them later covers everything. Today `main` has no protection and no ruleset (asked on 2026-12-29 and 2026-12-31), so **no check is required by GitHub.** Someone can merge a red pull request.
- **No new action.** `actions/checkout` stays pinned by its hash, `contents: read` is the only permission, and the summaries have none.
- `actionlint` finds nothing.
- **Each system has its own summary.** If checks are required one day, both `Portable core (Linux)` and `Windows` are needed. The summary of Windows runs on Linux, because it only compares two words.
- Each push to `main` has its own group, so a later push cannot replace a run that waits. For a pull request, a new push ends the old run.

### Before and after

Measured from the interface and the logs of GitHub. Minutes, Linux and Windows. The code grew between the rows, so they do not show the speed of the runners alone.

| Run of | Linux, one job | Windows | All runners |
|---|---|---|---|
| `8a54f8a` | 28.6 | 49.6 | 79 |
| `aa9f055` | 28.4 | 57.3 | 86 |
| `53394a6` | 27.3 | 58.2 | 86 |
| `c28b475` | 48.1 | 54.1 | 103 |
| `74d9d5b` | 41.2 | 60.7 | 102 |
| `55081a6` | 63.7 | 55.5 | 120 |
| `d09fc60` | 67.0 of 70 | 63.7 | 131 |

After the split, [run 52459023755](https://github.com/cnfzon/mirrorbridge/actions/runs/52459023755) of `300a6a0`, with the product code of `d09fc60`. One run, so it shows no usual value.

| Job | Minutes | Compiling | Tests |
|---|---|---|---|
| `Format and Clippy` | 0.5 | | |
| `Linux tests (default)` | 22.7 | 2.7 | 19.8 |
| `Linux tests (no default features)` | 24.6 | 2.6 | 21.7 |
| `Linux tests (test-fixtures)` | 14.3 | 1.8 | 12.3 |
| **All of Linux, from the start to the summary** | **24.8** | | |
| All Linux runners together | 62.2 | 7.1 | 53.8 |

**The three test jobs run the same programs, and one runner needed 1.7 times as long as another.** So the differences between the rows above come mostly from the runners.

Where the time goes, run of `d09fc60`:

| | Linux | Windows |
|---|---|---|
| Compiling before the first test run | 2.7 min | 4.0 min |
| Compiling before the second and third | 0.02 s | 0.1 s |
| Tests of the three runs | 21.6, 21.2, 21.2 min | 19.6, 19.2, 19.5 min |
| Of these, files with properties | 82% | 81% |
| Longest programs of one run | `actor_properties` 252 s, `queue_properties` 172 s, `heartbeat_properties` 154 s, `actor_overflow` 151 s | 248 s, 151 s, 157 s, 127 s |

| | Before | After | |
|---|---|---|---|
| Critical path | Linux or Windows, 50 to 67 min | Windows, 45 to 76 min | Measured |
| Margin of the slowest Linux job | 4% of the limit | 51% of the limit | Measured, one run |
| Compiling on Linux | 2.7 min | 7.1 min, three times | Measured, one run |
| Jobs at the same time | 3 | 5 | Measured |
| Waiting for a runner | 2 to 17 s | 2 to 7 s | Measured |
| Price | 0 | 0 | The repository is public, and [standard runners are free there](https://docs.github.com/en/billing/concepts/product-billing/github-actions) |
| Price if it were private | 0.40 + 0.64 + 0.01 = 1.05 USD for `d09fc60` | About 0.03 USD more for each run | Estimated with the [rates](https://docs.github.com/en/billing/reference/actions-runner-pricing) of 0.006 (Linux) and 0.010 USD (Windows) for each minute, each job rounded up |

**Limit of 50 minutes.** The slowest test job on Linux so far took 24.6 minutes. Twice that is 49. The first run met the target of 35 minutes for all of Linux with 24.8. The target is no limit.

**Windows is the slowest path now.** 63.7 of 110 minutes at that time.

### With step S5

Minutes of each job. The three commits after the split have the same workflow, and only the last one has the code of S5.

| Run of | Default | No default features | `test-fixtures` | Windows |
|---|---|---|---|---|
| `d787741` | 16.1 | 13.8 | 24.1 | 76.3 |
| `1e63cce` (`main`) | 22.8 | 24.0 | 19.0 | 44.9 |
| `58a456e` (S5) | 24.8 | 18.4 | 31.8 | 72.4 |

- **The files of S5 need 2.1 to 4.4 minutes of each test run**, about 14%. `retry_properties` alone needs 92 to 140 s and more on a slow runner. The tests grew from 1,031 to 1,199.
- **The runner matters more than the code:** the same programs took between 16.0 and 28.2 minutes in the three Linux jobs of `58a456e`.
- **Margin:** the slowest Linux job used 64% of its 50 minutes, and Windows at most 69% of its 110. No limit was changed.
- **One test uses one core for more than two minutes:** `an_overflow_without_an_end_stays_bounded` in `actor_overflow`, 117 to 135 s, older than S5. `cargo test` starts one program after the other, so three cores wait for it.

### With step S6

The first run of the step that reached the tests, [run 52856504688](https://github.com/cnfzon/mirrorbridge/actions/runs/52856504688) of `fca172b`. Same workflow, same limits. Two runs before it, of `09115eb` and `551f071`, had failed in "Format and Clippy": a program of the isolation script that must not compile failed for a wrong reason, because it used an old name. `fca172b` corrected the script.

| Run of | Default | No default features | `test-fixtures` | Windows |
|---|---|---|---|---|
| `fca172b` | 25.0 | 22.5 | 34.5 | **Stopped at 110, `BLOCKED`** |
| `67d9c5c`, with the three changes below | 18.3 | 24.5 | 24.6 | 62.1 |
| `885d87e`, the correction (CR-55) | 29.2 | 25.2 | 33.5 | 109.9 |

- **Windows did not finish.** Two of the three test runs passed in 45.1 and 37.3 minutes, and the third was still running at the limit. No test failed. The runner needed 1.4 to 1.6 times as long for the older programs as the slowest one of S5. The new files of S6 took about 2 minutes of each run, and the older files about 7% longer than before.
- **The limit stays, and so does the single Windows job.** The maintainer keeps both. So the tests became faster, with the same cases, seeds and assertions:

| Change | Effect, measured on one cloud VM with Linux |
|---|---|
| The world of the actor counts the open ends of each gesture. Before, it looked through all ends that were ever submitted, after each transition. | `actor_overflow` 3.7 s, before 120 to 136 s |
| No copy of the state where the old one can be moved | `actor_recovery_properties` with the next row 27 s, before 45 s |
| `[profile.test]` with `opt-level = 3` and `codegen-units = 1`, before 2 and the default. Overflow checks and debug assertions stay on, and the release profile is the same. | `actor_properties` 200 s, before 245 s. `properties` 95 s, before 114 s. Compiling takes longer. |

- All 1,429 tests passed after the first two changes, with the same hashes of the traces. The two longest property files passed after the third. CI and the fresh clone run everything with all three.
- **`885d87e` passed on Windows seven seconds before the limit.** The runner was slow: the test files that had not changed since `67d9c5c` took 1.76 times as long as in the run before. The new random runs of the correction (H11 and R7) account for about 100 s of 101 minutes of tests. So a run on a slow runner can still end as `BLOCKED`. The table below has the ways out that the maintainer can choose.
- The remark about `an_overflow_without_an_end_stays_bounded` in the section on S5 is history now.

### With the Windows split

Done on 2026-12-31 for Master Task 007.6.2, with the permission of the maintainer (A5). The limit was not the problem: a slow runner needed almost all of it. So the three test runs of Windows got a job each, as on Linux.

**Why.** Minutes of the one Windows job, limit 110. "First run" has the compiling in it.

| Run of | Tests | Windows | First, second, third test run | Compiling | Left of 110 |
|---|---|---|---|---|---|
| `1e63cce` (`main`) | 1,031 | 44.9 | 16.5, 13.6, 13.8 | 3.0 | 59% |
| `7eb4061` | 1,214 | 70.5 | 26.2, 21.4, 21.7 | 4.6 | 36% |
| `e4c729b` | 1,267 | 84.0 | 31.0, 26.0, 25.6 | 5.5 | 24% |
| `a93eec6` | 1,286 | 80.6 | 29.4, 25.1, 24.6 | 4.8 | 27% |
| `cd7a3fa` (`main`) | 1,286 | 58.3 | 21.5, 17.7, 17.9 | 3.6 | 47% |
| `fca172b` | 1,420 | **Stopped at 110, `BLOCKED`** | 45.1, 37.3, more than 26.8 | 7.8 | 0% |
| `67d9c5c` | 1,429 | 62.1 | 22.6, 18.9, 19.2 | 3.9 | 44% |
| `885d87e` | 1,453 | 109.9 | 40.3, 34.2, 33.5 | 6.4 | 0.1% |
| `590e98b` | 1,459 | 107.1 | 38.6, 33.4, 33.3 | 6.0 | 3% |

- **91 to 93% of the time are tests, and 6 to 7% compiling.** Clippy, the release build, the isolation script and the probe script need less than 1.5 minutes together.
- **The same programs took 1.8 times as long on a slow runner** (`67d9c5c` against `885d87e`). Nobody can choose the runner.
- **Six files need two thirds of a test run:** `actor_properties` (190 to 361 s), `retry_properties` (134 to 256 s), `heartbeat_properties` (118 to 230 s), `queue_properties` (121 to 212 s), `hardening_properties` (93 to 185 s) and `properties` (97 to 172 s).

**Before and after, with the same product code and the same 1,459 tests.** Before: [run 52961438018](https://github.com/cnfzon/mirrorbridge/actions/runs/52961438018) of `590e98b`. After: [run 53053898041](https://github.com/cnfzon/mirrorbridge/actions/runs/53053898041) of `c28f7d4`, which changes only the workflow.

| | One job | Four jobs and a summary | |
|---|---|---|---|
| From the start to the last result | 107.1 min | 34.7 min | Measured |
| All runners together | 188.4 min | 160.8 min | Measured. The runners of the second run were faster, so this is no saving. |
| Windows runners together | 107.1 min | 96.2 min | Measured, the same remark |
| The same work on equal runners | 1 | About 1.1 | Estimated: compiling twice more, 10 min, and two more set-ups |
| Longest job on Windows | 107.1 min | 34.3 min | Measured |
| Limit of it | 110 min | 80 min | |
| Left of the limit | 0 to 3% on slow runners, 44 to 59% on fast ones | 57% | Measured |
| Left on a runner like the slowest one seen (45.1 min and the set-up) | None | About 42% | Estimated |
| Compiling on Windows | 3.9 to 7.8 min | 15.4 min, three times | Measured |
| Jobs at the same time | 5 | 8, then the summaries | Measured |
| Price | 0 | 0 | Public repository |
| Price if it were private, at 0.010 USD a minute | 1.08 USD for `590e98b` | About 0.1 USD more for each run, for compiling twice more | Estimated |

The jobs of that run:

| Job | Minutes | Compiling | Tests |
|---|---|---|---|
| `Windows checks` | 1.8 | | |
| `Windows tests (default)` | 30.1 | 5.0 | 24.6 |
| `Windows tests (no default features)` | 34.3 | 5.5 | 28.0 |
| `Windows tests (test-fixtures)` | 29.9 | 5.0 | 24.5 |
| `Windows` | 0.1 | | |

- **Nothing was left out:** each of the six test jobs reports 93 programs, 1,459 passed and 0 failed.
- **80 minutes** are 1.7 times the slowest single test run that was ever seen, with its compiling. A job that reaches them is `cancelled`, and the summary fails.
- One run shows no usual value. The [run of `main`](https://github.com/cnfzon/mirrorbridge/actions/runs/53124747470) at `36eee6d`, with 1,470 tests, needed 41.5 min, and its longest Windows job 41.4 min of 80. The last run with the single job, [on `main`](https://github.com/cnfzon/mirrorbridge/actions/runs/53053498637) at `5429b51`, had needed 109.7 min of 110.

### Next steps, not done

| Proposal | Effect | Price | Kind |
|---|---|---|---|
| Start the test programs side by side and not one after the other | The programs that use one core no longer hold the others up. Perhaps a third less for each test run. | A tool or a script of our own, and output that is harder to read. No test changes. | Assumption |
| Long properties in parts, for example `actor_properties` and `queue_properties` in jobs of their own | A few minutes less for each job | More jobs and names. The cases and seeds must stay the same. | Estimated |
| The second and third run become tests of the libraries without the fixtures | A third of the time, and a proof that is missing today | The specification asks for the three runs, so the maintainer decides | Assumption |
| A build cache | At most 2.7 min on Linux and 4 on Windows for each job | One more action to trust. Hits and misses `UNVERIFIED`. | Estimated |

None of them is needed now. The third row stays the most useful one if the tests grow by half again.

### What the three configurations prove

Asked again and independently for CR-47, because `--no-default-features` sounds like a product build.

| Question | Answer | Evidence |
|---|---|---|
| Do the three test runs use different programs? | **No.** The 72 programs are the same files | Second and third build: 0 s, every artifact fresh, equal paths |
| Do they run different tests? | No. The same tests in each: 1,031 then, 1,199 with S5 | Logs of `d09fc60` and `58a456e`, Linux and Windows |
| Why? | `control` and `orchestrator` list themselves as development dependencies with `test-fixtures`. Cargo unites the features of one build. | `cargo metadata`, unit graph |
| Is the feature in a product? | **No** | `cargo tree -e normal,build` has neither `test-fixtures` nor `proptest`. The isolation script checks it. |
| Which tests run as a product would? | Those of `contracts` and `coord`, which have no features | Build output |
| What checks the product configuration of `control` and `orchestrator`? | Clippy for the libraries, the release build, and the isolation script | Workflow |
| Does something run there? | **Since this change, yes.** The script drives a connection to `Ready`, through a lost link and to a stop, with a backend of its own, and compares the calls with and without the feature. | A mutant with another heartbeat only without the feature is caught, and the old script did not catch it. |
| Can code hide that exists only without the feature, or only in a release build? | **Not in the usual forms.** The script refuses `not(…)` in a `cfg`, `cfg!`, `debug_assertions` and `overflow_checks` in the sources of every package, unknown or default features, and the feature in any package of the workspace, also in an application that is added later. | An independent review wrote 13 mutants. 8 escaped the script of that moment. One escapes now: a new public constructor without the feature. |
| What is still not covered? | Every command: nothing in a product can confirm the target yet, so input never opens in that program. New ways to forge evidence under a name that the script does not know. The release profile without overflow checks. | [KI-35](known-issues.md) |

The three runs stay, as the maintainer ordered. **They must not be reported as three different configurations.**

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
