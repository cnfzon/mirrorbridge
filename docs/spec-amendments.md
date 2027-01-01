# Specification amendments

This page says which contract is in force. The original [WIN-IOS-MIRROR-SPEC-001 v1.0](specification.md) stays unchanged as the historical text.

## Rules

1. The specification applies unless an ADR with status `Accepted` changes it.
2. A `Proposed` ADR changes nothing, even after conditional acceptance or a merged pull request.
3. Where an accepted ADR and the specification differ, the ADR wins, but only for the points listed below.
4. A change to this page needs the matching ADR status, set by the maintainer.

## Contract baseline CB-3

| | |
|---|---|
| Date | 2026-12-26 |
| Original specification | WIN-IOS-MIRROR-SPEC-001 v1.0, unchanged |
| Accepted | [ADR-0001](adr/0001-architecture.md), [0002](adr/0002-static-screen-liveness.md), [0003](adr/0003-input-gate-and-release.md), [0004](adr/0004-control-contract-amendments.md), [0005](adr/0005-geometry-sources.md), [0006](adr/0006-session-derivation.md) |
| Clarified by | [ADR-0009](adr/0009-event-sender-guarantee.md), accepted 2026-12-26. It settles the wording of ADR-0004, point 7, and changes no behavior, so the baseline keeps its number. |
| Amended by | [ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md), accepted 2026-12-26. It settles a conflict between ADR-0004, point 9, and ADR-0005, point 8, about the position of a `Scroll`. The existing code already agrees, so the baseline keeps its number. |
| Clarified by | [ADR-0011](adr/0011-late-probe-answers.md), accepted 2026-12-27, option 1. It says what ADR-0002, point 7, means for a late probe answer. The existing code already agrees, so the baseline keeps its number. |
| Amended by | [ADR-0015](adr/0015-grace-time-of-unlisted-causes.md), accepted 2026-12-28. It gives a grace time to the closing causes that ADR-0004, point 3, does not list. No value of ADR-0004 changes and the code already agrees, so the baseline keeps its number. |
| Amended by | [ADR-0016](adr/0016-heartbeat-schedule.md), [ADR-0017](adr/0017-metrics-after-lost-events.md) and [ADR-0018](adr/0018-evidence-of-an-unlock.md), accepted 2026-12-28 with step S4. They fill gaps and settle one contradiction between ADR-0004 and ADR-0005. No frozen interface changes. |
| Amended by | [ADR-0014](adr/0014-first-reconnect-after-a-close.md), accepted 2026-12-29, option B with twelve limits. It settles a contradiction between ADR-0002 and ADR-0006. The baseline keeps its number. |
| Amended by | [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md), [ADR-0025](adr/0025-healthy-for-thirty-seconds.md), [ADR-0026](adr/0026-retry-hint-of-a-backend.md) and [ADR-0027](adr/0027-stream-attempt-without-a-picture.md), accepted 2026-12-29 with step S5. They fill gaps of ADR-0006 and settle one conflict in it. No frozen interface and none of its numbers changes, so the baseline keeps its number. |
| Amended by | [ADR-0012](adr/0012-release-ownership.md), [ADR-0013](adr/0013-user-confirmed-recovery.md) and [ADR-0028](adr/0028-no-rebuild-without-isolation.md), accepted 2026-12-30 with step S6. The first two amend each other: ADR-0012 says what is owed and to whom, ADR-0013 how the user answers. ADR-0013 adds one method with a default to the `ControlBackend` trait, so no backend has to change, and the baseline keeps its number. |
| Amended by | [ADR-0030](adr/0030-close-the-old-control-link.md) to [ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md), accepted 2027-01-01 under Master Task 007.6.3. They fill gaps between accepted records, for a link that ends without being closed, a release on a locked phone, the check that completes path A, and a release after a reported end. No frozen interface changes, so the baseline keeps its number. [ADR-0034](adr/0034-evidence-of-a-turn.md), about the picture of a turn, was accepted with them and superseded on the same day by [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md) (Master Task 007.6.3.1), which puts the rule of before in force again. |
| Deferred, not in force | [ADR-0007](adr/0007-receiver-process-boundary.md), until before P2 |
| Implemented | CB-3 is a contract and no statement about code. The state is [below](#tests-and-status-of-each-amendment). |

### Effective requirements

| Area | Now in force |
|---|---|
| Stream safety | One table computes the stream input eligibility from transport, pipeline and frame. A static picture with proven transport keeps input open. Unknown transport never gives `Full`. |
| Dispatch | A new effect needs evidence less than 250 ms old, or periodic evidence where a probe on request is not possible. Waiting never extends a deadline. |
| Input gate | A set of closing causes, open only when it is empty. One cleanup request for each invalidation. A release that is owed stays owed until its origin or the user ends it, also after a switch and in the next session (ADR-0012). One connection repeats a release that failed at most twice, and only after new evidence: after the unlock (ADR-0031), or after a reported end (ADR-0033). |
| Session state | Always computed by the table in ADR-0006 |
| Retries | 5 attempts for the stream, two cycles of 5 for control, at most 5 starts in any 60 s for each. The first automatic attempt of the stream after a reported close has no delay (ADR-0014). A locked phone costs no attempt and has a pace of its own (ADR-0024). 30 s of proven health renew the budget (ADR-0025). A backend may ask for a wait of up to 5 minutes (ADR-0026). |
| Control contract | Events with identity and fixed memory. A deterministic order for simultaneous events. Redacted `Debug`. |
| Unknown operations | Never sent again. Input reopens only after a confirmed end, a rebuild with verified isolation, or the user's confirmation, each followed by cleanup and validation. The check that completes the first way may fail twice in a row, like a heartbeat (ADR-0032). Without isolation, time alone ends no connection (ADR-0028). The user can confirm in a later session too, but only after a limit that the backend has declared (ADR-0013). |
| Geometry | One writer of the epoch. A picture counts for a turn only if it arrived after the state heard of it, in every mode (ADR-0035). Absolute input needs a `Valid` transform. An orientation counts only if W4 tested it. |
| Validation | A separate mode with nine predefined taps. It never opens normal input. |
| Target | `TargetUnconfirmed` keeps input closed until the user confirms the device |
| Relative-only backends | Work without metrics |
| Scroll position | Ignored by a `Relative` backend. `Absolute` and `Both` need a `Valid` snapshot for it, and never replace it by a relative scroll. |
| Receiver | Open. No receiver is approved. |

### Superseded requirements

| Section | Superseded text | Replaced by |
|---|---|---|
| 1.4, 3.4 (T10 to T12), 3.5, 3.6 | Frame age alone decides whether input is safe and when the stream is rebuilt | ADR-0002 |
| 3.10 (T16, T17) | Three frames over 50 ms always end the barrier. Kept for receivers without evidence. | ADR-0002, ADR-0005 |
| 3.1, 3.2 | `InputGate` stores one cause | ADR-0003 |
| 2.3, 3.5 | Release as a queued command | ADR-0003 |
| 3.2, 3.4 | Transitions assign session states | ADR-0006 |
| 3.4 (T18), 3.6 | Final failure directly after five control failures | ADR-0006 |
| 2.3, 2.4, 2.6 | Derived `Debug`; trait without events; `Scroll` without a position | ADR-0004 |
| 3.10 | A rebuilt control session is always enough to reopen input after an unknown command | ADR-0004. Now needs verified isolation or the user. |
| 1.4 | `FrameMetadata.geometry_epoch` | ADR-0005: `geometry_revision` |
| 3.4 (T06) | Metrics are always required for `ControlReady` | ADR-0005 |

Accepted records are not rewritten. Some sentences in them are therefore out of date. ADR-0003 calls ADR-0004 a proposal, but it is accepted. ADR-0003 also lists `TargetUnconfirmed` as reserved, but ADR-0002 put it in force, and ADR-0005 added `ValidationActive`, together with a cleanup request at the end of a validation run. ADR-0006 names rules that apply "until" ADR-0002 and ADR-0005 are accepted. That time has ended.

### Remaining assumptions and what must verify them

| Assumption | Verification |
|---|---|
| A receiver can deliver probe answers or periodic messages from the iPhone's mirroring session | M4, then the receiver decision in P2 |
| All time limits in ADR-0002, ADR-0004 and ADR-0005 | M4, P3 benchmarks, P4A, P4B |
| An encoder failure on the iPhone is rare enough to accept | M4. It cannot be detected. |
| WDA can report the end of an old operation, or isolate it | P4B. Until then the user confirms (path C). |
| Each real backend can declare how long an operation may act after its result became unknown | P4A, P4B. Until then `longest_operation` is `None`, and path C is not available. |
| WDA needs no extra rotation, and reports the interface orientation correctly | M3, W4 for each orientation |
| A static page is a safe test surface | P4B |
| Aspect ratio limit of 2% | W4 |

### History

| Baseline | Date | Contract |
|---|---|---|
| CB-1 | 2026-12-26 | Specification v1.0 with ADR-0001, which adds nothing to it |
| CB-2 | 2026-12-26 | CB-1 with ADR-0003 and ADR-0006. ADR-0002, ADR-0004 and ADR-0005 were conditionally accepted and not in force. |
| **CB-3** | 2026-12-26 | CB-2 with ADR-0002, ADR-0004 and ADR-0005. Clarified later that day by ADR-0009, and amended by ADR-0010. Clarified on 2026-12-27 by ADR-0011. Amended on 2026-12-28 by ADR-0015 to ADR-0021, on 2026-12-29 by ADR-0014 and ADR-0024 to ADR-0027, on 2026-12-30 by ADR-0012, ADR-0013 and ADR-0028, and on 2027-01-01 by ADR-0030 to ADR-0033 and ADR-0035. |

## Rules across several records

Each situation has exactly one result.

| Test | Situation | Result |
|---|---|---|
| RT-X-01 | Geometry changes while `execute` is busy | `GeometryPending` is added and `geometry_epoch` increases at once. The command gets at most 500 ms. If it finishes, its real result is recorded, and one cleanup and the barrier follow. If it is dropped, it is `Unknown`, and the gate also waits for the doubt to end. |
| RT-X-02 | Stream fails while control is in doubt | `StreamStale` is added and the session is `Reconnecting`. Each side recovers with its own budget. Neither recovery clears the other cause. |
| RT-X-03 | Device locks while a release is pending | `DeviceLocked` is added and the running cleanup request is kept. If it fails, `ReleasePending` stays. The rebuild waits for the unlock, and waiting uses no retry. If the connection works, it waits itself, and no rebuild is needed ([ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md)). |
| RT-X-04 | Stream recovers while geometry is pending | `StreamStale` is removed by its own rule. The new `stream_epoch` restarts the barrier. The session is `Degraded` until the geometry is committed. |
| RT-X-05 | Backend is replaced while old callbacks arrive | Old callbacks are discarded as `REC-002`. The snapshot and metrics are discarded. `TargetUnconfirmed` is set. An existing doubt stays. |
| RT-X-06 | Mirror-only session receives control events | Discarded. No cause, no cleanup, no retry. The session stays `Active` with input closed. |
| RT-X-07 | `UserStop` while in doubt, during the barrier, while a command waits for a probe, and during validation | `Disconnected` within 2 s. Waiting commands are `NotSent`. At most one cleanup request. |
| RT-X-08 | Stream becomes `Closed` during a validation run, after the first tap | The run aborts with one cleanup request. `ValidationActive` and `StreamStale` are both set, and are removed separately. |
| RT-X-09 | A command waits for a probe when the geometry changes | It is discarded as `NotSent`. The answer does not send it. |

## Accepted amendments

| ID | Section | Finding | ADR | Original behavior | Accepted amendment, now in effect |
|---|---|---|---|---|---|
| AM-01 | 3.1, 3.2, 3.8 | SR-05 | 0003 | `InputGate` holds one cause | The state holds a set of causes. The `InputGate` value is derived for display. |
| AM-02 | 2.3, 2.6, 3.5 | SR-06 | 0003 | Release exists as a queued command and as a method | The core uses only `release_all()`, outside the queue and the dispatch guard. `ControlCommand::ReleaseAll` stays in the type but is not sent. |
| AM-03 | 3.5, 3.7, 3.10 | SR-06 | 0003 | No rule for how many cleanups run, or when they count as done | One request for each invalidation, matched by session, epoch and ID. `ReleasePending` stays until it succeeds. |
| AM-04 | 3.2, 3.4 (T04, T06, T14, T15) | SR-02, SR-03 | 0006 | Transitions assign session states | Session state is a total function. T01 to T23 describe expected results. |
| AM-05 | 1.4, 3.4 | SR-15 | 0006 | First-frame timeout and stream loss during pairing have no transition | Back to `Discovering` without using a retry; `Reconnecting` |
| AM-06 | 3.4 (T18), 3.6 | SR-04 | 0006 | Cooldown and final failure contradict each other | Defined budget, window, cooldown and reset for each subsystem |
| AM-07 | 1.4, 3.4 (T10 to T12), 3.5, 3.6 | SR-01 | 0002 | Frame age decides whether input is safe | One eligibility table with defined evidence, and a check at dispatch |
| AM-08 | 3.10 (T16) | SR-01 | 0002 | Three frames over 50 ms end the barrier | One presented frame, 50 ms, and eligibility `Full`. The original rule stays for `Limited`. |
| AM-09 | 2.6, 3.6, 3.10 | SR-14 | 0004 | No events; a long gesture looks like a failure; reconnecting ends an unknown command | Busy rule, events with fixed memory, deterministic order, three recovery paths |
| AM-10 | 2.3, 2.4, 2.6 | SR-09 | 0004 | `Debug` prints sensitive values | Redaction in all types, errors and diagnostics |
| AM-11 | 2.3, 2.4 | SR-18 | 0004 | `Scroll` without position; two gesture IDs | Optional position. IDs are compared only where the command has one. |
| AM-12 | 1.4, 3.10 | SR-08, SR-16 | 0005 | Two writers of `geometry_epoch`; source of `rotation` undefined | One writer; orientation evidence for each direction; validation mode |
| AM-13 | 2.7, 3.4 (T06), 3.10 | SR-07 | 0005 | Metrics always required | Rules that depend on the coordinate mode |
| AM-14 | ADR-0004, point 7 | CR-07 | 0009 | "A sender never waits" can be read as a promise about any wait | A sender never waits for capacity or for the receiver. It may wait for the mutex, without a guaranteed upper limit. The critical section is restricted. |
| AM-15 | 2.3, 2.6, ADR-0004, point 9, ADR-0005, point 8 | — | 0010 | The two records disagree about a `Scroll` with a position on a relative backend | `Scroll` is an explicit exception: a relative backend ignores the position. `Absolute` and `Both` need a `Valid` snapshot for it and never fall back to a relative scroll. |
| AM-16 | 3.5, 3.6, ADR-0002, point 7 | CR-11 | 0011 | ADR-0002, points 2 and 7 can be read differently for a late probe answer | Point 7 speaks only about the reopening. As evidence, a late answer counts from the sending of its probe. |
| AM-17 | 3.5, ADR-0004, points 3 and 7 | — | 0015 | ADR-0004 names the grace time of eight causes and says nothing about others | 0 ms for a cause that can hide something worse and for every cause that no row names. At most 500 ms for lost input that holds nothing, and for an event that was only read late. |
| AM-18 | 3.6, ADR-0004, point 1 | SR-14 | 0016 | The limit of a heartbeat is longer than its interval, and commands can hold it back for ever | From start to start, never twice at once, nothing caught up. After 1,000 ms, a check goes before new commands, unless a gesture is held. |
| AM-19 | ADR-0004, point 7, ADR-0005, points 7 and 8 | SR-07 | 0017 | Two records disagree about metrics that fail after lost events | ADR-0005 decides about the metrics. The health part counts by itself and at once. |
| AM-20 | ADR-0003 | SR-14 | 0018 | Nobody says what ends a lock if the backend cannot tell | Nothing without evidence that is newer than the lock |
| AM-21 | 2.5, ADR-0005, point 7, ADR-0017 | SR-17 | 0019 | Every error of the metrics call that is not about the link was read as "no metrics" | The kind decides, whichever call finds it. Only `UnsupportedOperation` and errors that can pass mean missing metrics. |
| AM-22 | ADR-0016, point 7 | SR-14 | 0020 | While something is held, every new command went before an overdue check | Only the held gesture and what ends something |
| AM-23 | ADR-0004, point 3, ADR-0016 | — | 0021 | Nobody says what a good report proves that was made after the limit | Nothing. Bad news always count. The results of commands keep the rule of ADR-0004. |
| AM-24 | 3.6, ADR-0002, ADR-0006 | — | 0014 | After a reported close, ADR-0002 reconnects at once and ADR-0006 waits 400 to 600 ms | No delay for attempt 1 of the stream after `TransportClosed`. It counts as before. Control and every other loss are unchanged. |
| AM-25 | 2.5, ADR-0006 | — | 0024 | A refusal by a locked phone counts as a failure | It costs a place in the window and no attempt. 30 s between two starts. After 5 minutes or 11 refusals, the user goes on. |
| AM-26 | ADR-0006, ADR-0014 | CR-45 | 0025 | "Healthy for 30 s" is not defined | 30 s between the first and the newest proof of one epoch, with no gap over 5 s for control. Never while the phone is known to be locked. |
| AM-27 | 2.5, ADR-0006 | CR-46 | 0026 | `retry_after_ms` has no meaning for a reconnect | A lower limit up to 5 minutes. Above it, the user goes on. Never cut short. |
| AM-28 | 1.4, ADR-0006 | CR-49 | 0027 | A first-frame timeout uses no attempt, and every automatic start is one | It keeps its charge if an automatic start began the connection. An attempt without a sender ends after 5 s. |
| AM-29 | 3.5, ADR-0003, G2 | KI-18 | 0012 | Any cleanup of a newer control epoch ends a pending release | Only its origin or the user ends it. It outlives the session and closes input for every phone. |
| AM-30 | 2.6, 3.10, ADR-0004, point 5 | KI-19 | 0013 | Path C within the original connection, after a "longest possible duration" without a source | Also in a later session of the process. Bound question, two statements, a limit that the backend declares. |
| AM-31 | 3.10, ADR-0004, point 5 | — | 0028 | After 2,000 ms without a proof, the session is rebuilt | Only with verified isolation. Otherwise the connection stays and can still report the end. |
| AM-32 | 2.6, ADR-0004, ADR-0006 | CR-61 | 0030 | The link counts as closed when its event channel closes or `disconnect()` fails, and nobody closes it | Every link that ended is closed once more, by the one `disconnect()` that the session has for it. A failed `disconnect()` is not repeated. |
| AM-33 | 3.5, P-08 of P1B-2 | CR-58 | 0031 | A release that fails without `DeviceLocked` needs a reconnect, also on a locked phone | If this connection itself has said that the phone is locked, the release waits for the unlock and costs nothing. At most two repetitions. |
| AM-34 | ADR-0016, point 4 | CR-56 | 0032 | The first check after lost evidence may not fail, also the one that completes path A | That one check may fail like a heartbeat, up to twice in a row |
| AM-35 | 3.10, ADR-0004, point 5, ADR-0028 | KI-42, CR-63 | 0033 | Nothing repeats a release that fails after a reported end | The same connection repeats it after new evidence, at most twice, counted together with AM-33. The state says that the release is still missing. |
| AM-36 | 3.10, ADR-0005, points 3, 4 and 7 | CR-67 | 0034 | A picture counts only if it arrived after the state heard of the turn | **Superseded by AM-37.** It also counts if its own turn proves that it came after the one change that the backend saw. |
| AM-37 | 3.10, ADR-0005, points 3, 4 and 7 | CR-67A, CR-67B | 0035 | AM-36 | A picture counts only if it arrived after the state heard of the turn, in every mode. This is the rule from before AM-36, now written down. |

AM-07 to AM-13 were the proposals PP-01 to PP-07 in CB-2. AM-14 was PP-10, AM-15 was PP-11, AM-16 was PP-12, AM-17 was PP-16, AM-24 was PP-15, and AM-25 to AM-27 were PP-19 to PP-21. AM-28 was question 5 of the S5 design. AM-29 and AM-30 were PP-13 and PP-14, and AM-31 was ruling D2 of Master Task 007.6. AM-32 to AM-36 were authorized by rulings B2 to B6 of Master Task 007.6.3, and AM-37 by rulings C1, C2 and C4 of Master Task 007.6.3.1. AM-18 to AM-23 were never proposals: the maintainer decided the questions of the [S4 review](phase-1b3-s4-design.md) and of Master Task 007.4.1 directly.

## Pending proposals

| ID | Section | ADR | Original behavior | Pending proposal | Effective behavior now |
|---|---|---|---|---|---|
| PP-08 | Receiver, 5.8 | 0007 | Receiver left open | External process | Original |
| PP-09 | 3.10 | [0008](adr/0008-unknown-operation-persistence.md) | The doubt after an `Unknown` command exists only in memory | Local marker that survives a restart | The doubt survives a session, but not the process |
| PP-17 | 3.6 | [0022](adr/0022-gesture-that-never-ends.md) | A held gesture that moves holds a check back without a bound (ADR-0020) | Four options, decided with measurements | ADR-0020 |
| PP-18 | 3.6 | [0023](adr/0023-evidence-heard-late.md) | A report from within the limit counts however late it is heard (ADR-0021) | Three options | ADR-0021 |
| PP-22 | 3.3, 3.10 | [0029](adr/0029-confirmation-needs-a-presented-picture.md) | The target can be confirmed as soon as a sender is connected, also without a picture (ADR-0002, point 5) | A confirmation needs a valid picture of the connected sender that was presented, and names it by the receipt of the renderer. The supplement of 2027-01-01 adds a number for each sender. The maintainer supports option C in principle, and the record stays proposed. | ADR-0002 |
| PP-23 | 2.2, 2.4 | None yet | A backend may change its abilities only with a new `capability_revision`. Nobody says what follows if it breaks that rule. | A contradiction within one revision ends the connection, as a defect of the adapter | The command that depends on it is refused, input closes, and the release stays with its origin (CR-57). The connection goes on. |
| PP-24 | 2.2, 3.10 | None yet, see [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md#alternatives-considered) | Nothing that the core hears says which turn a picture or a reading belongs to, so a turn that nobody reports can hide behind one that was reported | Either the receiver gives the rotation or the capture time of a picture, or the backend numbers its geometry and puts that number on its reports and its readings, so that a missing report shows as a gap. No examined receiver or backend has either. | A picture counts only if it arrived after the report was heard. RT-02-05 stays partly done, and KI-33 stays a condition for real input at a position. |

## Decisions on open points of P1B-1

The maintainer decided these on 2026-12-26 in Master Task 005. They do not change an accepted record.

| Point | Decision | Conditions |
|---|---|---|
| Seventh event slot `stale`, in addition to the six of ADR-0004 | Accepted as a compatible extension | Events of another session or control epoch never change the current state, open the gate, end a doubt or count as an `OperationEnded`. They can be counted, and memory stays fixed. ADR-0004 still applies: the reader discards them and counts `REC-002`. |
| Integers with a unit in the name (`_us`, `_ms`, `_px`) instead of new types | Accepted | Conversions, limits and counters are tested at their boundaries. Virtual and system time never mix. |
| Strict reading of open cases in command validation | Accepted with constraints | Each rule names its basis or is marked as implementation policy, with an accepted and a refused case. See the [table](../crates/control/README.md#rules-and-their-basis). |
| KI-14, proof that nothing was sent after a dropped future | Deferred to P1B-3, [ruled below](#ruling-on-ki-14-for-step-s3) | Until S3, a dropped future or a timeout without proof is `Unknown`. It is never sent again, and neither waiting, reconnecting nor a late answer changes it. Isolation is `NotGuaranteed` by default. |

### Ruling on KI-14 for step S3

The maintainer ruled on 2026-12-27 in Master Task 007.2.1. It applies ADR-0004 and changes nothing in it.

1. A command that was never handed over, with proof that no I/O began, is `NotSent`.
2. If the backend can prove that nothing was given to the operating system or the transport, it is `NotSent`.
3. A future that was started and then dropped is `Unknown`, unless there is such a proof.
4. A timeout alone never proves `NotSent`.
5. A command that finished keeps its real result.
6. If the end and the timeout are ready together, the end is processed first (ADR-0004, point 3).
7. An `Unknown` command is never sent again.
8. No rule of ADR-0004 is relaxed only to get fewer `Unknown` results.

An addition to `ControlBackend` that carries such a proof needs a design and an ADR of its own. Until then only case 1 can give `NotSent` after a drop. The [S3 design](phase-1b3-s3-design.md#9-cancellation-and-proof-of-delivery) applies these rules.

The decisions for phase P1B-2 (D1 to D4, the cleanup identity, and the policies P-01 to P-14) are in the [design record](phase-1b2-design.md). They fill gaps and change no accepted record. P-14 is in force since ADR-0010 was accepted.

## Tests and status of each amendment

P1B-1 implemented the control part of AM-09 to AM-11, and AM-14. P1B-2 implements the session logic. The [test matrix](testing-matrix.md) has the state of each test. "RT" tests are defined in the ADRs, and "RT-X" tests above. [testing.md](testing.md#regression-test-contracts) counts them.

| ID | Affected tests of the specification | New tests | Implementation | Verification |
|---|---|---|---|---|
| AM-01 | UT-S04, UT-I12 | RT-03-01, -02, -11 | Done in P1B-2 | PASS, simulated |
| AM-02 | UT-I04, CT-04, IT-16 | RT-03-03 to -06 | Done in P1B-2 and P1B-3 S2 | RT-03-03 to -06 PASS, simulated |
| AM-03 | UT-I08, UT-S11, IT-15 | RT-03-07 to -10, RT-X-03 | Requests and attempts done in P1B-2. The actor is done in P1B-3 S3, the reconnect after a failed release in S5. | RT-03-07 to -10 PASS, simulated. The rest is UNVERIFIED. |
| AM-04 | UT-S01 to UT-S12 | RT-06-01, -02, -08 to -12, RT-X-02, -06 | Done in P1B-2 | PASS, simulated. RT-X-02 and -06 are UNVERIFIED, P1B-4. |
| AM-05 | UT-S04, UT-S12 | RT-06-03 to -05 | States done in P1B-2, the first-frame timeout in P1B-3 S5 | RT-06-03 to -05 PASS, simulated |
| AM-06 | UT-S05 to UT-S07, IT-10 | RT-06-06, -07, -13 to -15 | Done in P1B-3 S5 | PASS, simulated. Real times need M4 and M5. |
| AM-07 | UT-I12, IT-03, IT-06 | RT-02-01 to -04, -06 to -23, RT-X-09 | Eligibility table and reopening done in P1B-2, probes and deadlines in P1B-3 S1, the dispatch policy in P1B-3 S2, reconnects in S5 | RT-02-01 to -04 and -06 to -23 PASS, simulated. RT-X-09 is UNVERIFIED. The times also need M4. |
| AM-08 | IT-07 | RT-02-05, RT-X-04 | Done in P1B-2, partly | RT-02-05 is partly done: input stays closed if the turn is heard no earlier than its only picture, and that is the decision of ADR-0035 (CR-67). RT-X-04 is UNVERIFIED and belongs to P1B-4. Also needs M3 and M4. |
| AM-09 | CT-06, CT-07, IT-05, IT-11, IT-12, IT-15 | RT-04-01 to -13, -17 to -29, RT-X-01, -05, -07 | Types, trait, event channel, mock, and the reducer's part of P1B-2. The actor is done in P1B-3 S3, the heartbeat in S4 and the recovery in S6. | PASS with the mock for the [implemented contracts](testing-matrix.md). The rest is UNVERIFIED, and path A and B also need P4B. |
| AM-10 | — | RT-04-14, -30 | Shared types, trait, mock and orchestrator. Adapters and diagnostics are open. | PASS for these types, the rest is UNVERIFIED |
| AM-11 | CT-05 | RT-04-15, -16 | Done | PASS with the mock |
| AM-12 | UT-C09, UT-C12, CT-08, IT-07 | RT-05-01 to -10, -13 to -32, -34, RT-X-08 | Snapshot, barrier and validity done in P1B-2. The validation mode is open, P4B. | The [contracts of P1B-2](testing-matrix.md#implemented-contracts-of-p1b-2) PASS, simulated. The rest is UNVERIFIED, also needs W4. |
| AM-13 | UT-S01 to UT-S03 with a relative mock | RT-05-11, -12, -33 | Done in P1B-2 | PASS, simulated |
| AM-14 | — | None. RT-04-10, -13 and -28 and the reentrancy tests cover it. | Done | PASS with the event channel and the mock |
| AM-15 | — | RT-05-11, -12, -33 with `Scroll` added, P1B2-P14-01 | Done in P1B-2 | PASS with the mock. Real scrolling needs B5 and the W tests. |
| AM-16 | IT-03 | Listed in ADR-0011 (`cr_11_…`) | Done before the decision | PASS in virtual time |
| AM-17 | — | A15-01 to A15-09 of ADR-0015: `grace_causes.rs`, `grace.rs` | Done in P1B-3 S3 | PASS, simulated |
| AM-18 | — | RT-04-01, `actor_heartbeat.rs`, `heartbeat.rs` | Done in P1B-3 S4 | PASS, simulated |
| AM-19 | — | RT-04-26, RT-05-31, CR-18: `actor_lost_events.rs`, `actor_metrics.rs`, `actor_health.rs` | Done in P1B-3 S4 | PASS, simulated |
| AM-20 | — | `heartbeat.rs`, `actor_errors.rs` | Done in P1B-3 S4 | PASS, simulated. The real backends are UNVERIFIED (KI-27, KI-28). |
| AM-21 | — | `actor_metrics_errors.rs`, S1 in `safety_properties.rs` | Done with S4 | PASS, simulated |
| AM-22 | — | `actor_gestures.rs`, S3 | Done with S4 | PASS, simulated |
| AM-23 | — | `actor_deadline.rs`, S2 | Done with S4 | PASS, simulated |
| AM-24 | IT-10 | A14-01 to A14-09 of ADR-0014, RT-06-06: `retry.rs`, `actor_retry.rs` | Done in P1B-3 S5 | PASS, simulated |
| AM-25 | IT-10 | A24-01 to A24-27 of ADR-0024, CR-48: `retry_locks.rs`, `actor_retry.rs`. The 30 s from call to call, CR-52, and A24-27, the end of the 5 minutes at the call, CR-54: `retry_calls.rs`, `actor_starts.rs`, `actor_start_properties.rs` | Done in P1B-3 S5 | PASS, simulated. The times are UNVERIFIED. |
| AM-26 | — | RT-06-14 and the table of ADR-0025, CR-51: `retry.rs`, `actor_retry.rs` | Done in P1B-3 S5 | PASS, simulated |
| AM-27 | — | `retry_locks.rs`, CR-44 in `actor_retry.rs` | Done in P1B-3 S5 | PASS, simulated. No real backend gives a hint yet. |
| AM-28 | IT-10 | RT-06-03 and CR-49: `retry.rs` | Done in P1B-3 S5 | PASS, simulated |
| AM-29 | IT-15 | RO-01 to RO-12 of ADR-0012 | Step S6 of P1B-3 | PASS with the mock and virtual time |
| AM-30 | IT-11, IT-12 | RT-04-19 to -21, UC-01 to UC-17 of ADR-0013 | Step S6 of P1B-3 | PASS with the mock and virtual time |
| AM-31 | — | RT-04-18, A28-01 to A28-08 of ADR-0028 | Step S6 of P1B-3 | PASS with the mock and virtual time |
| AM-32 | — | Listed in ADR-0030: `old_link.rs`, `cleanup.rs`, `heartbeat.rs`, `cr_61_…` | Corrections of P1B-3 (007.6.3) | PASS with the mock and virtual time |
| AM-33 | IT-15 | Listed in ADR-0031: `lock_wait.rs`, `retry_properties.rs` P21 | Corrections of P1B-3 (007.6.3) | PASS with the mock and virtual time. RT-X-03 itself belongs to P1B-4. |
| AM-34 | IT-05 | Listed in ADR-0032: `path_a_checks.rs`, `cr_56_…` | Corrections of P1B-3 (007.6.3) | PASS with the mock and virtual time |
| AM-35 | IT-05, IT-15 | Listed in ADR-0033: `release_retries.rs`, `ki_42_…` | Corrections of P1B-3 (007.6.3) | PASS with the mock and virtual time |
| AM-36 | IT-07 | Superseded, see AM-37 | — | NOT_APPLICABLE |
| AM-37 | IT-07 | Listed in ADR-0035: `stale_picture.rs`, `mode_changes.rs`, `turn_evidence.rs`, `turn_properties.rs`, `turn_once_properties.rs`, `cr_67_…` | Corrections of P1B-3 (007.6.3.1) | PASS with the mock and virtual time, for the safe rule. RT-02-05 itself is partly done. |
| PP-08 | IT-01, IT-02 | Listed in ADR-0007 | Deferred to P2 | UNVERIFIED, needs M1 to M4 |
| PP-09 | — | Listed in ADR-0008 | Waits for the maintainer | UNVERIFIED |
| PP-17 | — | Listed in ADR-0022 | Waits for the maintainer | UNVERIFIED |
| PP-18 | — | Listed in ADR-0023 | Waits for the maintainer | UNVERIFIED |
| PP-22 | — | A29-01 to A29-47 of ADR-0029 | Waits for the maintainer | UNVERIFIED. Three tests that fail today are in `open_findings.rs`. |
| PP-23 | — | None yet. The behavior now: `release_owner.rs` | Waits for the maintainer | UNVERIFIED |
| PP-24 | — | None yet. The behavior now: `stale_picture.rs` | Waits for a receiver (P2) or a backend (P4) that can do it | UNVERIFIED |

## Traceability of findings

The findings are described in the [specification review](spec-review.md). Severity uses the scale of section 4.1, from S1 (cosmetic) to S5 (wrong input or a privacy risk). It rates what would happen if the original text were implemented literally.

Status: **Accepted** means that the contract is settled but not implemented. **Planned** means that no contract change is needed and the work belongs to a later phase. **Partly done** means that P1B-1 or P1B-2 implemented a part, and the rest is open. **Done** means that code and tests exist. For P1B-2 both refer to the branch `feat/orchestrator-core`.

| Finding | Subject | Severity | Resolution | Owner module | Target phase | ADR | Tests | Status |
|---|---|---|---|---|---|---|---|---|
| SR-01 | Static screen counts as a stall | S4 | One eligibility table and a check at dispatch | `stream`, `orchestrator` | P1B logic, P2 evidence | 0002 | RT-02-01 to -23, IT-03, IT-06, M4 | Partly done |
| SR-02 | Recovery waits for an event that never comes | S3 | Derived session state | `orchestrator` | P1B | 0006 | RT-06-02, UT-S12 | Done |
| SR-03 | Session state derived and also assigned | S2 | Derived only | `orchestrator` | P1B | 0006 | RT-06-01, -11 | Done |
| SR-04 | Cooldown contradicts final failure | S4 | Retry rules | `orchestrator` | P1B, P3 | 0006 | RT-06-06, -07, -13, -14, IT-10 | Done with the mock. IT-10 needs P3. |
| SR-05 | Gate stores one cause | S5 | Set of causes | `orchestrator` | P1B | 0003 | RT-03-01, -02, -08, -11 | Done |
| SR-06 | Release can be blocked by the guard | S5 | One cleanup path | `orchestrator`, `control` | P1B, P3 | 0003 | RT-03-03 to -10, UT-I04 | Partly done |
| SR-07 | BLE can never become active | S3 | Rules by coordinate mode | `orchestrator` | P1B | 0005 | RT-05-11, -12, -33 | Done |
| SR-08 | Two writers of the geometry epoch | S5 | One writer, stream revision | `orchestrator`, `stream` | P1B | 0005 | RT-05-13, -16, -27 to -34 | Partly done |
| SR-09 | Debug output contains typed text | S5 | Redacted `Debug` | `contracts`, `control` | P1B | 0004 | RT-04-14, -30 | Partly done |
| SR-10 | Types in the wrong crates | S1 | Shared types move to `contracts` | `contracts` | P1B | None needed | Dependency check in CI | Partly done |
| SR-11 | Latency target impossible at 60 Hz | S2 | Target for each dispatch rate | `orchestrator` | P4A, P6 | None yet | Input benchmark | Planned |
| SR-12 | No receiver or decoder contract | S3 | Define it at the start of P2 | `stream` | P2 | 0002, 0007 | IT-01, IT-02, IT-08 | Planned, waits for ADR-0007 |
| SR-13 | Mirrored and controlled phone may differ | S5 | Confirmation by the user | `orchestrator`, desktop | P3 | New ADR in P3 | IT-17 | Planned |
| SR-14 | Backend cannot report events or be interrupted | S5 | Busy rule, events, three recovery paths | `control`, `orchestrator` | P1B | 0004, 0016, 0018 | RT-04-01 to -13, -17 to -29 | Partly done |
| SR-15 | Missing transitions | S3 | Total function | `orchestrator` | P1B | 0006 | RT-06-01, -03, -05 | Partly done |
| SR-16 | Source of `rotation` undefined | S5 | Orientation sources and validity | `orchestrator`, adapters | P1B logic, P2, P4B | 0005 | RT-05-01 to -10, -15, -17 to -26, M3, W4 | Partly done |
| SR-17 | Six error kinds without a strategy | S2 | Documented defaults; the command is never resent | `contracts`, `orchestrator` | P1B | None needed | One reducer test for each kind | Planned |
| SR-18 | Scroll position, two gesture IDs | S5 | Optional position, IDs compared where both exist | `control` | P1B | 0004 | RT-04-15, -16 | Done |
| SR-19 | First sequence number undefined | S2 | Starts at 1 | `orchestrator` | P1B | None needed | Test of the first command | Done |
| SR-20 | Audio drift from 80 to 200 ms, shorter than 500 ms | S2 | Keep adjusting the presentation time | `stream` | P2 | None needed | IT-09 | Planned |

Totals: 1 done, 4 partly done, 10 accepted, 5 planned.
