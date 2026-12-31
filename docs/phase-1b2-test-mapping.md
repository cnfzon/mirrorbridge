# Phase 1B-2 test mapping

Additional tests for the [design record](phase-1b2-design.md). They are tracked apart from the [122 regression contracts](testing-matrix.md), whose number and text stay the same. The entries of P1B-2 are implemented: all 38 tests of their own are `PASS`, the last one since step S5 of P1B-3. The four of P1B-3 are `PASS` too. The maintainer accepted P08-02 as `PARTIAL` for this phase on 2026-12-26. Virtual time and mocks are never evidence about a device.

The first round of 2026-12-26 had 29 entries. The second round narrowed some of them to what no contract covers yet, and added 21.

## Accounting

Each entry has three independent properties: its class, the phase that implements it, and its status. An earlier version had a class "Future", which mixed the class with the phase. Its four entries now have the class that fits their content.

| Class | Meaning | Entries | P1B-2 | P1B-3 |
|---|---|---|---|---|
| Existing | An accepted contract already covers it. The case becomes a parameter of that contract and is **not** counted. | 8 | 7 | 1 (D4-04) |
| Additional | Regression test for behavior that no contract covers | 31 | 29 | 2 (D3-13, D4-06) |
| Policy | Checks an implementation policy or a constraint of the maintainer | 11 | 9 | 2 (P08-03, P08-04) |
| **Total** | | **50** | **45** | **5** |

| Status | Entries | P1B-2 | P1B-3 |
|---|---|---|---|
| PASS | 50 | 45 | 5 |
| PARTIAL | 0 | 0 | 0 |
| UNVERIFIED | 0 | 0 | 0 |
| **Total** | **50** | **45** | **5** |

42 entries count as tests of their own: 38 for P1B-2 and 4 for P1B-3. No entry needs a device. No number on this page may be added to the coverage of the 122 contracts.

Hardware must confirm some of the assumptions later. These checks belong to the [validation plan](hardware-validation.md) and are not entries here:

| Assumption | Check |
|---|---|
| A static phone sends no frames and still answers | M4 |
| The current frame and the fresh readings belong together (D3-02, D3-14) | M3, W4 |
| Windows reports a monitor change as assumed (D3-17) | P5, on two monitors with different scaling |
| Relative scrolling does not move the pointer (P14-01) | B5 |
| Nothing stays pressed after a failed release | B6 |

## Entries

All IDs start with `P1B2-`. "Original contract" names the covering contract for the class Existing, and otherwise the closest one and what it leaves open.

