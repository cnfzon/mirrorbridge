# Phase 1B-3, step S6: recovery from an unknown command, and who owes a release

Implemented under Master Task 007.6 on 2026-12-30 and corrected under Master Task 007.6.1 on 2026-12-31 ([CR-55 and condition 5](#cr-55-the-question-about-the-limit)). This page describes the code as it is. The plan it replaces is in the history of this file. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, and everything here was shown with a mock and a virtual clock, so nothing is evidence about a real phone.

**Result.** A command with an unknown result and a release that nobody has confirmed now have a way to end, and each has its own. Until then input stays closed. Nothing on this page opens the gate: a way that worked to its end takes one entry away, and the gate still asks every closing cause. The trait got one method with a default, the actor no port and no timer, and no dependency is new.

| Record | Decides |
|---|---|
| [ADR-0004](adr/0004-control-contract-amendments.md), point 5 | The three paths, and what is no evidence |
| [ADR-0012](adr/0012-release-ownership.md) | Who can release what was pressed (rulings D1 and D5) |
| [ADR-0013](adr/0013-user-confirmed-recovery.md) | The question to the user, and `longest_operation` (rulings D1 and D3) |
| [ADR-0028](adr/0028-no-rebuild-without-isolation.md) | No rebuild after 2,000 ms without isolation (ruling D2) |

Ruling D4: the rebuild of path B is an automatic start of [S5](phase-1b3-s5-design.md), with one place in the window and one settlement. Still proposed: ADR-0008. A process that ends forgets the doubt and the obligation ([KI-17](known-issues.md)).

## 1. Words

| Word | Meaning | Ends |
|---|---|---|
| Record | What the caller was told about the command: `Delivery::Unknown` | Never. No path changes it. |
| Doubt | Nobody knows whether that operation still acts on a phone. At most one in the process. | Path A, B or C |
| Obligation | This process pressed something, and nobody has shown that it was released. At most one in the process. | A release by its origin, or the user and a later release and check |
| Request | The current connection has to clean up. ID and attempt, as in ADR-0003. | Success of its newest attempt, or the end of the connection |
| Origin | Backend kind, identified device or none, and the number of the selection | — |
| Question | What the user is asked. One at a time, with an ID that is unique in the process. | An answer, or any change of what it is bound to |

**Why one obligation is enough.** Only an open gate creates one, and an open gate has none. A new control epoch creates only a request, because it has pressed nothing. For the same reason there is only one doubt.

## 2. The parts

`recovery.rs` holds the types and the rules that only read. `reducer/recovery.rs` holds the changes.

| # | Topic | As built | Source |
|---|---|---|---|
| 1 | Place of the doubt and the obligation | In the core, outside the session, so a stop, a new session or another target does not end them | D1, ADR-0012, point 3 |
| 2 | What a command brings along | Its identity, origin and isolation when it was dispatched, and later the limit of its backend. Nothing of it is replaced. The text and the coordinates of the command are not kept. | D3, ADR-0013, ruling 2 |
| 3 | The limit | The actor asks `longest_operation` once for each command, right before the last look at whether it may start, and reports the answer with the result. It counts from the unknown result. `None`, a value that does not fit or a sum that overflows: no path C. A value is rounded up to the next microsecond, never down. | D3 |
| 4 | An abandoned command | Has no limit. The state gave it up before its backend answered, so nobody has reported one. | ADR-0013, ruling 2 |
| 5 | Same origin | The same selection, or the same backend kind with the same identified device. Two phones that nobody identified are never the same one. | D5 |
| 6 | `ReleasePending` | While a request or an obligation exists, but only in a session that controls something | ADR-0012, point 1 |
| 7 | Reported end | Session, epoch and sequence have to fit the doubt, or the command that still runs. Kept until the result is there. | [Section 3](#path-a-the-backend-reports-the-end) |
| 8 | The release after the end | The same cleanup ID and the next attempt, also if the attempt before had succeeded (KI-38). One call at a time. | ADR-0003, ADR-0004 |
| 9 | The rebuild | Starts at the end of a turn, at 2,000 ms or later, through the scheduler of S5 | D2, D4 |
| 10 | The question | Created only at the end of a turn. So an answer that sits in the same batch cannot fit it. | ADR-0013, ruling 5 |
| 11 | The answer | Compared with the whole question of the state before the batch. Used once. | ADR-0013, point 3 |
| 12 | The last step of every path | A release that begins after the evidence, then a good check that begins after that release. "Good" means: healthy, abilities known, no lock, and metrics if the backend needs them. | ADR-0004, ADR-0013, point 4 |
| 13 | What the window can show | `State::recovery()`: the way of the doubt, the way of the release, whether the end can still be heard, and the question | D2 |

### What is kept apart

No event ends a doubt or an obligation by accident. This is the whole table:

| Event | Doubt | Obligation |
|---|---|---|
| Time | No | No |
| A good check, a renewed budget | No | No |
| A release by the same origin | No. It is a part of a path, never a path. | **Ends** |
| A release by another origin | No | No |
| Reconnect with `NotGuaranteed`, another target, pause, retry by the user | No | No |
| Stop, new session | No | No |
| Path A to its end | **Ends** | Ends with the release in it, because that is a release by the origin |
| Path B to its end | **Ends** | The same |
| Path C, only the part of the operation | **Ends** | No |
| Path C, only the part of the release | No | **Ends** |

## 3. The three paths

### Path A: the backend reports the end

`OperationEnded` with the session, control epoch and sequence of the doubt, on the original connection. Then a release that begins after the operation has ended, then a check that begins after that release.

**Which release counts.** The state asks for a release at the moment when input closes, so one often runs already, or has ended, when the report comes. It may have begun while the operation still pressed something. The rule is what the state can prove:

| The report comes | Did the running release begin after the end? | Result |
|---|---|---|
| Before the unknown result | Yes. The backend gets one call at a time, so it began after the command had returned. | It counts |
| In the turn that brings the unknown result | Yes, for the same reason | It counts |
| In the turn that asks for the release | Yes. A call goes out after the turn. | It counts |
| Later | Nobody can tell | One more attempt with the same ID. The old one does not count. |
| After the release has succeeded or failed | No | One more attempt with the same ID (KI-38) |

**A report counts once.** A backend that says it again starts nothing new. **It stays true, though:** if the release after it fails, the end is still reported, and the next release of this connection that works is enough. A failed release in doubt starts nothing by itself (P1B2-P08-04). Exception since 2027-01-01: after a reported end, this connection repeats it at most twice, each time only after a new good check or a reported unlock ([ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md)).

**Not used as evidence:**

- A report about another command, epoch or session, or in the same read as a report that the link is gone.
- A report beside lost events. Nobody knows what is missing, for example a report about something newer. See [KI-41](known-issues.md).
- A report about a command that the backend has not got yet. If it comes between the decision and the call, the call is not made, and the command has the result `NotSent`.

### Path B: isolation

Only if the backend had declared `Verified` when the command was dispatched, **and** the connection of now has the same origin and declares it too. No other backend can lend its isolation. On the original connection the rebuild starts 2,000 ms after the unknown result, through the scheduler of S5: one place in the window, one settlement, no attempt of its own. If the phone is locked it waits for the unlock, and without an attempt that is left the connection stays, because it can still report the end.

With `NotGuaranteed` the time ends no connection (ADR-0028). Waiting has no deadline, starts no attempt and costs nothing.

### Path C: the user

| # | Condition for the question | Doubt | Obligation |
|---|---|---|---|
| 1 | A running session with a control target that is connected and needs nothing else from the user | Yes | Yes |
| 2 | No lock, no release that has not ended, and no check that still has to prove something. A heartbeat may run. | Yes | Yes |
| 3 | A picture, and a target that the user has confirmed for the stream epoch and the control epoch of now | Yes | Yes |
| 4 | The first 2,000 ms are over, or this is not the original connection | Yes | — |
| 5 | Path B cannot follow | Yes | — |
| 6 | The declared limit is over | Yes | — |
| 7 | Its own backend cannot release it: another origin | — | Yes |

`Obstacle` names the first condition that fails. The question carries the operation, the release, or both. For **each** part the user has to say two things: "這是受影響的手機" (this is the affected phone) and "先前的操作已停止，沒有按鍵或觸控仍被按住" (the earlier operation has stopped, and no key or touch is still held). A part without both confirms nothing. **There is no answer "everything is released".** The window of P5 has to show both parts, no ticked box, no countdown, and closing it is no answer. This is written at the type, because no code can enforce it here.

After the answer: a new release, then a check. Then what was confirmed ends, and nothing else. If either fails, or the connection, the picture or the confirmed target changes, the answer is used up, and a new question with a new ID can follow.

**What counts as a failure.** The path asks for a check that began after the release and is a good one. While the answer waits for that, every check of this connection that began after the release is looked at. It has to pass the same conditions, whether the state still waits for it or news have already started another one:

- It did not end with an error. A check that takes too long is one.
- Its report was made during the check and within its limit. When the application hears it does not matter ([ADR-0021](adr/0021-evidence-after-the-limit.md)). If the check has two parts, the first one counts as soon as it is there.
- The abilities are not older than the newest ones that are known when the answer arrives. So the user is asked once more if the abilities change while a check runs that still brings the old ones. That is the safe side.
- The metrics are there, valid and in time, if the backend cannot work without them.
- No lock, and the link and its authorization are there.

Two things are no failure of a check: the actor drops the read of the metrics because nobody waits for it any more, and the barrier of the geometry reads the phone on its own account. A check that began before the release says nothing about the time after it. Whatever the backend has proved (paths A and B) stays.

### Three questions about the records, and their answers

The first version of this step had to choose a reading. The maintainer answered all three on 2026-12-31 ([ADR-0013, points 7 to 9](adr/0013-user-confirmed-recovery.md#clarifications-of-2026-12-31)).

| Question | Answer | In the code |
|---|---|---|
| Does "confirmed for the current control epoch" (condition 5) mean that the user has to confirm the target again after a reconnect? | **Yes, before the question can appear.** The gate keeps its own rule (ADR-0002, D2): there, a confirmation ends only with another target, or with a new sender that does not prove to be the same phone. | **Changed.** The state keeps the two epochs of the last confirmation. Path C needs the ones of now, and names `TargetUnconfirmed` as the obstacle otherwise. |
| When does a confirmed obligation end: with the release, or with the check after it? | With the good check after the release | As before, with a [test of its own](#6-tests) |
| After a failed release, does the reported end count for a later release? | Yes, for the same session, control epoch and command sequence. It needs a later release that works and a good check. | As before, with a test of its own |

A look at the phone counts from the moment when a sender is connected, also if no picture was shown yet. That is older than this step, see [KI-44](known-issues.md).

## 4. How they meet

| Together | First | Result |
|---|---|---|
| The report and the end of the 2,000 ms | The report | Path A, no rebuild |
| The report and an answer of the user | The report | Path A. The question is withdrawn, one release. |
| The report during the release after an answer | — | Path A takes over the doubt. One more attempt, because the release may be older. What the user confirmed about the release stays. |
| An answer and a change of anything that the question is bound to | The change | The answer is stale and counted |
| Two answers in one read of the inbox | The newest counts | The older one is dropped |
| A stop, a lost authorization, another target or a retry, with anything of this page | The stop and so on | No question and no rebuild |
| The end of the 2,000 ms and a retry of the user | The user | One connection. The state had said that the end could still come (`hears_end`). |

**After a rebuild the gate opens without a new confirmation by the user,** if path A or B ended the doubt and no other cause is left. That is ADR-0004: the evidence comes from the backend. The confirmation of the target is still valid, because target and picture are the same.

`hears_end` says whether path A can still come on this connection, so that a window can warn before a retry gives that up. `awaits_release_after_end` says that it has come and that only its release is missing ([ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md)). **It is a chance and no promise:** a backend need not report an end, and a report can be lost.

## 5. Bounds

| What | Bound |
|---|---|
| Doubts, obligations, questions, answers in work | One each |
| Releases for one reported end | One, and one more only if a release was running or done |
| Rebuilds for one doubt on its original connection | One |
| Effects of an hour in doubt | One check per second and nothing else |
| Deadlines | Two at most: the 2,000 ms, and the limit. None of them is in the past, so nothing wakes the actor again and again. |
| Largest batch of the actor | 89 events of 92. The inbox has one more place for each of its three sessions: the answer of the user. 90 since [CR-70](phase-1b3-corrections.md#cr-70-a-report-of-the-link-that-the-user-leaves), with the last report of a link that was closed. |
| Numbers of questions and selections | From the counters of the process. If one runs out, the state stops asking and says that the user has to act. |

## 6. Tests

The full list with counts, seeds and mutation tests is in [testing.md](testing.md#tests-of-p1b-3-step-s6). Three levels, as in S5, and none replaces another:

1. **Reducer** (`recovery.rs`, 95 tests): events that the test writes itself. It shows that the rules hold, also for orders that no actor can produce, and nothing about the actor.
2. **Actor and mock** (`actor_recovery.rs`, 49 tests): the real actor, the real executor and a phone that acts. It counts the calls that the backend got.
3. **An independent judge.** On the reducer: the books of `support/ledger.rs`, which watch every transition of every test of the crate. With the actor: `support/past.rs`, which knows the calls, the words of the user and what the phone really did. Neither asks the state whether something may end.

`ki_18_ki_38.rs` has the six tests that were written first. All six failed on `cd7a3fa`.

### Contracts

"Own" means a new test. "Parameter" means that a test of the named contract covers it.

| Contract | Reducer | Actor and mock | Judge and random runs |
|---|---|---|---|
| RT-04-04 | `rt_04_04_no_tap_in_doubt_ever_reaches_the_phone` | `rt_04_04_no_command_in_doubt_reaches_a_backend` | R2, A1 |
| RT-04-05 | `rt_04_05_nothing_of_this_ends_a_doubt` | The same name | R1, A1 |
| RT-04-06 | `rt_04_06_the_recovery_is_the_last_step` | `rt_04_06_close_discard_record_release_recover` | R1 |
| RT-04-17 | `rt_04_17_…` (26) | `rt_04_17_…` (11) | R3, A1, A3 |
| RT-04-18 | `rt_04_18_…` (2) | `rt_04_18_only_isolation_rebuilds` | R4, A2 |
| RT-04-19 | `rt_04_19_a_confirmation_alone_opens_nothing` | `rt_04_19_uc_10_…` | R1, A1 |
| RT-04-20 | `rt_04_20_the_question_waits_for_an_hour` | `rt_04_20_uc_12_…` | — |
| RT-04-21 | `rt_04_21_a_switch_leaves_only_the_user` | The same name | R1, A1 |

RT-04-30 is not part of this step and stays `PARTIAL`.

### Entries of the records

Counted apart from the 122 contracts.

| Entry | Reducer | Actor and mock | Own or parameter |
|---|---|---|---|
| RO-01 | `ro_01_…` in `cleanup.rs`, `ki_18_another_backend_…` | `ro_01_…` | Own. The test in `cleanup.rs` expected the opposite before. |
| RO-02, RO-04, RO-05 | `ro_02_…`, `ro_04_…` (2), `ro_05_…`, `ki_18_the_same_kind_…` | `ro_02_ro_04_ro_05_…` | Own. RO-05 also as R1 and A1. |
| RO-03, RO-06, RO-07, RO-10, RO-11 | One each | One each | Own |
| RO-08, RO-09 | One each | `ro_08_ro_09_…` | Own |
| RO-12, UC-17 | `ro_12_uc_17_…` | — | Own. Pure `Debug` output. |
| UC-01 | `uc_01_…` (5) | `uc_01_a_new_connection_needs_a_new_look_at_the_phone` | Own. Both judges know condition 5. |
| UC-02 | `uc_02_…` | `uc_02_…` (2) | Own |
| UC-03 | `uc_03_…` (2) | `uc_03_…` (2) | Own. The default and the mock in `crates/control/tests`. |
| UC-04 | `uc_04_…` | `uc_04_…` | Own |
| UC-05, UC-06 | One each | R3 only without the actor | Own |
| UC-07 | `uc_07_…` (5) | `uc_07_the_answer_races_a_change` | Own |
| UC-08 | `uc_08_…` | `uc_08_…` | Own |
| UC-09 | `uc_09_a_later_session` | `p1b2_d4_06_…` | Own |
| UC-10 | `uc_10_…` (9) | `rt_04_19_uc_10_…`, `uc_10_…` (3) | R7, and a parameter of RT-04-19 |
| UC-11 | `uc_11_…` (2) | — | Own |
| UC-12 | `rt_04_20_…` | `rt_04_20_uc_12_…` | Parameter of RT-04-20 |
| UC-13 | R1 | A1 | Property |
| UC-14 | `uc_14_…` | A1 | Own |
| UC-15 | `uc_15_…` (2) | `uc_15_the_answer_races_the_end` | Own |
| UC-16 | `uc_16_…` | `uc_16_…` (2) | Own |
| A28-01, A28-02 | One each | `a28_01_a28_02_…` | Own |
| A28-03 | `a28_03_…` (4) | `a28_03_…` | Own, and half of RT-04-18 |
| A28-04 to A28-07 | One each | One each | Own |
| A28-08 | `a28_08_…` | `uc_16_a08_…` | Own |
| P1B2-D4-04 | `p1b2_d4_04_…` | `rt_04_04_…` | Parameter of RT-04-04 |
| P1B2-D4-06, P1B2-P08-04 | One each | One each | Own |

P1B2-P08-02, P1B2-P08-03 and P1B2-D3-13 pass as before, with their tests of S5 and S2. All 44 contracts of P1B-3 are `PASS` now, see the [exit criteria](phase-1b3-plan.md#exit-criteria).

### Injected, and reachable with an actor

| Only with injected events | Why no actor of today produces it |
|---|---|
| A question and an answer with a wrong field | The type has no public constructor. The window can only give back what it got. |
| An operation that ends while its own `execute` still runs, and then `Unknown` | The mock does not do it by itself. The actor test injects the report. |
| A report about a number that was never sent | A backend with a defect. The actor test injects it between the decision and the call. |
| A counter at its end, a clock at its end | 2^64 steps |
| A check that begins in the microsecond of the release | One call at a time, and each needs a turn |

### Counterexamples of the old code

Two runs of the real actor on `cd7a3fa`, from the failing tests. Times in ms of the virtual clock.

| KI-18 | `cd7a3fa` | Now |
|---|---|---|
| 2,022 | Phone A: the button goes down | The same |
| 2,071 | The user chooses backend B. Input closes, and the release of A begins. | The same |
| 2,072 | That release fails | The same, and the obligation stays with A |
| 2,075 | The first release of B works | The same. It ends nothing of A. |
| 3,071 | The user confirms the target, and **input opens**. The button on A is still down. | Input stays closed. The state asks the user about the release of A. |

| KI-38 | `cd7a3fa` | Now |
|---|---|---|
| 2,021 | The command goes out | The same |
| 3,521 | Its limit. `Unknown`, and the release begins. | The same |
| 3,522 | The release works | The same |
| 3,722 | The phone carries out the old command. The key goes down. | The same |
| 3,723 | The backend reports the end. **Nothing follows, and the key stays down.** | A second attempt with the same ID begins |
| 3,724 | — | It works, and nothing is pressed |
| 3,725 | — | The check after it ends the doubt |

## 7. What was checked

| Check | Result |
|---|---|
| Every command of the task in a fresh clone of the last commit | Named in the pull request, because a commit cannot contain its own number |
| The six tests of `ki_18_ki_38.rs` | FAIL on `cd7a3fa`, PASS here |
| Contracts, entries of the ADRs, properties R1 to R7 and A1 to A3 with 100,000 cases and five seeds | PASS, [tests](testing.md#tests-of-p1b-3-step-s6) |
| Every older test | PASS. What changed in them and why is in [a table of its own](testing.md#older-tests-that-changed-in-step-s6). |
| Mutation tests | 134 mutants of the step, and 82 new and 59 older ones of the correction. No unexplained survivor. [Step](testing.md#mutation-tests-of-step-s6), [correction](testing.md#mutation-tests-of-the-correction-cr-55) |
| Outside events | The inbox refuses every `Event::Control`, as before, so nobody outside the actor can report an end, a limit, isolation or a release (`only_the_actor_creates_some_events`). New there is only the answer of the user. Outside the crate, no production build can make a question (`scripts/check-production-isolation.sh`). |
| Private data | Question, answer and state show no device, no command and no text in their `Debug` output (UC-17, RT-04-14) |
| CPU time, sizes and heap | [Baseline](performance-baseline.md#step-s6-the-recovery) |
| Windows, Linux | CI of the pull request |
| A real phone, backend, receiver or window | `UNVERIFIED`. [What to measure](hardware-validation.md#recovery-measurements-s6) |

## 8. Open

| Topic | Needed before |
|---|---|
| [ADR-0028, open question](adr/0028-no-rebuild-without-isolation.md#open-question): the end was reported, then the connection was lost before the release | A backend without isolation. Until then only path C is left. |
| [KI-41](known-issues.md): a report that another one replaced, or that came beside lost events, is not used | A backend that reports ends |
| [KI-17](known-issues.md): the end of the process | ADR-0008, a bridge |
| KI-19 for real backends: every one keeps `None` until its limit was measured | P4A, P4B |
| The dialog | P5 |

## 9. What the reviews found

Four rounds with five independent AI contexts, each with a scope of its own and without the opinion of the author. **That is no human review.** Severity as in [S5](phase-1b3-s5-design.md#12-what-the-reviews-found). No defect of this list was ever on `main`. No round found an unsafe opening of input that a backend without a defect can cause. Each confirmed defect got a failing test first, then the fix, then another review.

| # | Round | Severity | Found | Result |
|---|---|---|---|---|
| A1, B1, B2 | 1 | P1 | A valid report that nobody read for 1,000 ms was thrown away for good, because the rule for old events also covered it | Fixed. A report does not get less true. Lost events beside it still make it useless. |
| A2, B3 | 1 | P2 | A report that came before the unknown result was forgotten | Fixed. The command keeps it until its result is there. |
| A3 | 1 | P2, tests | The books gave the owed release to the new target if a loss and a choice of the user came in one batch | Fixed |
| B4, B5 | 1 | P2, tests | Nothing showed that the limit belongs to this command. The judge accepted ends without evidence and did not notice evidence that was ignored. | Tests and stricter rules |
| A4 | 1 | P3 | The question comes after a reconnect without a new confirmation of the target | Stayed at first. **Changed** after the external review: [condition 5](#three-questions-about-the-records-and-their-answers) |
| A5 | 1 | P3 | A counter that ends in the middle of a step closes an open gate without a release | Stays. It needs 2^64 steps, and input never opens again in that process. |
| B6 | 1 | P3 | The older of two answers in one turn is dropped. The rounding of the limit had no test. | Stays, with tests |
| C1 | 2 | P2, new with the fix of A2 | After an early report, the release that followed did not count, and another one was asked for. If that one failed, the doubt stayed. | Fixed, [which release counts](#path-a-the-backend-reports-the-end) |
| C2 | 2 | P2 | `hears_end` was true while only the user could go on | Fixed |
| C3 | 2 | P3 | A report that another one replaced in the same read is lost | [KI-41](known-issues.md) |
| C4 | 2 | P2, tests | The books were wrong about early reports in both directions | Fixed |
| C5 | 2 | P3 | `WaitsForEnd` beside `hears_end: false` | Stays. The text of the type says it now. |
| D1 | 3 | P2 | The report and the result in one turn, and the release asked for before: a third order with the effect of C1 | Fixed |
| D2 | 3 | P2 | A report between the decision to send a command and the call counted for that command. **Input opened while the operation was still to come.** It needs a backend that names a number that it never got. | Fixed. The command is not called, and its result is `NotSent`. |
| D3 | 3 | P3, tests | The books called a check good on a locked phone and without the metrics | Fixed |
| D4 | 3 | P3 | After a failed release, books and state disagreed about whether the report still counts | Fixed, [the third answer](#three-questions-about-the-records-and-their-answers) |
| E1 | 4 | P2, tests | No test noticed if a release from before the report ended an obligation on a dying link | A direct test, and the books ask for it now |
| E2 | 4 | P3, tests | The books missed three signs of a lock | Fixed |

The fourth round read the correction of the third one and found no defect in the product. None of the four rounds saw CR-55.

## 10. After the external review of pull request 14

Master Task 007.6.1, 2026-12-31. The review held back the merge at `67d9c5c`.

### CR-55: the question about the limit

**Severity:** P1. No version of it was on `main`, and no real backend exists.

The actor asked the backend for `longest_operation` **after** the last look and before `execute`. The answer comes from code of the backend, so time can pass and news can arrive. Neither was checked again. The contract says that the call has to return at once, but nothing enforces that, and D4 is a limit of one microsecond.

The example of the review, with the real actor and the virtual clock: the probe goes out at 0 and is answered at 10 ms, the tap is created at 240 ms and decided at 249 ms, and the last look is at 249,999 µs.

| The answer takes | Age of the evidence at `execute` | At `67d9c5c` | Now |
|---|---|---|---|
| 0 µs | 249,999 µs | Sent | Sent |
| 1 µs | 250,000 µs | **Sent** | `NotSent`, `NoRecentEvidence` |
| 2 µs | 250,001 µs | **Sent** | `NotSent`, `NoRecentEvidence` |
| 1,000 µs | 250,999 µs | **Sent** | `NotSent`, `NoRecentEvidence` |

**The same gap let through everything else that ends an authorization.** All of these were tried while the backend was asked, with commands with and without a position:

| What changes during the question | At `67d9c5c` | Now |
|---|---|---|
| The deadline of the command (TTL), 1 µs and more | Sent | `NotSent`, `Timeout` |
| A stop, a lock, a lock with an unlock, a lost authorization, one that comes back, a lost link, another backend, other abilities, geometry of the phone, of the picture and of the window (2), a lost stream, a broken pipeline, a lost input, lost events: 16 causes with 3 commands each | All 48 sent | All 48 `NotSent` |
| The epochs of the session, the stream, control and geometry, as a consequence of these causes | The command of the old epoch was sent | Never sent |
| New evidence, for example a frame | Not used | Counts, and the command starts |

**The order now:**

1. The first look: the news, the clock, the state. A command that cannot start is taken back here, or waits for the next turn. Nobody asks the backend about it, so a stop, a lock and the release after a late command do not wait for an answer.
2. The backend is asked, once for each command. The answer is kept with the identity of the command: session, control epoch and sequence.
3. The last look: the same three steps again, with the same limits as in S3. Only this one lets the command start.
4. `execute`. No code of the backend, of a port or of the clock runs between 3 and 4.

A command that is held back after the question is `NotSent`. It has no doubt, no second question and no second start, and its answer is worth nothing for another command. What stays is a pause of the operating system, [KI-43](known-issues.md).

### Condition 5 and the two other questions

See [the answers of the maintainer](#three-questions-about-the-records-and-their-answers). Condition 5 changed the code, the other two only got tests. Before the change, a new control connection alone left the question open to an old confirmation: the user had looked at the phone before the link broke, and was asked about "this phone" after it.

### Tests, and what they show without the fix

| Test | Without the fix |
|---|---|
| `cr_55_…` in `actor_authorization.rs` (10) and in `actor_recovery.rs` (1) | Nine fail. The other two are about news before the question, which was right before. They fail on the first version of the fix. |
| `rt_04_03_every_event_at_every_point_of_the_actor`, with the question as a new place | Fails |
| H11 in `hardening_properties.rs`: random news and times during the question | Fails in the first cases |
| `uc_01_the_target_is_confirmed_for_this_connection_and_this_picture`, `uc_01_a_new_connection_needs_a_new_look_at_the_phone` | Fail |
| The properties of the recovery, since both judges know condition 5 | 5 of 7 fail |
| `uc_10_a_confirmed_release_ends_only_after_a_good_check`, `rt_04_17_the_end_that_waits_for_a_release_belongs_to_one_command_of_one_connection` | Pass. The code already followed these rules. |

### What the reviews of the correction found

Independent AI contexts, each without the opinion of the author. **That is no human review.** No defect of this list was ever on `main`.

| # | Round | Severity | Found | Result |
|---|---|---|---|---|
| F1 | 1 | P2, new with the first version of the fix | The backend was asked although there was news, so a waiting stop had to wait for its answer | Fixed, step 1 above |
| F2 | 1 | P3 | News can arrive between the look into the channels and the reading of the clock | Stays, [KI-43](known-issues.md). Another look would only move the gap. |
| F3 | 1 | P3, tests | Nothing showed that no other function of the backend is called after the last look | The rig counts every call |
| B1 | 1 | P2, tests | H11 counted the time of the command from the call and that of the state from the decision | Both from the decision |
| B2 to B5 | 1 | P3, tests | The books accepted an answer that was used up, a stream of another phone, and a look that the state had refused. They took a missing picture for an obstacle of a release by its own backend. | Stricter books |
| B6 | 1 | P3 | The target can be confirmed before a picture was shown | [KI-44](known-issues.md), a decision before P5 |
| G1 | 2 | P1, older than the correction | News during the check after the answer start another check. **If the first one failed, that was ignored, and the answer still ended the doubt or the release.** ADR-0013, point 4, says that any failure uses the answer up. | Fixed. `uc_10_…` for the reducer and for the actor, and R7 |
| G2 | 2 | P2, new with the fix of F1 | A command that was already too late was still announced to the backend, so the release after it waited for the answer | Fixed, step 1 above |
| G3 | 2 | P3, tests | The books did not use an answer up when a check ended with an error | Fixed in both judges |
| J1 | 3 | P1, the rest of G1 | A replaced check that **did** answer, but without the metrics, with an old report or with old abilities, was thrown away as stale. The same for the first part of a check that nobody ended. | Fixed, [what counts as a failure](#path-c-the-user) |
| J2 | 3 | P3, tests | Neither judge knew these failures, and R7 did not make them | Both know them, and R7 makes them |
| J3 | 3 | P3, tests | Nothing protected the other side: a check from before the release, and the evidence of paths A and B | Two new tests |
| J4 | 3 | P3, tests | A test promised the same number of looks with and without a question, and did not compare the numbers | It does now, also for a question after the third look |
| K1 | 4 | P3, tests | A helper of the judges overflowed at the end of the clock, and seven older tests failed | Fixed before any push |
| K2 | 4 | P3, tests | The judge of the actor tests called a check without metrics bad, also for a backend without positions, and did not know old abilities | Fixed. The test goes through all four modes. |
| K3 | 4 | P3 | If a check names newer abilities, and the next one older ones, the second one is good | Stays. The revision increases with every change, that is a rule for backends (`Capabilities`). The state remembers a new one when a connection, an event or a good check that counts has brought it. |
| K4 | 4 | P3, docs | Two sentences of this page were not exact | Corrected |
| L1 | Own run with the seed `20261230` | P3, tests | The books counted checks that the next one had replaced, and one that answered after the end of the link. So they called a doubt overdue that the product rightly kept. | Fixed. A replaced or a bad check proves nothing in the books, in either direction. The case is in `recovery_properties.regressions`. |

The fourth round found nothing in the product code of the correction. After it, only tests and documents changed.
