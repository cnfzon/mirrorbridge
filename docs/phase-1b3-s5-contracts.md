# Phase 1B-3, step S5: its contracts

**Plan only. Nothing here is implemented, and no contract changes its status.** Part of the [design of S5](phase-1b3-s5-design.md), written for Master Task 007.4.2. The ADRs define the contracts. R1 to R7 are properties to be written, with 100,000 cases each.

## Expected result

| | PASS | PARTIAL | Not implemented | Total |
|---|---|---|---|---|
| Today | 86 | 5 | 31 | 122 |
| RT-02-02 | +1 | −1 | | |
| RT-03-09, RT-06-03, -06, -07, -13, -14, -15 | +7 | | −7 | |
| After S5 | **94** | **4** | **24** | 122 |

Checked against the [test matrix](testing-matrix.md). The four that stay `PARTIAL` are RT-04-06 (waits for S6), RT-04-17, RT-04-18 and RT-04-30. P1B2-P08-02 is counted apart from the 122, so its `PASS` does not change these numbers. The sum holds only if RT-06-14 gets its ruling (ADR-0025), and RT-06-03 and RT-06-06 the answer to [question 5](phase-1b3-s5-design.md#11-before-s5-can-start). Otherwise they stay as they are, and the numbers are lower.

## RT-02-02

No evidence for 2,000 ms: closed at once, `Dead` at 1,000 ms, reconnect at 2,000 ms.

| | |
|---|---|
| 1. Status | `PARTIAL`. The closing, `Dead` and the request exist (`stream_model.rs`). A stand-in starts. |
| 2. Decisions it needs | KI-21 option A (ruled). ADR-0014 changes nothing here. |
| 3. Initial state | Session active, stream `Live` with evidence E1, control `Ready`, newest evidence at 0, budget unused |
| 4. Events | None. The phone stops answering. |
| 5. Mock backend | Not used. The stream model answers no probe. |
| 6. Virtual time | 750 ms: the probe of 500 ms is slow, input closed, 850 ms at the latest. 1,000: `Dead`, the failure. 2,000: request and start. |
| 7. Expected effects | At 2,000 ms exactly one `StartReceiver` with a new epoch, in the same transition as the request |
| 8. Expected state | `Recovering`, session `Reconnecting`, one automatic start, control still `Ready` |
| 9. Safety invariant | Input stays closed from the first slow evidence until the reopening rules of ADR-0002 hold |
| 10. Failure it finds | The delay is added to the 2,000 ms, or a caller has to start |
| 11. Boundary tests | Evidence at 1,999.999 ms and at 2,000 ms. Factors 0.8 and 1.2. An actor that is 1 ms and 10 min late. |
| 12. Property tests | R1: in random losses, the start is never before request, failure + delay or the window |
| 13. Mutation targets | The delay from the request; the delay added; a start in the deadline phase |
| 14. With the actor | The actor sets its timer to 2,000 ms and starts without any event |
| 15. Hardware | The rule needs none. The times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, M4 |

## RT-03-09

Cleanup fails and control reconnects.

| | |
|---|---|
| 1. Status | Not implemented |
| 2. Decisions it needs | None |
| 3. Initial state | Input open, a button held, control `Ready`, epoch 1 |
| 4. Events | The window changes its scaling, so a release is needed. It fails. Then the new connection works. |
| 5. Mock backend | First `release_all`: `Transient`. Epoch 2: `connect` and release succeed. Variant: the first release of epoch 2 fails too. |
| 6. Virtual time | 0: failure. 400 to 600: start of epoch 2. Variant: 800 to 1,200 after the second failure, epoch 3. |
| 7. Expected effects | `Release`; later `Disconnect` of epoch 1 and `Connect` of epoch 2; `Release` of epoch 2 before `ReadState` |
| 8. Expected state | `Recovering`, then `Ready`. `ReleasePending` from the start of the cleanup until the release of the new epoch succeeded. |
| 9. Safety invariant | Input never opens in between. No command is sent again. |
| 10. Failure it finds | A new connection counts as a release, or `Ready` comes before the release |
| 11. Boundary tests | The release fails after 999 ms, and at its limit of 1,000 ms. `UserStop` 1 µs before the start and in the same batch. |
| 12. Property tests | R2: while `ReleasePending` exists, no dispatch, over any number of attempts |
| 13. Mutation targets | `connection_lost()` clears the request; the order of release and check; the charge twice |
| 14. With the actor | From the held button to `Ready` again with the mock, journal of all calls |
| 15. Hardware | Whether a phone lets go of a button by itself: B6, W tests |

## RT-06-03

No first frame for 5 s, ten times in a row.

| | |
|---|---|
| 1. Status | Not implemented. The timer does not exist. |
| 2. Decisions it needs | [Question 5](phase-1b3-s5-design.md#11-before-s5-can-start) for a timeout inside an automatic attempt. None for the rest. The new epoch of [topic 17](phase-1b3-s5-design.md#2-the-parts) is a detail of the design. |
| 3. Initial state | Session started, stream `Discovering`, nothing shown yet |
| 4. Events | Ten times: `SenderConnected`, answers to probes, no picture |
| 5. Mock backend | Not used, control is not connected before the first picture |
| 6. Virtual time | `SenderConnected` at t: back at t + 5,000. Ten times. |
| 7. Expected effects | Ten `StartReceiver`, each with a new epoch. No `Connect`. |
| 8. Expected state | `Discovering` each time, no charge, empty window, session `Discovering` |
| 9. Safety invariant | A picture of an older sender never counts for a new one |
| 10. Failure it finds | Waiting for the user costs an attempt, or the timer counts from the start of the session |
| 11. Boundary tests | Picture at 4,999.999 ms and at 5,000 ms. Sender connects again at once. The timeout inside an automatic attempt: that start stays charged, and the next one has the delay of attempt 2. No evidence at all for 2,000 ms: that is a loss and costs one attempt. |
| 12. Property tests | R3: random handshakes, the budget changes only with a loss |
| 13. Mutation targets | The limit; the charge; the same epoch again; the timer after the first picture |
| 14. With the actor | The timer wakes the actor without an event |
| 15. Hardware | The rule needs none. The times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, M1, M2, M4 |

## RT-06-06

Five failures of the stream.

| | |
|---|---|
| 1. Status | Not implemented |
| 2. Decisions it needs | ADR-0014 for the first delay. [Question 5](phase-1b3-s5-design.md#11-before-s5-can-start) for an attempt that nobody answers. |
| 3. Initial state | Stream `Live`, budget unused, control `Ready` |
| 4. Events | `TransportClosed`; then after each start `SenderConnected` and `TransportClosed` |
| 5. Mock backend | Control stays connected and healthy |
| 6. Virtual time | Factor 1.0: starts at 0, 1,000, 3,000, 7,000, 15,000 ms. The fifth fails. |
| 7. Expected effects | Five `StartReceiver`, none in the next hour |
| 8. Expected state | `Failed`, session `Faulted`, control still `Ready`, input closed |
| 9. Safety invariant | A failed stream never ends control, and the picture is marked as old |
| 10. Failure it finds | A sixth start, a cooldown for the stream, or the loss itself counted as the first of five |
| 11. Boundary tests | The fourth and the fifth failure. A duplicate close after the last one. `Fatal` instead of the third. |
| 12. Property tests | R4: without 30 s of health, never more than 5 starts |
| 13. Mutation targets | 5 to 4 and 6; the cooldown of control used here; the first loss charged |
| 14. With the actor | One hour of virtual time after the last failure without a wakeup for the stream |
| 15. Hardware | The rule needs none. The times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, M5 |

## RT-06-07

Ten failures of control.

| | |
|---|---|
| 1. Status | Not implemented |
| 2. Decisions it needs | ADR-0024, or its rejection, for the variant with a lock |
| 3. Initial state | Stream `Live`, control `Ready`, budget unused |
| 4. Events | The link breaks, and every attempt fails |
| 5. Mock backend | `connect` fails with `TransportLost`. Variants: `Timeout` after 5,000 ms, the first release fails. |
| 6. Virtual time | Factor 1.0: 500, 1,500, 3,500, 7,500, 15,500; cooldown until 45,500, window until 60,500; 60,500, 61,500, 63,500, 67,500, 75,500 |
| 7. Expected effects | Ten `Connect`, each with a new epoch. Nothing after the tenth. |
| 8. Expected state | `Recovering` during the cooldown, then `Failed`. Session `Degraded`, stream `Live`. |
| 9. Safety invariant | The picture goes on. The gate stays closed. |
| 10. Failure it finds | The cooldown or the window alone decides, or the cycle begins again for ever |
| 11. Boundary tests | Start at 60,499.999 and at 60,500 ms. `RetryControl` in the cooldown. `AuthExpired` as the third failure. |
| 12. Property tests | R4 for control: at most 10 charged starts without health |
| 13. Mutation targets | Number of cycles; the maximum of cooldown and window; the end of an entry |
| 14. With the actor | Ten failures of the mock in one run, the stream model beside it |
| 15. Hardware | How long a real `connect` takes: B and W tests |

## RT-06-13

A failure every 100 ms for 10 minutes.

| | |
|---|---|
| 1. Status | Not implemented |
| 2. Decisions it needs | None |
| 3. Initial state | Both sides healthy, for each side alone and for both together |
| 4. Events | Whatever connects fails 100 ms later. The user retries whenever a side has given up, and starts a new session for the stream. A second run without any action of the user. |
| 5. Mock backend | `connect` succeeds, `Disconnected` after 100 ms |
| 6. Virtual time | 600 s. The judge looks at every window (t − 60 s, t] that ends with an automatic start. It begins again at each action of the user, because ADR-0006 empties the window there. |
| 7. Expected effects | At most five automatic starts in each window. Over an action of the user there can be more: a model gave up to 10 for control. The report lists them. |
| 8. Expected state | One side `Failed` does not change the other |
| 9. Safety invariant | No storm of connections |
| 10. Failure it finds | The window is cleared by a reset, a new cycle or a charge |
| 11. Boundary tests | Starts 59,999.999 and 60,000 ms apart |
| 12. Property tests | R5: the judge counts from the journal of the effects, not from the state |
| 13. Mutation targets | 5 to 6; `<` and `<=`; clearing at a reset; one window for both sides |
| 14. With the actor | The same with the mock, and at most eight turns in a poll |
| 15. Hardware | The rule needs none. The times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, none |

## RT-06-14

Healthy for 29,999 ms and for 30,000 ms, then a failure.

| | |
|---|---|
| 1. Status | Not implemented |
| 2. Decisions it needs | ADR-0025. Without a ruling, the test cannot say what is measured. |
| 3. Initial state | Attempt 1 failed and attempt 2 has just connected, so two are charged |
| 4. Events | Good checks, then a loss. For the stream, evidence and then a close. |
| 5. Mock backend | Health reports at chosen times |
| 6. Virtual time | Last proof 29,999 or 30,000 ms after the first |
| 7. Expected effects | The next start has the delay of attempt 3, or of attempt 1 |
| 8. Expected state | Number goes on; number is 1. The window keeps its entries. |
| 9. Safety invariant | A reset clears no doubt, release or lock |
| 10. Failure it finds | Time without a proof counts |
| 11. Boundary tests | The two times; a gap of 5,000 and 5,001 ms; the reset with a full window; every row of the truth table |
| 12. Property tests | R6: a judge calculates the spans from the reports |
| 13. Mutation targets | 30,000; the gap; the reset at the end of the connection; the span kept in a new epoch |
| 14. With the actor | An hour of heartbeats, then a silent link: the number is 1 |
| 15. Hardware | Lateness of checks on Windows: M4-15 |

## RT-06-15

The same seed twice.

| | |
|---|---|
| 1. Status | Not implemented |
| 2. Decisions it needs | None. The seed becomes a part of `Event::Start`. |
| 3. Initial state | Two states with the same seed, one with another |
| 4. Events | The same faults for both sides |
| 5. Mock backend | The same script |
| 6. Virtual time | Ten minutes |
| 7. Expected effects | Equal lists of effects with equal times for the same seed. Different ones for the other. |
| 8. Expected state | Equal states after each transition |
| 9. Safety invariant | — |
| 10. Failure it finds | A random source outside of the inputs, or one side uses the numbers of the other |
| 11. Boundary tests | Smallest and largest factor, 800 and 1,200, for each base |
| 12. Property tests | R7: every replay of the other properties compares the whole state |
| 13. Mutation targets | The side left out of the function; the number left out; a factor outside of 0.8 to 1.2 |
| 14. With the actor | The journal of the actor is replayed through `reduce_batch()` |
| 15. Hardware | None |

## P1B2-P08-02

Cleanup failure, heartbeat loss and `Disconnected` together.

| | |
|---|---|
| 1. Status | `PARTIAL`. It is not one of the 122. The request is tested with the reducer in six orders, and with the actor in one. |
| 2. Decisions it needs | None |
| 3. Initial state | Input open, a button held, two heartbeats have failed, the third runs, epoch 1 |
| 4. Events | All six orders for the reducer. For the actor, those of [section 7](phase-1b3-s5-design.md#7-three-failures-at-once). |
| 5. Mock backend | Health checks do not answer, `release_all` fails, `Disconnected` at a chosen time. Epoch 2 works. |
| 6. Virtual time | 0: the last one of the three, or the first that ends the link. 400 to 600 ms after the link was given up: one start. |
| 7. Expected effects | One `Connect`. One `Release` of epoch 2, before its `ReadState`. No `Dispatch` of an old command. |
| 8. Expected state | `Recovering`, then `Ready`. One automatic start, one attempt charged. |
| 9. Safety invariant | `ReleasePending` stays until epoch 2 has released. The stream has the same state, epoch and budget as without the failures. A doubt from before stays. |
| 10. Failure it finds | Each failure asks for an attempt, or the later ones move the start |
| 11. Boundary tests | Each signal 1 µs before, at and after the start of the attempt, and after `Ready` |
| 12. Property tests | The actor property of [section 7](phase-1b3-s5-design.md#7-three-failures-at-once), level 3, with the list of the orders that occurred |
| 13. Mutation targets | The guard for a request that exists; the charge; the cleanup of the old epoch; the epoch of a late answer |
| 14. With the actor | Required, from a real loss of the heartbeat up to input that opens again. **Injected orders alone do not complete it.** |
| 15. Hardware | Whether a real backend reports all three: P4A, P4B |
