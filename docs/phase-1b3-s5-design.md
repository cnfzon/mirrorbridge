# Phase 1B-3, step S5: design of retries and reconnects

**Design only. Step S5 is not authorized, and nothing on this page is implemented.** Rewritten on 2026-12-29 for Master Task 007.4.2, against the code of `main` after step S4 (`805c468`). It replaces the text of Master Tasks 007.4 and 007.4.1. Names are proposals. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

The nine contracts, each with its events, times and tests, are on a page of their own: [contracts of S5](phase-1b3-s5-contracts.md).

**Result.** The state already asks for at most one attempt for each side, `needed_attempt()`. S5 decides when it starts, what it costs and when to give up. The structure of the actor, the frozen trait and the dependencies stay. [ADR-0014](adr/0014-first-reconnect-after-a-close.md) is accepted. Three proposals wait for the maintainer: [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md) (locked phone), [ADR-0025](adr/0025-healthy-for-thirty-seconds.md) (healthy for 30 s) and [ADR-0026](adr/0026-retry-hint-of-a-backend.md) (hint of a backend).

## 1. Words

| Word | Meaning |
|---|---|
| Side | The stream or control. Each has a budget of its own, and they never read each other's. |
| Request | "A new connection is needed", with an ID that is unique in the process. At most one for each side. |
| Attempt | A request that has started. Its identity is the new `stream_epoch` or `control_epoch`. At most one for each side. |
| Charge | The attempt counts as one of the five of its cycle. Exactly once, when it ends. |
| Window | The times of the last five automatic starts |
| Failure 0 | The loss that began everything. **It is not one of the five.** ADR-0006 says "after the fifth failure" and "no sixth start", so the five failures are those of the five attempts. |

## 2. The parts

