# ADR-0026: How long a backend may ask to wait

- Status: Accepted
- Accepted: 2026-12-29, option D, by the maintainer in Master Task 007.5, section B3
- Date: 2026-12-29
- Amends: [ADR-0006](0006-session-derivation.md), retry rules
- Classification: Gap in the specification (CR-46)

The maintainer rejected a cut at 60 s and chose option D. Step S5 implements it. The limit of 5 minutes is `[ASSUMPTION]`.

## Original requirement

Specification, section 2.5: `ControlError` has `retry_after_ms: Option<u64>`. No text says what it does. The type itself says: "Earliest useful time for another connection attempt, in milliseconds from now. Never a permission to send the command again."

## Evidence of the conflict

Before S5, the value was lost before the reducer saw it (CR-44, [error matrix](../phase-1b3-s5-design.md#4-errors-on-their-way-to-the-state)). The first design of S5 cut it at 60 s. Then the application would ask again at a time at which the backend has said that it is useless, and each such attempt would use the budget.

## Proposed change

**Option D.** Three things are kept apart:

| | Meaning | Rule |
|---|---|---|
| Hint of the backend | Not useful before | A lower limit for the next **automatic** start |
| Limit of the product | 300,000 ms | Up to it, the whole wait is respected. Above it, nothing starts by itself, and control waits for the user (`Failed`). The hint is never shortened. |
| Action of the user | `RetryControl` | Starts at once and drops the hint. The user knows more than the backend. |

1. `earliest = max(request, failure + delay, hint, window, cooldown, wait of a lock)`. No start comes before the latest of them.
2. The hint counts from the transition in which the state hears the error. That is never earlier than the backend meant.
3. `None` and 0 ms mean no additional wait. Neither shortens a delay.
4. The kind of the error decides first whether anything is tried again. A hint never makes a final error one that can be tried again.
5. A hint counts only with an error that ends the connection or the attempt. With any other error, no connection attempt follows, so there is nothing to delay, and it is not kept.
6. While an attempt waits, a later hint of the same epoch can only move it later. The limit of the product counts from the first failure of this wait, so repeated hints cannot go on for ever.
7. The hint ends with the start of an attempt, `RetryControl`, `UserStop`, another target and the end of the session. A hint of an older epoch is stale like its error.
8. The conversion to microseconds and the sum saturate. A value that is above the limit is found before the sum, so `u64::MAX` never becomes a time.

| Hint in ms | Start after a failure, attempt 1 (400 to 600 ms) | Non-retryable kind |
|---|---|---|
| None, 0, 1 | 400 to 600 | None |
| 499 | 499 to 600 | None |
| 500 | 500 to 600 | None |
| 501 | 501 to 600 | None |
| 30,000 | 30,000 | None |
| 59,999; 60,000; 60,001 | The same value | None |
| 300,000 | 300,000 | None |
| 300,001; `u64::MAX` | None, the user | None |

**If the wait of a backend ever has to be kept,** and not only makes sense, that needs a contract of its own. Today every hint is advice, and only therefore may the user drop it.

With a refusal by a locked phone, the 5 minutes of [ADR-0024](0024-retries-while-the-phone-is-locked.md) win: a hint of 300,000 ms then ends in the pause. The window, the cooldown and the wait of a lock can only move these times later. The stream has no hint, because the receiver reports no `ControlError`.

## Compatibility impact

`ControlBackend` and `ControlError` do not change. Events of the reducer get the hint next to the kind.

## Alternatives considered

| | Alternative | Why not |
|---|---|---|
| A | Ignore it | Attempts that the backend has called useless use up the budget |
| B | At most 60 s | The same, only later. An attempt at 60 s after a hint of 300 s is as useless as one at 500 ms. |
| C | Always respect it | `u64::MAX` or a wrong unit stops the recovery for ever, and nobody tells the user |

## Required regression tests

All values of the table, each with a retryable and a final kind. Each source: `connect`, the first release, a check, a read of the barrier, a command that ended the link. Two hints during one wait, in both orders. A hint together with a full window, a cooldown and a lock: the latest wins. `RetryControl`, `UserStop`, another target and another session during the wait. An old epoch. A clock near its end.
