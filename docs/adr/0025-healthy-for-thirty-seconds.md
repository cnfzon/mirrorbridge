# ADR-0025: What "healthy for 30 seconds" means

- Status: Accepted
- Accepted: 2026-12-29, option D, by the maintainer in Master Task 007.5, section B2
- Date: 2026-12-29
- Amends: [ADR-0006](0006-session-derivation.md), the rule "Reset", and the same words in [ADR-0014](0014-first-reconnect-after-a-close.md) ("`Live` for 30 s without interruption")
- Classification: Contract ambiguity (CR-45)

The maintainer rejected the time between the first evidence and the end of the connection as a measure, and preferred a predicate of its own or evidence that has to stay recent. Step S5 implements option D. The times are `[ASSUMPTION]`.

## Original requirement

ADR-0006: "After 30 s without interruption in `Live` or `Ready`, the attempt number and the cycle go back to the start. The window is not cleared."

## Evidence of the conflict

Since step S4, a control connection that works can leave `Ready`: for new abilities, for missing metrics in the mode `Absolute`, and with a doubt it never becomes `Ready`. Read literally, such a connection never earns a reset. Read loosely, a connection that merely exists does, also if it has hung since its first second. The [comparison](../phase-1b3-s5-design.md#5-healthy-for-30-s) shows both on the same timelines.

## Proposed change

**Option D: what counts is proven health of the transport, with recent evidence and named ends.** Each side has a span of its own, `since` and `last`, for its current epoch. When `last - since` reaches 30,000 ms, the attempt number and the cycle go back to the start **at that proof**. No timer is needed, and what happens later cannot take it back.

**Control**

| | |
|---|---|
| Begins | With the first proof after the first release of this epoch has succeeded |
| A proof | A health report of a check of this epoch that is good by ADR-0021: made for this check and within its limit, connected, authorized, and with abilities that are not older than the known ones. It counts once, at `observed_us`. |
| Grows | With each proof, to its time. Never with time alone. |
| Is broken by | The end of the connection. A bad report of a check, or an error of it other than `DeviceLocked`. A failed release. A state in which only the user can go on. More than 5,000 ms between two proofs. Then the next proof begins a new span. |

**Stream**

| | |
|---|---|
| Begins | With the first `Live` of this epoch |
| Grows | To the newest evidence while the state is `Live`. Without evidence support, to the newest valid frame. |
| Is broken by | `Dead`, a close, a reconnect, or 1,000 ms without interruption in `Stalled`. During a shorter `Stalled` the span does not grow. It is not subtracted either: the next evidence counts from where the span began. |

**5,000 ms** is longer than the 4.0 s that can lie between two answers of a backend that works while commands go first ([S4](../phase-1b3-s4-design.md#13-what-interrupted-checks-cost-a-backend)).

A check can come later than that, and still nothing is wrong: a command may run for up to 6.5 s, and two checks with a read of the geometry between them can take 5,000 ms. Then the span begins again. That is the safe direction, and it delays the reset by 30 s at most, unless such commands never stop.

**While the phone is known to be locked, the span grows and nothing is reset.** The reset follows with the first proof without a lock ([ADR-0024](0024-retries-while-the-phone-is-locked.md)).

**What it does not do.** It does not clear the rolling window, a doubt, `ReleasePending` or a lock. It opens nothing. The two sides never read each other's span. A repeated event adds nothing, because a check answers once and `last` only grows. An answer of an older epoch is stale and never reaches the span.

### Truth table for control

| # | Situation | Counts as healthy | Reason |
|---|---|---|---|
| 1 | Connected, released, checks good | Yes | |
| 2 | Connected, nothing proven yet | No | No proof |
| 3 | Locked, and the report says so | The span grows, the reset waits for the unlock | The transport answered. A reset during a lock would allow retries without end. |
| 4 | Locked, and the check ends with the error `DeviceLocked` | Adds nothing, breaks after 5 s | An error carries no report |
| 5 | Unauthorized | No, broken | Only the user goes on, with a fresh budget |
| 6 | Metrics missing, any mode | Yes | ADR-0005 and ADR-0017: the metrics are no sign of the transport |
| 7 | Geometry barrier runs | Yes | Another cause, with its own end |
| 8 | New abilities | Yes, if the report knows them or newer ones | The next check adopts them |
| 9 | A report with older abilities | No, broken | It is a failed check since S4 |
| 10 | First release still pending | No | The connection was not usable yet |
| 11 | A later release pending | Yes | It has a limit of its own |
| 12 | A release failed, also in doubt | No, broken until one succeeds | Otherwise a connection that cannot release would earn a new budget |
| 13 | Doubt (`Unknown`), release succeeded | Yes | The budget is about the transport. The doubt stays. |
| 14 | One failed heartbeat | No, broken | "Without interruption" |
| 15 | Events lost | Adds nothing until the next proof | If the link is gone, that check says so |
| 16 | Gesture without end | Adds nothing, breaks after 5 s | No check ends (ADR-0022). A successful command is no proof (S4, D7). |
| 17 | Windows sleeps or the actor is not polled | Broken by the gap | Nobody knows what happened in between |
| 18 | Stream `Stalled` or `Recovering` | Yes | The sides are independent |
| 19 | Works for 29 s, fails, again and again | No | Each connection begins a new span |
| 20 | A command of 5 s | Yes, or broken if the gap passes 5 s | See above |

### A report that is heard late (CR-51)

29 s are proven. The backend makes the next report 30 s after the first one, and nobody polls the actor for ten minutes. Then it hears that report, perhaps together with a failure, a lock or the end of the link. Four questions look alike and have different answers:

| Question | Answer | Record |
|---|---|---|
| Was the connection healthy for 30 s? | Yes. The report was made for its check and within its limit, and it says when. The budget is reset at that moment. | This one, ADR-0021 |
| Is it healthy now? | Nobody knows. The time in between adds nothing, and more than 5,000 ms to the next proof begin a new span. | This one |
| May a command go out? | Not because of this report. A new effect needs evidence of the stream that is less than 250 ms old. | ADR-0002 |
| May the report lift a closing cause? | As ADR-0021 says today. Whether it should, after so long a time, is the open question of [ADR-0023](0023-evidence-heard-late.md), which stays `Proposed`. | ADR-0018, ADR-0021 |

So these records decide the case without a new rule. What comes with the report has its own effect:

- **The end of the link in the same turn** is ranked first, and it ends the connection. The answer of a connection that is over is stale: no reset.
- **The end of the link in a later turn** finds the budget reset. The failure is the first one of a new cycle.
- **A lock in the same turn** is known before the report counts. The span grows, and the reset waits for the first proof without a lock.
- **A failed check** cannot be in the same turn, because only one check runs at a time.

The window is not cleared in any of these cases, so a late report can never allow more than 5 starts in 60 s.

## Compatibility impact

The rule becomes stricter for a connection with failed checks and looser for one that is not `Ready` for a reason that is not the transport. While the phone is known to be locked, the reset waits. The numbers of ADR-0006 stay. RT-06-14 keeps its limits, 29,999 and 30,000 ms, measured between proofs.

## Alternatives considered

| | Alternative | Why not |
|---|---|---|
| A | From the first proof to the end of the connection | A connection that hangs, or that slept for ten minutes, earns a full budget |
| B | `Live` or `Ready` without a break | A phone with new abilities every 20 s, or a doubt, never earns a reset |
| C | A predicate, evaluated at the end of the connection | Close to D. Without a limit for the gap it has the fault of A after a sleep. Evaluated at the end, three failed checks would erase an hour of health. |

**Price of D.** A connection with one failed check every 20 s never earns a reset. That matters only if it is also lost ten times. A receiver without evidence support is `Stalled` on every still picture, so its stream can use up its five attempts over a long session. Both are on the safe side, and M4 shows how often they occur `[VERIFY_ON_DEVICE]`.

## Required regression tests

RT-06-14 for both sides, in three modes, with 29,999 and 30,000 ms. Every row of the table. Gaps of 5,000 and 5,001 ms. `Stalled` for 999 and 1,000 ms. For A14-01 of ADR-0014, the 30 s count between the first and the newest evidence, not until the close. A sleep of ten minutes. An hour of health and then three failed checks: the number is 1. The same answer twice, and answers of an old epoch: no change. A property with a judge of its own that calculates the spans from the reports.
