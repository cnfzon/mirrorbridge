# ADR-0024: Reconnects of control while the phone is locked

- Status: Proposed
- Date: 2026-12-29
- Would amend: [ADR-0006](0006-session-derivation.md), "Counted attempt" of control
- Classification: Gap in an accepted record

The maintainer gave the direction in Master Task 007.4.2, section F, and decides about this text. Nothing here is implemented. 30 s and 5 minutes are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## Original requirement

- ADR-0006 counts every automatic start of a reconnect. After two cycles of five, control is `Failed`.
- The specification, section 2.5, for `DeviceLocked`: stop, and wait until the user unlocks the phone.
- [ADR-0018](0018-evidence-of-an-unlock.md): only evidence that is newer than the lock ends it, and S5 decides how often a backend without events tries.

## Evidence of the conflict

A backend that refuses `connect` or the first release while the phone is locked fails each time. If it refuses at once, ten attempts are used up 75 s after the loss (calculated without the random factor). Control is `Failed` although nothing is broken. Phones are locked for longer than that all the time.

## Proposed change

A lock is no failure of the transport. So it gets a pace and an end of its own.

| # | Situation | Rule |
|---|---|---|
| 1 | The connection exists and the backend reports events | Wait for the reported unlock, then a check that passes (ADR-0018). No attempt. |
| 2 | The connection exists and the backend reports no events | The heartbeat asks (ADR-0016, ADR-0018). No attempt. |
| 3 | No connection, and the last attempt was refused with `DeviceLocked` | The next automatic start is at least 30 s after the start of the refused one |
| 4 | What a refusal costs | The start stays in the rolling window. The number of the attempt and the cycle do not change. |
| 5 | 5 minutes without a connection after the first refusal in a row, or 11 refusals in a row | No more automatic starts. Control waits for the user. |
| 6 | `UserStop`, a lost authorization, a backend that is not supported, another target | End the schedule at once, in the same transition |

**What counts as a refusal.** An attempt ends in exactly one of three ways, and the first one counts:

| End of an attempt | Examples | Cost |
|---|---|---|
| Refused by the lock | `connect` fails with `DeviceLocked`. The first release of the new connection fails with `DeviceLocked` and the connection ends. | The start in the window |
| Failed or connected | Every other error that may be tried again. Also a connection that becomes `Ready`, or that works while the phone is locked. | The start in the window, and one attempt of the cycle |
| Ended for good, or replaced | `AuthExpired`, `UserStop`, a new target, `RetryControl` | Nothing is counted any more: the schedule ends |

The attempt is charged **when it ends and not when it starts**. Nothing is ever refunded, so it cannot be refunded twice. The state keeps the running attempt in one place and takes it out when it is charged. A later answer of the same attempt finds nothing to charge.

**The 5 minutes** begin with the first refusal. Failures of the transport in between do not stop them. Only these end them: evidence by ADR-0018 that the phone is not locked, `RetryControl`, another target, or another session. A reported unlock is no such evidence. While control waits for it on an open connection (rule 1), no attempt runs, so that wait has no limit, and the 5 minutes begin again when it ends.

**The 11 refusals** `[ASSUMPTION]` are as many as fit into 5 minutes at the pace of rule 3. They matter only for a backend that reports an unlock each time and refuses again: without them it could go on for ever. The same things end the count, and nothing else does.

**An unlock during the attempt.** If the backend reported an unlock while the refused call ran, nobody knows which was first. The refusal costs the same, but the next start need not wait for 30 s, only for the delay of ADR-0006 and the window. The 5 minutes go on.

**The user** goes on with `RetryControl` at any time, also in the pause. It starts at once, with a fresh budget, an empty window and new 5 minutes. If the phone is still locked, rule 3 begins again. While the pause lasts, the window shows the lock (`DeviceLocked` has priority over other causes) and that a retry is needed. No new value of `ControlState` is needed: `Failed` means that only the user can go on.

**How the application learns of an unlock without a connection.** It does not. Neither the picture nor time proves it. Only an attempt finds out, so an unlock can stay unnoticed for up to 30 s, or until the user retries after the pause.

### No endless retries

