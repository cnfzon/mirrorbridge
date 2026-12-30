# ADR-0014: The first reconnect after a reported close

- Status: Accepted
- Accepted: 2026-12-29, by the maintainer in Master Task 007.4.2, option B, with the [limits](#limits-of-the-acceptance) below
- Date: 2026-12-27
- Amends: [ADR-0006](0006-session-derivation.md), the base delay of the first attempt of the stream
- Resolves: KI-22
- Classification: Conflict between two accepted records

The decision is in force. Step S5 of P1B-3 implements it. The maintainer had agreed with the direction on 2026-12-27 (Master Task 007.2.1).

## Limits of the acceptance

1. Only for a stream whose close was reported explicitly.
2. Only attempt 1 has a base delay of 0.
3. It still uses one automatic start of the budget.
4. The rolling window does not change.
5. Attempts 2 to 5 follow ADR-0006.
6. The reconnect of control does not change.
7. An evidence timeout keeps option A of KI-21.
8. A failure of the pipeline keeps the rules of KI-20.
9. `UserStop` always has priority.
10. A close that is reported twice starts nothing twice.
11. A recovery that is already pending gets no second task.
12. It never opens the input gate earlier.

## Original requirement

- [ADR-0002](0002-static-screen-liveness.md), point 4, row 1: the reconnect comes "2,000 ms after the newest evidence, or at once if the transport closed".
- ADR-0006, retry rules: "Base delay before attempts 1 to 5: 500, 1,000, 2,000, 4,000, 8,000 ms, each times a seeded factor from 0.8 to 1.2".

## Evidence of the conflict

After a reported close, the first record starts the reconnect at 0 ms, and the second one after 400 to 600 ms. Both are accepted, and neither names the other. The ruling on KI-21, `earliest_start = max(requested, failed + delay)`, does not help: for a close, `requested` and `failed` are the same moment, so the whole delay stays.

For an evidence timeout there is no conflict. The failure counts from the newest evidence, the request comes 2,000 ms later, and the first delay is at most 600 ms. The first attempt therefore starts at the request. The same holds for a pipeline that failed 2,000 ms before.

Today nothing starts a reconnect, so no user is affected.

## Decision

One rule, for the **stream** only:

> The first attempt after a failure that the transport reported has no base delay. Every later attempt follows ADR-0006 without a change.

"First" means that the attempt number of ADR-0006 is 1: the session is new, or the stream was `Live` for 30 s without interruption since the last attempt.

| Stays as it is | |
|---|---|
| Budget | The start without a delay is an automatic start and uses one of the five attempts |
| Rolling window | At most 5 starts in any 60 s. It is checked before every start and can delay this one. |
| Later delays | Attempt 2 waits 800 to 1,200 ms, and so on |
| `UserStop` | Ends every attempt, also one that is due at the same moment |
| Control | A lost control connection keeps the delays of ADR-0006. ADR-0002 says nothing about it. |

The change says when a reconnect may **begin**. Input stays closed until all closing causes are gone (ADR-0002, point 7, and ADR-0003).

### Cases

| Case | Text before | Result |
|---|---|---|
| Explicit close, attempt 1 | Contradiction: 0 ms or 400 to 600 ms | At once |
| Explicit close, attempt 2 to 5 | The delay of that attempt | Unchanged, counted from the close |
| Evidence timeout | 2,000 ms after the newest evidence (KI-21, option A) | Unchanged |
| Pipeline failure | One rebuild of the part after 2,000 ms, then the stream (KI-20) | Unchanged. A close in between is a failure of its own and follows this record. |
| Receiver failure | `Fatal` leads to `Failed` and is never retried. ADR-0002, point 5, treats an ended receiver process like a close. | `Fatal`: no reconnect. An ended process: like a close. The adapter reports which one it is (P2). |
| Reconnect storm | A sender that connects and closes at once | Only the first start is immediate. The number returns to 1 only after 30 s of `Live`, so immediate starts are at least 30 s apart. Without that, the fifth failure leads to `Faulted`. |
| Duplicate close | One reconnect task for each subsystem | The second close finds no connected stream and is counted as ignored. It starts nothing and moves no time. |
| Concurrent `UserStop` | Stop has the highest priority (ADR-0004, point 3) | No start, whatever order the events arrive in. The actor has to read both before anything starts, see the [S3 design](../phase-1b3-s3-design.md#6-simultaneous-ready-events). |
| Budget exhausted | `Failed`, session `Faulted` | Unchanged. A close gives no additional attempt. |
| Cooldown or window active | The later time wins | Unchanged. The stream has no cooldown, only the window. A full window delays also a first attempt. |
| Recovery already pending | One task | The request stays, with its ID. If its number is 1, the close removes the rest of its delay. If its number is higher, nothing changes. A reconnect that has started is not started again. |

### What S5 would need in the state

`StreamReconnect` needs one more value: whether the transport reported the failure. The time then is `requested` for attempt 1 after a report, and `max(requested, failed + delay)` in every other case. Both are checked against the window.

## Compatibility impact

ADR-0002 stays as it is. In ADR-0006 only the first base delay of the stream gets an exception. No frozen interface and no value of a limit changes.

## Alternatives considered

| | Alternative | For | Against |
|---|---|---|---|
| A | The delay of ADR-0006 always applies | One rule for all | Contradicts ADR-0002. The user looks at an old picture for half a second longer without a benefit. |
| **B** | **No delay for the first attempt after a report (accepted)** | Fulfils both records. The delay exists to protect against repeated failures, and the first one is not repeated. | One more value in the state |
| C | A short fixed delay, such as 100 ms | Gives a receiver time to free its port | A new number without evidence. If a receiver needs it, the adapter should wait for its own port. `[VERIFY_ON_DEVICE]` in P2. |
| D | No delay after any report | Simple | A sender that closes at once would use all five attempts within a second |

The random factor also spreads the load of many clients. Here one PC talks to one phone, so that reason is weak for the first attempt.

## Required regression tests

They are written with S5. They are counted apart from the 122 contracts.

| ID | Situation | Expected |
|---|---|---|
| A14-01 | Close after 30 s of `Live` | One start at the same time, one attempt used |
| A14-02 | Close 29,999 ms after the last start | The delay of the next number |
| A14-03 | Evidence timeout; pipeline failure | The start is not earlier than today |
| A14-04 | Close twice; close and timeout; close while an attempt waits | One start |
| A14-05 | Close and `UserStop` ready together, in both orders | No start |
| A14-06 | Close with a full window, and with an exhausted budget | Waits until the oldest start is 60 s old; no start |
| A14-07 | A sender that closes after each connection, for 10 minutes | `Faulted` after five attempts, and never more than 5 starts in 60 s |
| A14-08 | The control connection is lost | The delays of ADR-0006 |
| A14-09 | `Fatal`, before and after a close | No start |

## Notes of the review for S5

Added on 2026-12-29. They change no rule. They come from reading the code after step S4 and from the review of S5.

- **"The close removes the rest of its delay" has no effect today.** Without a report, attempt 1 is requested 1,000 or 2,000 ms after the failure, and its delay is at most 600 ms. So nothing is left of it when it is requested. Only a full window can still hold it back, and a close does not empty the window. After an evidence timeout, the state also ignores a later `TransportClosed`, because no connected stream is left. The rule stays, for a delay that could become longer.
- **"Counted from the close"** means the failure behind it. If the evidence was 1,000 ms old already, the transport was `Dead` before the close was reported, and the delay of the attempts 2 to 5 counts from then, as after an evidence timeout. That is at most 1,000 ms earlier.
- **Limit 9 needs care.** A transition processes every deadline that has passed before it looks at the events, also before `UserStop`. A start that is tied to its deadline would therefore come before a stop in the same batch. S5 has to start attempts only at the end of a transition, after all events. See the [S5 design](../phase-1b3-s5-design.md#3-one-start).
