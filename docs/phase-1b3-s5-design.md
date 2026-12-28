# Phase 1B-3, step S5: readiness of retries and reconnects

**Design only. Step S5 is not authorized, and nothing on this page is implemented.** Master Task 007.4 asked for it, and Master Task 007.4.1 for [section 6](#6-refinement-after-the-hardening-of-s4). Where the two differ, section 6 is newer. It checks the plan of S5 against [ADR-0006](adr/0006-session-derivation.md), [ADR-0002](adr/0002-static-screen-liveness.md), [ADR-0004](adr/0004-control-contract-amendments.md) and the code after [step S4](phase-1b3-s4-design.md). Names are proposals. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`. Sums of times are calculated and not measured.

**Result.** The state already asks for exactly one attempt for each side, `needed_attempt()`, and accepts its start, `AttemptDue`. S5 only has to decide **when** that start comes. The actor needs no new structure. Two questions should be answered first: [ADR-0014](adr/0014-first-reconnect-after-a-close.md), and what a locked phone costs ([question 2](#4-open-questions)).

ADR-0008, ADR-0012, ADR-0013 and ADR-0014 stay `Proposed`. S5 contains no recovery from `Unknown`, no path C and no state on disk. Those are S6 or need rulings of their own.

## 1. What exists after S4

| Part | State | Missing for S5 |
|---|---|---|
| `State::needed_attempt()` | At most one for each side, with an ID | Nobody starts it |
| `StreamReconnect` | `requested_us` and `failed_us` | Whether the transport reported the end |
| Control attempt | Only its ID | The time of the failure |
| `Event::AttemptDue` | Starts the attempt if the ID is still the needed one. Today a caller sends it. | The state starts it by itself |
| `automatic_starts` | Counts the starts | Number, cycle and window |
| `UserEvent::RetryControl` | Starts at once | Gives a fresh budget |

## 2. The topics

| # | Topic | Proposal | Source |
|---|---|---|---|
| 1 | Owner of the budget | The reducer. One `Retry` for each side in the session: attempt number, cycle, the last five start times, since when the side is healthy. Fixed size, about 80 bytes each. The actor only waits for `next_deadline()`, so a replay shows every start. | ADR-0006; plan, section 7 |
| 2 | Stream and control are independent | Two values of the same type that never read each other. A failure, a start and a reset of one side never change the other. A control attempt may run while the stream reconnects. | ADR-0006, "Separate budgets"; RT-06-04 |
| 3 | First delay | 500 ms × factor, 400 to 600 ms, counted from the failure. Exception for the stream: topic 5. | ADR-0006 |
| 4 | KI-21, option A | `earliest = max(requested, failed + delay)`. The times are never added together. After an evidence timeout the first attempt starts at the request, 2,000 ms after the newest evidence. | Ruling of 2026-12-27 |
| 5 | KI-22 and ADR-0014 | Option B of ADR-0014: a close that the transport reported starts attempt 1 at once. **Needs its acceptance.** Without it, S5 would have to choose between two accepted records. | ADR-0014, proposed |
| 6 | Reported close or evidence timeout | `StreamReconnect` gets `is_reported`. `TransportClosed` sets it, `Dead` and a failed pipeline do not. A report that follows a timeout removes the rest of the delay of attempt 1 and starts nothing twice. | ADR-0014, cases |
| 7 | Backoff and jitter | The delay is a pure function of `(seed, side, number of this start in the session)`. The caller gives the seed with the session. No generator lives in the state, and two parts cannot take each other's numbers. Integer arithmetic: base × (800 + n mod 401) / 1,000. | ADR-0006; RT-06-15 |
| 8 | Merging of requests | The existing rule stays: a second failure while an attempt is needed or runs asks for nothing. It also moves no time, or failures that repeat could delay the start for ever. | ADR-0006, "One task" |
| 9 | Heartbeat loss and transport loss | Both end in the same place, `need_attempt()`. They differ before it: a lost link ends at once, a silent one after three checks. Control has no exception for a reported close, because ADR-0014 is about the stream only. The delay counts from the moment when control was given up. | ADR-0016; ADR-0006 |
| 10 | Cleanup that fails | It ends the connection and asks for one attempt, as today. The new connection cleans up before it is `Ready`. If that fails too, it is the next failure of the same cycle. | ADR-0003, point 5; P1B2-P08-03 |
| 11 | `ReleasePending` | Survives the loss, the waiting and the attempt. Only a release of the newest epoch removes it. RT-03-09 tests that input never opens in between. | ADR-0003 |
| 12 | `Unknown` | A doubt stays through every reconnect and every reset of the budget. A connection that works again never ends it, and no command is sent again. While a doubt exists, a failed cleanup asks for the rebuild of ADR-0004, point 5, which counts once like any other start. | ADR-0004; P1B2-P08-04 |
| 13 | `UserStop` | Ends every needed attempt in the same transition. A start and a stop in one batch: the stop comes first (ADR-0004, point 3). | ADR-0006, case 9 |
| 14 | Session and epoch | An attempt has an ID of the process. `AttemptDue` with an old ID or session is stale. If the state starts attempts by itself, this event is needed only by tests. A new session has a new budget and an empty window. | ADR-0006, case 10 |
| 15 | After the attempt was planned, before it starts | Before each start the state looks again: the side still needs it, no user action replaced it, the window has room. **The budget is used at the start and not at the planning.** An attempt that is cancelled costs nothing. `RetryControl` replaces a planned one and is refused while one runs. | ADR-0006; ruling on KI-21 |
| 16 | Budget exhausted | Stream: `Failed` after the fifth failure, session `Faulted`. Control: 30 s, one more cycle, then `Failed`, and the picture stays. The start of the second cycle is the later of the cooldown and the window. With quick failures that is 60 s after the first start and not 30 s after the last failure. | ADR-0006 |
| 17 | P1B2-P08-02 | The test of S4 goes on: after each of the six orders there is exactly one start, one use of the budget, a release of the new epoch before `Ready`, no repeated command, and an untouched stream. Then it is `PASS`. | Exit criterion 2 |
| 18 | RT-02-02 | The stand-in in `stream_model.rs` goes away. The state must start the reconnect in the transition at 2,000 ms after the newest evidence, with ideal scheduling, also with the largest factor (600 ms after a failure at 1,000 ms). Then it is `PASS`. | KI-21 |
| 19 | Contracts, tests, limits | [Section 3](#3-contracts-and-tests) | |
| 20 | Open questions | [Section 4](#4-open-questions) | |

**Healthy for 30 s** needs no timer. The state remembers since when a side is `Live` or `Ready`, and looks at the next failure whether 30 s have passed. So 29,999 ms continue the count, and 30,000 ms start again at 1 (RT-06-14). Since S4, a connection that works can leave `Ready` for a moment, see [question 7](#4-open-questions).

**One start in the state:**

1. A side fails. If no attempt is needed or running, it notes `failed_us` and `requested_us`, and calculates `earliest`.
2. `next_deadline()` contains the later of `earliest`, the end of the cooldown, and the moment when the window has room.
3. At that time the state writes the start into the window, raises the number, and returns `Connect` or the restart of the receiver. The new epoch follows the rules of today.
4. The attempt ends with `Ready` or `Live`, or with a failure. A failure goes back to 1.

## 3. Contracts and tests

| Contract | Test |
|---|---|
| RT-03-09 | A failed cleanup, the real delay, the new epoch, and a release before `Ready`. Also if the first release of the new epoch fails. |
| RT-06-03 | No first frame for 5 s, ten times: `Discovering`, and the budget of the stream is untouched |
| RT-06-06 | Five failures of the stream, `Faulted`, and no sixth start within an hour |
| RT-06-07 | Ten failures of control, the pause, then `Failed`. The stream sees nothing. |
| RT-06-13 | A failure every 100 ms for ten minutes, for each side and for both together: never more than five starts in 60 s |
| RT-06-14 | 29,999 and 30,000 ms, for both sides |
| RT-06-15 | The same seed twice, and two seeds that differ |
| Completed as well | RT-02-02 and P1B2-P08-02. Apart from the 122: P1B2-P08-03, P1B2-P08-04, and the tests of ADR-0014 if it is accepted. |

If all pass, the matrix has 94 contracts `PASS`, 4 `PARTIAL` and 24 not implemented: 7 new ones and RT-02-02.

More tests: one microsecond around every time; a stop, a change of the target, a lost authorization and `RetryControl` at each step of an attempt, also in one batch; a sleep of ten minutes, after which one start follows and not several; a `Connect` that never answers (5,000 ms); an actor that waits for an attempt and has no other timer; a property with 100,000 cases and a judge that counts starts in every window of 60 s by itself; mutants for every limit.

| Limit | Value |
|---|---|
| Needed or running attempts | 1 for each side |
| Automatic starts | 5 in any 60 s for each side. Stream 5 in a row, control 10. |
| Deadlines | One more for each side. A start moves it or removes it, so it cannot repeat within a transition. |
| Effects | The same as today for a start by a caller. The bounds of a batch have to be searched again, because two sides can start in one transition. |
| Memory | About 200 bytes more in `State` |

## 4. Open questions

| # | Question | Recommendation | Without it |
|---|---|---|---|
| 1 | Accept [ADR-0014](adr/0014-first-reconnect-after-a-close.md), option B? | Yes | S5 cannot fulfil both records |
| 2 | **What does a locked phone cost?** A backend that refuses the connection or the first release while the phone is locked fails each time. With the rules of today, ten attempts are used after about 80 s if each one is refused at once, and control is `Failed` although nothing is broken. This happens whenever a phone stays locked for longer than that. | A lock ends the counting: with events, wait for the unlock without an attempt (as today). Without events, one attempt every 30 s that does not use the budget, but stays within the window. **This needs an ADR**, because ADR-0006 counts every automatic start. | The user has to press "retry" after each longer lock |
| 3 | Does `retry_after_ms` of an error have an effect? The specification has the field and no rule. | The later of it and the own delay, with an upper limit of 60 s, so that a backend cannot stop the recovery | It stays without effect |
| 4 | Is `AttemptDue` still an event of the public interface? | No. The state starts attempts, and tests use virtual time. | Two ways to start |
| 5 | Is a connection that authorizes and then fails its first health check a failed attempt or a new failure? | A failed attempt: only `Ready` for 30 s resets, so the result is the same | — |
| 6 | Which part starts the receiver again after its process has ended? | The state asks as today, and the adapter of P2 does it | P2 |
| 7 | Does the 30 s of a healthy side start again when it leaves `Ready` for a moment? Since S4 this happens on a connection that works: a cleanup while a check is overdue, new abilities, or metrics that are missing in the mode `Absolute`. | No. The time runs from the first `Ready` of a connection until that connection ends, so only a real failure starts it again. ADR-0006 says "`Live` or `Ready`" and does not consider this case. | A good connection could use up its budget over a day, because its count never starts again |

## 5. Order of the work, if it is authorized

1. `Retry` with its pure functions and its unit tests.
2. The stream: RT-02-02, RT-06-03, RT-06-06.
3. Control: RT-06-07, RT-03-09, P1B2-P08-03 and -04.
4. RT-06-13 to -15 and the property.
5. P1B2-P08-02 in six orders with the actor.
6. Bounds, mutation tests, and an independent review.

## 6. Refinement after the hardening of S4

ADR-0008, ADR-0012, ADR-0013 and ADR-0014 are still `Proposed`. "Needs a ruling" means that an accepted record would have to change.

| # | Question | Answer | Needs a ruling |
|---|---|---|---|
| 1 | Does ADR-0014, option B, fit KI-21 and the code of S4? | Yes. Its first delay is 0 for a close that the transport reported, so `max(requested, failed + 0)` is the request. It is about the stream only. Nothing of ADR-0019 to ADR-0021 touches the stream. | ADR-0014 |
| 2 | What does a locked phone cost? | Only an attempt that **starts** costs something. Since S4 a lock on a connection that works starts none: the connection stays, and heartbeats ask. What is left is a backend that refuses `connect` or the first release because of the lock. | Yes, see 3 |
| 3 | How does a long lock not end in endless attempts, or in `Failed`? | An attempt refused with `DeviceLocked` raises no attempt number, but goes into the window. The next one follows after 30 s. That is 2 per minute, never two at once, and the screen says "locked". It has no limit in number while the phone stays locked. If that is not wanted: stop after a time, and wait for the user. | Yes, ADR-0006 counts every start |
| 4 | Backends with and without events | What matters is whether the **connection** still exists, and not only whether the backend has events. An unlock can only be reported on a connection that is open. So: open connection with events, wait. Open connection without events, heartbeats. No connection, point 3 for both kinds. | With 3 |
| 5 | `retry_after_ms` | A wish to wait longer: `earliest = max(own delay, failed + retry_after)`. It never shortens a delay, and it never makes an error retryable that is not. More than 60 s counts as 60 s, so that no backend can stop the recovery. A senseless value cannot overflow, because the sum saturates. | Yes, the specification has no rule |
| 6 | What exactly is healthy for 30 s? | The time since the **first good proof of this connection** until this connection ends, at least 30,000 ms. For the stream: since the first `Live` of this epoch. It is looked at when the next failure comes, so there is no timer. | Yes, it makes "`Live` or `Ready`" in ADR-0006 more precise |
| 7 | Do missing metrics stop that time? | No. The connection works (ADR-0005, point 7), also in the mode `Absolute`, where control leaves `Ready` | With 6 |
| 8 | Does leaving `Ready` for a moment start it again? | No. New abilities, an overdue check after a cleanup, a lock and lost events with a good proof all leave the connection as it is | With 6 |
| 9 | `Unknown` and `ReleasePending` | They keep input closed and change nothing in the budget. With a doubt, control never becomes `Ready`. With the words of ADR-0006 the count of such a connection would never start again, and with point 6 it does. No attempt ends a doubt. | With 6 |
| 10 | What does starvation change? | A loss can be found late (8.5 s) or never during an endless gesture (ADR-0022). The delay counts from when it is found, so no attempt starts early or twice. **But if a backend goes on with checks that were dropped, a healthy connection can be given up every 8.3 to 8.5 s (KI-30). It never gets healthy for 30 s, so the ten attempts are used up and control becomes `Failed` on a phone that works.** Decide KI-30 before such a backend is used with S5. | KI-30 |
| 11 | Errors that must not be tried again (CR-33) | `AuthExpired`, `PermissionDenied`, `HardwareUnsupported` and `ProtocolMismatch` start nothing, and end a planned attempt and a running cooldown, whichever call found them. Only `RetryControl`, `Reauthorized` or another target goes on, with a fresh budget. `StaleSession` and `TransportLost` ask for one counted attempt. | No, ADR-0006 and ADR-0019 |
| 12 | Does `AttemptDue` have to stay? | Not for the product: the state starts attempts at a deadline. Many tests of today use it. So S5 keeps it for tests only, behind the feature `test-fixtures`, and the same rules apply to it. | No |
| 13 | The contracts of S5 | Below | |
| 14 | P1B2-P08-02 | Below | |

**Contracts and what each one needs first**

| Contract | Needs | Decisive check |
|---|---|---|
| RT-02-02 | ADR-0014 or the ruling on KI-21 alone | The start is in the transition at 2,000 ms, and not a caller's |
| RT-03-09 | — | Input never opens between the failed cleanup and the release of the new epoch |
| RT-06-03 | — | Waiting for a first frame uses no budget |
| RT-06-06 | — | No sixth start within an hour of virtual time |
| RT-06-07 | Point 3 for a locked phone | Ten failures, the pause, `Failed`, stream untouched |
| RT-06-13 | — | A judge of its own counts every window of 60 s |
| RT-06-14 | Point 6 | 29,999 and 30,000 ms, also with a doubt and without metrics |
| RT-06-15 | — | Same seed, same times |

**P1B2-P08-02 is complete when all three levels pass.**

| Level | Today | S5 adds |
|---|---|---|
| Reducer, six orders, three modes, batched and one by one | PASS | One start by the state, one use of the budget |
| Actor and mock | One order that can happen (`the_third_failure_and_a_disconnect_at_once_need_one_attempt`) | Every order that the actor can produce, with a real heartbeat loss, up to `Ready` again: one connection, a release before `Ready`, no repeated command, stream untouched |
| Orders that the actor cannot produce | Only an argument from reading the code | A property that shows that they do not occur, or their test |

**Before S5 starts:** ADR-0014, and one new ADR for points 3, 5 and 6. Everything else follows from accepted records.
