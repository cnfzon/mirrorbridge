# Audit of the 122 regression contracts

Master Task 007.6.2, 2026-12-31 to 2027-01-01, on `main` at `5429b51`. Three independent AI contexts checked every row of the [matrix](testing-matrix.md), and the author of this page checked their findings again. **This is no human review.** All evidence is scripted or comes from the mock, in virtual time. None of it says anything about a real iPhone.

The full table is [testing-matrix-audit.csv](testing-matrix-audit.csv): one row for each contract, with its source, tests, initial state, sequence of events, observable result, invariant, kind of evidence and judge.

## Result

| | Claimed | At `5429b51` | After the review (`36eee6d`) | After the [corrections](phase-1b3-corrections.md) |
|---|---|---|---|---|
| `PASS` | 102 | 95 | 101 | **101** |
| Partly | 1 | 8 | 2 | **2** |
| Not implemented | 19 | 19 | 19 | **19** |
| Together | 122 | 122 | 122 | 122 |

- **RT-02-05 was not `PASS` any more.** The order of events in its test is right. If the report of the turn is heard together with its picture, input stays closed, which the contract does not allow. That is a defect of the product, [CR-67](phase-1b3-integration-review.md#cr-67-a-turn-heard-together-with-its-picture). Master Task 007.6.3 corrected it, and this page said `PASS` for a while. **That was withdrawn** in Master Task 007.6.3.1: the correction let a tap go to the wrong end of the phone after a half turn that nobody reports ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). So the contract is `PARTIAL`, now by a decision and not by mistake.
- **Six contracts were `PASS` too early:** RT-04-14, RT-05-05, RT-05-30, RT-06-06, RT-06-08 and RT-06-10. The product was right, and a part of the contract had no test. They have one now.
- RT-04-30 is partly done, as the matrix said: a real adapter does not exist.
- No contract rests only on the hash of a trace. Each of the four hashes only says that a replay gives the same result, and a judge checks the same run.

The 122 stay 122. Tests without a contract of their own are [counted apart](testing.md).

## Changes that the tests let through

Each row is one change to the product that broke a contract while every test that the auditors ran still passed. The tests on the right fail with it now. They are in `contract_gaps.rs`, unless another file is named.

| Contract | Change to the product | Test |
|---|---|---|
| RT-04-14 | A waiting command prints the length of its text | `redaction.rs`, `rt_04_14_no_waiting_command_is_visible` |
| RT-05-01 | The shapes of the picture and the window are not compared | `rt_05_01_the_shapes_alone_are_a_mismatch` |
| RT-05-05 | A turn that only a reading shows is ignored. **Taps would land turned by 180 degrees.** | `rt_05_05_a_reading_alone_shows_a_direct_turn`, and one with the actor |
| RT-05-07 | A square picture is not ambiguous | `rt_05_07_one_square_side_is_enough` |
| RT-05-07 | A square window is not ambiguous | The same |
| RT-05-30 | The offset of the crop is ignored. **Taps would land beside their place.** | `rt_05_30_each_value_of_the_crop_needs_a_new_snapshot` |
| RT-05-30 | The size of the frame is ignored | The same |
| RT-05-34 | The metrics of the old phone stay | `rt_05_34_the_new_phone_starts_without_…` |
| RT-06-06 | The session says `Reconnecting` for ever after the fifth failure | `rt_06_06_the_session_itself_is_faulted` |
| RT-06-08 | A mirror-only session accepts two kinds of control events | `events.rs`, `rt_06_08_…` |
| RT-06-10 | A report of the decoder from an old stream epoch counts | `events.rs`, `rt_06_10_…` |

For five more contracts, only a test with another purpose noticed the change. They have a direct test now: RT-02-15 (a later epoch), RT-03-02 (events that its list left out), RT-03-07 (an older session), RT-06-09 (a receiver that waits for its start), and RT-06-10 (the two kinds of RT-06-08).

`events.rs` builds its lists with a `match` over every kind of event now. A new kind does not compile until somebody gives it an entry.

## Gaps in judges and properties

Open, and none of them changes a verdict. Planned for the first step of [P1B-4](phase-1b4-plan.md). IDs such as M1-03 or T-04 come from the reports of the auditors and also occur in the table. Those that are missing here are closed.

| ID | Gap |
|---|---|
| T-04 | `long_traces_keep_every_invariant_and_do_not_grow` has open input in only 0.7 % of its steps, because its recovery never answers the question of a doubt. It says little about growth while input is open. The long run with the actor does not have this problem. |
| T-05 | `safety_properties.rs:762` looks for a second dispatch by its sequence number. A second dispatch would have a new number, so it can never fail. `Sim::outcome` and `Rig::check` cover the rule. |
| M1-03 | RT-02-02 in `stream_model.rs` asks the product for the time of the newest evidence. `actor_retry.rs` calculates it alone. |
| M1-06 | Some limits are compared with the constants of the product. One table with literal numbers is missing. |
| M2-07 | The helper `stop()` in `actor_stop.rs` accepts any number of attempts. `scenarios.rs`, `stop_during_a_cleanup`, notices a second cleanup. |
| M2-06 | `needed_attempt(..) == None` after a stop, in the property of RT-06-09, can never fail. |
| | `session.rs:111` compares a pure function with itself. |
| | No random world changes only the crop or compares the snapshot with the phone. |

10 of 23 changes that reviewer R5 made are caught by scenarios and not by any property. The properties alone are no proof.

## Duplicates and situations that cannot happen

- RT-X-06 is RT-06-08 again. RT-X-05 is mostly RT-04-12, RT-05-34 and RT-04-21 in one sequence, and RT-X-07 mostly RT-04-08. They stay separate contracts.
- Ten contracts are tested in the reducer and with the actor. The second run adds the executor and the mock, so no test should go.
- RT-03-01 and RT-03-11 cover `ValidationActive`, which nothing sets before P4B.
- RT-06-01 goes through 57,344 inputs, and sessions reach 3,392 of them. Another test covers those.

## Notes for the contracts that are open

| Contract | Note |
|---|---|
| RT-05-13 | 11 events end a snapshot. Most are tested alone. One table with a waiting and a dispatched command is missing. |
| RT-05-14 | Near it: 20 resizes in 200 ms, 10 turns in 1 s. Missing: 20 turns in 10 s with commands on the way, at the backend. |
| RT-X-03 | Its words and the table of P-08 disagree for a release that times out ([CR-58](phase-1b3-integration-review.md#cr-58-the-lock-and-the-error-of-the-release)). It cannot be written before a decision. |
| RT-X-07 | It also asks for a stop during validation. That mode belongs to P4B, so P1B-4 can only reach "partly". |
| RT-X-08, RT-05-19 to -26 | They need the validation mode of P4B. |

What each of these rows has and misses, part by part, is in the column `notes` of the table.
