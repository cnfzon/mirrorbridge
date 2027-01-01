# ADR-0033: The original connection repeats a release after a reported end, at most twice

- Status: Accepted
- Accepted: 2027-01-01, under the maintainer's authorization in Master Task 007.6.3, ruling B5
- Date: 2027-01-01
- Amends: [ADR-0003](0003-input-gate-and-release.md#logical-cleanup) for a repetition, and P1B2-P08-04 in the reading of [ADR-0028](0028-no-rebuild-without-isolation.md#what-it-changes-in-existing-tests), for one case
- Answers: the open question of ADR-0028 as far as the original connection still works
- Classification: Gap between accepted records. Findings KI-42 and CR-63.

Up to 2 repetitions is `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`. It was tested with the mock and virtual time only.

## Original requirement

- [ADR-0004](0004-control-contract-amendments.md), point 5, path A: the backend reports the end of the operation, a release follows, and then a good check ends the doubt.
- P1B2-P08-04: a release that fails in doubt starts only the rebuild, and with `NotGuaranteed` nothing at all.

## Evidence of the conflict

The phone carried out the command late and pressed a key. The backend reported the end. The release after that failed once with `Transient`. Phone, link and backend worked, but an hour later the key was still down, because nothing repeated the release. The same happened when a locked phone refused the release and was unlocked later.

The operation is known to be over, and only this connection knows it. So only a release on this connection can complete path A.

**An existing limit?** There was none to use. The specification and P-08 limit how long one release may take and how many connections a side may start. The five attempts of a cycle and the five places of the window belong to connections, and this case starts none. [ADR-0031](0031-wait-for-the-unlock-with-a-pending-release.md) brought the first limit for releases on one connection. This ADR uses the same counter and the same number, so both reasons together allow two repetitions and not four.

## Decision

A release that failed is repeated on its own connection, **only** if all of this holds:

1. The connection is the original one of the doubt, and it works: no reported loss, no stop, no other target, nothing that needs the user.
2. It reported a valid `OperationEnded` for the operation in doubt, and this release began after the report.
3. The error is `Transient`, `Timeout`, `Cancelled` or `DeviceLocked`.
4. A hint of the backend is not longer than 300 s ([ADR-0026](0026-retry-hint-of-a-backend.md)).
5. This connection has repeated its release fewer than twice since the last one that worked.

**Only new evidence starts it, never time.** The evidence is one of these:

- a good check of this connection that began after the failure and does not leave the phone locked. Usually that is the next heartbeat.
- a reported unlock that ends a known lock, by [ADR-0018](0018-evidence-of-an-unlock.md). It counts from the start of the release that failed.

A check that fails before the repetition begins takes the evidence back. After a refusal with `DeviceLocked`, the heartbeat goes on as an ordinary heartbeat, so it finds an unlock that nobody reports within a second.

One piece of evidence allows one repetition. It begins at the end of the turn, so a stop, a lock or a loss in the same batch goes first. It never begins before the time of the hint, and never while another release runs. Repeated reports of the same unlock allow nothing more.

**What stays the same:** the session, the origin, the control epoch, the sequence of the command and the ID of the cleanup request. Only the number of the attempt goes up. **The command is never sent again.** No connection starts, and no attempt and no place in the window is used.

**After a repetition that worked**, a check that begins after it has to be good. Only that ends the doubt. It may fail like a heartbeat ([ADR-0032](0032-the-check-that-completes-path-a.md)).

**What ends it:** `UserStop`, another target, `RetryControl`, lost authorization, any loss of the connection, and the second repetition that failed. What is owed and what is in doubt stay as they are. An answer of the user starts a request of its own, which replaces the release that waits. What is left of the two repetitions then goes for that one, because the end was reported. After that the connection stays and listens, and nothing calls the phone but the heartbeat.

**Path B goes first.** With a proven isolation the rebuild begins 2,000 ms after the unknown result, as before. Repetitions only fill the time until then.

## What the window can know (CR-63)

`hears_end` keeps its meaning: the end can still be reported. `RecoveryStatus` has a second flag, `awaits_release_after_end`: the end **was** reported on this connection, and the release that has to follow has not worked. It stays true when the repetitions are used up, because a later release on this connection would still be enough. Both flags are lost with the connection, so a window can say before a retry what the user gives up. They are never true together.

| State | `hears_end` | `awaits_release_after_end` | Way out of the doubt |
|---|---|---|---|
| The end can come | true | false | `WaitsForEnd`, then path B or C |
| The release after it runs, the first one or a repetition | false | true | `InProgress(ReportedEnd)` |
| It failed, and the next good check repeats it | false | true | `InProgress(ReportedEnd)` |
| The same, and the phone is locked | false | true | `Unavailable(Locked)` |
| The same, and the backend asked to wait | false | true | As without a repetition. The user can be faster. |
| The repetitions are used up | false | true | As without a repetition |
| It worked, and the check is missing | false | false | `InProgress(ReportedEnd)` |

The flag says nothing about the command, the device or what was pressed.

## What the evidence is worth

| | Ends the doubt | Ends the pending release |
|---|---|---|
| A release by the same origin that worked | Only after a reported end or with a proven isolation, and with a good check | Yes ([ADR-0012](0012-release-ownership.md)) |
| A statement of the user | Path C, with its own conditions ([ADR-0013](0013-user-confirmed-recovery.md)) | Path C |

A statement of the user is no reported end, so a release that follows it and fails is not repeated.

## What is not decided

These three go beyond the authorization. They are **proposed only**:

- **A lost connection.** The report belongs to the connection that brought it. If that one is lost before the release has worked, its end still does not count for the next one.
- **The first check after a failed release** has to prove something, because the report asked for it. So its first failure still ends the original connection (ADR-0016, and ADR-0032 by its own limits). The same holds for a check after lost events or an unlock. The next connection releases what is pressed, but the doubt stays. See [KI-58](../known-issues.md).
- **An unlock that crossed the refusal, and health reports that never say whether the phone is locked.** Nobody can tell which of the two was newer, and by ADR-0018 only a proof ends a lock. So the release waits until an unlock is reported that is certainly newer. That holds for every refused call and was so before. See [KI-61](../known-issues.md).

## Compatibility impact

`RecoveryStatus` has one more field. Backends see up to two more calls of `release_all` on the same connection. The contract of the trait already allows repeated calls.

## Alternatives considered

- **Repeat after some time, for example every second.** That needs a schedule of its own, and it calls a phone that nobody has shown to work.
- **No limit, because every heartbeat is new evidence.** A backend whose heartbeat works and whose release never does would be called for ever.
- **Start a new connection.** It releases everything, but it cannot prove the end without isolation (ADR-0028). The doubt would stay for ever.
- **Make `hears_end` true again.** It would then be true while nothing can be heard any more. S6 had corrected exactly that.

## Required regression tests

`release_retries.rs`: a key that is pressed late, with each of the three errors; a lock of a minute and of an hour; a release that always fails or hangs, and then an hour without another call; the same ID and the next attempt in all three modes; half an answer, a bad one, an old one and one from before the failure; the same unlock three times in one turn and during the attempt; an unlock that crossed the refusal or was lost, and the same without a health report that could tell; a heartbeat that fails after the refusal; hints of 300,000 ms and 1 ms more; every error that is not repeated; health reports that say "not locked" without a report; an unlock that ended no lock; lost events and a check that cannot tell; a user who is faster than the hint; no report, the report of another command, and a report beside lost events; everything that ends the repetitions, before the unlock and in the same turn; path B; a second operation; the flag and the ways in each state; an answer of the user without a report. `ki_42_…` in `open_findings.rs` run with all tests now.