Between two resets of the budget, a start is either charged or refused by the lock. At most 10 are charged. A row has at most 11 refusals, and only a charged start can prove that the phone is not locked. So there are at most 10 + 11 × 11 = 131 starts, never more than 5 in 60 s, and then the user has to act. A [model](../phase-1b3-s5-design.md#10-what-was-checked) of the rules, not of the product, found at most 99 with regular patterns and 27 in 100,000 random runs.

### Transitions

"Locked wait" is the wait of rule 3. All of these are for a connection that does not exist, unless the row says so.

| State | Event | Next state | Window | Charged | Next start |
|---|---|---|---|---|---|
| `Recovering`, attempt runs | `connect` refused: locked | Locked wait. 5 minutes begin, if they do not run. | Start stays | No | Start + 30 s |
| `Recovering`, attempt runs | First release refused: locked, no events | Locked wait | Start stays | No | Start + 30 s |
| `Recovering`, attempt runs | First release refused: locked, with events | Waits for the unlock on the open connection | Start stays | No | None |
| `Recovering`, attempt runs | Connected, the check says "locked" | Connected and locked, heartbeats go on | Start stays | Yes | None |
| `Recovering`, attempt runs | Error of the transport | Backoff | Start stays | Yes | ADR-0006 |
| Locked wait | 30 s passed, window has room | `Recovering`, attempt runs | One more | — | — |
| Locked wait | 5 minutes passed | Pause: `Failed` | — | — | None |
| Locked wait | `RetryControl` | `Pairing`, connects | Emptied | Fresh budget | At once, not automatic |
| Locked wait | `UserStop`, authorization lost, other target | Ends | — | — | None |
| Backoff | Attempt refused: locked | Locked wait. The number stays. | Start stays | No | Start + 30 s |
| Waits for the unlock | Unlock reported | `Recovering`, or the pause after 11 refusals | — | — | Now, if the window has room |
| Waits for the unlock | `Disconnected` | Backoff | — | — | ADR-0006 |
| Pause | Time, a late answer, a reported unlock | Pause | — | — | None |
| Pause | `RetryControl` | `Pairing`, connects | Emptied | Fresh budget | At once |

## Compatibility impact

ADR-0006 changes in one row: a refusal by the lock is a counted start of the window, and no counted attempt of a cycle. No frozen interface changes, and no enum gets a value. The first release needs its own error kind for this: today the state replaces `DeviceLocked` by `Transient` in two cases before it decides about the connection, so S5 has to classify the refusal before that.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Count refusals like failures (as today's text) | `Failed` after 75 s on a phone that works |
| No limit in time | An attempt every 30 s for a whole night, which can cost the battery of the phone |
| Charge at the start and refund after a refusal | Two answers of one attempt could refund twice |
| Wait for the user at once | Every short lock would need a click |
| Take a changing picture as a proof of the unlock | ADR-0018: the picture is no evidence about control |

## Required regression tests

Written with S5, if this record is accepted. They are counted apart from the 122 contracts. Times in seconds after the first refusal, attempts refused at once.

| ID | Situation | Expected |
|---|---|---|
| A24-01 | `connect` refused for 5 minutes | Starts at 30, 60, … 270. None at 300. `Failed`. |
| A24-02 | 29,999 and 30,000 ms after a refused start | No start; one start |
| A24-03 | 299,999 and 300,000 ms after the first refusal, a start due then | One start; pause |
| A24-04 | Each refusal takes 5 s | The pace counts from the starts, and no two attempts overlap |
| A24-05 | Three failures, one refusal, one failure | The delay after the last one is that of attempt 5 |
| A24-06 | Lock and transport failure in turn, for one hour | Ends with the user, at most 5 starts in any 60 s |
| A24-07 | First release refused, without events | Locked wait, `ReleasePending` stays, input closed |
| A24-08 | First release refused, with events, and the unlock reported after 8 hours | No start before, then one |
| A24-09 | Connected and locked, with and without events | No attempt for ten minutes |
| A24-10 | Refusal, then a second answer of the same attempt | Charged once or not at all, one attempt |
| A24-11 | Refusal and `Disconnected` in one batch, both orders | One attempt, the same result |
| A24-12 | Unlock reported while the refused call runs | The next start does not wait for 30 s, the 5 minutes go on |
| A24-13 | An unlock reported 100 times during the pause; an unlock after each of 100 refusals | No start; the pause after 11 refusals |
| A24-14 | `UserStop` in the same batch as a start that is due, both orders | No start |
| A24-15 | Authorization lost, unsupported, other target during the locked wait | No start of the old schedule, then or later |
| A24-16 | `RetryControl` during the wait, during a running attempt, and in the pause | At once; refused; at once, with new 5 minutes |
| A24-17 | Window full of failures, then a refusal | The later of the window and 30 s |
| A24-18 | The process sleeps for ten minutes during the wait | One transition, no start, pause |
| A24-19 | A doubt and a pending release exist before the lock | Both are still there after every start and after the pause |
| A24-20 | The stream fails and recovers meanwhile | Its budget and its starts are the same as without the lock |
| Property | Random locks, failures, unlocks and user actions, 100,000 cases | A judge of its own counts starts, charges and windows. At most one attempt at a time. |
