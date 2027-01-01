# Regression test matrix

Who has to write each of the 122 regression test contracts of [baseline CB-3](spec-amendments.md#contract-baseline-cb-3), and when. The ADRs define the situations and the expected results. This page does not repeat them.

| State | Contracts | Meaning |
|---|---|---|
| Implemented | 101 | The complete contract is tested |
| Partly implemented | 2 | They count as **not** implemented. RT-04-30: the part of a later phase is missing. RT-02-05: the product does not open input if it hears of the turn no earlier than of its only picture. That is a decision for safety ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md), CR-67). |
| Not implemented | 19 | No test exists |

- "Phase" is the phase that completes the contract. The phases are in the [roadmap](roadmap.md#p1-core-contracts-state-machine-and-mock).
- "Device check" names the [hardware test](hardware-validation.md) that must confirm the assumption behind the contract. All of them are `UNVERIFIED`. "No" means that the contract is pure logic.
- `PASS` refers to a run in CI on Linux and Windows with the mock and virtual time. It is no evidence about a real device.
- The three test runs of CI use the [same programs](testing.md#what-the-three-configurations-prove), so a `PASS` is one configuration and not three.
- Every row was checked on 2027-01-01 by independent AI contexts, see the [audit](testing-matrix-audit.md). It has the initial state, events, result, invariant and judge of each contract. Six contracts had been `PASS` too early and got the missing tests. They are marked "completed by the audit" below.
- The tests of P1B-1 (7 contracts) reached `main` with [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5). Those of P1B-2 (51 contracts) followed with [pull request 6](https://github.com/cnfzon/mirrorbridge/pull/6). Those of P1B-3, step S1 (9 contracts and a part of RT-02-02) reached it with [pull request 8](https://github.com/cnfzon/mirrorbridge/pull/8). Those of step S2 (10 contracts) reached it with [pull request 9](https://github.com/cnfzon/mirrorbridge/pull/9). Those of step S3 (6 contracts and a part of RT-04-06) reached it with [pull request 10](https://github.com/cnfzon/mirrorbridge/pull/10). Those of step S4 (3 contracts) reached it with [pull request 11](https://github.com/cnfzon/mirrorbridge/pull/11). Those of step S5 (7 contracts and the rest of RT-02-02) reached it with [pull request 13](https://github.com/cnfzon/mirrorbridge/pull/13). Those of step S6 (7 contracts and the rest of RT-04-06) reached it with [pull request 14](https://github.com/cnfzon/mirrorbridge/pull/14). Those of the audit came with [pull request 15](https://github.com/cnfzon/mirrorbridge/pull/15).

## Implemented contracts of P1B-1

File names without a path are in `crates/control/tests/`.

| Contract | Tests |
|---|---|
| RT-04-02 | `mock.rs`: `rt_04_02_…`. The actor: `orchestrator/tests/actor_grace.rs`: `a_backend_that_ends_at_the_limit_…` |
| RT-04-13 | `events.rs`: `rt_04_13_…` (2), `mock.rs`: `every_connection_has_one_receiver_of_its_own` |
| RT-04-15 | `validation.rs`: `rt_04_15_…` |
| RT-04-16 | `contracts/tests/validation.rs` and `validation.rs`: `rt_04_16_…` |
| RT-04-25 | `events.rs` and `src/events.rs`: `rt_04_25_…` |
| RT-04-28 | `events.rs`: `rt_04_28_…` |
| RT-04-29 | `validation.rs`: `rt_04_29_…` (2) |

## Implemented contracts of P1B-2

The step is the one of the [readiness assessment](phase-1b2-readiness.md#order-of-the-work). File names are in `crates/orchestrator/tests/`. Everything runs in virtual time with scripted events. The tests of P1B-1 for the backend's part of RT-03-06, RT-04-09 to -12, -14, -24 and -27 are still there and still pass.

| Contract | Step | Tests |
|---|---|---|
| RT-02-05 | S5 | `geometry.rs`: `rt_02_05_one_frame_after_a_rotation_is_enough_with_evidence`, where the turn is heard before its picture. The barrier itself: `p1b2_d3_04_…`. **Partly:** if the turn is heard together with its only picture or later, input waits for the next picture ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). `open_findings.rs`: `cr_67_…` has the words of the contract and fails, and `should_panic` says so. The safety that took its place: `stale_picture.rs`, `mode_changes.rs`, `turn_evidence.rs`, `turn_properties.rs`, `turn_once_properties.rs`. |
| RT-02-09 | S2 | `stream.rs`: `rt_02_09_other_traffic_is_no_evidence` |
| RT-02-12 | S2 | `stream.rs`: `rt_02_12_every_combination_matches_one_row` |
| RT-02-13 | S2 | `stream.rs`: `rt_02_13_limited_control_needs_every_condition` |
| RT-02-15 | S2 | `stream.rs`: `rt_02_15_frames_before_the_first_answer_never_give_limited`; `contract_gaps.rs`: `rt_02_15_…` |
| RT-03-01 | S1 | `session.rs`: `rt_03_01_the_gate_opens_only_after_the_last_cause_in_any_order`; in the reducer: `properties.rs`: `p9_…` |
| RT-03-02 | S4 | `cleanup.rs`: `rt_03_02_no_ordinary_event_removes_a_pending_release`; `contract_gaps.rs`: `rt_03_02_…` |
| RT-03-03 | S5 | `geometry.rs`: `rt_03_03_a_geometry_change_during_a_drag_causes_one_cleanup` |
| RT-03-06 | S4 | `cleanup.rs`: `rt_03_06_a_second_cleanup_and_a_cleanup_without_a_press_end_the_same_way`; `mock_backend.rs`: `rt_03_06_a_second_release_changes_nothing_on_the_phone` |
| RT-03-07 | S4 | `cleanup.rs`: `rt_03_07_a_foreign_cleanup_result_is_ignored` |
| RT-03-08 | S5 | `geometry.rs`: `rt_03_08_several_causes_during_one_press_share_one_cleanup` |
| RT-03-11 | S1 | `session.rs`: `rt_03_11_the_displayed_gate_follows_the_priority` |
| RT-04-09 | S3 | `events.rs`: `rt_04_09_a_disconnect_closes_input_at_once_while_idle_and_while_busy` |
| RT-04-10 | S3 | `events.rs`: `rt_04_10_notices_cannot_hide_a_lock_or_a_disconnect` |
| RT-04-11 | S4 | `cleanup.rs`: `rt_04_11_a_lock_and_an_unlock_between_two_reads_count_as_a_lock` |
| RT-04-12 | S3 | `events.rs`: `rt_04_12_events_of_an_old_session_or_epoch_are_discarded_and_counted` |
| RT-04-14 | S6 | `redaction.rs`: `rt_04_14_no_command_is_visible_anywhere_in_the_orchestrator`, `rt_04_14_a_device_and_its_appearance_stay_hidden`, `rt_04_14_no_waiting_command_is_visible`. Completed by the audit. |
| RT-04-24 | S3 | `events.rs`: `rt_04_24_an_empty_receiver_says_nothing` |
| RT-04-27 | S3 | `events.rs`: `rt_04_27_the_last_events_before_the_end_are_processed` |
| RT-05-01 | S5 | `geometry.rs`: `rt_05_01_a_portrait_picture_and_a_landscape_window_are_invalid`; `contract_gaps.rs`: `rt_05_01_…` |
| RT-05-02 | S5 | `geometry.rs`: `rt_05_02_an_upright_landscape_picture_is_not_rotated_again` |
| RT-05-03 | S5 | `geometry.rs`: `rt_05_03_left_and_right_without_a_record_are_ambiguous` |
| RT-05-04 | S5 | `geometry.rs`: `rt_05_04_upside_down_does_not_follow_from_the_other_three` |
| RT-05-05 | S5 | `geometry.rs`: `rt_05_05_the_control_reading_starts_the_barrier_after_a_direct_turn`; `contract_gaps.rs`: `rt_05_05_…` (2). Completed by the audit. |
| RT-05-06 | S5 | `geometry.rs`: `rt_05_06_a_matching_shape_with_an_unknown_orientation_is_ambiguous` |
| RT-05-07 | S5 | `geometry.rs`: `rt_05_07_a_square_picture_is_ambiguous`; `contract_gaps.rs`: `rt_05_07_…` |
| RT-05-08 | S5 | `geometry.rs`: `rt_05_08_the_ratio_may_differ_by_two_percent` |
| RT-05-09 | S5 | `geometry.rs`: `rt_05_09_two_different_readings_are_not_used`, `rt_05_09_a_reading_from_before_the_change_is_not_used` |
| RT-05-10 | S5 | `geometry.rs`: `rt_05_10_only_the_interface_orientation_counts` |
| RT-05-11 | S5 | `geometry.rs`: `rt_05_11_a_relative_backend_needs_no_metrics` |
| RT-05-12 | S5 | `geometry.rs`: `rt_05_12_both_is_limited_to_relative_commands_without_a_valid_transform` |
| RT-05-15 | S5 | `geometry.rs`: `rt_05_15_time_never_makes_an_ambiguous_transform_valid` |
| RT-05-16 | S5 | `geometry.rs`: `rt_05_16_only_the_orchestrator_counts_the_epoch` |
| RT-05-17 | S5 | `geometry.rs`: `rt_05_17_exactly_the_tested_orientations_can_be_valid` |
| RT-05-18 | S5 | `geometry.rs`: `rt_05_18_a_record_ends_with_its_versions_or_a_failed_run` |
| RT-05-27 | S5 | `geometry.rs`: `rt_05_27_an_equal_frame_size_does_not_hide_a_turn` |
| RT-05-28 | S5 | `geometry.rs`: `rt_05_28_a_move_between_monitors_during_a_press_mixes_no_values` |
| RT-05-29 | S5 | `geometry.rs`: `rt_05_29_a_resize_during_a_drag_cancels_it_at_once` |
| RT-05-30 | S5 | `geometry.rs`: `rt_05_30_another_crop_needs_a_new_snapshot`; `contract_gaps.rs`: `rt_05_30_…`. Completed by the audit. |
| RT-05-32 | S5 | `geometry.rs`: `rt_05_32_a_late_acknowledgement_of_an_older_layout_is_ignored` |
| RT-05-33 | S5 | `geometry.rs`: `rt_05_33_both_rejects_everything_during_the_barrier` |
| RT-05-34 | S5 | `geometry.rs`: `rt_05_34_a_backend_switch_discards_the_pending_snapshot`; `contract_gaps.rs`: `rt_05_34_…` |
| RT-06-01 | S1 | `session.rs`: `rt_06_01_every_input_gives_the_state_of_the_table`, `rt_06_01_with_the_invariants_active_means_that_no_cause_is_left` |
| RT-06-02 | S6 | `lifecycle.rs`: `rt_06_02_a_recovered_stream_needs_no_second_control_connection` |
| RT-06-04 | S6 | `lifecycle.rs`: `rt_06_04_the_session_is_active_only_after_both_sides_recovered` |
| RT-06-05 | S6 | `lifecycle.rs`: `rt_06_05_a_pairing_that_ends_without_a_stream_does_not_open_input` |
| RT-06-08 | S3 | `events.rs`: `rt_06_08_mirror_only_ignores_every_control_event`. Completed by the audit. |
| RT-06-09 | S6 | `properties.rs`: `rt_06_09_a_stop_ends_every_session_within_two_seconds`; `contract_gaps.rs`: `rt_06_09_…` |
| RT-06-10 | S3 | `events.rs`: `rt_06_10_every_callback_with_an_old_identity_changes_nothing`, `the_lists_of_events_are_complete`. Completed by the audit. |
| RT-06-11 | S6 | `lifecycle.rs`: `rt_06_11_a_lost_authorization_cancels_the_scheduled_attempt` |
| RT-06-12 | S3 | `events.rs`: `rt_06_12_a_second_ready_in_one_epoch_has_no_effect` |

Three tests of the specification gained the orchestrator's part: UT-C09 (`geometry.rs`: `ut_c09_…`), UT-I10 (`geometry.rs`: `ut_i10_…`) and UT-C12 (RT-05-02). The orientation of a real phone still needs W4.

## Contracts of P1B-3, step S1

File names are in `crates/orchestrator/tests/`. Everything runs in virtual time with the [stream model](phase-1b3-s1-design.md#stream-model-for-tests).

| Contract | State | Tests | Evidence and limit |
|---|---|---|---|
| RT-02-01 | PASS | `stream_model.rs`: `rt_02_01_…` | 10 s without a frame, probes answered: input stays open |
| RT-02-02 | PASS since [S5](#contracts-of-p1b-3-step-s5) | `stream_model.rs`: `rt_02_02_…` (2) | Closing, `Dead` and one start at 2,000 ms by the reducer. Until S5, a stand-in started it. |
| RT-02-03 | PASS | `stream_model.rs`: `rt_02_03_…` | Closed exactly 250 ms after the frame began to wait |
| RT-02-04 | PASS | `stream_model.rs`: `rt_02_04_…`, `probes.rs`: `a_part_that_…` (2) | Decoder, renderer and stream apart. The rebuild itself is modeled. |
| RT-02-06 | PASS | `stream_model.rs`: `rt_02_06_…`, `late_evidence.rs`: `cr_11_…` | Earlier closure, old epoch, slow answer |
| RT-02-08 | PASS | `stream_model.rs`: `rt_02_08_…` | The reason is `StreamStale` with its conditions. No window shows it yet. |
| RT-02-10 | PASS | `stream_model.rs`: `rt_02_10_…` | Answers alone never open a damaged picture |
| RT-02-11 | PASS | `stream_model.rs`: `rt_02_11_…` | 3 s of slow answers, no reconnect |
| RT-02-22 | PASS | `stream_model.rs`: `rt_02_22_after_…`, `mock_backend.rs`: `rt_02_22_a_new_tap_…` | The reducer opens with the second answer. A new tap reaches the mock once. D4 at dispatch is tested in S2. |
| RT-02-23 | PASS | `stream_model.rs`: `rt_02_23_…` | Documents a limit: input stays open. M4 is `UNVERIFIED`. |

## Contracts of P1B-3, step S2

| Contract | State | Tests | Evidence and limit |
|---|---|---|---|
| RT-02-07 | PASS | `dispatch.rs`: `rt_02_07_…` | The gate closes and opens again within the 200 ms of a tap. Also a late submission with new numbers. |
| RT-02-14 | PASS | `dispatch.rs`: `rt_02_14_…` | One microsecond around 250 ms, for a new and for a waiting tap |
| RT-02-16 | PASS | `dispatch.rs`: `rt_02_16_…` | E1, E2 and both. The stall is virtual, no real loop. |
| RT-02-17 | PASS | `dispatch.rs`: `rt_02_17_…` | A probe on demand, or the one on its way. The tap is sent once. The real round trip needs M4. |
| RT-02-18 | PASS | `dispatch.rs`: `rt_02_18_…` | The deadline does not move, and the late answer sends nothing |
| RT-02-19 | PASS | `dispatch.rs`: `rt_02_19_…` | The whole gesture gets `NotSent`, no cleanup |
| RT-02-20 | PASS | `dispatch.rs`: `rt_02_20_…` | An `Up` and a cleanup pass the waiting command |
| RT-02-21 | PASS | `dispatch.rs`: `rt_02_21_…`; the limit of 64: `queue.rs`: `the_65th_command_does_not_fit` | One probe for ten taps, in order |
| RT-03-04 | PASS | `dispatch.rs`, `mock_backend.rs`: `rt_03_04_…` | One cleanup request. The release itself is performed by the scripted backend. |
| RT-03-05 | PASS | `dispatch.rs`: `rt_03_05_…` | One cleanup each |

Tests of the specification that gained the queue's part, counted apart from the 122:

| Test | State | Where | Missing |
|---|---|---|---|
| UT-I01, 1,000 absolute movements in 1 s | PASS | `queue.rs`: `ut_i01_…` | — |
| UT-I02, sum of 1,000 relative movements | PASS | `queue.rs`: `ut_i02_…`, property P5 | — |
| UT-I03, order of down, move and up | PASS | `queue.rs`: `ut_i03_…`, property P6 | — |
| UT-I04, full queue loses no release | PASS | `dispatch.rs`: `rt_03_04_…`, property P10 | — |
| UT-I05, repeated sequence | PASS | `queue.rs`: `ut_i05_…`, property P8 | — |
| UT-I06, expired tap | PASS | `queue.rs`: `every_command_expires_…`, property P2 | — |
| UT-I07, no answer after the execution | PASS | `mock_backend.rs`: `a_lost_answer_…`; `actor_grace.rs`: `rt_04_07_…` | — |
| UT-I08, rotation during a drag | PASS | `queue.rs`: `whatever_closes_the_gate_…` | — |
| UT-I09, reconnect with waiting input | PASS | `queue.rs`: `a_disconnect_during_a_dispatch_…`, property P3 | The test starts the reconnect. The actor and its own reconnect: `actor_retry.rs`, `no_command_waits_for_a_reconnect`. |
| UT-I10, unsupported multi-touch | PASS | `geometry.rs`: `ut_i10_…` | — |
| UT-I11, overflow of a relative movement | PASS | `queue.rs`: `ut_i11_…` | — |
| UT-I12, stale stream | PASS | Property P3, RT-02-19 | — |

The external review added 24 tests for CR-12 to CR-14, 3 properties and 2 simulations. They belong to no contract, so the numbers of this page stay the same.

## Contracts of P1B-3, step S3

All tests run the real actor or `reduce_batch()` with the mock, in virtual time. The cases, the judge and the limits are in the [record of the step](phase-1b3-s3-design.md#16-contracts).

| Contract | State | Tests | Evidence and limit |
|---|---|---|---|
| RT-03-10 | PASS | `actor_stop.rs`: `rt_03_10_…` (2) | A stop with a stuck release ends after 2,000 ms, and the release is reported as unconfirmed |
| RT-04-03 | PASS | `actor_races.rs`: `rt_04_03_…`; `actor_defects.rs`: `rt_04_03_…` (2); `control/tests/mock.rs`: `rt_04_03_…` | Every event at every point of the actor where something can arrive |
| RT-04-06 | PASS, was PARTIAL until [S6](#contracts-of-p1b-3-step-s6) | `actor_grace.rs`, `grace.rs`: `rt_04_06_…` | Close, discard, drop, record, release |
| RT-04-07 | PASS | `actor_grace.rs`: `rt_04_07_…` (3); `grace.rs`: `rt_04_07_…`; `grace_causes.rs` | One cleanup request, `Unknown` without a proof |
| RT-04-08 | PASS | `actor_stop.rs`: `case_01_…`, `case_03_…`, `case_08_…`; `scenarios.rs`: `stop_during_a_cleanup` | Counts requests. A second attempt of one request is allowed (ADR-0004). |
| RT-04-22 | PASS | `batch.rs`: `rt_04_22_…` (4); `actor_simultaneous.rs`: `rt_04_22_…` | All 1,957 ordered subsets of the six events, and all of nine. The expected result comes from the test's own table. |
| RT-04-23 | PASS | `actor_grace.rs`, `grace.rs`: `rt_04_23_…` (4) | A later cause only shortens the time |

## Contracts of P1B-3, step S4

File names are in `crates/orchestrator/tests/`. The [record of the step](phase-1b3-s4-design.md#7-the-three-contracts) says what each one shows.

| Contract | Tests |
|---|---|
| RT-04-01 | `actor_heartbeat.rs`: `rt_04_01_…` |
| RT-04-26 | `actor_lost_events.rs`: `rt_04_26_…`, and the backend's part in `crates/control/tests/events.rs`: `rt_04_26_…` |
| RT-05-31 | `actor_metrics.rs`: `rt_05_31_…` |

## Contracts of P1B-3, step S5

File names are in `crates/orchestrator/tests/`. The [page of these contracts](phase-1b3-s5-contracts.md) has the initial state, times, limits, negative cases, properties and mutants of each one.

| Contract | State | Tests with the reducer | Tests with the actor, in `actor_retry.rs` |
|---|---|---|---|
| RT-02-02 | PASS, was PARTIAL | `stream_model.rs`: `rt_02_02_…` (2) | `rt_02_02_…` |
| RT-03-09 | PASS | `retry_second_review.rs`: `rt_03_09_…` | `rt_03_09_…` (2) |
| RT-06-03 | PASS | `retry.rs`: `rt_06_03_…` (2), `a27_…` (7) | The limit wakes the actor in `rt_02_02_…` |
| RT-06-06 | PASS, completed by the audit | `retry.rs`: `rt_06_06_…` (3); `contract_gaps.rs`: `rt_06_06_…` | `rt_06_06_…` |
| RT-06-07 | PASS | `retry.rs`: `rt_06_07_…` (2) | `rt_06_07_…` |
| RT-06-13 | PASS | `retry.rs`: `rt_06_13_…` (3); `retry_calls.rs`: `cr_52_the_window_…` | `rt_06_13_…`. From the calls of the backend: `actor_starts.rs`: `cr_52a_…`, `cr_52_…`, and `actor_start_properties.rs` (4). It was `PASS` too early before [CR-52](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52). |
| RT-06-14 | PASS | `retry.rs`: `rt_06_14_…` (2), `a14_02_rt_06_14_…`, `a25_…` (6) | `rt_06_14_…` |
| RT-06-15 | PASS | `retry.rs`: `rt_06_15_…`; vectors in `src/retry.rs` | `rt_06_15_…` |

P1B2-P08-02, counted apart from the 122, is `PASS` too: `three_failures.rs` (2) and `actor_three_failures.rs` (3).

## Contracts of P1B-3, step S6

File names are in `crates/orchestrator/tests/`. The [record of the step](phase-1b3-s6-design.md#6-tests) has the times, the limits and the entries of the ADRs (RO, UC, A28).

| Contract | State | Tests with the reducer, in `recovery.rs` | Tests with the actor, in `actor_recovery.rs` |
|---|---|---|---|
| RT-04-04 | PASS | `rt_04_04_…` | `rt_04_04_…` |
| RT-04-05 | PASS | `rt_04_05_…` | `rt_04_05_…` |
| RT-04-06 | PASS, was PARTIAL | `rt_04_06_…`, and `grace.rs` for the first steps | `rt_04_06_…`, and `actor_grace.rs` |
| RT-04-17 | PASS, was PARTIAL | `rt_04_17_…` (26); `ki_18_ki_38.rs`: `ki_38_…` (2) | `rt_04_17_…` (11) |
| RT-04-18 | PASS, was PARTIAL | `rt_04_18_…` (2) | `rt_04_18_…` |
| RT-04-19 | PASS | `rt_04_19_…` | `rt_04_19_uc_10_…` |
| RT-04-20 | PASS | `rt_04_20_…` | `rt_04_20_uc_12_…` |
| RT-04-21 | PASS | `rt_04_21_…` | `rt_04_21_…` |

The part of the backend in RT-04-17 and RT-04-18 is in `crates/control/tests/`: `mock.rs`: `a_late_answer_…` (3), `an_old_operation_never_reports_to_the_new_connection`; `events.rs`: `an_end_counts_only_…`, `a_stale_end_…`; `properties.rs`: `only_the_latest_new_end_is_evidence`. Random runs for all of them: `recovery_properties.rs` (4 tests) and `actor_recovery_properties.rs` (3).

## Partly implemented contracts

| Contract | Tests of the part that exists, in `crates/control/tests/` if no crate is named | Missing |
|---|---|---|
| RT-04-30 | `contracts/tests/redaction.rs`, `mock.rs`: `nothing_of_the_mock_prints_a_secret` | Real adapters, diagnostics and logs |
| RT-02-05 | `orchestrator/tests/geometry.rs`: `rt_02_05_…` | No test is missing. The product keeps input closed if the report of the turn is heard together with its only picture or later, and that is a decision ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). |

## ADR-0002: stream liveness and dispatch

Situations and expected results: [source](adr/0002-static-screen-liveness.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-02-01 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | M4 |
| RT-02-02 | orchestrator | P1B-3 | Reducer, stream model, retry policy | Yes | PASS | M4 |
| RT-02-03 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | M4 |
| RT-02-04 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | M4 |
| RT-02-05 | orchestrator | P1B-2, CR-67 is decided and not fixed | Rotation barrier | Partly | FAIL in some orders of events, by decision ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)) | M4 |
| RT-02-06 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | No |
| RT-02-07 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-08 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | No |
| RT-02-09 | orchestrator | P1B-2 | Stream model | Yes | PASS | No |
| RT-02-10 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | No |
| RT-02-11 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | M4 |
| RT-02-12 | orchestrator | P1B-2 | Stream model | Yes | PASS | No |
| RT-02-13 | orchestrator | P1B-2 | Stream model | Yes | PASS | No |
| RT-02-14 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-15 | orchestrator | P1B-2 | Stream model | Yes | PASS | No |
| RT-02-16 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-17 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | M4 |
| RT-02-18 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-19 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-20 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-21 | orchestrator | P1B-3 | Dispatch policy | Yes | PASS | No |
| RT-02-22 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | No |
| RT-02-23 | orchestrator | P1B-3 | Reducer, stream model | Yes | PASS | M4 |

## ADR-0003: input gate and cleanup

Situations and expected results: [source](adr/0003-input-gate-and-release.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-03-01 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |
| RT-03-02 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |
| RT-03-03 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |
| RT-03-04 | orchestrator | P1B-3 | Scheduler | Yes | PASS | No |
| RT-03-05 | orchestrator | P1B-3 | Scheduler | Yes | PASS | No |
| RT-03-06 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |
| RT-03-07 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |
| RT-03-08 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |
| RT-03-09 | orchestrator | P1B-3 | Actor, recovery | Yes | PASS | No |
| RT-03-10 | orchestrator | P1B-3 | Actor, recovery | Yes | PASS | No |
| RT-03-11 | orchestrator | P1B-2 | Input gate, cleanup | Yes | PASS | No |

## ADR-0004: control contract

Situations and expected results: [source](adr/0004-control-contract-amendments.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-04-01 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-02 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-03 | `control`, orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-04 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-05 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-06 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-07 | `control`, orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-08 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-09 | `control`, orchestrator | P1B-2 | Reducer | Yes | PASS | No |
| RT-04-10 | `control`, orchestrator | P1B-2 | Reducer | Yes | PASS | No |
| RT-04-11 | `control`, orchestrator | P1B-2 | Reducer | Yes | PASS | No |
| RT-04-12 | `control`, orchestrator | P1B-2 | Reducer | Yes | PASS | No |
| RT-04-13 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-14 | `contracts`, orchestrator | P1B-2 | Queue entry, reducer events, effects | Yes | PASS | No |
| RT-04-15 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-16 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-17 | `control`, orchestrator | P1B-3 | Actor | Yes | PASS | W tests, P4B |
| RT-04-18 | `control`, orchestrator | P1B-3 | Actor | Yes | PASS | W tests, P4B |
| RT-04-19 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-20 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-21 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-22 | `control`, orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-23 | orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-24 | `control`, orchestrator | P1B-2 | Reducer | Yes | PASS | No |
| RT-04-25 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-26 | `control`, orchestrator | P1B-3 | Actor | Yes | PASS | No |
| RT-04-27 | `control`, orchestrator | P1B-2 | Reducer | Yes | PASS | No |
| RT-04-28 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-29 | `contracts`, `control` | P1B-1 | None | Yes | PASS | No |
| RT-04-30 | `contracts`, adapters, diag | P1B-4 | Diagnostics. Each adapter repeats it. | Partly | PASS for the part | No |

## ADR-0005: geometry and validation mode

Situations and expected results: [source](adr/0005-geometry-sources.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-05-01 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-02 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-03 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-04 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-05 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-06 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-07 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-08 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-09 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-10 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-11 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-12 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-13 | orchestrator | P1B-4 | Snapshot, scheduler | No | UNVERIFIED | No |
| RT-05-14 | orchestrator | P1B-4 | Snapshot, scheduler | No | UNVERIFIED | No |
| RT-05-15 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-16 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-17 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-18 | orchestrator | P1B-2 | Transform validity | Yes | PASS | W4 |
| RT-05-19 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-20 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-21 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-22 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-23 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-24 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-25 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-26 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-05-27 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-28 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-29 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-30 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-31 | orchestrator | P1B-3 | Heartbeat | Yes | PASS | No |
| RT-05-32 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-33 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |
| RT-05-34 | orchestrator | P1B-2 | Geometry snapshot | Yes | PASS | No |

## ADR-0006: session and retries

Situations and expected results: [source](adr/0006-session-derivation.md#required-regression-tests).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-06-01 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-02 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-03 | orchestrator | P1B-3 | Retry policy | Yes | PASS | No |
| RT-06-04 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-05 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-06 | orchestrator | P1B-3 | Retry policy | Yes | PASS | No |
| RT-06-07 | orchestrator | P1B-3 | Retry policy | Yes | PASS | No |
| RT-06-08 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-09 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-10 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-11 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-12 | orchestrator | P1B-2 | Session derivation | Yes | PASS | No |
| RT-06-13 | orchestrator | P1B-3 | Retry policy | Yes | PASS | No |
| RT-06-14 | orchestrator | P1B-3 | Retry policy | Yes | PASS | No |
| RT-06-15 | orchestrator | P1B-3 | Retry policy | Yes | PASS | No |

## Rules across records

Situations and expected results: [source](spec-amendments.md#rules-across-several-records).

| Test | Responsible | Phase | Needs | Implemented | Execution | Device check |
|---|---|---|---|---|---|---|
| RT-X-01 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-02 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-03 | orchestrator | P1B-4 | All of P1B-2 and P1B-3, with [ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md) (CR-58) | No | UNVERIFIED | No |
| RT-X-04 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-05 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-06 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
| RT-X-07 | orchestrator | P4B. All but the stop during validation in P1B-4. | All of P1B-2 and P1B-3, validation mode | No | UNVERIFIED | No |
| RT-X-08 | orchestrator | P4B | Validation mode | No | UNVERIFIED | W4 |
| RT-X-09 | orchestrator | P1B-4 | All of P1B-2 and P1B-3 | No | UNVERIFIED | No |
