# ADR-0031: A release without an answer waits for the unlock

- Status: Accepted
- Accepted: 2027-01-01, under the maintainer's authorization in Master Task 007.6.3, ruling B3 (option A with conditions)
- Date: 2027-01-01
- Amends: P-08 of the [design of P1B-2](../phase-1b2-design.md#p-08-failed-cleanup), rows 3 and 8, and with it [ADR-0003](0003-input-gate-and-release.md#logical-cleanup) for a repetition. Clarifies RT-X-03.
- Keeps: [ADR-0018](0018-evidence-of-an-unlock.md) and [ADR-0024](0024-retries-while-the-phone-is-locked.md) word by word
- Classification: Gap between accepted records. Finding CR-58.

Up to 2 repetitions is `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## Original requirement

- P-08: a release that fails with `Timeout`, `Transient` or `Cancelled` needs a reconnect. Only `DeviceLocked` waits for the unlock.
- RT-X-03: the phone locks while a release is pending. The release fails, `ReleasePending` stays, the rebuild waits for the unlock, and waiting uses no retry. The record does not say with which error the release fails.
- ADR-0024: a lock is no failure of the transport. The pace of a locked phone needs the error `DeviceLocked`.

## Evidence of the conflict

A locked phone can also give no answer at all. Measured with the mock on `36eee6d`, with a phone that is locked for 200 s and releases that hang: 11 releases on 11 connections, all during the lock. The tenth attempt was charged after 83.5 s. Control was `Failed`, and the unlock changed nothing. The same happened with `Transient`.

## Decision

A release that failed waits on its connection for the unlock, and no reconnect is planned, **only** if all of this holds:

1. The error is `Transient`, `Timeout` or `Cancelled`.
2. The connection works: no reported loss, no closed channel, no lost authorization, no stop and no other target.
3. **This connection itself** said that the phone is locked: a report, or an answer to a call. Since then no event is missing and no unlock was seen.
4. The backend reports events, so it will report the unlock.
5. Nothing is in doubt, or this is the new connection that proves the isolation (path B). Otherwise [ADR-0028](0028-no-rebuild-without-isolation.md) and P1B2-P08-04 decide.
6. The 5 minutes and the 11 refusals of ADR-0024, rule 5, are not over.
7. A hint of the backend is not longer than 300 s ([ADR-0026](0026-retry-hint-of-a-backend.md)).
8. This connection has repeated its release fewer than twice since the last one that worked.

Otherwise the table of P-08 decides, as before. In particular, a first release on a new connection that has not said anything about the lock yet is settled like any other failure. Nobody knows there that the phone is locked.

**During the wait** input is closed, the release is still owed, and the heartbeat goes on. Nothing is repeated, nothing starts, and time alone ends nothing.

**What it costs:**

| | Number of the attempt | Rolling window |
|---|---|---|
| First release of an automatic attempt fails | The attempt ends here and is charged once. It connected, but it did not get further. | Its start stays |
| A later release fails | — | — |
| The wait, also if it is long | — | — |
| A repetition after the unlock | — | — |
| The next real start, after the wait has ended without an unlock | When it ends, by ADR-0024 | One entry |

The 5 minutes stand still while control waits, as in rule 1 of ADR-0024. They begin again when the wait ends.

**What ends the wait:**

| Event | Result |
|---|---|
| A reported unlock by ADR-0018, or a good check that began after the failure and says "not locked" | One more release on this connection: the same request, the next attempt. Not before the time of the hint. Then a good check, and only that makes control `Ready`. |
| A heartbeat that fails after that, before the release begins | The evidence does not hold any more. The next unlock or good check is needed. |
| Another lock before this release begins | The wait goes on without a limit, also if a failed heartbeat had taken the evidence back before |
| Events lost | A check decides. "Locked" is new evidence, so the wait goes on. "Not locked" allows the release. If the check cannot tell, or its answer is not usable, the wait ends. |
| Events that go on missing | If another loss comes 5 s after the first one or later, and no check has answered in between, the wait ends. An answer is a good check, or one that began after the loss and was refused with `DeviceLocked`, which is as good as a report (ADR-0018). The next check can need up to 5 s: 1.5 s for the one that runs, 2 s until the barrier makes room for it ([ADR-0016](0016-heartbeat-schedule.md)), and 1.5 s for itself. Otherwise a channel that loses something every 400 ms would hide every answer, and control would wait for ever. `[ASSUMPTION]` |
| `Disconnected`, a closed channel, three failed heartbeats in a row, `TransportLost` | The connection ends. The next start is at least 30 s after the failed release (ADR-0024, rule 3), and after every other limit. An unlock from the start of that release on ends these 30 s, as in ADR-0024. |
| `UserStop`, another target, lost authorization, `RetryControl` | At once, as always. What is owed stays by [ADR-0012](0012-release-ownership.md). |

**What is newer than the failure.** An unlock counts from the **start** of the release that failed, because nobody knows when in the call the phone was locked (ADR-0024, rule 3). A repeated report of the same unlock ends no lock, so it is no evidence. A check counts if it began after the failure. One that says nothing about the lock counts only if no lock is known any more.

**A check that has to prove something may not fail.** That is [ADR-0016](0016-heartbeat-schedule.md), point 4, and it stays as it is. Such a check is the first one of a connection, and the next one after an unlock and after lost events. If it fails with an error that the connection could get over, the connection ends at once, and with it the wait. The next start then follows the row of a connection that ends. Another lock takes the evidence away, but not the need for a proof that is still missing. Every other check may fail twice in a row. Whether a wait should get over a failed proof too is an open question ([KI-58](../known-issues.md)).

**A check that says "not locked" ends only the wait.** The lock itself stays until the check after the release, as in the last section of ADR-0018. Without this rule, a backend whose health reports are right and whose report of the unlock never comes would hold the release back for ever. The first version of this change had that fault, and the independent review found it.

**A check is newer than a loss** if the state asked for it because of the loss, also in the same microsecond. An answer to a check that already ran proves nothing (ADR-0018).

**After two repetitions** the connection ends with the next failure and the normal budget decides. So a fault that outlasts the lock still ends in `Failed` after ten charged attempts. A lock hides no lasting fault.

The refusal `DeviceLocked` keeps its own way. The connection ends, and a new one follows the unlock (P-08, row 3, and ADR-0024).

## Records this reconciles

| Record | Result |
|---|---|
| P-08 | Its table of errors stays. This ADR adds one exception to its first row. |
| RT-X-03 | "Waiting uses no retry" now holds for every passing error of the release |
| ADR-0018 | Unchanged. Time, a repeated report of an unlock and a lost event prove nothing. |
| ADR-0024, rule 1 | Applies to this wait: open connection, reports, no attempt, no limit in time |
| ADR-0024, rules 3 to 6 | Unchanged. They bound everything after the wait. |
| KI-36 (events lost while control waits), CR-52 (time of the call), CR-54 (the last look) | Unchanged |

## The test that stays open

`cr_58_the_unlock_brings_control_back` plans 20 hanging releases and asks that control is not `Failed` 600 s after the unlock. With this decision 1 of them hangs during the lock and 11 after it, so for this test the fault **lasts after the unlock**, and the normal limits apply. Its assertion contradicts the ruling "a fault that lasts after the unlock follows the normal limit". The test keeps its text and its `#[ignore]` until the maintainer has decided about it. Three tests replace what it wanted to show: `a_fault_that_ends_with_the_lock_costs_nothing`, `a_fault_that_outlives_the_lock_uses_up_the_retries` and `the_planned_hangs_of_cr_58_outlive_the_lock`.

## What is not decided

**Proposed only**, see [KI-60](../known-issues.md):

- **The link is lost during the lock, or the user tries again.** The new connection calls its first release before anything on it has said that the phone is locked. So that release is settled like any other failure, and the budget is used up after about 110 s, or 90 s after a retry. Then an unlock alone brings nothing back. Before this ADR, the same happened without any loss.
- **A doubt without a reported end, on a locked phone.** The unlock repeats no release there, because P1B2-P08-04 forbids it.

## Compatibility impact

None for the interfaces. While the phone is locked, control shows `Recovering` with the reason `WaitingForUnlock`.

## Alternatives considered

- **Option B, 30 s between the starts while the phone is locked.** Needs no events, but it spends the budget on a phone that cannot answer, and ends after 5 minutes.
- **Wait as soon as the flag "locked" is set.** The flag can be older than lost events or come from another connection. In the prototype control then stayed in `Recovering` for ever.
- **Repeat after some time.** It calls a locked phone again and again, and ADR-0018 says that time proves nothing.

## Required regression tests

`lock_wait.rs`: each of the three errors; a fault that ends with the lock; one that outlasts it; no start and no charge during the lock; lost events with each answer of the check; health reports that say "not locked" without a report of the unlock; an unlock from before the call, from its start and from its time; a failed check that takes the evidence back, also before another lock; an answer from before a loss; a closed channel, a reported loss and three failed checks; no events; a lock nobody confirmed; the five minutes, a wait that is no part of them, and the moment at which they begin again; events that go on missing, with each kind of answer in between; health reports that never say whether the phone is locked; a lock with a time from the future; a hint, also for the next connection; the count of each connection; path B; a stop, another target and lost authorization; a second lock; and the new connection during a lock that is not decided yet. `retry_properties.rs`, P21, has 100,000 random cases in which the phone locks while a release fails. Its judge calculates when such a release waits, what that costs, and when the next attempt and the next start have to come. `support/again.rs` keeps books of its own about each repetition in the random worlds of the actor.
