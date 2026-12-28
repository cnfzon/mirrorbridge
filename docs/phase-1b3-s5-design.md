# Phase 1B-3, step S5: readiness of retries and reconnects

**Design only. Step S5 is not authorized, and nothing on this page is implemented.** Master Task 007.4 asked for it. It checks the plan of S5 against [ADR-0006](adr/0006-session-derivation.md), [ADR-0002](adr/0002-static-screen-liveness.md), [ADR-0004](adr/0004-control-contract-amendments.md) and the code after [step S4](phase-1b3-s4-design.md). Names are proposals. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`. Sums of times are calculated and not measured.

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