| ID | Situation | Expected | Fixture | Class | Original contract | Phase | Status |
|---|---|---|---|---|---|---|---|
| D1-01 | Metrics with each `Rotation`, but no orientation reading | `Ambiguous`, absolute input closed | Scripted metrics | Additional | RT-05-03, -06 vary the reading only | P1B-2 | PASS |
| D1-02 | Reading with reliability `None` or `Inferred` | Not used; `Ambiguous` | Scripted readings | Additional | RT-05-10 covers the device orientation | P1B-2 | PASS |
| D2-01 | Stream reconnect with a proof | `TargetUnconfirmed` is not set again | Proof from the mock | Additional | — | P1B-2 | PASS |
| D2-02 | Stream reconnect without a proof | `TargetUnconfirmed` set, stream `Live`, input closed | Reconnect without a proof | Additional | — | P1B-2 | PASS |
| D2-03 | Same address, name, resolution and picture, alone and together | Same as D2-02 | Lookalike device data | Additional | — | P1B-2 | PASS |
| D2-04 | Confirmation for an older session, stream epoch or control epoch | Ignored | Old confirmations | Existing | RT-06-10, as a further callback | P1B-2 | PASS |
| D3-01 | `Relative`, control reconnects on a static screen | Barrier completes without a new frame | Static screen | Additional | RT-02-05 needs a new frame | P1B-2 | PASS |
| D3-02 | The same with `Absolute` and two equal, fresh readings | Barrier completes, transform `Valid` | Static screen, readings, W4 record in the mock | Additional | — | P1B-2 | PASS |
| D3-03 | Barrier completes while other closing causes are set | Only `GeometryPending` is removed | Every set of causes | Existing | RT-03-01 | P1B-2 | PASS |
| D3-04 | Conditions 2 to 7 of D3 broken, one at a time | No commit | One fixture for each condition | Additional | — | P1B-2 | PASS |
| D3-05 | Phone turned to the other landscape direction while control was away | Current frame refused | Reading differs from the last snapshot | Additional | RT-05-05, -27 cover the start of the barrier | P1B-2 | PASS |
| D3-06 | Frame presented again many times | Receive time, age, evidence and timeouts unchanged; `StreamStale` not removed | Static screen, clock | Additional | — | P1B-2 | PASS |
| D3-07 | `Slow`, `Dead` or an `Invalid` frame between request and acknowledgement | No commit. Starts again when `Full`, or needs a new frame in a new stream epoch. | Scripted stream evidence | Additional | — | P1B-2 | PASS |
| D3-08 | Acknowledgement of the old barrier before the new snapshot was published | Ignored and counted | Old acknowledgement, 50 ms not over | Additional | RT-05-32 covers the time after publishing | P1B-2 | PASS |
| D3-09 | Correct epochs, but a frame that is too old or of another geometry revision; a newer frame | Ignored; accepted | Moving picture | Additional | RT-06-10 covers session and epochs | P1B-2 | PASS |
| D3-10 | Two older acknowledgements arrive late, in both orders | Ignored | Two reconnects | Existing | RT-05-32 | P1B-2 | PASS |
| D3-11 | The same acknowledgement again after a new barrier started | Ignored | Repeated acknowledgement | Existing | RT-05-32 | P1B-2 | PASS |
| D3-12 | Acknowledgement missing, then 501 ms late | Diagnostic at 500 ms, input closed; then committed if all conditions hold | Clock | Policy | Spec 3.10 | P1B-2 | PASS |
| D3-13 | Barrier completed with the current frame, then a tap without recent evidence | Refused or waits by ADR-0002, D4 | Dispatch policy | Additional | RT-02-14, -17 | P1B-3 | PASS |
| D3-14 | First control connection on a static screen, `Relative` and `Absolute` | Barrier completes without a new frame. `TargetUnconfirmed` still closes input until confirmed. | Mirroring for 10 s, then control | Additional | RT-05-11 does not fix the picture | P1B-2 | PASS |
| D3-15 | Window resize on a static screen, no gesture | New snapshot after 50 ms without a new frame | Static screen, viewport events | Additional | RT-05-29 covers a drag | P1B-2 | PASS |
| D3-16 | DPI change in place on a static screen | New physical rectangle, no mixed values, no new frame | Static screen, DPI event | Additional | RT-05-28 covers a press | P1B-2 | PASS |
| D3-17 | Window moves to a monitor with another DPI and back within 50 ms, size and DPI events in both orders | One commit with the last values | Two virtual monitors | Additional | RT-05-28 covers a press | P1B-2 | PASS |
| D3-18 | 20 resizes, 10 ms apart | One cleanup request, one commit 50 ms after the last one, epochs strictly increase | Viewport events, clock | Additional | RT-05-29 has one resize | P1B-2 | PASS |
| D3-19 | DPI change before publishing, after publishing, and after the UI presented | Pending snapshot discarded, its acknowledgement ignored, last DPI committed | DPI event at three moments | Additional | RT-05-34 covers a backend switch | P1B-2 | PASS |
| D3-20 | Phone turns, then a resize, DPI change or reconnect before the new frame arrives | Still waits for the new frame | Turn without a frame | Additional | — | P1B-2 | PASS |
| D3-21 | Phone turns between the two readings of a barrier that uses the current frame | No commit; new frame needed | Two different readings | Additional | RT-05-09 covers the readings only | P1B-2 | PASS |
| D4-01 | Property: any order of stop, restart, reconnect, backend switch, new epoch and time | Doubt stays, input closed | Random event sequences | Additional | RT-04-05, -21 stay in one session | P1B-2 | PASS |
| D4-02 | Late answer to the command after a restart | Record stays `Unknown` | Old answer | Existing | RT-06-10 | P1B-2 | PASS |
| D4-03 | New session with another, an unproven and no device identity | Input closed, mirroring works | Three device cases | Additional | — | P1B-2 | PASS |
| D4-04 | Commands offered while a doubt exists | None accepted | Doubt from an old session | Existing | RT-04-04 | P1B-3 | PASS |
| D4-05 | `OperationEnded` from the old session in a new one | Discarded, doubt stays | Old event | Existing | RT-04-12, -17 | P1B-2 | PASS |
| D4-06 | Paths B and C in a later session, and each missing condition | Only a complete path ends the doubt | Actor, `Verified` mock | Additional | RT-04-18, -19 stay in one session | P1B-3 | PASS |
| D4-07 | `Debug` output of a doubt | No device reference or command content | Known secrets | Additional | RT-04-14 covers commands | P1B-2 | PASS |
| CL-01 | Cleanup success with a wrong session, epoch or cleanup ID | Ignored and counted | Old results | Existing | RT-03-07 | P1B-2 | PASS |
| CL-02 | Attempt 1 succeeds after attempt 2 was requested | `ReleasePending` stays until attempt 2 succeeds | Two attempts | Additional | RT-03-07 has no attempt | P1B-2 | PASS |
| CL-03 | Attempt 1 fails late, attempt 2 succeeds, in both orders | The late failure has no effect | Two attempts | Additional | — | P1B-2 | PASS |
| P08-01 | Cleanup fails with each error kind | Control state and reconnect as in the table of P-08; no attempt used; `ReleasePending` stays; stream unchanged | Scripted cleanup errors | Policy | RT-X-03 covers the lock | P1B-2 | PASS |
| P08-02 | Cleanup failure, heartbeat loss and `Disconnected` for one connection, in every order | One reconnect needed. The original command is not sent again. | Failure signals | Policy | ADR-0006, "One task" | P1B-2 | PASS |
| P08-03 | Cleanup fails after every reconnect; control never `Ready` for 30 s | Ten starts, at most 5 in 60 s, then `Failed`. Each start counts once. | Scheduler, clock, seed | Policy | RT-06-07, -13 have other causes | P1B-3 | PASS |
| P08-04 | First cleanup fails while in doubt | Only the rebuild of ADR-0004 starts, counted once. Without isolation nothing starts (ADR-0028). | Actor | Policy | RT-04-05 | P1B-3 | PASS |
| P10-01 | `UserStop` repeated at random times during the teardown | One deadline, one set of effects | Clock | Policy | RT-04-08 has one stop | P1B-2 | PASS |
| P10-02 | `Start` during `Stopping`, and after `Stopped` | Refused; new session ID | Backend that answers late | Policy | — | P1B-2 | PASS |
| P10-03 | Closing causes added and removed in any order during `Stopping` | Gate never open, also with an empty set | Random event sequences | Additional | RT-03-01 has no stop | P1B-2 | PASS |
| P10-04 | Teardown ends early; one part of it never ends | `Disconnected` at once; at exactly 2,000 ms and not before | Each part missing once | Policy | RT-03-10 covers the backend | P1B-2 | PASS |
| P10-05 | Stop with a confirmed, an unconfirmed and no cleanup, and in mirror-only mode | `CTL-002` only for the unconfirmed one | Four sessions | Policy | RT-03-10 covers the unconfirmed one | P1B-2 | PASS |
| P13-01 | `Debug` output of a `SessionSnapshot` | No session ID and no secret | Known secrets | Policy | RT-04-14 covers commands | P1B-2 | PASS |
| P13-02 | Random events with and without a visible change | `revision` increases exactly with a visible change | Random event sequences | Policy | — | P1B-2 | PASS |
| P13-03 | Every reachable snapshot | An open gate implies `Running`, control `Ready`, eligibility not `Closed`, state `Active` | Inputs of RT-06-01 | Additional | RT-06-01 checks the state only | P1B-2 | PASS |
| P14-01 | `Scroll` with a position on a `Relative` backend | One relative scroll, no pointer movement | Mock that records how it scrolled | Additional | RT-04-15 checks acceptance only | P1B-2 | PASS |

