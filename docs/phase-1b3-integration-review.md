# Integration review of P1B-3

> **This page is the record of a moment.** It describes `main` at `5429b51` and the tests of [pull request 15](https://github.com/cnfzon/mirrorbridge/pull/15), merged as `36eee6d`. The maintainer answered its questions with Master Task 007.6.3. CR-56, CR-57, CR-58, CR-61, CR-63 and KI-42 are corrected since then, see the [corrections](phase-1b3-corrections.md). CR-67 was corrected too, and that was withdrawn, because it could send a tap to the wrong end ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). Nothing below was rewritten, and links to the state of today are in the [known issues](known-issues.md).

Master Task 007.6.2, 2026-12-31 to 2027-01-01. It covers steps S1 to S6 as they are on `main` after [pull request 14](https://github.com/cnfzon/mirrorbridge/pull/14) (`5429b51`).

**No product code changed.** Every finding waits for a decision of the maintainer. Everything here is simulated, with the mock and virtual time, or read in the code. Nothing is evidence about an iPhone, a receiver, Windows or a real backend.

## Result

| | |
|---|---|
| New findings | 12: [CR-56 to CR-67](#findings). Two can lead to input that should be closed, and both need an adapter or a backend that breaks a rule or meets a case that no rule covers. Nine keep input closed for too long or hide something from the user. One can send a click to a wrong place after a lost movement. |
| Known issues confirmed | KI-31, KI-37, KI-41, KI-42, KI-43, KI-44. **KI-42 is worse than its entry said**, see [below](#ki-42-is-worse-than-recorded). |
| Reproductions | 17 tests in `crates/orchestrator/tests/open_findings.rs`: 13 for 11 of the new findings, two for KI-42 and two for KI-44. Each one fails on the code of `main`, for the reason that it names. They are `#[ignore]`d, so no run counts them as passed. |
| The 122 contracts | The [audit](testing-matrix-audit.md) found no false `PASS` in the sense that the product does the opposite of a tested rule. It found **7 contracts that were `PASS` too early**. Six only lacked a test, and have it now. RT-02-05 is `PARTIAL` again, because the product breaks it in one order of events (CR-67). |
| Exit of P1B-3 | [Not complete yet](#exit-verdict) |

Run the reproductions:

```sh
cargo test -p mirrorbridge-orchestrator --test open_findings --locked -- --ignored
```

## Method

- **Five independent AI contexts** read the code against the records, each with its own part of the 20 topics. Three more audited the 122 contracts. They worked on private copies without write access to this repository. The conclusion documents (progress, known issues, designs of the corrections, pull requests) had been removed from the copies, and nobody told them what the author expected. **This is no human review.**
- Then the author of this page checked every finding: again in the code, against the accepted records and the design records that the reviewers could not see, and with a new test for each confirmed one. Several findings changed their weight that way, see [the corrected ratings](#what-the-check-changed).
- For seven findings, a throw-away change of the product showed that the test can pass and [what else the change touches](#what-a-correction-would-touch). None of it is in the repository.

Severity:

| | Meaning |
|---|---|
| P0 | Input reaches a wrong place or phone, twice, or while it must be closed, with an adapter that keeps its contract |
| P1 | An accepted rule is broken with a lasting effect, or a P0 effect that needs an adapter outside its contract |
| P2 | Input stays closed without need, the user is not told something, or a defect that only a future adapter can reach |
| P3 | Gap in tests, wrong text, or a short closing on the safe side |

**No P0 was found.**

## Findings

| ID | Severity | What happens | Broken rule | Test |
|---|---|---|---|---|
| CR-56 | P1 | After a reported end and a good release, **one** lost answer of the check ends the healthy original connection. Path A is gone for good. | ADR-0028: only this connection can prove the end, and no usable one is given up. ADR-0016, point 4, lets the first failure count "after a connection or lost events", and this check is neither. | `cr_56_…` |
| CR-57 | P1, safety | An `Up` that is refused at its place in the rate limit closes input without recording who owes the release. Another backend can then open input while the first one still holds the button. | ADR-0012, points 1 and 4 | `cr_57_…` |
| CR-58 | P1, ruling | A release that **times out** on a locked phone starts reconnects at once. Ten of them are used up in 81 s, and the unlock no longer helps. | RT-X-03: "The rebuild waits for the unlock, and waiting uses no retry." The table of [P-08](phase-1b2-design.md#p-08-failed-cleanup) says the opposite for a timeout. | `cr_58_…` (2) |
| CR-59 | P1, safety | A second `SenderConnected` without a close before it is ignored. The target stays confirmed and the gate stays open, for an iPhone that nobody confirmed. | ADR-0002, point 5: the target is unconfirmed "whenever the … mirrored device changes". No record says what a second sender means. | `cr_59_…` |
| CR-60 | P2, ruling | One request for a probe that the receiver could not send ends all probes of the epoch. While the picture moves, input stays closed for ever and nothing reconnects. The adapter has no event to say that a sending failed. | ADR-0002, point 3, wants a probe every 500 ms. S1 decided that an unserved request is not repeated, without naming this result. | `cr_60_…` |
| CR-61 | P2 | The event channel closes, or `disconnect()` returns an error. The state counts the link as closed, and nobody closes it. Every later connection to this backend object fails, and after a stop a key can stay pressed. | ADR-0004, point 7: treated as `Disconnected`, with a new epoch after it | `cr_61_…` (2) |
| CR-62 | P2, ruling | A `Both` backend that answers with an older orientation closes **relative** input for ever, after four reads. With no orientation at all, input stays open. | ADR-0005, point 8, against its own row RT-05-09 | `cr_62_…` |
| CR-63 | P3, question | The end was reported, and its release failed. The state says `hears_end: false`, and nothing in it tells a window that a valid report still waits for a release. A retry drops that report. | None for sure. ADR-0028 wants the state to say what a retry gives up, and S6 decided `false` for this case (C2), which property A3 asserts. | None, see [below](#cr-63-a-report-that-waits-for-its-release) |
| CR-64 | P3 | A receiver that ends before an iPhone connected is not noticed. The session says `Discovering` for ever. | ADR-0014: an ended process counts like a close. The [S5 design](phase-1b3-s5-design.md) leaves the choice between `Fatal` and `TransportClosed` to the adapter of P2. `Fatal` works. | `cr_64_…` |
| CR-65 | P2, ruling | A movement is lost, and a click that the user made 5 ms after it is sent. It lands where the pointer was before. | [S2](phase-1b3-s2-design.md#13-known-limitations): a click after a lost movement "would hit another place". The same list allows a click that is submitted after the loss, because "the window knew the result by then". Here it did not. | `cr_65_…` |
| CR-66 | P3 | The loop is 250 ms late when a probe is due. Input closes because of a probe that was never sent. | ADR-0002, point 3: `Slow` counts from the sending | `cr_66_…` |
| CR-67 | P2 | The phone turns, one picture of it comes, and the screen is static. If the report of the turn is heard in the same turn of the loop as the picture, input stays closed until the next picture. This also holds for `Relative`. | RT-02-05. [P1B-2, D3](phase-1b2-design.md), condition 3: a picture "received after that **change**". The code uses the time of hearing. | `cr_67_…` |

### CR-56: one failed check gives up path A

`begin_path_a` (`reducer/recovery.rs`) asks for a proof. `check_failed` (`reducer.rs`) ends the connection with the first failure of any check that has to prove something. With `NotGuaranteed`, which is every real backend for now, the new connection proves nothing. Without a declared limit ([KI-19](known-issues.md)) the user cannot end the doubt either, so control stays closed until the process ends.

- **Proposed fix:** while the check belongs to path A on the original connection, `Transient`, `Timeout` and `Cancelled` count like a failed heartbeat. The next check still has to prove. Three in a row end the connection, as always.
- The same first-failure rule applies after `CapabilitiesChanged`, a reported unlock and the answer of the user. There it costs a reconnect, and no evidence is lost. The fix leaves these alone.
- **Needs** a short ADR, because it narrows point 4 of ADR-0016.

### CR-57: a cleanup that nobody owes

`close_input()` in `reducer/dispatch.rs` begins a cleanup without `owe_release()`. The regular path in `settle` does both. The way there needs a backend that takes an ability away **without** a new `capability_revision`, which the specification forbids (2.2, rule 5). Two reviewers found it independently. The books of the test support did not notice it either.

- **Proposed fix:** record the obligation in `close_input()`. One line. In addition, treat different abilities with a known revision as a change.
- It restores an accepted rule, so it needs no ADR.

### CR-58: the lock and the error of the release

| The release on a locked phone ends with | Starts while locked | After the unlock |
|---|---|---|
| `DeviceLocked` | 0 | Control comes back |
| `Timeout`, `Transient`, `TransportLost`, once | 1, charged | Control comes back |
| `Timeout`, each time | 10 in 81 s, all charged | `Failed`. Only the user can retry. |

Both rules are in force, so this is no plain defect. **Before RT-X-03 can be written in P1B-4, the maintainer has to choose:**

- **A (recommended):** a known lock goes before the kind of the error. With events, control waits for the unlock on the open connection. The heartbeat goes on, and if it fails three times, the pace of ADR-0024 applies (30 s, 5 minutes, 11 refusals).
- **B:** the kind of the error decides, as today. Then RT-X-03 gets the words "with `DeviceLocked`".

### CR-59: a second sender

`stream_accepts` refuses `SenderConnected` while a sender is connected. That is right as far as the limits of ADR-0027 are concerned, and wrong for the confirmation. Whether a receiver can report this order is unknown, because none exists. [ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md) proposes the rule: a second sender without a proof takes the confirmation away, and the next one needs a picture of the new sender.

### CR-60: a probe request that is never served

The request stays open until `ProbeSent` arrives. After 250 ms the transport is `Slow`, and nothing else follows: no second request and, as long as frames renew the age of the evidence, no reconnect.

S1 wants one request on purpose: "A stalled executor gets one request, not one every 500 ms" (`an_unserved_request_is_not_repeated`). No record says that input then stays closed for good beside a moving picture. So it is a decision with an unknown price, and not a mistake in the code.

- **A (recommended):** ask again with a new ID after 1,000 ms without a report, so at most once a second. That test of S1 then expects this limit.
- **B:** keep one request, and give the adapter an event for a sending that failed. Then every adapter has to use it.

The same family: with E1 and probes that are never answered, moving frames keep the transport `Unknown` for as long as they come, although row 6 of ADR-0002 promises `Alive` or `Dead` within 1,000 ms. **Should such an epoch end after a limit?**

### CR-61: a link that nobody closed

- After a channel that closed without `Disconnected`, ask for `disconnect()` as after every other loss. It is safe to repeat.
- After an error of `disconnect()`, drop the backend object, as after a call that did not return. Today a backend that reports its own timeout ends worse than one that hangs. The trait does not say what such an error means, so the contract needs one sentence.

### CR-62: an old orientation

After three repeated reads with an old time, `read_finished` gives up, and only a new change starts another barrier. ADR-0005 speaks with two voices here:

- Point 8: `Both` needs no orientation for relative input. Without any, it opens.
- Row RT-05-09: an old reading is not used, and "`GeometryPending` stays". The row names no mode, and its test uses `Absolute`.

**Recommended:** treat the orientation as unknown after the last read. Relative input of `Both` opens, and absolute input stays closed, as the row wants. The number of reads in the test of RT-05-09 then changes, because the barrier goes on.

### CR-63: a report that waits for its release

`hears_end` means "the end can still come". S6 made it `false` here on purpose, because it had been `true` while only the user could go on. So this is no broken rule, and the first idea of this review, to make it `true` again, would undo that correction. A3 in `actor_recovery_properties.rs` fails with it.

What is missing is a state of its own: "the end was reported, and a release is owed". It is only useful together with a decision on [KI-42](#ki-42-is-worse-than-recorded), because today nothing repeats that release.

### CR-64: a receiver that ends alone

**Proposed fix:** write into the port contract of P2 that a process that ends without a sender is reported as `Fatal`, or accept `TransportClosed` in `Discovering` and start again under the budget.

### CR-65: a click after a lost movement

The rule protects what waits at the moment of the loss. The gap is the time until the window has heard of it. A click that is made in that time was aimed with the lost movement. The actor only finds out when it runs.

- **Proposed fix:** a click whose creation time is before the moment at which the loss was reported is refused like one that waited.
- **Or** keep the limit and correct its reason. It can hit a wrong place with a relative backend, so the first way is recommended, before E1 sends real input.

### CR-66: a probe that was never sent

A late loop gives the request the time at which it was due, and finds its limit passed in the same transition. It closes input for one more round, which is the safe side. **Proposed fix:** the limit counts from the transition that emits the request.

### CR-67: a turn heard together with its picture

- **Proposed fix:** if the picture itself turned between portrait and landscape together with the phone, and it arrived after the time in the report, it is the picture of that turn. The condition on the shape is needed: for a turn from one landscape direction to the other, a picture that was already on its way would look the same. That case stays closed, as in [KI-31](known-issues.md).
- Two relatives with the same fix: the window of the phone turns more than 50 ms after the picture, and the first reading of the barrier is still the old one.
- How often an iPhone sends only one picture after a turn is `[VERIFY_ON_DEVICE]` (M4).

### KI-42 is worse than recorded

The entry said that the doubt stays. The reproductions show more:

- The operation pressed a key late, its end was reported, and the release after it failed **once** with `Transient`. The phone, the link and the backend work. **The key is still down an hour later**, and nobody releases it.
- The same after a locked phone refused the release, was unlocked and reported that. Nothing follows.

Input is closed all the time, so nothing else reaches the phone. The ruling of Master Task 007.6.2 keeps KI-42 open. The proposal stays: on the original connection, a release that is owed after a reported end is repeated with the next good heartbeat or after a reported unlock, with a small limit. It changes P1B2-P08-04.

### What the check changed

| Finding of a reviewer | Their rating | Here | Why |
|---|---|---|---|
| Click after a lost movement | P1 | P2, ruling (CR-65) | The S2 record names the limit. Its reason is wrong, and no known issue had it. |
| Second sender | P0 under a condition | P1 (CR-59) | No receiver exists, and the order may be impossible. |
| Lost press of a second finger lets the first one go on | P2 | Question | S2 decided it on purpose (CR2-16), and no backend may send several fingers before [KI-15](known-issues.md) is decided. ADR-0002, point 6, reads differently, so KI-15 has to settle it. |
| Modifier forgotten when the gate closes | P2 | Question | S2 gives this task to the window. Shift and Enter can arrive as Enter if P5 forgets it. Now in [KI-57](known-issues.md). |
| One lost request ends all probes | P1 | P2, ruling (CR-60) | A test of S1 wants exactly one request |
| `hears_end` is false while a report waits | P2 | P3, question (CR-63) | S6 decided it (C2), and property A3 asserts it. The fix that the reviewer and the author had in mind would have undone that. |
| Old orientation closes `Both` | P2 | P2, ruling (CR-62) | ADR-0005 disagrees with itself |
| Healthy stream restarted after a pause of 2,000 ms | P1 | Known | KI-37, with ADR-0023 |
| Report of the end beside lost events | P2 | Known | KI-41 |

### What a correction would touch

One throw-away correction at a time, run against the existing tests that had failed with all seven together. With all seven together, 39 of 1,283 existing tests failed. It shows the size of each decision. None of this code is in the repository, and the real corrections need their own review.

| Finding | Existing tests that fail with it | What that means |
|---|---|---|
| CR-56, CR-57 | None | No existing test wants the behavior of today |
| CR-59 | 30: 25 properties with the actor (`p1_…` to `p16_…`, `h1_…` to `h11_…`), its long runs and recorded trace, both sequences of `actor_together.rs`, and `rt_04_17_a_release_after_the_report_counts`. Five of the properties were run with this change alone. The others stop with the same message in the run with all seven. | The judges do not know a second sender in one epoch. They have to learn it, which is a change of the contract ([ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md)). |
| CR-60 | `an_unserved_request_is_not_repeated`, `p6_late_ticks_request_no_more_probes`, `an_hour_replays_to_the_same_trace` | The first one and the limit in the second are the decision of S1. The third is a hash of a trace. |
| CR-61 | `p1b2_p08_02_…` (2) and the recorded trace of the actor | One more `disconnect()` after a lost link, so the expected calls change |
| CR-62 | `rt_05_09_a_reading_from_before_the_change_is_not_used`: 5 readings, and not 4 | The barrier goes on without an orientation. The row RT-05-09 stays as it is for absolute input. |
| CR-63 | `a3_a_report_is_never_ignored`, `r5_there_is_a_way_back_from_everywhere`, `rt_04_17_the_release_after_the_report_fails` | The decision of S6 itself. **So that change is not recommended.** |

### Minor points

- A release that is heard after the end of a stop, a user event in the same turn as its reason, and the healthy span beside a voided check (R3): a few milliseconds or one extra click. No change proposed.
- A session ID that is used again after two others is accepted. The adapter counts up, so it cannot happen today. The comment in `event.rs` should say who guarantees it.
- A receiver with its own schedule that probes faster than about every 60 ms breaks the rule about slow probes. The port contract of P2 needs a minimum.
- `scripts/check-dependencies.sh` does not see `std::time`, `std::fs`, `std::net` or `std::thread` in the core crates. None is there today (checked by hand). Planned for [P1B-4](phase-1b4-plan.md).

## Topics

Each topic was read in the code and run with tests by at least one independent context.

| # | Topic | Verdict | Findings |
|---|---|---|---|
| 1 | Probe scheduler and liveness | Safe. Gaps in liveness. | CR-60, CR-66, KI-37 |
| 2 | Queue, coalescing and TTL | Holds, with one gap | CR-65 |
| 3 | Actor, batch and executor | Holds | |
| 4 | Dispatch authorization and D4 | Holds. The last look has the gap of KI-43 and no other. | |
| 5 | Heartbeat and recovery of the metrics | Holds | CR-62 |
| 6 | Retry and reconnect | Holds: windows, charges, cooldown, 110 starts | CR-58, CR-64 |
| 7 | Unknown, paths A, B and C | Nothing ends a doubt without its evidence. Path A can be lost without need. | CR-56, KI-41, KI-42 |
| 8 | Ownership of a release | Holds on the regular path | CR-57 |
| 9 | Isolation between sessions | Holds | Minor point on IDs |
| 10 | Replacement of the backend | Holds | CR-57, CR-61 |
| 11 | Stream, control and geometry epochs | Hold | CR-59, CR-67 |
| 12 | `OperationEnded` and late evidence | Hold | CR-63, KI-41 |
| 13 | One cleanup at a time | Holds | |
| 14 | `UserStop` and teardown | 2 s hold in every state that was reached | CR-61 |
| 15 | Bounds of queues, loops and memory | Hold | |
| 16 | Counters at their maximum | Hold: no wrap, no reuse | CR-61 |
| 17 | Jumps of the clock and a late scheduler | Safe side | CR-66, CR-67, KI-37 |
| 18 | Isolation of the product from mock and fixtures | Holds | Minor point on `std` |
| 19 | Correct judges in the tests | Good on the whole | [Gaps](testing-matrix-audit.md#gaps-in-judges-and-properties) |
| 20 | Accepted ADRs against the code | Match, except for the findings | Three outdated sentences corrected |

### Did an earlier correction break something elsewhere?

Asked for CR-10 to CR-55 and KI-18 to KI-40. None of these corrections opens input or sends a command again. One finding grew on the border of earlier corrections:

- **CR-56** is new with S6: the proof check of path A took over the first-failure rule of S4, which was written for other cases.

CR-57 to CR-62 and CR-64 to CR-67 are older than S6. CR-63 is a decision of S6 itself.

## Exit verdict

The seven [exit criteria](phase-1b3-plan.md#exit-criteria) of P1B-3:

| # | Criterion | State |
|---|---|---|
| 1 | All 44 contracts are `PASS` | Met. RT-06-06 was `PASS` too early and is complete now. RT-02-05 belongs to P1B-2. |
| 2, 3 | P08-02 and five more | Met |
| 4 | Properties of P1B-2 with the actor | Met |
| 5 | Every bound has a test | Met |
| 6 | Mutation tests | Met. The audit found [11 more surviving changes](testing-matrix-audit.md#changes-that-the-tests-let-through), and all are caught now. |
| 7 | No real clock or unseeded random value | Met |

**Verdict: the written criteria are met, and the integration is not ready to be built on.** CR-56 and CR-57 break accepted records, CR-58 blocks a contract of P1B-4, and CR-67 breaks RT-02-05. They should be fixed or decided in a separate correction before P1B-4 writes tests on top of them. The [plan of P1B-4](phase-1b4-plan.md#entry-conditions) makes that an entry condition.

## Decisions for the maintainer

| # | Question | Recommendation |
|---|---|---|
| 1 | Correct CR-56, CR-57, CR-61 and CR-67 in one task of their own, before P1B-4? | Yes. CR-56 and CR-67 each with a short ADR. |
| 2 | CR-58: which rule holds for a locked phone? | A: the lock goes before the kind of the error |
| 3 | CR-59 and KI-44: accept [ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md)? | Yes, option C |
| 4 | CR-60: ask again after 1,000 ms, and may an epoch without any answer go on for ever? CR-62: which part of ADR-0005 holds for relative input? | Ask again, the second part together with M4. Point 8. |
| 5 | CR-65: refuse the click, or keep the limit? | Refuse, before E1 |
| 6 | CR-64 and CR-66 | With the port contract of P2 |
| 7 | KI-42 with the new evidence | Decide before a real backend |
