# ADR-0024: Reconnects of control while the phone is locked

- Status: Accepted
- Accepted: 2026-12-29, by the maintainer in Master Task 007.5, section B1, on the condition that the resets are spelled out first (CR-48). [The matrix](#what-ends-what) does that. It changes no rule of this record.
- Clarified: 2026-12-30, by the maintainer in Master Task 007.5.1: a check that became void is no evidence of an unlock (last point of the rules for an unlock below)
- Clarified: 2026-12-30, by the maintainer in Master Task 007.5.2: rule 5 also ends a start that was decided in time and has not reached the backend ([the last look](#the-last-look-before-the-call) below, CR-54)
- Date: 2026-12-29
- Amends: [ADR-0006](0006-session-derivation.md), "Counted attempt", "After the fifth failure" and "Reset" of control
- Classification: Gap in an accepted record

The maintainer gave the direction in Master Task 007.4.2, section F. Step S5 implements it. 30 s, 5 minutes and 11 refusals are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## Original requirement

- ADR-0006 counts every automatic start of a reconnect. After two cycles of five, control is `Failed`.
- The specification, section 2.5, for `DeviceLocked`: stop, and wait until the user unlocks the phone.
- [ADR-0018](0018-evidence-of-an-unlock.md): only evidence that is newer than the lock ends it, and S5 decides how often a backend without events tries.

## Evidence of the conflict

At the time of this record nothing started an attempt by itself. A backend that refuses `connect` or the first release while the phone is locked fails each time. If it refuses at once, ten attempts are used up 75 s after the loss (calculated without the random factor). Control is `Failed` although nothing is broken. Phones are locked for longer than that all the time.

## Proposed change

A lock is no failure of the transport. So it gets a pace and an end of its own.

| # | Situation | Rule |
|---|---|---|
| 1 | The connection exists and the backend reports events | Wait for the reported unlock, then a check that passes (ADR-0018). No attempt. |
| 2 | The connection exists and the backend reports no events | The heartbeat asks (ADR-0016, ADR-0018). No attempt. |
| 3 | No connection, and the last attempt was refused with `DeviceLocked` | The next automatic start is at least 30 s after the start of the refused one. This limit comes on top of all others: delay, window, cooldown and hint ([ADR-0026](0026-retry-hint-of-a-backend.md)). |
| 4 | What a refusal costs | The start stays in the rolling window. The number of the attempt and the cycle do not change. |
| 5 | 5 minutes after the first refusal in a row, or 11 refusals in a row | No more automatic starts, **whatever the last failure was**. An attempt that runs may end. If it fails, control waits for the user. |
| 6 | `UserStop`, a lost authorization, a backend that is not supported, another target | End the schedule at once, in the same transition |

**Rule 5 goes before rule 1.** A refusal that ends after the 5 minutes, or the eleventh in a row, leads to the pause, also on an open connection.

**A later release that the phone refuses** is no attempt. It costs nothing, begins no 5 minutes and is not one of the 11. With events, control waits as in rule 1. If that wait ends by lost events or `Disconnected`, the next start is 30 s after the refusal. Without events the connection ends, and attempt 1 follows by ADR-0006.

**What counts as a refusal.** An attempt ends in exactly one of three ways, and the first one counts:

| End of an attempt | Examples | Cost |
|---|---|---|
| Refused by the lock | `connect` fails with `DeviceLocked`. The first release of the new connection fails with `DeviceLocked` and the connection ends. | The start in the window |
| Failed or connected | Every other error that may be tried again. Also a connection that works: the first check that answers after its first release has ended. The answer is a good report or the error `DeviceLocked`, which means the same as a "locked" report (ADR-0018). The release succeeded, or it failed in doubt, where the connection stays. The connection need not become `Ready`, so a lock, a doubt or missing metrics do not keep an attempt open. | The start in the window, and one attempt of the cycle |
| Ended for good, or replaced | `AuthExpired`, `UserStop`, a new target, `RetryControl` | Nothing is counted any more: the schedule ends |

The attempt is charged **when it ends and not when it starts**. Nothing is ever refunded, so it cannot be refunded twice. The state keeps the running attempt in one place and takes it out when it is charged. A later answer of the same attempt finds nothing to charge.

**The 5 minutes** begin with the first refusal. Failures of the transport in between do not stop them. Only these end them and the count of refusals:

- evidence by ADR-0018 that the phone is not locked. A reported unlock alone is none.
- a connection that has been [healthy for 30 s](0025-healthy-for-thirty-seconds.md), also while the phone is locked. The next refusal begins new 5 minutes.
- `RetryControl`, a new authorization, another target or another session. They also give a fresh budget and an empty window.

While control waits for a reported unlock on an open connection (rule 1), no attempt runs, so that wait has no limit in time, and the 5 minutes begin again when it ends. The count of refusals goes on.

**If events were lost during that wait,** the unlock may be among them. Then the wait ends and rule 3 applies: one attempt, at least 30 s after the refused one. Before S5 nothing ended it ([KI-36](../known-issues.md)). A lost event is no evidence of an unlock, so the lock itself stays.

**The budget is not renewed while the phone is known to be locked.** A locked phone that connects and drops every 31 s would otherwise be called all night. The span of ADR-0025 grows meanwhile, and the reset follows with the first proof without a lock.

**The 11 refusals** `[ASSUMPTION]` are as many as fit into 5 minutes at the pace of rule 3. They matter only for a backend that reports an unlock each time and refuses again: without them it could go on for ever. The same things end the count, and nothing else does.

**An unlock during the attempt.** If the backend reported an unlock while the refused call ran, nobody knows which was first. The refusal costs the same, but the 30 s of rule 3 do not apply. All other limits do: delay, window, cooldown and hint. The 5 minutes go on. Three details:

- A check that began while the call ran and says "not locked" counts like such a report, as long as the state still waits for its answer. A check that became void, because events were lost or a lock was reported after it was due, proves nothing (ADR-0018). Then the 30 s apply.
- The time in the report counts, and not the time at which it is heard. An unlock that is older than the refused call but heard after it ends the wait of rule 1. The 30 s still apply, because the refusal is newer. An unlock from the start of the call on ends the 30 s, whenever it is heard, also on a link that closes already. So does a report that a wrong clock dates in the future: the 11 refusals and the window still bound the attempts.
- If events were lost while the refused call ran, the unlock may be among them, and no other report may follow. Then control does not begin to wait, and rule 3 applies at once. No wait has begun, so the 5 minutes go on.

**The old connection closes first.** A start after a reported unlock waits until `disconnect()` has returned, at most 800 ms.

**The end of the budget.** The cooldown after the fifth attempt counts from the failure, so it goes on while control waits for the unlock. If ten attempts are charged and a later release is refused, control is `Failed` at once: no attempt is left that an unlock could start.

**The user** goes on with `RetryControl` at any time, also in the pause. It starts at once, with a fresh budget, an empty window and new 5 minutes. A check of the old connection that still runs can no longer make control `Ready`, and it plans nothing. The next connection begins with a check of its own, so it also finds the lock again if there is one. If the phone is still locked, rule 3 begins again. While the pause lasts, the window shows the lock (`DeviceLocked` has priority over other causes) and that a retry is needed. No new value of `ControlState` is needed: `Failed` means that only the user can go on.

**How the application learns of an unlock without a connection.** It does not. Neither the picture nor time proves it. Only an attempt finds out, so an unlock can stay unnoticed for up to 30 s, or until the user retries after the pause.

### The last look before the call

Rule 5 is about the call of `connect()`, like the 30 s of rule 3. Between the decision and the call, time can pass. So the actor looks at the clock once more, right before the call:

- If the 5 minutes are over at that look, nobody makes the call, and control waits for the user. **Exactly at the end is over.** 1 µs earlier is not.
- A start without a call was none. It gives its place in the window and its number back. It costs no attempt, it is no refusal and no failure of the backend, and nothing has to be closed.
- The look decides nothing else. It ends no start before the 5 minutes are over, and adds no wait.
- A call that has begun may end, also after the 5 minutes, as in rule 5.
- A start that the user asked for is never too late: `RetryControl`, a new authorization, another target, and the first connection of a session.
- **What stays:** the operating system can stop the thread between this look and the first instruction of the backend. Then the call begins late, once, and no check of this process can prevent or see that. So this is no promise of hard real time ([KI-40](../known-issues.md)).

### No endless retries

Between two resets of the budget, a start is either charged or refused by the lock. At most 10 are charged, and nothing starts after the tenth. Only a charged start can end a row of refusals, and after the eleventh refusal in a row nothing starts. So each charged start has at most 10 refusals before it: at most 10 × 11 = **110 starts**, never more than 5 in 60 s, and then the user has to act. The same number holds if the last row ends with an eleventh refusal instead.

**What the 110 count, exactly (CR-48).** Automatic starts of control within one session and for one target, from one reset of the budget to the next one or to the end. A reset of the budget is one of four things: 30 s of proven health without a known lock (ADR-0025), `RetryControl` or a new authorization, another target, another session. Nothing else is one. In particular, the end of a cooldown, the end of an entry of the window, a proof that the phone is not locked, and a connection that worked for less than 30 s are none. The start that the user asks for is not automatic and does not count. After 30 s of health a new 110 begin, so a phone that is well for 30 s between its failures is called without an end, and never more than 5 times in 60 s. That is wanted: such a connection works.

The number was reached with the reducer (`cr_48_the_bound_of_110_starts_is_reached_and_not_passed`) and with the actor and the mock (`cr_48_a_hostile_phone_gets_110_starts_and_no_more`). A judge that knows only the inputs and the effects counts it in every random run. The model of the first version of this record had found the same.

### Transitions

"Locked wait" is the wait of rule 3. **In every row, no start comes at or after the end of the 5 minutes, or after the eleventh refusal in a row.** The pause follows instead. All of these are for a connection that does not exist, unless the row says so.

| State | Event | Next state | Window | Charged | Next start |
|---|---|---|---|---|---|
| `Recovering`, attempt runs | `connect` refused: locked | Locked wait. The number stays. 5 minutes begin, if they do not run. | Start stays | No | Start + 30 s |
| `Recovering`, attempt runs | First release refused: locked, no events | Locked wait | Start stays | No | Start + 30 s |
| `Recovering`, attempt runs | First release refused: locked, with events | Waits for the unlock on the open connection | Start stays | No | None |
| `Recovering`, attempt runs | Connected, the check says "locked" | Connected and locked, heartbeats go on | Start stays | Yes | None |
| `Recovering`, attempt runs | Error of the transport | Backoff | Start stays | Yes | ADR-0006 |
| `Recovering`, attempt runs | 5 minutes passed | The attempt goes on. If it fails: pause. | — | At its end | None |
| `Recovering`, the backend was not called yet | 5 minutes passed at the last look before the call | Pause: `Failed` | Start taken back | No | None |
| Backoff or cooldown | 5 minutes passed since a refusal | Pause: `Failed` | — | — | None |
| Locked wait | 30 s passed, window has room | `Recovering`, attempt runs | One more | — | — |
| Locked wait | 5 minutes passed | Pause: `Failed` | — | — | None |
| Locked wait | `RetryControl` | `Pairing`, connects | Emptied | Fresh budget | At once, not automatic |
| Locked wait | `UserStop`, authorization lost, other target | Ends | — | — | None |
| Waits for the unlock | Unlock reported | `Recovering` | — | — | The latest of delay, window, cooldown and hint |
| Waits for the unlock | Events lost | Locked wait | — | — | Refused start + 30 s |
| Waits for the unlock | `Disconnected` | Locked wait. The refused attempt is already settled. | — | No | The latest of refused start + 30 s and ADR-0006 |
| Pause | Time, a late answer, a reported unlock | Pause | — | — | None |
| Pause | `RetryControl` | `Pairing`, connects | Emptied | Fresh budget | At once |

### What ends what

Eight things are kept apart, and no event clears all of them by accident. "—" means that the event leaves it alone.

| Event | Number and cycle | Window | Refusals in a row | 5 minutes | Healthy span | Planned attempt | Running attempt | Only the user can go on |
|---|---|---|---|---|---|---|---|---|
| Proof that the phone is not locked: a good check by ADR-0018 | — | — | 0 | End | Grows | — | Charged | — |
| Reported unlock, no proof yet | — | — | — | Begin again if control waited for it | — | Planned if control waited for it. The 30 s of rule 3 do not apply if the unlock is from the start of the refused call or later. | — | — |
| Events lost | — | — | — | Begin again if control waited for an unlock | Nothing is added | Planned if control waited, at least 30 s after the refused start | — | — |
| `DeviceLocked` refuses the attempt | — | — | One more | Begin if they do not run. Stand still while control waits for a report. | Ends | Planned, or a wait for the report | Ends without a charge | At 5 minutes or 11 refusals |
| Connected, and the check says "locked" | — | — | — | — | Grows | — | Charged | — |
| Connected and locked, proven for 30 s | Wait for the first proof without a lock | — | 0 | End | Grows | — | — | — |
| Connected and not locked, proven for less than 30 s | — | — | 0 | End | Grows | — | Charged | — |
| Not locked, proven for 30 s (ADR-0025) | 1, first cycle, no cooldown | — | 0 | End | Goes on | — | — | — |
| Transport lost or any error that may be tried again | — | — | — | — | Ends | Planned | Charged | After the tenth charge |
| `RetryControl`, `Reauthorized` | 1, first cycle | Empty | 0 | End | Ends | Replaced by that of the user | Forgotten | No |
| `UserStop` | — | — | — | — | Ends | Dropped | Forgotten | The session ends |
| Another target | 1, first cycle | Empty | 0 | End | Ends | Dropped, the new target connects | Forgotten | No |
| Another session | All of it is new, with a new seed | | | | | | | No |
| Authorization lost, or another final error | — | — | — | — | Ends | Dropped | Forgotten | Yes |
| Cooldown is over | — | — | — | — | — | May start | — | — |
| 60 s after a start | — | That entry ends | — | — | — | May start | — | — |

No row touches a doubt, `ReleasePending`, a known lock or the confirmation of the target. Those have owners and rules of their own (ADR-0003, ADR-0004, ADR-0018). Another target needs a new confirmation, and a lock of the phone that was left stays known until evidence ends it.

## Compatibility impact

ADR-0006 changes in three places. **Counted attempt:** a refusal by the lock is a start of the window and no attempt of a cycle, and the charge comes at the end of the attempt. **After the fifth failure:** control can become `Failed` earlier, after 5 minutes or 11 refusals, even with no charged attempt. **Reset:** none while the phone is known to be locked. No frozen interface changes, and no enum gets a value. The first release needs its own error kind for this: today the state replaces `DeviceLocked` by `Transient` in two cases before it decides about the connection, so S5 has to classify the refusal before that.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Count refusals like failures (as today's text) | `Failed` after 75 s on a phone that works |
| No limit in time | An attempt every 30 s for a whole night, which can cost the battery of the phone |
| Charge at the start and refund after a refusal | Two answers of one attempt could refund twice |
| Wait for the user at once | Every short lock would need a click |
| Take a changing picture as a proof of the unlock | ADR-0018: the picture is no evidence about control |

## Required regression tests

Written with S5: `retry_locks.rs`, `retry.rs` and `actor_retry.rs`. They are counted apart from the 122 contracts. Times in seconds after the first refusal, attempts refused at once.

| ID | Situation | Expected |
|---|---|---|
| A24-01 | `connect` refused for 5 minutes | Starts at 30, 60, … 270. None at 300. `Failed`. |
| A24-02 | 29,999 and 30,000 ms after a refused start | No start; one start |
| A24-03 | 299,999 and 300,000 ms after the first refusal, a start due then | One start; pause |
| A24-04 | Each refusal takes 0 s, and 5 s | The pace counts from the starts, no two attempts overlap, and 11 refusals fit into 5 minutes only with the 5 s |
| A24-05 | Three failures, one refusal, one failure | The delay after the last one is that of attempt 5 |
| A24-06 | Lock and transport failure in turn, for one hour | Ends with the user, at most 5 starts in any 60 s |
| A24-07 | First release refused, without events | Locked wait, `ReleasePending` stays, input closed. A later release refused the same way: attempt 1 by ADR-0006, nothing counted as a refusal. |
| A24-08 | First release refused, with events. The unlock is reported after 8 hours; is lost with other events; the link breaks after 1 s | No start before, then one; one after 30 s; one after 30 s. The same for a later release, counted from its refusal. |
| A24-09 | Connected and locked, with and without events | No attempt for ten minutes |
| A24-10 | Refusal, then a second answer of the same attempt | Charged once or not at all, one attempt |
| A24-11 | Refusal and `Disconnected` in one batch, both orders | One attempt, and in one batch both orders are charged as a failure of the transport, because the event is ranked first |
| A24-12 | Unlock reported while the refused call runs | The next start does not wait for 30 s, the 5 minutes go on |
| A24-13 | An unlock reported 100 times during the pause; an unlock after each of 100 refusals | No start; the pause after 11 refusals |
| A24-14 | `UserStop` in the same batch as a start that is due, both orders | No start |
| A24-15 | Authorization lost, unsupported, other target during the locked wait | No start of the old schedule, then or later |
| A24-16 | `RetryControl` during the wait, during a running attempt, and in the pause | At once; refused; at once, with new 5 minutes |
| A24-17 | Window full of failures, then a refusal | The later of the window and 30 s |
| A24-18 | The process sleeps for ten minutes during the wait | One transition, no start, pause |
| A24-19 | A doubt and a pending release exist before the lock | Both are still there after every start and after the pause |
| A24-20 | The stream fails and recovers meanwhile | Its budget and its starts are the same as without the lock |
| A24-21 | Refused once, then failures of the transport until 300 s | No start at or after 300 s, `Failed` |
| A24-22 | Refused, then healthy and locked for an hour, then lost | Automatic starts go on, with new 5 minutes at the next refusal |
| A24-23 | Locked, connects and drops after 31 s, for eight hours | Ends with the user after 10 charged attempts |
| A24-24 | Refused with a hint of 60 s, unlock after 1 s; refused with a hint of exactly 300 s | Start at 60 s; pause, because the 5 minutes are over |
| A24-25 | Connected in doubt, also with a refused first release; without metrics in the mode `Absolute`; the check ends with the error `DeviceLocked` | Charged at the first check that answers. `RetryControl` is not refused because of the attempt. |
| A24-26 | Start at 299 s, refused with events at 304 s; the eleventh refusal with events, then an unlock, lost events or `Disconnected` | Pause, no start |
| A24-27 | Start due at 299.999 s. The thread sleeps for 0, 999, 1,000, 1,001 and 100,000 µs before the last look. The same for a hint of 299,999 ms. | One call at 299.999 and 299.999999 s. No call for the other three: pause, and the user can go on. |
| Property | Random locks, failures, unlocks and user actions, 100,000 cases | A judge of its own counts starts, charges and windows. At most one attempt at a time. |
