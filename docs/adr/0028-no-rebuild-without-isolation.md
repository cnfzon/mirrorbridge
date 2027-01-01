# ADR-0028: No rebuild after 2,000 ms without isolation

- Status: Accepted
- Accepted: 2026-12-30, by the maintainer in Master Task 007.6, ruling D2
- Date: 2026-12-30
- Amends: [ADR-0004](0004-control-contract-amendments.md), point 5, the first bullet after the table of the paths
- Amended by: [ADR-0033](0033-repeat-a-release-after-a-reported-end.md) of 2027-01-01 (P1B2-P08-04 after a reported end, on a connection that still works). The text below stays as it was accepted, and its open question stays open for a lost connection.
- Classification: Conflict within an accepted record

Only what is written under "Decision" was accepted. The [open question](#open-question) was not.

## Original requirement

ADR-0004, point 5: "The actor waits for path A on the usable connection for at most 2,000 ms after the timeout. After that, or if the connection is lost, it rebuilds the session. A backend without isolation then needs path C." The 2,000 ms are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## Evidence of the conflict

- **The rebuild helps nobody without isolation.** Path B needs `OperationIsolation::Verified`. With `NotGuaranteed` the new connection proves nothing about the old operation, so the doubt stays.
- **It destroys the only evidence.** `OperationEnded` counts only from the original control epoch (point 6). After the rebuild, path A is impossible for good.
- **It costs an attempt of the budget** for a connection that worked.
- The same point says that the connection stays open while path C waits. A connection that is torn down after 2,000 ms is not that connection.

Every real backend is `NotGuaranteed` until P4B has evidence, so this is the normal case and not the exception.

## Decision

The doubt began on a connection. "Original" below means that connection: the same session and control epoch.

| Situation | Rule |
|---|---|
| Original connection usable, less than 2,000 ms since the result became unknown | Wait for path A. Nothing else is started. |
| Exactly 2,000 ms or later, `Verified`, same origin | Path B: disconnect, new control epoch, connect, clean up, validate. The scheduler of S5 starts it and counts it once. |
| Exactly 2,000 ms or later, `NotGuaranteed` | **The time alone ends no connection.** The actor goes on listening for `OperationEnded`, without a limit. Path C is offered as soon as all conditions of [ADR-0013](0013-user-confirmed-recovery.md) hold. |
| The connection is really lost, at any time | The reconnect of ADR-0006 and S5, as for every loss |
| No evidence, and path C is not available | Input stays closed. The state names the reason. The picture goes on and the user can stop. |
| The user stops, or retries by hand | As before, at any time. A retry gives up the original connection, so path A is lost. The state says so before the user decides. |

- Waiting starts no attempt, uses no budget and wakes nobody without a deadline.
- An `OperationEnded` that is processed in the same batch as the end of the 2,000 ms goes first. Then no rebuild starts.
- The end of a session, a lost authorization and a lock keep their priority.
- Time alone never ends a doubt. Neither does a rebuild with `NotGuaranteed`.

## What it changes in existing tests

| Contract | Before | Now |
|---|---|---|
| RT-04-18 | `NotGuaranteed` "waits for path C", after a rebuild | Waits for path C, or for a late path A, on the original connection. The number of `connect` calls does not change. The half about `Verified` is unchanged. |
| P1B2-D4-06 | Paths B and C in a later session | Unchanged. A later session comes from a stop and not from the 2,000 ms, so path A is already lost there. |
| P1B2-P08-04 | The first cleanup fails in doubt: "only the rebuild of ADR-0004 starts, counted once" | With `Verified`: exactly that, after 2,000 ms. With `NotGuaranteed`: nothing starts, and nothing is counted. |
| RT-04-05 | A reconnect without isolation keeps input closed | Unchanged. The reconnect comes from a real loss or from the user. |
| RT-04-20 | One hour without a retry | Unchanged, and now also true before path C is offered |
| Checks of P1B-2 and S5 that a failed cleanup in doubt starts nothing | Held because the rebuild did not exist yet | Hold with `NotGuaranteed`. With `Verified` they end after 2,000 ms. |

## Compatibility impact

No interface changes. The state gets a reason that says why control cannot recover, and whether path A can still come. For a backend without isolation and without a declared limit (KI-19), a doubt can now last until the user stops, retries, or the backend reports the end. Before, it lasted just as long, but on a connection that could no longer report the end.

## Alternatives considered

- **Keep the rebuild.** See the evidence above.
- **Rebuild once path C is refused or not available.** It would still give up path A for nothing.
- **A longer wait instead of none.** Every number would be a guess, and none of them makes the rebuild useful.
- **Keep the connection for `Verified` too.** Path B would never begin while the old connection works, although the evidence for it exists.

## Required regression tests

| ID | Situation | Expected |
|---|---|---|
| A28-01 | `NotGuaranteed`, 1,999,999, 2,000,000 and 2,000,001 µs, then one hour | No `disconnect`, no `connect`, nothing charged, one hour with a bounded number of wakes |
| A28-02 | The same, and `OperationEnded` after one hour | Path A ends the doubt |
| A28-03 | `Verified` at the same three times | One rebuild, at 2,000,000 µs, one place in the window, one charge at most |
| A28-04 | `OperationEnded` 1 µs before the limit, at it and after it | Path A, path A, path B |
| A28-05 | `Disconnected` before and after the limit | The reconnect of S5, once |
| A28-06 | `UserStop`, lost authorization and lock in the batch of the limit | They go first. No rebuild. |
| A28-07 | `RetryControl` while path A could still come | The state said that the evidence would be lost. The doubt stays after the retry. |
| A28-08 | No limit declared, no end reported | The reason is shown, the stream runs, `UserStop` ends the session in 2 s |

## Open question

Not decided, and nothing of it is implemented. The strict reading applies.

**An end that was reported, on a connection that was lost before the cleanup.** The backend reported `OperationEnded` in the original epoch, and then the release failed or the link broke. The operation is known to be over. ADR-0004 still asks for the release "in the same control epoch", so path A is lost, and only path B or C ends the doubt. A rule like "a reported end of the original epoch, together with a later release by the same origin" would be enough in theory. It would need a ruling, because it lets evidence of one connection count for another one.
