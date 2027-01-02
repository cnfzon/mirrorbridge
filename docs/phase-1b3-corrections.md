# Corrections after the integration review of P1B-3

Master Tasks 007.6.3 and 007.6.3.1, 2027-01-01. They correct findings of the [integration review](phase-1b3-integration-review.md) on top of `main` at `36eee6d` ([pull request 15](https://github.com/cnfzon/mirrorbridge/pull/15)).

**The correction B6 was withdrawn before the merge** under Master Task 007.6.3.1, because it could send a tap to the wrong end of the phone. [Section 10](#10-corrections-before-the-merge-master-task-007631) has that story, what was found with it, and every test that changed. Sections 1 to 9 say what is true now, and name what was true before.

Everything here was tested with the mock and virtual time. **Nothing is evidence about an iPhone, a receiver, Windows or a real backend.** All of that stays `UNVERIFIED`.

## 1. Result

| Ruling | Finding | What was wrong | Correction | Record | Tests |
|---|---|---|---|---|---|
| B1 | CR-57, KI-46 | An `Up` that was refused at its place in the rate limit closed input, and nobody had written down which backend still holds the button | `settle` records the origin of the release on every way from open to closed, before anything else changes it. An origin that exists already is never overwritten. | No ADR, because [ADR-0012](adr/0012-release-ownership.md) already asks for it | `release_owner.rs`, `cr_57_…` |
| B2 | CR-61, KI-50 | A closed event channel, or a `disconnect()` that fails, counted as a closed link | Such a link is closed once more. A backend object whose `disconnect()` failed is never used again. | [ADR-0030](adr/0030-close-the-old-control-link.md) | `old_link.rs`, `cr_61_…` (2) |
| B3 | CR-58, KI-47 | A release without an answer on a locked phone used up all ten attempts in 83.5 s | The release waits for the unlock on its connection, without a start and without a charge | [ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md) | `lock_wait.rs`, `retry_properties.rs` P21, `cr_58_a_release_that_times_out…` |
| B4 | CR-56, KI-45 | One lost answer of the check that completes path A ended the original connection | This one check may fail twice in a row, like a heartbeat | [ADR-0032](adr/0032-the-check-that-completes-path-a.md) | `path_a_checks.rs`, `cr_56_…` |
| B5 | KI-42, CR-63, KI-52 | After a reported end, a release that failed once was never repeated, and a key stayed down for good | At most two repetitions on the same connection, each after new evidence. The state has a flag of its own for it. | [ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md) | `release_retries.rs`, `ki_42_…` (2) |
| B6 | CR-67, KI-56 | The picture of a turn does not count if the state hears of both at once | **None: withdrawn.** The rule is the one of `36eee6d` again. Input waits for the next picture, in every mode. | [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md), which supersedes [ADR-0034](adr/0034-evidence-of-a-turn.md) | `stale_picture.rs`, `mode_changes.rs`, `turn_evidence.rs`, `turn_properties.rs`, `turn_once_properties.rs`, `cr_67_…` |
| — | CR-70, KI-64 | A turn that the old link reported while the user left it was dropped | The old link closes before the next connection gets its number, and its last report is read | No ADR. It changes a sentence of the [S5 design](phase-1b3-s5-design.md#the-old-link) and no contract. | `stale_picture.rs`, `old_link.rs`, `retry_properties.rs` |

`corrections_together.rs` runs the corrections against each other, for example a silent end during the wait for the unlock.

- **Contracts:** 101 `PASS`, 2 partly, 19 not implemented, of 122, as before these corrections. RT-02-05 was `PASS` while ADR-0034 was in force and is `PARTIAL` again.
- **Tests that were ignored:** 17 before, 8 now. One of them was removed with the consent of the maintainer, see [below](#the-test-that-mixes-two-faults).
- No change of the specification, of a frozen interface, of CI, of a time limit, of a seed or of the number of random cases.
- P1B-3 is not declared complete here. That is a decision of the maintainer.

## 2. The 17 tests that failed on `36eee6d`

All 17 were run on the unchanged baseline first, and all 17 failed for the reason that they name. "Resolved" means that the `#[ignore]` is gone, nothing else in the test changed, and every test run includes it.

| Test | Class | Failed with | Now |
|---|---|---|---|
| `cr_56_one_lost_answer_does_not_give_up_path_a` | Defect | One `disconnect()` on a connection that works | Resolved (B4) |
| `cr_57_a_refusal_at_its_place_still_owes_the_release` | Defect | "the first backend still holds the button" | Resolved (B1) |
| `cr_58_a_release_that_times_out_on_a_locked_phone_uses_no_retry` | Defect, two accepted records disagreed | 10 starts while the phone was locked | Resolved (B3) |
| `cr_58_the_unlock_brings_control_back` | **Its premise does not hold** | `Failed`, "only the lock was in the way" | **Removed** (ruling C5 of 007.6.3.1), [see below](#the-test-that-mixes-two-faults) |
| `cr_59_a_second_sender_needs_its_own_confirmation` | Defect in the contract | `TargetUnconfirmed` is missing | Ignored, waits for [ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md) |
| `cr_60_one_lost_probe_request_does_not_end_all_probes` | Choice of a policy (S1) | One request in a minute | Ignored, [design](#cr-60-a-request-for-a-probe-that-nobody-serves) |
| `cr_61_a_link_with_a_closed_channel_is_disconnected` | Defect | No `disconnect()` | Resolved (B2) |
| `cr_61_a_disconnect_that_fails_once_does_not_end_control` | Defect | `Failed` | Resolved (B2) |
| `cr_62_an_old_orientation_does_not_close_relative_input` | Choice of a policy, ADR-0005 says two things | `GeometryPending` stays | Ignored, [design](#cr-62-an-old-orientation-and-a-both-backend) |
| `cr_64_a_receiver_that_ends_before_a_sender_came_is_noticed` | Gap in the port contract of P2 | Nothing happens | Ignored, P2 |
| `cr_65_a_click_made_before_the_loss_was_known_is_not_sent` | Defect of a rule of S2, safety | The click is sent 300 counts away | Ignored, [design](#cr-65-a-click-after-a-lost-movement), 007.6.4 |
| `cr_66_a_late_loop_does_not_blame_a_probe_that_was_never_sent` | Defect, safe side | Input closes once | Ignored, P2 |
| `cr_67_the_picture_of_a_turn_counts_when_the_report_is_heard_with_it` | Defect, and its correction was unsafe | `GeometryPending` stays | **Not met, by decision.** Its body is unchanged and runs in every test run with `#[should_panic(expected = …)]`, so it says itself that it fails. |
| `ki_42_a_key_is_not_held_for_ever_after_one_failed_release` | Defect | A key is down for an hour | Resolved (B5) |
| `ki_42_the_unlock_starts_the_release_again` | Defect | No release after the unlock | Resolved (B5) |
| `ki_44_a_phone_without_a_picture_cannot_be_confirmed` | Choice of a policy, direction decided | The confirmation is taken | Ignored, waits for ADR-0029 |
| `ki_44_no_question_about_the_past_without_a_picture` | The same | The question is offered | Ignored, waits for ADR-0029 |

Together: 7 resolved, 1 decided and not met, 1 removed, 8 still ignored (CR-59, CR-60, CR-62, CR-64, CR-65, CR-66 and twice KI-44). No test got a new `#[ignore]`, and no hash was changed to hide a failure.

### The test that mixes two faults

`cr_58_the_unlock_brings_control_back` plans 20 releases that hang, locks the phone for 200 s, and then expects that control is not `Failed` ten minutes after the unlock. The unlock does not remove the hangs that are left.

| | Hangs during the lock | After the unlock | Starts during the lock | End |
|---|---|---|---|---|
| `36eee6d` | 11, on 11 connections, the last one after 83.5 s | 0 | 10 | `Failed`, and the unlock changes nothing |
| Now | 1 | 11: one repetition here and one for each of ten attempts | 0 | `Failed`, because the fault outlasts the lock |

So its last line asks for control that never gives up although every release fails. ADR-0031 and the retry budget exclude that. The maintainer agreed to remove it. Its source, its failure on `79a930d` and the comparison are kept with the evidence of the task (`evidence/cr-58/`). Two tests stand for the two halves:

| Test in `lock_wait.rs` | Fault | Expected, and measured |
|---|---|---|
| `a_fault_that_ends_with_the_lock_costs_nothing` | Only while the phone is locked, for 1 s to 1 h, with each of the three errors | No start and no charge. After the unlock one release, one good check, `Ready`, and a command is sent. |
| `a_fault_that_outlives_the_lock_uses_up_the_retries` | Also after the unlock | No charge during the lock. Then one repetition and ten charged attempts, and `Failed`. Only the user goes on. |

`the_planned_hangs_of_cr_58_outlive_the_lock` counts each of the 20 hangs with its connection and its time. All three run in every test run. The rules for a locked phone did not change with it.

## 3. Older tests that changed

| Test | Before | Now | Why |
|---|---|---|---|
| `cleanup.rs` `p1b2_p08_02_several_failure_signals…`, `heartbeat.rs` `p1b2_p08_02_a_lost_heartbeat…` | One kind of end: the channel closes without a report, and no `disconnect()` is expected | Two kinds in the same six orders. With a reported end the old expectation is unchanged. With a silent end exactly one `disconnect()`. | The old input could not tell the two apart (ADR-0030) |
| `recovery.rs`, three tests `rt_04_17_…` in which the release after the report fails | The release fails once | Both repetitions fail too, and then the same assertions as before | ADR-0033 repeats the release, so one failure is no longer the end |
| `actor_recovery_properties.rs`, A3 | The judge knows one release after a report | It also knows up to two repetitions, each after new evidence | ADR-0033 |
| `actor_properties.rs` `an_hour_of_faults_replays_to_the_same_trace` | `0x7074F1BFD83DEFB1` | `0x518D3CC6315B73EA` | [Traces](#5-traces-and-recorded-values) |
| `scenarios.rs` `a_recorded_trace_is_the_same_on_every_platform` | Effects `0x4EAF999A373CD3CE`, effects and state `0x1FED41BDB0C7B955` | The same effects. Effects and state `0x5093A03F2D7F6327`, the value from before CR-67 was touched. | The state has new private fields |
| The five tests of the [table for CR-70](#older-tests-that-changed-for-cr-70), and the recorded hour of mixed faults | | | The old link closes first |

No other assertion, case, seed or limit of a test from before these corrections changed.

## 4. Bounds

| What | Bound | Reached in a test |
|---|---|---|
| Repetitions of a release on one connection, for ADR-0031 and ADR-0033 together | 2, `[ASSUMPTION]` | Yes, and then an hour without another call |
| Calls of `release_all` in one request | 3: the first one and two repetitions | Yes |
| Starts and charges while control waits for the unlock | 0 | Yes, for 1 h |
| Calls to the phone while control waits | One heartbeat per second | Yes |
| The wait itself | No time limit while the phone answers. It ends with the connection, with three failed heartbeats, with a loss that no check can explain, or 5 s after the first of several losses without an answer. | Yes, each |
| Failures of the check that completes path A | 2 in a row, the third ends the connection | Yes |
| `disconnect()` for a link that ended silently | 1, with its limit of 800 ms and the limit of `UserStop` | Yes |
| Memory of the new rules | A fixed number of fields: one counter, a few times and flags. No list and no queue. | By the types |
| New timers | None. Every repetition starts with an event of the connection. | Yes |

## 5. Traces and recorded values

Each difference was looked at, process by process, against the output of `36eee6d`.

| Recorded value | Difference |
|---|---|
| The hour of faults with the actor | First a `Disconnect` after a channel that closed silently (ADR-0030, value `0x6BBF9C290910D47C` at that commit). Then a release that waits for the unlock in the place of reconnects (ADR-0031). Nothing after that changed anything in it, CR-70 included: the actor always made the two calls one after the other. |
| The hour of mixed faults without the actor, `0xF891F6C54D7050B1` before and `0xC086C6776615D87B` now | 24 times the user retries or chooses while a link is open. `Disconnect` and `Connect` came in one transition, and now `Connect` follows 20 ms later, when the model has closed the link. Everything that differs comes after one of these, and the number of connections, receivers and new budgets is the same. |
| Effects of the recorded scenario | None |
| State of the recorded scenario | Only new private fields and their values: what is known about a repetition, and the sign of a silent end. No field that existed before has another value. |
| `an_hour_replays_to_the_same_trace` and the other recorded runs | None |

## 6. Mutation tests

Each mutant changes one rule of the corrections by hand, in a copy outside the repository. It is killed if a test fails. The stages are first the file of the correction, and then the other files that touch the same rule. CI does not run mutants, and they are not in the repository.

| Run | At | Mutants | Killed | Survived | Then |
|---|---|---|---|---|---|
| 1 | `c444041` | 102 | 79 | 23 | Two are equivalent. The others showed gaps in the tests and got tests, or belonged to a rule that the review removed. |
| 2 | `eaea86a` | 103 | 96 | 7 | Two are equivalent. The other five got tests, one of them only in run 3. |
| 3, first the new rules, then all | `631ec38`, `63b26ef` | 23 and 123 | 19 and 119 | 4 and 4 | `T13` and `O4` again. One more belonged to a rule that changed, and the others got tests. |
| 4, the rule of CR-67 | `937e0bf` | 41 | 39 | 2 | Both are equivalent |
| 5, the same with everything that is remembered | `7a6a885` | 67 | 56 | 9 | `T13` again. The others got tests. Two more mutants did not fit the code and ran again. |
| 6, what survived and what the last change touches | `fd708b7` | 15 | 14 | 1 | It got a test |
| 7, the wait for the unlock and the owner of a release, after the last change of these rules | `9f4fdc0` | 43 | 42 | 1 | `O4` again |
| 8, after B6 was withdrawn: the rule for pictures and the positions, and then B1 to B5 again | `1334f0f` | 26 and 86 | 26 and 85 | 0 and 1 | `O4` again |
| 9, the rule of CR-70, and then all of run 8 again on the final product | `dc45712` | 13 and 112 | 11 and 111 | 2 and 1 | `C7`, `C8` and `O4`, all equivalent |

The mutants of ADR-0034 (`T…`) went with its code. Run 8 includes the five that the task asks for, and the tests kill each of them: the shortcut of ADR-0034 is back, `Both` passes the barrier, only the last direction counts, a refused command is sent later, and positions stay closed for ever.

**What survives changes nothing that can be seen:**

- `O4`, "the causes are not settled again after the last number of a counter". In both ways that lead there, the missing release is among the causes already. The line stays as a protection.
- `C7`, "the cleanup of the old connection goes on while its link closes". The state leaves a link only when no release runs, so there is nothing to end. The next connection does the same again.
- `C8`, "an automatic start closes the old link too". Every automatic start finds the link closing already, because the state has closed it in the transition that ended the connection.

## 7. Reviews

**There was no human review in this task.** The reviewers were AI contexts that got a clone without the conclusions of the author, wrote their own probes, and could not change the repository.

| Round | At | Findings that changed the product |
|---|---|---|
| 1, several contexts, each with its own part | `c444041` | **P0:** the first rule of CR-67 let a later reading "follow" its picture for 2 s, and a half turn looks the same, so a tap went to the wrong end of the phone. The rule was removed. Also an unlock from before the failure and a check from before a loss that counted as new evidence, a hint that was lost with the connection, and the clock of the five minutes. |
| 2, several contexts, and the supplement of ADR-0029 | `eaea86a` | A barrier that ended without a snapshot blocked the next picture as well (closed for good on a static screen). A wait without an end if events go on missing. Ten points about the supplement of ADR-0029. |
| 3, one context | `631ec38` | **P0 by its effect, rare:** the correction of round 2 took a picture from *during* that barrier, and the readings had contradicted it. Now a picture has to arrive after the last such reading. Also a barrier that ends ambiguous, and the limit for missing events (5 s and not 3 s). |
| 4, one context | `63b26ef` | A regression of round 3: health checks that are all refused with `DeviceLocked` did not end the count of missing events, so a healthy wait ended hours after an old loss. An open end of round 2: in `Both`, the next picture brought no positions. **New, and older than this task:** [CR-68](#cr-68-a-report-that-explains-two-readings), which is not corrected, because the rulings do not cover it. |
| 5, the same context | `3462e7d` | **P1:** the correction of round 4 let the picture count a second time after a barrier in vain. In `Both` that opened the wrong end after a half turn that nobody reports. Removed: input stays closed until the next picture. |
| 6, the same context | `937e0bf` | The same through four other ways: the link ends, the barrier begins again, the window was minimized, or relative input had opened first. Now the picture of a turn gives positions **once**. |
| Own random test with a model of the phone, `turn_once_properties.rs` | `08e4814` | The checks of a backend that had only relative input were never compared, so a second turn that they had read was forgotten |
| 7, the same context | `265256e` | The same through five kinds of answers that the state cannot use, for example one that is too old. Now it remembers every answer that it waited for. |
| 8, the same context | `7a6a885` | The same with a value from the future, which needs a wrong clock. Corrected. Three cases in which one slow turn looks like two and input waits for the next picture: kept on the safe side, see the [limits](adr/0034-evidence-of-a-turn.md#limits). Two parts of the rule had no test. |

Rounds 5 to 8 were all about CR-67. Each of them found a story in which a tap went to the wrong end, and each such story has a half turn that no event reports. All of these stories stay closed on `36eee6d`, because there the picture never counted. What was left then, the same half turn before the state had heard the new direction, was called a limit of ADR-0034 that lasts for one interval of the checks at most. **That was wrong.** The external review of the pull request showed that it lasts until the next picture. [Section 10](#10-corrections-before-the-merge-master-task-007631) has the reviews after that.

Each confirmed finding first got a test that failed. Findings that were limits of an accepted record are in the ADRs and in [KI-58 to KI-62](known-issues.md).

## 8. Design for the next round

Nothing in this part is implemented. The supplement to [ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md#supplement-the-proof-that-a-picture-was-shown) is in that record, which stays `Proposed`.

### CR-65: a click after a lost movement

A relative backend moves the pointer by distances. If one distance is lost, everything that the user aimed with it goes to another place. Three moments have to be kept apart:

| Moment | Who knows | What is still wrong |
|---|---|---|
| **Found.** The actor sees that a movement is too late, or that there was no room for it. | The state | Presses that wait behind it, and presses that are on their way |
| **Read.** The window reads that in the snapshot. | The window | The user has not seen it. A press that was made in the same moment is aimed with the old distance. |
| **Steered again.** The user moves the pointer after that, by the picture, or presses again after the window said that a press was not sent. | The user | Nothing |

**Proposal: a number and no time.**

1. The state counts the losses of a control epoch and shows the number in the snapshot.
2. The window puts a number on every command: the last loss after which the user has steered again. It takes the new number with the first movement that was made after it had read of the loss, or with the first press that was made after it had read that a press was refused for this reason.
3. The state refuses a command that **depends on the place of the pointer** if its number is not the newest one: pressing a button, a tap, a scroll or a drag without a position, in `Relative`, or relative commands of `Both`. It checks that when the command comes in and again right before it is sent.
4. The refusal has a reason of its own, so that the window can say why nothing happened.

**What is never refused for this reason:**

- **`Up`, and every release and cleanup.** If the `Down` was sent, its `Up` is sent with any number. If the `Down` was refused, nothing is pressed, and its `Up` follows it into the refusal, as today.
- A movement. It is what ends the state, and it cannot press anything.
- Absolute commands. They carry their own position, and the geometry epoch protects them.
- `UserStop`, `RetryControl` and the answers of the user.

A drag whose movement is lost ends with a release, as today (specification, 3.7).

**Why no time.** The review had proposed to refuse a press that was made before the loss was reported. A separate model went through every order of up to 7 steps (move, press, work, work too late, read), with equal and different times, and with a command that is still on its way:

| Rule | Bad presses sent | Good ones refused | First example |
|---|---|---|---|
| Today: what waits behind it | 399,808 | 0 | Lost, and the press comes a moment later |
| Made before the actor found the loss | 264,016 | 304 | The press is made after that, and the window does not know yet |
| Made before the window read of it | 36,544 | 672 | The window has read it, and the user presses 1 µs later |
| Number that the window has read | 61,824 | 0 | The same |
| Number after the user steered again | 0 | 0 | |

The last row is right by definition, because the model calls a press good once the user has steered again. The value of the model is in the other rows: no comparison of times can do it, also not with equal times handled in either way, and the number that the window has merely read is not enough either. Two queues make no difference for the number, because it travels with the command. This is no test of an implementation.

**What limits it:** one number in the state and one in each command. It is no field of the frozen `CommandEnvelope`: `Event::Command` can carry it beside the number of the input. The number starts again with each control epoch, and a command of an old epoch is refused anyway.

**The user can get stuck?** No. One movement is enough, and a second press as well. Nothing waits for a picture, because a static screen sends none.

**Tests to write:** a loss in the queue, at the entry and in the inbox; the press before, in and after the transition that finds the loss, each with the same microsecond; the press in the same batch before and behind the loss; a press on its way while the window reads; `Down` sent and then the loss, with `Up` before, at and after it; a refused `Down` with its `Up`; two losses in a row; a loss during a drag, with one cleanup; a reconnect; `Absolute` unchanged; a property with a judge that knows what the user has seen. `cr_65_…` stays as it is.

### CR-60: a request for a probe that nobody serves

Supported in principle: ask again with a new ID after 1,000 ms. Before that, three things have to be settled.

| Question | Proposal |
|---|---|
| The old request is sent late | A request replaces the one before it. The adapter keeps one place, so it cannot send both. If the old one is on its way already, its `ProbeSent` has an ID that the state has given up. It is ignored and counted, as today. |
| The old answer arrives | Ignored by its ID. It would be true evidence, and not using it is the safe side. **The adapter has to recognize an answer by an identifier in the message of the phone.** If the protocol has none, an answer to the old probe could count for the new one and make the evidence younger than it is. Then no second request is allowed before the first one is settled. `[VERIFY_ON_DEVICE]` |
| At most one waits (ADR-0002, point 6) | In the state that stays true: the old one ends in the transition that makes the new one. On the network, two can be on their way for a moment, at most one for each 1,000 ms. |
| The report and the limit in one transition | The report wins if the probe was sent before the limit. Otherwise a slow loop would throw a good probe away. |
| How often | At most one each second. **To decide:** after how many in a row does the state call the receiver broken? Five are proposed, which is 5 s. Then the reconnect of ADR-0014 follows, under its budget. |

`an_unserved_request_is_not_repeated` from S1 then expects the limit of 1,000 ms. That changes a decision of S1, so it needs an ADR.

### CR-62: an old orientation and a `Both` backend

Supported in principle: only the relative part goes on.

1. After the third repeated read with an old time, the barrier goes on with "orientation unknown", and the metrics of that answer do not count either, because nothing says that they are newer.
2. `Both`: a snapshot without a transform. Relative commands open. Absolute ones are refused with `StaleGeometry` before any I/O, as for every missing transform.
3. `Absolute`: `GeometryPending` stays, as the row RT-05-09 says.
4. The condition for the picture stays. An old orientation never makes an old picture good.
5. The next check that brings a fresh orientation starts the barrier again. Another old one changes nothing, so there is no loop. **This point is for `Absolute` too:** today a barrier that has given up stays closed for good, also if every later reading is fresh and new pictures come (measured: 240 pictures in 60 s, on `36eee6d` and now).

ADR-0005 says two things here, so a short ADR has to say that RT-05-09 speaks about positions. The number of reads in its test changes. `cr_62_…` stays as it is.

### CR-68: a report that explains two readings

**New**, found by the fourth review. It is in the code since P1B-2 and was reproduced on `36eee6d`. It needs a half turn that the backend does not report, so it belongs to [KI-33](pre-device-safety.md#3-turns-that-nobody-reports-ki-33), and no real input at a position is allowed before that is answered. But here the state has **read** both directions and still opens with the second one.

The phone turns, the report and the picture come, and a reading says landscape left. Then the phone makes a half turn without a report and without a picture. The screen still shows landscape left.

| # | What begins the barrier again | Today |
|---|---|---|
| 1 | The window is resized or gets another scaling before the second reading | Opens with landscape right, and a tap goes to the wrong end |
| 2 | Control connects again | The same |
| 3 | The metrics were missing and come back | The same |
| 4 | The window was minimized, and only heartbeats read the phone | The same |
| 5 | A picture from after the first reading is heard after the half turn | The same |

**Three more orders,** found by the first review of 007.6.3.1, need no barrier that begins again, and are the same on `36eee6d`:

| # | What happens | Today |
|---|---|---|
| 6 | A check reads the first direction while the barrier still waits for its 50 ms. Then the phone turns, and the barrier reads the other direction twice. | Opens with the second direction |
| 7 | Only checks read both directions, while the backend has no positions, and then it gets them | The same |
| 8 | The window is minimized from the start, and only checks read the phone | The same |

**Cause:** "the control side has reported a change, so a different reading is no surprise" holds until a snapshot is committed, and not only for the first reading after it. A barrier that begins again also forgets what the one before had heard.

**Proposal:**

1. A report explains one change of the direction. The reading that shows it uses the report up.
2. What was read before a barrier begins again stays known, so a different direction after it asks for a new picture.
3. While no barrier can begin (no visible window, or only the user can go on), a check that reads another direction than the one before asks for a new picture as well.

Input then stays closed until the next picture, which is the rule of KI-31. The clarification belongs to ADR-0005, point 3. **The simple version is not enough:** a throw-away change ("a half turn is only explained by a report that was heard after the last reading of the direction") closed rows 1, 2, 3 and 5. But then the next picture did not always open input any more, which `turn_properties.rs` (G4) noticed. Row 4 was not tried. What the state remembered for ADR-0034 (the last answers with their times) is gone with it, so the correction has to bring its own. It needs its own design and its own review. **Ruling of 2027-01-01:** it has to keep a contradicting direction that was read, across barriers.

**Tests to write:** the eight rows in `Absolute` and `Both`, with and without a picture afterwards; the same with a report of the half turn; RT-02-05 unchanged. The reproductions of the reviewer are kept with the evidence of the task.

### CR-64 and CR-66

Both wait for the contract of the receiver in P2, as decided. They stay open as KI-53 and KI-55, and their tests stay ignored.

## 9. Proposal for Master Task 007.6.4

The maintainer set the order CR-65, CR-68, CR-62 on 2027-01-01. Nothing of it is authorized yet.

**Smallest scope:**

1. CR-65, because it is the only open finding that can send input to a wrong place with an adapter that keeps its contract.
2. CR-68, because a position can be at the wrong end of the phone although the state has read the right one. It needs a half turn that nobody reports.
3. CR-62, with its short ADR, for `Both` and for a barrier that has given up. It is in the same file as CR-68. It may only open relative input.

**New since that ruling:** CR-71 ([KI-65](known-issues.md)), a turn that is reported during a `connect()` that does not succeed. Its effect is the one of CR-68, and it needs no turn that nobody reports. Recommended together with CR-68.

**Possible, but not needed for the rest:** CR-60 with its ADR. It needs the answer about the limit, and its worth shows only with a receiver.

**Not in it:** ADR-0029, because its first part is a field of the port contract of P2; CR-64 and CR-66; anything of P1B-4.

| # | Question | Recommendation | Ruling of 2027-01-01 (007.6.3.1) |
|---|---|---|---|
| 1 | CR-68: correct it in 007.6.4, before the other points of KI-33? | Yes. It removes cases in which the state already had the evidence, and it does not replace the conditions of KI-33. | Second in the order |
| 2 | `cr_58_the_unlock_brings_control_back` asks for a fault that outlasts the lock and for control that never fails. [ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md) and the retry budget exclude that. | Accept the two separate tests in its place and remove it | Yes, done |
| 3 | KI-58: may a check that has to prove something also fail twice while a release waits on that connection? | Yes, with its own ADR, before a backend that reports ends | First the proposal of a narrow ADR: only a passing failure while the original connection still owes a release. The first check of a connection, authorization, a lost link and a lock are judged apart. |
| 4 | KI-60: a new connection whose first release fails during a lock, before it has said that the phone is locked. Shall it wait too? | Not now. It needs a proof that the phone is locked, and the first health check of a connection could give it. Decide with the first adapter that reports a lock. | Waits for that adapter. KI-61 is tracked. |
| 5 | The assumptions of this round: two repetitions of a release (ADR-0031, ADR-0033), and 5 s until events that go on missing end the wait (ADR-0031) | Keep them for the mock phase, and measure with the first backend (P4A, P4B) | Yes |
| 6 | The supplement of ADR-0029: source generation and receipt | Accept it with the port contract of P2 | The direction is confirmed, and the ADR stays `Proposed`. What counts as acceptance is settled before step 3 of P1B-4, and the port contract together with P2. |
| 7 | CR-65: does a lost movement also stop text and keys? They go to the focus, and a refused click does not move the focus. | Yes for the first key after a refused press, no otherwise | Open. CR-65 has to keep apart what the window knows and whether the user has steered again, and to keep every release that is needed. |
| 8 | CR-60: five unanswered requests in a row, and then? | Reconnect under the budget | Open |
| 9 | PP-23: a backend that changes its abilities without a new `capability_revision` | End the connection as soon as it is seen. Today input closes, and the release stays with its origin. See the [proposal](spec-amendments.md#pending-proposals). | Open |
| 10 | CR-71, and CR-69 ([KI-63](known-issues.md)) | CR-71 with CR-68. CR-69 at the latest with the first adapter that reads a direction. | New |

## 10. Corrections before the merge (Master Task 007.6.3.1)

An external AI review of [pull request 16](https://github.com/cnfzon/mirrorbridge/pull/16) at `79a930d` showed a tap that goes out on a picture from before the report of a turn, also 60 s and 60 health checks later. The maintainer held the merge back. The rulings: safety first, B1 to B5 stay, and B6 is narrowed or withdrawn.

### CR-67A and CR-67B: positions from an old picture

`review16.rs` from the appendix of the task ran with Rust 1.100.1 on both fixed versions and on the corrected one. Each cell is six sessions: `Absolute` and `Both`, each with 300 ms, 4 s and 60 s.

| Situation | `36eee6d` | `79a930d` | Now |
|---|---|---|---|
| One turn to the left, one picture | 0 of 6 | 6 of 6 | 0 of 6 |
| One turn to the right, one picture | 0 of 6 | 6 of 6 | 0 of 6 |
| To the left, and then half a turn that nobody reports | 0 of 6 | **6 of 6, wrong end** | 0 of 6 |
| The same, and a picture after it | 6 of 6 | 6 of 6 | 6 of 6 |

The reducer and the actor see the same events in the second and the third row, with the same numbers and times. [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md) has the list of what they can see, and why no longer wait and no further reading can tell the two apart.

The correction came in two steps, and only the second one is right:

1. **CR-67A.** Backends with positions wait for a picture from after the report. Relative input kept the shortcut, because it cannot send a place.
2. **CR-67B.** Three reviews found eleven orders in which that exception leaves something behind for the positions that the same session gets later. Two corrections of it each left a hole. So nothing of the shortcut is left: `geometry.rs` is the file of `36eee6d` byte by byte.

**What the withdrawal keeps and what it takes.** The task asks to keep the checks that B6 had added around old evidence. They guarded the shortcut: how old the picture of a turn may be, which answers contradict it, and that it counts once. Without the shortcut no picture from before the report counts at all, so each of them is included in the one rule that is left. Their tests stay and run.

**What it costs** is in [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md#what-it-costs): one more picture for each turn whose report comes no earlier than its picture, and on a static screen that can last.

### CR-70: a report of the link that the user leaves

Found by the fourth review of this task, in a story in which the backend reports **every** turn. The phone is locked. It turns to the left, with a report and a picture after it, and the barrier has not ended yet. The user retries. The state takes the next control epoch at once, while the actor still closes the old link. The phone turns to the right, and the old link reports it with the old epoch. The state drops it, as RT-06-10 asks. The next connection reads landscape right, the first report seems to explain that, and the picture of landscape left gives positions.

| Story, `Absolute` and `Both` | `36eee6d` | `79a930d`, `1334f0f` | Now |
|---|---|---|---|
| Locked, and the user retries | Wrong end | Wrong end | Closed until the next picture |
| The same, and a release waits for the unlock: 240 sessions in each mode | 0 of 480 wrong | **480 of 480 wrong** | 0 of 480 wrong |
| The user chooses another backend of the same phone | Wrong end | Wrong end | Closed until the next picture |
| Each of them without the second turn | Right place, without a new picture | The same | The same |

The defect is older than these corrections. But ADR-0031 keeps a link open that had ended on `36eee6d`, so it made the defect reachable in one more situation. That is a new position from an old picture, which the first ruling of this task excludes, and so it is corrected here.

**Correction.** The state asks for the end of the old link and keeps its epoch until that has come. Only then it takes the next epoch and connects. An automatic reconnect has always done that. The actor also reads the channel once more when `disconnect()` has answered or is given up, because a report of that last moment went away with the channel.

**What does not change:** an event of an old epoch still changes nothing. The backend gets the same calls at the same times, because the actor makes one call at a time. A stop keeps its limit. An `OperationEnded` that the old link still reports ends no doubt without the release and the check after it.

**What it costs:** what a phone reports while the user leaves it counts until its link is closed, at most 800 ms longer than before. So a turn in that time asks the next phone for one more picture, and a lock stays until an unlock is reported, as it is for everything that was heard before the choice. Input is only closed longer and never opened.

#### Older tests that changed for CR-70

| Test | Before | Now |
|---|---|---|
| `bounds.rs` `only_the_last_choice_of_a_batch_connects` | One `Connect` | No `Connect` before `Disconnected`, and then the same one |
| `fix_review.rs` `a_failed_call_can_show_a_lock_too`, `a_locked_connection_counts_before_the_end_of_its_channel` | The choice alone begins the attempt that fails | The old link answers `Disconnected` first. The assertions are the same. |
| `retry_calls.rs` `ki_39_the_user_acts_in_the_turn_of_the_timeout` | `Connect` at once after a choice | No `Connect` before `Disconnected`, for every action. The assertions after it are the same. |
| `retry_second_review.rs` `bad_news_count_before_a_retry_of_the_same_batch` | The number of `Connect` at once | None at once, and the same number after `Disconnected` |
| `support/judge.rs`, used by every retry property | `Disconnect` and `Connect` in one moment are right for the user | Never right. With the defect put back, 7 of the 16 tests of that file fail, already with 3,000 cases. |
| `support/line.rs` | A result of an attempt counts as long as its epoch is the newest | Not after the user has given the attempt up. The state ignores it too. |
| `retry_properties.rs` `an_hour_of_mixed_faults` | `0xF891F6C54D7050B1` | `0xC086C6776615D87B`, see [Traces](#5-traces-and-recorded-values) |
| Unit test of the actor, `the_largest_batch_is_smaller_than_the_limit` | 89 events, with 3 results | 90 events, with 4 results, of 92 |

### CR-71: a report during an attempt that fails

Found by the fifth review, and **not corrected**. If the backend reports a turn while `connect()` runs, and that attempt fails or times out, nobody reads its channel. ADR-0004, point 6, takes the receiver after a **successful** `connect` only. The next connection then takes an older picture for the new direction, and a tap goes to the wrong end. It is the same on `36eee6d`, no correction here makes it more likely, and the contract has to change for it. So it is [KI-65](known-issues.md), an open condition for real input at a position.

### Assertions, judges and recorded values that changed against `79a930d`

Each of them belonged to ADR-0034, which is withdrawn. The same test files pass on the product of `36eee6d`, so they ask for what was right before.

| Where | Before | Now |
|---|---|---|
| `turn_evidence.rs`, 23 tests, [named below](#the-23-tests-of-turn_evidencers) | In the part of the story without a second turn, input opens with the picture of the turn | Input is closed until the next picture, and that one opens it with the right direction. The turns, the pictures and the reports of the stories are the same. Where a story needed an answer of the phone that nobody asks for any more, the test sends it, and asserts that it is dropped. |
| `turn_evidence.rs` `relative_input_may_use_the_picture_of_a_turn_again` | Opens | `relative_input_cannot_use_…`: closed until the next picture |
| `turn_evidence.rs` `a_picture_from_the_time_of_the_last_answer_is_not_newer` | The time of the last answer decides | `a_picture_from_the_time_of_the_report_is_not_newer`: the time of the report decides |
| `turn_evidence.rs`, new | | `every_order_hides_a_half_turn`, `more_pictures_do_not_interrupt_relative_input`, `relative_input_keeps_a_current_picture` |
| `corrections_together.rs`, the step `is_turned` of five tests | Open after one picture | First closed, and a command is refused. Then the next picture opens. |
| `turn_properties.rs`, G2 | A picture from before the report may count with its own turn, or for relative input | In every mode, the picture arrived after every report that the state had heard. With that, G1 finds nothing of its own any more and stays as it was. |
| `turn_properties.rs`, how often something has to happen in 100,000 stories | 20,000 turns whose own picture is the evidence; 26,000 that need another one | 14,000 and 41,000. Also 168,000 snapshots, 118,000 of them with positions, 55,000 turns on a static screen, and 46,000 stories that one more picture opens. A snapshot from before the report: none, asserted. |
| `turn_once_properties.rs`, G5 | Positions once | No snapshot at all after the report without a new picture, in any mode |
| `open_findings.rs` `cr_67_…` | `PASS` | The same body with `#[should_panic]`, [see above](#2-the-17-tests-that-failed-on-36eee6d) |
| `open_findings.rs` `cr_58_the_unlock_brings_control_back` | Ignored | Removed |
| `scenarios.rs`, hash of the state | `0xCE905D9FBA6BA29B` | `0x5093A03F2D7F6327`, the value from before CR-67 |

No number of cases, no seed, no time limit and no replay changed.

#### The 23 tests of `turn_evidence.rs`

`rt_02_05_every_order_in_one_batch`, `rt_02_05_every_order_one_after_another`, `rt_02_05_the_actor_hears_both_at_once`, `the_picture_has_to_come_after_the_change`, `a_report_that_comes_late`, `the_same_turn_explains_no_second_report`, `every_turn_has_its_own_picture`, `a_first_reading_that_is_still_the_old_one`, `two_directions_in_one_barrier_need_a_new_picture`, `an_old_orientation_is_right_with_the_next_picture`, `a_link_that_ends_with_the_second_answer_leaves_no_picture_for_the_next`, `a_barrier_that_begins_again_needs_the_next_picture`, `positions_that_come_later_need_the_next_picture`, `checks_with_a_minimized_window_notice_a_second_turn`, `an_answer_that_nobody_can_use_still_tells_the_direction`, `two_directions_before_the_report_use_the_picture_up`, `metrics_that_come_too_late_show_no_second_turn`, `an_old_window_after_the_report_shows_a_second_turn`, `another_backend_has_heard_no_direction`, `a_second_turn_does_not_stop_relative_input`, `a_picture_from_during_the_barrier_counts_no_more_than_the_first`, `a_reading_before_the_report_is_a_doubt_too`, `a_new_connection_has_not_heard_of_everything`.

The first three carry the number of RT-02-05 and now hold that it is **not** met: they pass if input stays closed with one picture. Some others tell a story with and without a second turn, and both end alike now, so they do not show any more that the state noticed the difference. Their names are kept, so that each can be compared with `79a930d`.

### Reviews of 007.6.3.1

All of them by AI contexts that got a clone and the task, and not the conclusions of the author. **No human reviewed anything.**

| Round | At | Result |
|---|---|---|
| 1 | `a6a541e` | CR-67A is corrected. Positions after a time with only relative input can still be wrong (CR-67B). Older and recorded: three more orders of CR-68, and CR-69 ([KI-63](known-issues.md)). |
| 2 | `e962454` | The first correction of CR-67B leaves ways through barriers that begin again and through layouts |
| 3 | `fcfb02d` | Eight findings in the exception for relative input, two of them with the wrong end. So the whole exception was withdrawn (`1334f0f`). |
| 4 | `1334f0f` | Nothing of the rule is left, and 4,000 random sessions without faults give the traces of `36eee6d`. Found CR-70. Two gaps in tests, both closed. |
| 5 | `5cad0f8` | No defect in the correction of CR-70: 165,000 random stories without a wrong end, where `1334f0f` has 35 in 95,000. Found CR-71, and two gaps in tests that are closed now. |
| 6 | `82a0188` | No defect in the last change of the product: 39,000 stories, 25,600 of them with a report of every turn, and no tap at the wrong end. The same probe finds the defect before the correction. Found a test that failed by an overflow in the support of the tests, and three gaps in tests, all closed. Noted, and older: after a loss that the backend reports, the snapshot of the old connection stays until the next one begins. Input is closed all the time. |