| # | Topic | Design | Source |
|---|---|---|---|
| 1 | Owner of the budget | The reducer. One `Retry` for each side in the session. The actor only waits for `next_deadline()`, so a replay shows every start. | ADR-0006 |
| 2 | Separate budgets | Two values of one type. A failure, a start or a reset of one side never changes the other. | ADR-0006 |
| 3 | Identity of an attempt | The new epoch. Its answers are matched as today, so an answer of an older attempt is stale. | ADR-0004 |
| 4 | Identity of a request | `attempt_id` of today, from the counter of the process. A second reason keeps the first request with its ID and its time. Only a later hint can move it (ADR-0026, point 6). | ADR-0006 |
| 5 | Session and epoch | A new session has a new `Retry` and an empty window. Nothing of the old one is carried over. | ADR-0006 |
| 6 | Automatic starts | The window gets its entry at the start. The charge follows when the attempt ends (ADR-0024): it failed, or its first check after the first release answered, for the stream the first picture. For everything but a lock, that gives the same numbers as "each automatic start counts". | ADR-0006 |
| 7 | Retry by the user, or a new authorization | Starts at once, with a new `Retry` and an empty window. It is no automatic start. Refused while an attempt runs. If it fails, the count begins at attempt 1. | ADR-0006 |
| 8 | Jitter | A pure function of the seed of the session, the side, and the number of this start in the session. The caller gives the seed with `Event::Start`, so a replay has it. No generator lives in the state. | RT-06-15 |
| 9 | Backoff | `base * (800 + n mod 401) / 1000` with integers. Bases 500, 1,000, 2,000, 4,000, 8,000 ms. Attempt 1 of the stream after a reported close: 0. | ADR-0006, ADR-0014 |
| 10 | Window | A start at `t` needs fewer than five starts in `(t - 60 s, t]`. An entry that is exactly 60 s old does not count. | RT-06-13 |
| 11 | Cooldown | Control only: 30 s after the end of attempt 5. Attempt 6 waits for the cooldown and the window, and for the delay of 500 ms after the failure, which is over by then. | ADR-0006 |
| 12 | Healthy for 30 s | A span between proofs, [section 5](#5-healthy-for-30-s) | ADR-0025, proposed |
| 13 | Locked phone | A pace of 30 s, not charged, a pause after 5 minutes | ADR-0024, proposed |
| 14 | `retry_after_ms` | A lower limit up to 5 minutes, above it the user | ADR-0026, proposed |
| 15, 16 | Kinds of errors | [Section 6](#6-which-errors-are-tried-again) | ADR-0006, ADR-0019 |
| 17 | First-frame timeout | 5,000 ms after `SenderConnected` without a picture, the state goes back to `Discovering`. It takes a **new** `stream_epoch` and asks for a receiver, so that a late picture of the old sender cannot count. **Waiting for the user costs nothing.** If the timeout ends an automatic attempt, that start was counted and stays charged, or its number would stay at 1 and every later close would start again without a delay. The pace is limited by the 5 s themselves. | ADR-0006, point 3; the epoch is new here |
| 18 | Several failures | While a request or an attempt exists, another failure of the same epoch asks for nothing | ADR-0006 |
| 19 | Failed cleanup | Ends the connection and asks for one attempt, as today. In doubt it does not (ADR-0004, point 5, belongs to S6). | ADR-0003 |
| 20 | Lost heartbeat | Three failures in a row, one last release if input was open, then one request | ADR-0016 |
| 21 | `TransportClosed` | Marks the request of the stream as reported. Attempt 1 then has no delay. | ADR-0014 |
| 22 | The receiver ended | `Fatal`: `Failed`, no attempt. A process that ended is reported as `TransportClosed`. The adapter of P2 decides which one it is. | ADR-0014 |
| 23 | `UserStop` | Ends requests and attempts. [Section 3](#3-one-start) says why a deadline must not start anything. | ADR-0004 |
| 24 | `RetryControl` | Replaces a waiting request, its hint and the wait of a lock. If it comes together with a start that is due, there is one connection, and it is the user's. | ADR-0006 |
| 25 | Another target | Ends the request, the attempt and the whole `Retry` of control. The first connection to the new target is no automatic start. A lock that was left stays (ADR-0018). | ADR-0006, ADR-0018 |
| 26 | `Unknown` | Stays through every attempt, reset and pause. No command is sent again. | ADR-0004 |
| 27 | `ReleasePending` | Only a release of the newest epoch that succeeds removes it. An attempt, a reset or a pause never does. | ADR-0003 |
| 28 | Suspend and resume | One transition after waking, with one start for each side at most, however many times have passed. If the clock stands still during the sleep, every wait only becomes longer. | [Pre-device plan](pre-device-safety.md#1-suspend-and-resume-adr-0023) |
| 29 | End of the clock | Sums saturate. A time of `u64::MAX` is never due, and the actor does not set its timer to it. So a wait that would end there becomes `Failed` at once, or control would wait for ever without a word. | S4 |
| 30 | Bounds | [Section 8](#8-bounds) | |
| 31 | `AttemptDue` | Only with the feature `test-fixtures`, like `CommandDispatched`. 16 lines of the tests use it. A product cannot start an attempt from outside, and the isolation script gets a forbidden line for it. | P1B2 |
| 32 | Actor | No new call, port or timer. `ConnectFailed` and four other events carry the hint. | [Section 4](#4-errors-on-their-way-to-the-state) |
| 33 | KI-30 | If a backend goes on with checks that were dropped, a phone that works is given up every 8.3 to 8.5 s. It is never healthy for 30 s, so the budget ends and control becomes `Failed`. S5 cannot tell this from a bad link. **Measure KI-30 before such a backend is used with S5.** | KI-30 |

## 3. One start

1. A side fails. If no request exists, the state notes the time of the failure, the time of the request, whether the transport reported it, and the hint.
2. `earliest = max(request, failure + delay, hint, window, cooldown, wait of a lock)`. `next_deadline()` contains it.
3. **At the end of the transition, after every event,** the state starts the attempt if `earliest <= now` and the side still needs it. For control, also no command and no release may run, no other target may wait, and the old link may not be closing. **The stream never waits for control:** its start may go out while a release hangs. It writes `now` into the window and returns `Connect` or `StartReceiver`.
4. The attempt ends once: it works, it fails, it was refused by the lock, or it was ended. Then it is charged or not, and 1 follows if necessary.

**The time of the failure** of control is the moment at which the link is given up. For a lost heartbeat that is the end of the last release and not the third failed check, so the first delay is not used up by the release.

**Why "at the end".** `transition()` processes every deadline that has passed at its own time, and only then the events. That is right for limits. A start would be wrong there: if the actor wakes 5 ms after `earliest`, and a `UserStop` is in the same batch, the deadline comes first. `Connect` would go out, and the stop only after it. The same holds for a lost authorization, another target and a lock. The older text of this page said "the stop comes first", and with a start at the deadline that would have been false. Replacing a target and dispatching a command already wait for the last moment of a transition (`Moment::is_last`), and a start has to do the same. It also gives one start after a sleep, and not one for each deadline.

**A start that is due but blocked.** `next_deadline()` leaves out times that are not later than now. So a blocked start has no deadline any more, and an event has to bring the next look. Each reason has one, and a test has to show it: a running command ends with `CommandFinished`, a release with `CleanupFinished`, another target replaces the request, and a closing link ends with `Disconnected` after 800 ms at most. A release has 1,000 ms from its call, but the call may first wait up to 500 ms for a command, and a second release may follow. So the wait can be longer than 1,000 ms.

**The old link.** Today the state asks for `Disconnect` only with the next `Connect` or with a stop. Without S5 nobody sees a difference. With S5, a wait can take 5 minutes, or for ever in `Failed`, and the backend keeps its link for all this time ([KI-34](known-issues.md)). S5 should ask for `Disconnect` when the wait begins, except while control waits for an unlock on that link, or while a doubt may still end on it. That needs one more state of the link, "closing", because today `Disconnected` counts only as the answer to a stop:

- The answer to this disconnect ends "closing" and nothing else. A start waits for it, with the limit of 800 ms of the call. `RetryControl` too, so "at once" can mean up to 800 ms later.
- No second `Disconnect` follows for the same epoch, neither with the next `Connect` nor with a stop. A stop during "closing" waits for the same answer.
- The actor drops the event channel with the disconnect, so a later `Disconnected` of the backend is not heard. Nothing needs it then.
- Tests: `UserStop`, a start that is due, and `RetryControl` during "closing", with a disconnect that hangs.

## 4. Errors on their way to the state

CR-44, confirmed. `ControlError` has `kind`, `delivery`, `diagnostic_code` and `retry_after_ms`. **No path brings `retry_after_ms` or `diagnostic_code` to the reducer.** For `connect`, `release_all`, `health_check` and `device_metrics` they are lost in `perform()` of `executor.rs`, for `execute` in `executed()` of `actor.rs`, and for `disconnect` the whole error is dropped.

| # | Source | Original type | In the executor | In the actor | Event of the reducer | Kept | Lost | Matters for a retry | Matters for a delivery | Checked against | S5 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | `connect()` | `ControlError` | `Err(kind)` | `connect_failed` | `ConnectFailed(kind)` | Kind | Hint, code, delivery | Yes, the main case | No | Session, epoch, and that it connects | Add the hint |
| 2 | `execute()` | `ControlError` | Whole error | `executed` | `CommandFinished { delivery, error }` | Kind, delivery | Hint, code | Only if the kind ends the link | **Yes** | Session, epoch, sequence | Add the hint. Keep it from `is_dying` to the end of the last release, where today only `TransportLost` arrives. |
| 3 | `release_all()` | `ControlError` | `Err(kind)` | `released` | `CleanupFinished { result }` | Kind, start of the call | Hint, code, delivery | Yes. It ends the connection, except in doubt or if a newer release replaced it. | No | Session, epoch, cleanup ID, attempt | Add the hint. **Classify a lock before the kind becomes `Transient`** ([below](#a-lock-that-loses-its-name)). |
| 4 | `health_check()` | `ControlError` | `Err(kind)` | `check_failed` | `StateRead { Err(kind) }` | Kind, start of the call | Hint, code | If it ends the link, or is the third failure | No | Session, epoch, request ID; bad news also for a replaced check | Add the hint |
| 5a | `device_metrics()` of a check, about the phone (ADR-0019) | `ControlError` | `Err(kind)` | `check_failed` | `StateRead { Err(kind) }` | Kind | Hint, code | As 4 | No | As 4 | Add the hint |
| 5b | The same, `DeviceLocked` | `ControlError` | `Err(kind)` | A report that says "locked" | `StateRead { Ok }` | The lock | Hint, code | No, the connection stays | No | As 4 | None |
| 5c | The same, every other kind | `ControlError` | `Err(kind)` | Missing metrics | `StateRead { Ok, metrics: None }` | That they are missing | Kind, hint, code | No, no attempt follows (ADR-0017) | No | As 4 | None |
| 5d | `device_metrics()` of the barrier | `ControlError` | `Err(kind)` | `ReadRefusal` if it is about the phone | `GeometryRead { refusal }` | Kind of a refusal | Hint, code. The kind of every other error. | If it ends the link | No | Session, epoch, request ID | Add the hint to `ReadRefusal` |
| 6 | `disconnect()` | `ControlError` | Dropped | `disconnected` | `Disconnected`, or nothing after a given-up attempt | That it is over | Everything | No. The link is not used again, and nothing may wait for a hint of it. | No | Session, epoch, teardown | No hint. The early disconnect of [section 3](#3-one-start) needs the state "closing". |
| 7 | Event channel | `BackendEvent` in an `EventSnapshot` | — | `read_channel` | `Observed(snapshot)` | Everything | — | `Disconnected`, `AuthorizationLost`, lock and unlock | `OperationEnded` | Session and epoch in the channel and in the reducer, counters | None. An event has no hint. |
| 8 | Time limits of the actor | None, the actor makes the kind | — | `gives_up` | `ConnectFailed`, `CleanupFinished` or `StateRead` with `Timeout`. Metrics of a check: missing. A disconnect counts as done. A read of the barrier: an empty reading. | Kind `Timeout` | Nothing. There is no answer of the backend. | Yes | No. Without an answer nothing is known, so a command is never judged here. | As the call | No hint, `None` |
| 9 | The actor gives a call up | None | — | `gives_up`, `end` | A command: `Unknown` if it had started, else `NotSent`. A release for a disconnect: `Cancelled`. A connect for a newer one: nothing. | Delivery | Whatever the backend would have said later | No. Whoever gave it up has decided already. | **Yes** (KI-14) | As the call | None |
| 10 | Replaced in its place, or no longer awaited | None | — | `Places::put`, `next_call` | Nothing | — | The request, which nobody waits for | No | A command is never replaced | IDs only grow, and an old answer is stale | None |
| 11 | `Ports::backend()` | `ErrorKind` | — | `connect_failed` | `ConnectFailed(kind)` | Kind | Nothing | Yes | No | As 1 | No hint |
| 12 | The actor answers without a call, because the link is gone or no backend exists | None | — | `next_call`, `answer_without_backend` | The answer of that call with `TransportLost` or `Internal` | Kind | Nothing | Yes | No | As the call | No hint |
| 13 | The reducer reads bad news in a good answer | `HealthReport` | `Ok` | A report | `StateRead { Ok }`. Not connected becomes `TransportLost`, not authorized `AuthExpired`, an old revision or an old lock state `Transient`. | The meaning | Nothing | Yes | No | As 4 | No hint |

**Verified, not only read.** A program outside the workspace, without the feature `test-fixtures`, with a backend of its own: five places (`connect`, release, first check, later check, metrics), four kinds, and the hints `None`, 0, 1, 500, 30,000 and `u64::MAX` ms. In all 20 groups the inputs of the reducer, the calls and the final state were identical for every hint. `execute` and the barrier were only read.

### Which type carries it

| | A. Whole `ControlError` | **B. A small type of the orchestrator (recommended)** | C. One more field `retry_after_ms` | D. The actor turns the hint into a time |
|---|---|---|---|---|
| Form | Events carry the error of the backend | `Failure { kind, retry_after_ms }` in place of `ErrorKind` | `ConnectFailed(kind, hint)` and so on | `not_before_us` in the event |
| Frozen contract | Unchanged | Unchanged | Unchanged | Unchanged |
| Public API | Five events change | Five events change, once | Five events change, each in its own way | Five events change |
| Size (measured: `ControlError` 40 bytes, kind and hint 24, `Event` 128, `Effect` 112) | 40 for each | 24 for each. `Event` must not grow by more than 16. | The same | 24 |
| Effects | Unchanged | Unchanged | Unchanged | Unchanged |
| Memory | Fixed | Fixed | Fixed | Fixed |
| Replay | The code is a static text, equal in each replay | Two numbers | Two numbers | Depends on when the actor read the clock, so the event no longer shows what the backend said |
| Stale events | The identity of the event | The same | The same | The same |
| Privacy | A code chosen by an adapter reaches the log of the inputs | Nothing but numbers and a kind | The same | The same |
| Meaning | `delivery` of a `connect` means nothing and invites a wrong use | Only what the state needs | Easy to forget at one place | Two owners of the time |
| Tests | More values to compare | One constructor for tests | Each place by itself | Clock in every test |

B, because the compiler then finds every place that must decide about the hint. `diagnostic_code` stays out: no rule needs it, and diagnostics belong to P5.

### A lock that loses its name

`cleanup_finished()` turns `DeviceLocked` into `Transient` in two cases: if the link is already dying, and if an unlock was reported during the release. The lock itself is remembered, so this is right today. For the budget it would be wrong in the second case: the refusal would be charged as a failure of the transport. In the first case it is right, because the link failed first. S5 has to decide about the budget from the original kind.

## 5. Healthy for 30 s

CR-45, [ADR-0025](adr/0025-healthy-for-thirty-seconds.md), proposed. Four definitions on the same timelines of control. A script outside the product calculated them. "Reset" means that the next failure begins at attempt 1.

- **A:** from the first proof to the end of the connection. The older text of this page.
- **B:** `Ready` without a break.
- **C:** a predicate about the connection, evaluated at its end.
- **D:** a span between proofs that are at most 5 s apart, with named ends. The reset happens at the proof that completes 30 s.

| # | Timeline | A | B | D |
|---|---|---|---|---|
| 1 | Last proof 29,999 ms after the first, lost 500 ms later | Reset | Reset | Goes on |
| 2 | Last proof 30,000 ms after the first | Reset | Reset | Reset |
| 3 | One failed check at 20 s, lost at 45 s | Reset | Reset | Goes on |
| 4 | A failed check every 20 s for 10 minutes | Reset | Reset | Goes on |
| 5 | New abilities every 20 s, all checks good | Reset | **Goes on** | Reset |
| 6 | Metrics missing for 60 s, mode `Absolute` | Reset | **Goes on** | Reset |
| 7 | Locked for 60 s, checks answer | Reset | Reset | Goes on. Reset at the first proof after the unlock. |
| 8 | Doubt for 60 s, release succeeded | Reset | **Goes on** | Reset |
| 9 | Doubt for 60 s, every release failed | **Reset** | Goes on | Goes on |
| 10 | Hangs after the first proof for 60 s | **Reset** | **Reset** | Goes on |
| 11 | Sleeps for 10 minutes after 5 s, lost 3 s after waking | **Reset** | **Reset** | Goes on |
| 12 | Gesture without end from 10 s to 70 s, then lost | **Reset** | **Reset** | Goes on |
| 13 | The same, then 30 s of checks | Reset | Reset | Reset |
| 14 | Lost after 29 s, again and again | Goes on | Goes on | Goes on |
| 15 | Healthy for 60 s, then silent, three failed checks | Reset | Reset | Reset |

Bold results are the counterexamples. D is stricter than B in rows 3 and 4, because one failed check leaves `Ready` as it is (ADR-0016). In row 7 the lock leaves `Ready` as it is too, and B would allow [retries without end](adr/0024-retries-while-the-phone-is-locked.md). Row 15 is one against C, and against a first version of D: if the time is evaluated at the end, the failed checks that show the loss also erase the health before it. So D resets at the proof. Row 10 cannot last for 60 s with the heartbeat of S4, unless a gesture never ends, which is row 12.

The truth table with 20 situations is in the ADR.

## 6. Which errors are tried again

| Kind | From `connect`, the first release or a proof | From a command, or a heartbeat of a working connection |
|---|---|---|
| `Transient`, `Timeout`, `Cancelled` | Charged, next attempt | No attempt. In a heartbeat: one of three failures. |
| `TransportLost` | Charged, next attempt | One release, then a request |
| `StaleSession` | Charged, next attempt, defect reported | The same, defect reported |
| `Internal` | Charged, next attempt | Checked again. In a heartbeat: one of three failures. |
| `InvalidArgument`, `InvalidSequence`, `StaleGeometry` | Charged, next attempt, defect reported | No attempt. In a heartbeat: one of three failures. |
| `CapabilityChanged` | `connect` and release: charged, defect reported. Proof: checked again. | Checked again |
| `DeviceLocked` | [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md) | The connection stays |
| `UnsupportedOperation` | **Never**, `Unsupported` | Checked again |
| `HardwareUnsupported`, `ProtocolMismatch` | **Never**, `Unsupported` | **Never** |
| `PermissionDenied` | **Never**, `Failed` | **Never** |
| `AuthExpired` | **Never**, `Unauthorized` | **Never** |
| Stream: `TransportClosed`, evidence timeout, failed rebuild | — | Request |
| Stream: `Fatal` | — | **Never**, `Failed` |

This is what the code does since S4, with the charge added. "Never" also ends a request that waits, a cooldown and the wait of a lock. An error with a hint stays in its row.

## 7. Three failures at once

Cleanup failure, heartbeat loss and `Disconnected`. Whatever the order: one request, one start, one charge at most, no command again, `ReleasePending` until a release of the new epoch succeeds, and an untouched stream.

**The actor cannot produce every order.** It makes one call at a time, a waiting release goes before a check, and the channel is read once in each turn before the answers. Read from the code. The rows "Cleanup first, …" were also seen in tests of the review, outside the repository. S5 has to show all of them:

| Order | Can a real actor produce it? | How |
|---|---|---|
| Heartbeat, cleanup, `Disconnected` | Yes | The third check fails, the last release fails, then the event |
| Heartbeat, `Disconnected`, cleanup | Yes | The event arrives while the last release runs. Its answer is stale then. |
| `Disconnected` first, then the others | Only as stale answers | The link ends, and its calls end with it |
| Heartbeat and `Disconnected` in one turn | Yes | `the_third_failure_and_a_disconnect_at_once_need_one_attempt` exists |
| Cleanup and `Disconnected` in one turn | Yes | The event is ranked before the answer |
| Cleanup first, then `Disconnected` in a later turn | Yes | The channel stays open after the failed release. The request keeps its ID. |
| Cleanup first, then the heartbeat | Only in doubt | Without a doubt a failed release ends the connection. In doubt it stays, and the next checks can still fail. |
| Cleanup and heartbeat in one turn | No | Two answers of two calls that never run together |

So the test of S5 has three levels, and none replaces another:

1. **Reducer:** all six orders, in one batch and one by one, in three modes, injected. It shows that the rules hold, and nothing about the actor. The part without the start exists: `p1b2_p08_02_…`.
2. **Actor and mock:** each order marked "Yes" or "Only in doubt", from the real heartbeat loss up to `Ready` again.
3. **Property with the actor:** it writes down which orders occur in 100,000 random runs. An order marked "No" that occurs is a mistake of this table. An order that never occurs is reported as "not produced" and never as passed.

## 8. Bounds

| | Limit |
|---|---|
| Requests and attempts | One of both together for each side |
| Automatic starts | At most 5 in any 60 s for each side. Without a reset: 5 for the stream, 10 charged ones and at most 110 in total for control (ADR-0024). |
| Longest wait without a word to the user | 5 minutes. The wait for a reported unlock on an open connection has no limit, and the window shows the lock. |
| Deadlines | One more for each side |
| Starts in one transition | One for each side |
| Effects | A start of control gives `Disconnect` and `Connect`, one of the stream `StartReceiver`, as today with `AttemptDue`. New: both sides in one transition, and a `Disconnect` at the beginning of a wait. The search for the largest batch (13 found, 37 by the rules, 96 allowed) has to run again. |
| State | For each side: five times, two counters, a request with four times, a span with two. About 130 bytes, so about 260 more than the 2,128 of today. To be measured. |
| Loops | None. A transition starts nothing twice, because a start removes its request. |

## 9. Order of the work, if it is authorized

1. `Failure` in place of `ErrorKind` in five events. No other behavior changes, and every recorded trace is compared.
2. `Retry` with its pure functions, unit tests and a judge of its own.
3. The stream: RT-02-02, RT-06-03, RT-06-06, ADR-0014.
4. Control: RT-06-07, RT-03-09, P1B2-P08-03 and -04.
5. The accepted ones of ADR-0024 to ADR-0026.
6. RT-06-13 to -15 and the properties.
7. P1B2-P08-02 on its three levels.
8. `AttemptDue` behind the feature, bounds, mutation tests, independent review.

## 10. What was checked

| Claim | How | Kind of evidence |
|---|---|---|
| No hint reaches the reducer | Program with a backend of its own, 20 groups of 6 hints | Executed, code of `main` |
| Times of the starts, the window, the hints, the 110 | Model of the rules in Python, 100,000 random runs and regular patterns. A second model, written by a reviewer from the ADRs alone, gave the same times after the corrections. | Executed, **models and no product code** |
| Table in section 5 | Script, 15 timelines | Executed, a model |
| Deadlines come before events, the order of failures, the old link | Read. The old link was also seen in the program: ten seconds after the failure, no `disconnect`. | Code of `main` |
| Any behavior of a real backend or phone | — | `UNVERIFIED` |

Times of the model with a factor of 1.0, attempts that fail at once, in ms after the loss:

| Case | Starts |
|---|---|
| Stream, silent loss, after `Dead`. The request comes 1,000 ms after it. | 1,000, 2,000, 4,000, 8,000, 16,000, then `Failed`. That is 2,000 to 17,000 after the newest evidence. |
| Stream, reported close | 0, 1,000, 3,000, 7,000, 15,000, then `Failed` |
| Control | 500, 1,500, 3,500, 7,500, 15,500, then 60,500, 61,500, 63,500, 67,500, 75,500, then `Failed` |
| Control, locked | 30,000, 60,000, … 270,000 after the first refusal, then the pause at 300,000 |

The second cycle of control begins at 60,500 and not at 45,500, because the window is full until then.

## 11. Before S5 can start

| # | Needed | From | Recommendation |
|---|---|---|---|
| 1 | Authorization of S5 | Maintainer | After this page is accepted |
| 2 | ADR-0024, locked phone | Maintainer | Accept. Without it, a lock of 75 s makes control `Failed`. |
| 3 | ADR-0025, healthy for 30 s | Maintainer | Accept option D. RT-06-14 needs an answer. |
| 4 | ADR-0026, hint | Maintainer | Accept option D with 5 minutes. Without it, the hint stays without effect. |
| 5 | **An attempt of the stream that nobody answers,** or that ends with the first-frame timeout. A receiver cannot call the iPhone back. After `StartReceiver`, the state is `Recovering` until a sender connects, and no record gives that an end. | Maintainer | After 5,000 ms without a sender: `Discovering`, and the attempt is charged in both cases. ADR-0006 says that the timeout uses no attempt, and means a sender that connects by itself. Then the user has to start mirroring again, and no further attempt runs. |
| 6 | The disconnect at the beginning of a wait (KI-34) | Maintainer | As in [section 3](#3-one-start) |

KI-36, a defect in the wait for a reported unlock, needs a decision too: on its own before S5, or with ADR-0024.

Not needed for the phase with a mock, but before a real backend: KI-30, KI-27 to KI-29, ADR-0022, ADR-0023. ADR-0008, ADR-0012 and ADR-0013 belong to S6 or later.