## Test functions

File names are in `crates/orchestrator/tests/`. The fixture and the expected result of each entry are in the table above. For every `PASS`, the actual result was the expected one. No entry has hardware evidence. The last column names what is still open.

| ID | Test function | File | Actual | Evidence | `[VERIFY_ON_DEVICE]` |
|---|---|---|---|---|---|
| D1-01 | `p1b2_d1_01_a_rotation_is_no_orientation` | `geometry.rs` | PASS | Virtual time | W4 |
| D1-02 | `p1b2_d1_02_a_reading_without_reliability_is_not_used` | `geometry.rs` | PASS | Virtual time | W4 |
| D2-01 | `p1b2_d2_01_a_proof_keeps_the_confirmation` | `lifecycle.rs` | PASS | Virtual time | SR-13, P3 |
| D2-02 | `p1b2_d2_02_without_a_proof_the_user_confirms_again` | `lifecycle.rs` | PASS | Virtual time | SR-13, P3 |
| D2-03 | `p1b2_d2_03_a_lookalike_is_no_proof` | `lifecycle.rs` | PASS | Virtual time | SR-13, P3 |
| D2-04 | `rt_06_10_every_callback_with_an_old_identity_changes_nothing` | `events.rs` | PASS | Virtual time | None |
| D3-01 | `p1b2_d3_01_and_02_a_control_reconnect_needs_no_new_frame` | `geometry.rs` | PASS | Virtual time | M4 |
| D3-02 | `p1b2_d3_01_and_02_a_control_reconnect_needs_no_new_frame` | `geometry.rs` | PASS | Virtual time | M3, M4, W4 |
| D3-03 | `rt_03_01_the_gate_opens_only_after_the_last_cause_in_any_order` | `session.rs` | PASS | Virtual time | None |
| D3-04 | `p1b2_d3_04_every_condition_of_the_barrier_is_needed` | `geometry.rs` | PASS | Virtual time | None |
| D3-05 | `p1b2_d3_05_a_turn_while_control_was_away_needs_a_new_frame` | `geometry.rs` | PASS | Virtual time | W4 |
| D3-06 | `p1b2_d3_06_presenting_a_frame_again_is_no_evidence` | `geometry.rs` | PASS | Virtual time | M4 |
| D3-07 | `p1b2_d3_07_a_problem_during_the_presentation_prevents_the_commit` | `geometry.rs` | PASS | Virtual time | None |
| D3-08 | `p1b2_d3_08_an_acknowledgement_before_the_new_layout_exists_is_ignored` | `geometry.rs` | PASS | Virtual time | None |
| D3-09 | `p1b2_d3_09_the_acknowledged_frame_must_fit` | `geometry.rs` | PASS | Virtual time | None |
| D3-10 | `rt_05_32_a_late_acknowledgement_of_an_older_layout_is_ignored` | `geometry.rs` | PASS | Virtual time | None |
| D3-11 | `rt_05_32_a_late_acknowledgement_of_an_older_layout_is_ignored` | `geometry.rs` | PASS | Virtual time | None |
| D3-12 | `p1b2_d3_12_a_late_acknowledgement_still_counts` | `geometry.rs` | PASS | Virtual time | None |
| D3-14 | `p1b2_d3_14_control_can_start_on_a_static_screen` | `geometry.rs` | PASS | Virtual time | M3, M4, W4 |
| D3-15 | `p1b2_d3_15_and_16_a_resize_and_a_dpi_change_need_no_new_frame` | `geometry.rs` | PASS | Virtual time | None |
| D3-16 | `p1b2_d3_15_and_16_a_resize_and_a_dpi_change_need_no_new_frame` | `geometry.rs` | PASS | Virtual time | None |
| D3-17 | `p1b2_d3_17_two_monitors_within_50_ms_give_one_commit` | `geometry.rs` | PASS | Virtual time | P5, two monitors |
| D3-18 | `p1b2_d3_18_twenty_resizes_give_one_cleanup_and_one_commit` | `geometry.rs` | PASS | Virtual time | None |
| D3-19 | `p1b2_d3_19_a_dpi_change_discards_a_barrier_in_every_step` | `geometry.rs` | PASS | Virtual time | None |
| D3-20 | `p1b2_d3_20_a_later_change_does_not_forget_that_a_new_frame_is_needed` | `geometry.rs` | PASS | Virtual time | W4 |
| D3-21 | `p1b2_d3_21_a_turn_between_the_two_readings_prevents_the_commit` | `geometry.rs` | PASS | Virtual time | W4 |
| D4-01 | `p8_a_doubt_never_ends_by_itself` | `properties.rs` | PASS | Property, virtual time | None |
| D4-02 | `a_reported_end_does_not_remove_the_doubt` | `lifecycle.rs` | PASS | Virtual time | None |
| D4-03 | `p1b2_d4_03_a_doubt_closes_input_for_every_device_and_not_the_picture` | `lifecycle.rs` | PASS | Virtual time | SR-13, P3 |
| D4-05 | `a_reported_end_does_not_remove_the_doubt` | `lifecycle.rs` | PASS | Virtual time | None |
| D4-07 | `p1b2_d4_07_a_doubt_prints_no_device_and_no_command` | `lifecycle.rs` | PASS | Virtual time | None |
| CL-01 | `rt_03_07_a_foreign_cleanup_result_is_ignored` | `cleanup.rs` | PASS | Virtual time | None |
| CL-02 | `p1b2_cl_02_only_the_newest_attempt_ends_a_request` | `cleanup.rs` | PASS | Virtual time | B6 |
| CL-03 | `p1b2_cl_03_a_late_failure_of_an_older_attempt_has_no_effect` | `cleanup.rs` | PASS | Virtual time | B6 |
| P08-01 | `p1b2_p08_01_the_kind_of_a_failed_cleanup_decides_what_follows` | `cleanup.rs` | PASS | Virtual time | B6 |
| P08-02 | `p1b2_p08_02_…` (7) | `cleanup.rs`, `heartbeat.rs`, `three_failures.rs` (2), `actor_three_failures.rs` (3) | PASS since step S5 of P1B-3 | Virtual time, actor, mock backend | P4A, P4B |
| P10-01 | `p1b2_p10_01_a_second_stop_moves_no_deadline_and_repeats_no_effect` | `lifecycle.rs` | PASS | Virtual time | None |
| P10-02 | `p1b2_p10_02_a_new_session_waits_for_the_end_of_the_old_one` | `lifecycle.rs` | PASS | Virtual time | None |
| P10-03 | `rt_06_09_a_stop_ends_every_session_within_two_seconds` | `properties.rs` | PASS | Property, virtual time | None |
| P10-04 | `p1b2_p10_04_the_teardown_ends_early_or_at_exactly_two_seconds` | `lifecycle.rs` | PASS | Virtual time | None |
| P10-05 | `p1b2_p10_05_only_an_unconfirmed_release_is_reported` | `lifecycle.rs` | PASS | Virtual time | None |
| P13-01 | `p1b2_p13_01_a_snapshot_prints_no_session_id` | `session.rs` | PASS | Virtual time | None |
| P13-02 | `p1_no_sequence_of_events_breaks_an_invariant` | `properties.rs` | PASS | Property, virtual time | None |
| P13-03 | `p1_no_sequence_of_events_breaks_an_invariant` | `properties.rs` | PASS | Property, virtual time | None |
| P14-01 | `p1b2_p14_01_a_scroll_with_a_position_scrolls_as_its_mode_says` | `mock_backend.rs` | PASS | Mock backend | B5 |

- **P08-02 is `PASS` since step S5 of P1B-3.** It was accepted as `PARTIAL` with P1B-2, because that phase has no heartbeat: in `cleanup.rs`, a failed reading of the state stands for its loss. Step S4 added a real loss of the heartbeat, and S5 the one reconnect, with the actor from the held button to the next connection. See the [three levels and the two ways to pass](phase-1b3-s5-design.md#7-three-failures-at-once).
- P13-02 and P13-03 are checked by the test support after every transition of every test. The property is the test that reaches the most states.
- `p1b2_p14_a_scroll_is_admitted_as_adr_0010_says` in `geometry.rs` tests the decision before the dispatch for P14-01.
- D3-13 passes since step S2 of P1B-3: `p1b2_d3_13_…` in `dispatch.rs`.
- P08-03 passes since step S5 of P1B-3: `p1b2_p08_03_a_first_release_that_always_fails` in `retry.rs` and `p1b2_p08_03_no_release_ever_works` in `actor_retry.rs`.
- D4-04, D4-06 and P08-04 pass since step S6 of P1B-3: `p1b2_d4_04_…`, `p1b2_d4_06_…` and `p1b2_p08_04_…` in `recovery.rs`, the last two also in `actor_recovery.rs`. D4-04 with the actor is a part of `rt_04_04_…`. [ADR-0028](adr/0028-no-rebuild-without-isolation.md) changed what P08-04 expects without isolation.

## Tests of the review findings

Found by an external review of [pull request 6](https://github.com/cnfzon/mirrorbridge/pull/6). These 16 test functions are not entries of this mapping and not contracts. Those of CR-11 are also the regression tests of [ADR-0011](adr/0011-late-probe-answers.md), accepted on 2026-12-27.

| Finding | Tests | File |
|---|---|---|
| CR-10: a picture with an older geometry | `cr_10_…` (6) | `late_evidence.rs` |
| CR-11: late answers to probes | `cr_11_…` (6) | `late_evidence.rs` |
| CR-11: transport and evidence after a late answer | 3 unit tests | `src/liveness.rs` |
| Both, as a property with 100,000 cases | `p11_old_pictures_and_old_answers_never_open_input` | `properties.rs` |

## Scenarios requested for D3

| Scenario | Test of its own | Existing contract |
|---|---|---|
| Initial control connection on a static screen | D3-14 | — |
| Control reconnect on a static screen | D3-01, D3-02 | — |
| Resize on a static screen | D3-15 | — |
| DPI change on a static screen | D3-16 | — |
| DPI change by a move to another monitor | D3-17 | RT-05-28, during a press |
| Resize during an active gesture | None needed | RT-05-29 |
| Several resizes in a row | D3-18 | — |
| DPI change while a barrier is pending | D3-19 | — |
| Delayed acknowledgement | D3-12 | RT-05-32, if a newer snapshot is pending |
| Acknowledgements out of order | D3-08 | RT-05-32, with D3-10 and D3-11 as parameters |
| Stale stream epoch | None needed | RT-06-10 |
| Stale geometry epoch | D3-08 | RT-05-32 |
| Liveness expires during the presentation | D3-07 | — |
| Phone turns during the presentation | D3-21 | RT-05-09, for the readings |

D3-20 is not in the request. Without it, a resize shortly after a turn could commit a picture from before the turn.

## Fixtures of existing contracts

The expected results stay the same.

| Contract | What the fixture must provide |
|---|---|
| RT-06-02, -04, -05 | A proof of the same device from the mock, or a new confirmation |
| RT-05-18, -30, -34 | A new frame after the change |
| RT-05-28, -29 | A static and a moving picture. A new frame is no longer needed. |
| RT-05-11, -12, -33 | A `Scroll` with and without a position ([ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md)) |
| RT-06-09 | Lifecycle `Stopping` as a further reachable state |
