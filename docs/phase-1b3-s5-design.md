# Phase 1B-3, step S5: retries and reconnects

Implemented under Master Task 007.5 on 2026-12-29. This page describes the code as it is. It replaces the design of Master Task 007.4.2, which is in the history of this file. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, and everything here was shown with a mock and a virtual clock, so nothing is evidence about a real phone.

Each of the nine contracts has its events, times and tests on a page of its own: [contracts of S5](phase-1b3-s5-contracts.md).

**Result.** Each side, the stream and control, has a budget and a schedule of its own. The reducer decides when an attempt starts, what it costs and when only the user can go on. The actor got no new call, port or timer. The frozen trait and the dependencies are unchanged.

| Record | Decides |
|---|---|
| [ADR-0006](adr/0006-session-derivation.md) | Backoff, cycles, cooldown, window, no sixth start |
| [ADR-0014](adr/0014-first-reconnect-after-a-close.md) | The first reconnect after a reported close has no delay |
| [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md) | A phone that refuses because it is locked, with the table "What ends what" (CR-48) |
| [ADR-0025](adr/0025-healthy-for-thirty-seconds.md) | When the budget is full again, and a report that is heard late (CR-51) |
| [ADR-0026](adr/0026-retry-hint-of-a-backend.md) | `retry_after_ms` |
| [ADR-0027](adr/0027-stream-attempt-without-a-picture.md) | A stream attempt without a sender or a picture (CR-49) |

## 1. Words

| Word | Meaning |
|---|---|
| Side | The stream or control. They never read each other's budget. |
| Request | "A new connection is needed", with an ID that is unique in the process. At most one for each side. |
| Attempt | A request that has started. Its identity is the new `stream_epoch` or `control_epoch`. At most one for each side. |
| Charge | The attempt counts as one of the five of its cycle. Exactly once, with its first result. |
| Window | The times of the last five automatic starts |
| Failure 0 | The loss that began everything. **It is not one of the five.** The five failures of ADR-0006 are those of the five attempts. |

## 2. The parts

The budget is in `retry.rs`, a value without a clock. `reducer.rs` asks it and creates the effects.

| # | Topic | As built | Source |
|---|---|---|---|
| 1 | Owner of the budget | One `Retry` for each side in the session. The actor only waits for `next_deadline()`, so a replay shows every start. | ADR-0006 |
| 2 | Separate budgets | Two values of one type. A failure, a start or a reset of one side never changes the other. | ADR-0006 |
| 3 | Identity of an attempt | The new epoch. An answer of an older attempt is stale. | ADR-0004 |
| 4 | Identity of a request | `attempt_id` from the counter of the process. A second reason keeps the first request with its ID, its time and its random delay. Only a later hint can move it, and only to a later time. | ADR-0006, ADR-0026 |
| 5 | Session and epoch | A new session has a new `Retry` and an empty window | ADR-0006 |
| 6 | Automatic starts | The window gets its entry at the start. The charge follows with the first result: a failure, the first good check, for the stream the first valid frame. A refusal by the lock costs nothing. | ADR-0006, ADR-0024 |
| 7 | Retry by the user, or a new authorization | Starts at once, with a fresh budget and an empty window. It is no automatic start. Refused while an attempt runs. | ADR-0006 |
| 8 | Random delay | A pure function of seed, side and number of the start, see [the formula](#the-random-delay) | RT-06-15 |
| 9 | Window | A start at `t` needs fewer than five starts in `(t - 60 s, t]`. An entry that is exactly 60 s old does not count. | RT-06-13 |
| 10 | Cooldown | Control only: 30 s after the end of attempt 5. Attempt 6 waits for the latest of cooldown, window and delay. | ADR-0006 |
| 11 | Healthy for 30 s | A span between proofs, [section 5](#5-healthy-for-30-s) | ADR-0025 |
| 12 | Locked phone | A pace of 30 s from start to start, not charged. After 5 minutes or 11 refusals, only the user goes on. | ADR-0024 |
| 13 | `retry_after_ms` | A lower limit up to 5 minutes, above it the user | ADR-0026 |
| 14 | First picture | 5,000 ms after `SenderConnected`, or after an automatic start without a sender | ADR-0027 |
| 15 | `TransportClosed` | Marks the request of the stream as reported. Attempt 1 then has no delay. | ADR-0014 |
| 16 | `Fatal` of the receiver | `Failed`, no attempt. The adapter of P2 decides whether a process that ended is reported as `Fatal` or as `TransportClosed`. | ADR-0014 |
| 17 | Another target | Ends the request, the attempt and the whole budget of control. The first connection to the new target is no automatic start. A lock that was left stays (ADR-0018). | ADR-0006 |
| 18 | `Unknown` | Stays through every attempt, reset and pause. No command is sent again. | ADR-0004 |
| 19 | `ReleasePending` | Only a release of the newest epoch that succeeds removes it | ADR-0003 |
| 20 | Suspend and resume | One transition after waking, with one start for each side at most, however many times have passed | [Pre-device plan](pre-device-safety.md#1-suspend-and-resume-adr-0023) |
| 21 | End of the clock and of the counters | Sums saturate. A start that would have the time `u64::MAX` becomes `Failed` at once. If no number is left, the side gives up. | S4 |
| 22 | `AttemptDue` | Only with the feature `test-fixtures`. A product cannot start an attempt from outside, and the isolation script checks that. | P1B2 |
| 23 | KI-30 | If a backend goes on with checks that were dropped, a phone that works is given up every 8.3 to 8.5 s. It is never healthy for 30 s, so the budget ends and control becomes `Failed`. S5 cannot tell this from a bad link. **Measure KI-30 before such a backend is used.** | KI-30 |

### What is kept apart

Each value ends for reasons of its own, and no event clears all of them by accident:

| Value | Ends or begins again with |
|---|---|
| Attempts of this cycle, cycle, cooldown | 30 s of proven health without a lock, the user, another target |
| Window | Its own time, the user, another target |
| Refusals in a row | A proof that the phone is not locked, 30 s of health, the user, another target |
| The 5 minutes | The same. They stand still while control waits for a reported unlock, and begin again after it. |
| The 30 s of the pace | Their own time, an unlock from the start of the refused call on, the start of an attempt |
| Span of health | Everything that casts doubt on it (ADR-0025) |
| The attempt that runs | Its first result |
| The request that waits | Its start, or whatever makes it useless |

### The random delay

Integers only, so it is the same on every machine. `mix` is the finalizer of SplitMix64, with wrapping arithmetic on 64 bits:

```text
mix(x):   x += 0x9E3779B97F4A7C15
          x = (x ^ x >> 30) * 0xBF58476D1CE4E5B9
          x = (x ^ x >> 27) * 0x94D049BB133111EB
          return x ^ x >> 31

side   = mix(seed ^ 0x53545245414D5F31)   for the stream  ("STREAM_1")
         mix(seed ^ 0x434F4E54524F4C31)   for control     ("CONTROL1")
factor = 800 + mix(side ^ mix(n)) mod 401
delay  = base * factor / 1000             in microseconds, rounded down
```

- **`base`** is 500, 1,000, 2,000, 4,000 or 8,000 ms for the attempts 1 to 5 of a cycle. After a reported close, attempt 1 of the stream has the base 0.
- **`n`** is the number of the automatic start of this side in the session, beginning with 1. A retry of the user does not change it, so no factor comes twice.
- **The seed** comes with `Event::Start`. The caller draws it once for each session, so a replay has it. The product draws it when P5 connects the shell. No generator lives in the state.
- **The delay is fixed with the request.** No later look, event or hint draws another one.
- `mod 401` prefers some factors by less than 1 in 2^55. The numbers spread load, and nothing depends on their being hard to guess.

Vectors, in microseconds, calculated by a separate program in another language:

| Seed | Side | Attempts 1 to 5 |
|---|---|---|
| 0 | Stream | 541,500; 1,186,000; 1,600,000; 4,668,000; 9,392,000 |
| 0 | Control | 514,000; 1,183,000; 2,218,000; 3,756,000; 7,464,000 |
| `0x4D420B35` | Stream | 413,000; 899,000; 2,172,000; 3,700,000; 6,880,000 |
| `0x4D420B35` | Control | 515,500; 889,000; 2,040,000; 4,016,000; 7,384,000 |
| `u64::MAX` | Stream | 414,500; 1,036,000; 2,392,000; 3,784,000; 6,632,000 |
| `u64::MAX` | Control | 402,500; 904,000; 1,762,000; 4,700,000; 8,328,000 |

## 3. One start

1. A side fails. If no request exists, the state notes the time of the failure, the time of the request, the delay and the hint.
2. `earliest = max(request, failure + delay, hint, window, cooldown, pace of a lock)`. `next_deadline()` contains it.
3. **At the end of the transition, after every event,** the attempt starts if `earliest <= now` and the side still needs it. For control, no command and no release may run, no other target may wait, and the old link must have closed. **The stream never waits for control:** its start may go out while a release hangs. The start writes `now` into the window and returns `Connect` or `StartReceiver`.
4. The attempt ends once: it works, it fails, or the lock refused it. Then it is charged or not, and 1 follows if necessary.

**The time of the failure** of control is the moment at which the link is given up. For a lost heartbeat that is the end of the last release and not the third failed check, so the first delay is not used up by the release.

**Why "at the end".** `transition()` processes every deadline that has passed at its own time, and only then the events. That is right for limits, and wrong for a start: if the actor wakes 5 ms after `earliest` and a `UserStop` is in the same batch, `Connect` would go out before the stop. So a start waits for `Moment::is_last`, like the replacement of a target and the dispatch of a command. It also gives one start after a sleep, and not one for each deadline.

**A start that is due but blocked** has no deadline any more, because `next_deadline()` leaves out times that are not later than now. The end of what blocks it brings the next look: `CommandFinished`, `CleanupFinished`, another target, or `Disconnected` after at most 800 ms.

### Batches

`Event::rank` orders the events of one batch, and starts come after all of them. So a stop, a lost authorization, a lock, another target or a retry of the user in the same batch always goes before a start that is due. With a retry of the user there is one connection, and it is the user's. If the picture recovers in the same batch, the reconnect of the stream is withdrawn and nothing is charged.

### The old link

**A link that failed closes at once and not with the next `Connect` (KI-34).** It has an internal state: `Open`, `Closing`, `Closed`. `SessionState` and `ControlState` have no new value.

- One `Disconnect` goes out for each epoch at most, also with a stop or a retry during `Closing`.
- An automatic start waits until `Disconnected` has come. The 800 ms of the call are the limit.
- **The user need not wait for the state:** `RetryControl` returns `Connect` at once. The actor makes one call at a time, so it calls the backend only after `disconnect()` has returned.
- A stop during `Closing` waits for the same answer, within its own 2,000 ms.
- The stream does not wait at all.
- `Disconnect` clears neither `ReleasePending` nor `Unknown`.

**A link that works closes too, if only the user can go on,** because the user needs another one. That happens after a final error. It stays for its last release.

**Two links stay open:** one on which control waits for a reported unlock, and one that works and on which the end of an operation in doubt can still be reported, for a backend with events.

**After a connect timeout,** the state has no link to close, but the backend may hold half of one. The actor calls `disconnect()` by itself, as since S3, for at most 800 ms. During that time the state already says that the link is closed ([KI-39](known-issues.md)). The calls never overlap, because the actor makes one at a time. But the state can record the next start up to 400 ms before the actor calls `connect()`.

## 4. Errors on their way to the state

CR-44. Before S5, no path brought `retry_after_ms` to the reducer. Now every event that reports a failed call has `Failure { kind, retry_after_ms }` in the place of `ErrorKind`. The compiler found each place that had to decide about the hint. `ControlError`, `ControlBackend` and the kinds are unchanged. `diagnostic_code` still stays out: no rule needs it, and a code chosen by an adapter does not belong into the log of the inputs.

"Counts" means that the hint is a lower limit for the next automatic start. "Final" kinds never lead to one.

| # | Source | Lost before S5 | Event now | When the hint counts | Identity that is checked | Test |
|---|---|---|---|---|---|---|
| 1 | `connect()` | Hint, code | `ConnectFailed(Failure)` | Always, unless the kind is final | Session, epoch, and that it connects | `cr_44_the_hint_of_every_call_reaches_the_schedule` |
| 2 | `execute()` | Hint, code | `CommandFinished { delivery, error: Option<Failure> }` | If the kind ends the link: `TransportLost`, `StaleSession`. It is kept until the last release is over. **The delivery is settled first and does not change.** | Session, epoch, sequence | `cr_44_the_hint_of_a_command_and_its_delivery`, `cr_44_the_hint_of_a_harmless_error_has_no_effect` |
| 3 | `release_all()` | Hint, code | `CleanupFinished { result: Result<(), Failure> }` | If the failure ends the connection. In doubt only if the link is dying. Also if the link ended while the call ran, and a reconnect waits. | Session, epoch, cleanup ID, attempt | `cr_44_the_hint_of_the_last_release_of_a_dying_link`, `the_hint_of_a_lost_release_moves_the_plan` |
| 4 | `health_check()` | Hint, code | `StateRead { result: Err(Failure) }` | If the kind ends the link, if a proof failed, or with the third failed heartbeat. Not with the first or second. | Session, epoch, request ID | `cr_44_the_hint_of_the_third_failed_check`, `the_hint_of_a_first_failed_check_delays_nothing` |
| 5a | `device_metrics()` of a check, about the phone (ADR-0019) | Hint, code | `StateRead { result: Err(Failure) }` | As 4 | As 4 | `cr_44_the_hint_of_the_metrics_reaches_the_schedule` |
| 5b | The same, `DeviceLocked` | Hint, code | A report that says "locked" | Never, the connection stays | As 4 | `retry_locks.rs` |
| 5c | The same, every other kind | Kind, hint, code | `StateRead { Ok, metrics: None }` | Never, no attempt follows (ADR-0017) | As 4 | `actor_metrics_errors.rs` |
| 5d | `device_metrics()` of the barrier | Hint, code | `GeometryRead`, `ReadRefusal { failure, began_us }` | If the kind ends the link | Session, epoch, request ID | `the_hint_of_a_lost_read_of_the_barrier_moves_the_plan` |
| 6 | `disconnect()` | The whole error, **on purpose** | `Disconnected` | Never. The link is not used again, and nobody may wait for a hint of it. | Session, epoch, link state | `ki_34_…` |
| 7 | Event channel | Nothing | `Observed(snapshot)` | An event has no hint | Session and epoch, counters | `ki_36_…` |
| 8 | Time limits of the actor | There is no answer | The event of the call, with `Timeout` | No hint exists | As the call | `actor_deadline.rs` |
| 9 | The actor gives a call up | What the backend would have said later | A command: `Unknown` if it had started, else `NotSent` (KI-14) | No hint exists | As the call | `actor_grace.rs` |
| 10 | Replaced, or no longer awaited | The request | Nothing | — | IDs only grow | `actor_slots.rs` |
| 11 | `Ports::backend()` | Nothing | `ConnectFailed(Failure)` | No hint exists | As 1 | `actor_errors.rs` |
| 12 | The actor answers without a call | Nothing | The answer of that call with `TransportLost` or `Internal` | No hint exists | As the call | `actor_errors.rs` |
| 13 | Bad news in a good answer | Nothing | `StateRead { Ok }` | No hint exists | As 4 | `heartbeat.rs` |

**A lock that loses its name.** `cleanup_finished()` turns `DeviceLocked` into `Transient` for the state machine in two cases: if the link is dying, and if an unlock was reported during the release. For the budget the original kind decides: in the second case it stays a refusal and costs nothing. In the first case the link had failed before, so it is charged.

**One attempt more after `UnsupportedOperation`.** This kind is final from a proof. If the link ends in the same turn, the end goes first, and the kind of an answer that nobody waits for any more does not say whether it came from a proof. So one attempt starts, and its own proof says the same again. The state then becomes `Unsupported`.

## 5. Healthy for 30 s

CR-45, [ADR-0025](adr/0025-healthy-for-thirty-seconds.md), option D, with the truth table of 20 situations and the reasons against the other definitions. What counts is the time between the first and the newest **proof**, and never time alone.

| | Control | Stream |
|---|---|---|
| A proof | A good health report of this epoch after its first release, at `observed_us` | The newest evidence while the state is `Live` |
| The reset | At the proof that completes 30,000 ms | The same |
| A new span | The end of the connection, a failed check, a failed release, more than 5,000 ms between two proofs | `Dead`, a close, a reconnect, 1,000 ms in `Stalled` |
| While the phone is known to be locked | The span grows, and the reset waits for the first proof without a lock | Not affected |

The reset gives back the attempts, the cycle and the cooldown. **It never clears** the window, `Unknown`, `ReleasePending`, `DeviceLocked` or a lost authorization, and it opens nothing.

**A consequence for a caller that is late.** An actor that nobody polled for 2,000 ms or longer finds the limit for a silent stream passed, although newer evidence may already wait in its inbox. Deadlines go before events since S1, so the stream reconnects. The same happens to a frame at the limit of 5,000 ms. S5 did not make this rule, but it gives it an effect: a new receiver starts. See [KI-37](known-issues.md).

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

"Never" also ends a request that waits, a cooldown and the wait of a lock. A hint changes nothing in this table.

## 7. Three failures at once

P1B2-P08-02: cleanup failure, heartbeat loss and `Disconnected`. Whatever the order: one request, one start, one charge at most, no command again, `ReleasePending` until a release of the new epoch succeeds, and an untouched stream.

**Two ways to pass (CR-50).** An operation in doubt changes what may follow:

| | Path A: nothing is in doubt | Path B: a command has an unknown result |
|---|---|---|
| Reconnect | One automatic attempt | One automatic attempt |
| After the first release and check of the new epoch | Control is `Ready`, and input opens when everything else allows it | Control stays `Recovering` with the reason `UnknownOperation`. **`Unknown` stays, and input stays closed.** |
| The command | Never sent again | Never sent again |
| What S6 adds | Nothing | A way out of the doubt (ADR-0012, ADR-0013, both `Proposed`) |

A test that asks for `Ready` in path B would ask for a defect, so both paths are tested by name.

**The actor cannot produce every order.** It makes one call at a time, a waiting release goes before a check, and the channel is read once in each turn before the answers. The tests have three levels, and none replaces another:

1. **Reducer** (`three_failures.rs`): all six orders, in one batch and one by one, in three modes, both paths, and each signal just before and after the start. Injected. It shows that the rules hold, and nothing about the actor.
2. **Actor and mock** (`actor_three_failures.rs`): one story for each order that an actor can produce, from the real loss of the heartbeat to the end of path A or B.
3. **Random stories with the actor** (the same file): 100,000 runs write down which orders occurred.

| Order. `=` means one turn. | Can an actor produce it? | Level 2 | Occurred in 100,000 random stories |
|---|---|---|---|
| Heartbeat, release | Yes | Yes | 15,218 |
| Heartbeat, `Disconnected`, release | Yes | Yes | 11,402 |
| Heartbeat, then `Disconnected` and release in one turn | Yes | Yes | 4 |
| Heartbeat, release, `Disconnected` | Yes, the link is closing already | Yes | 1,481 |
| `Disconnected`, heartbeat, release | Yes. The two answers are stale. | Level 3 only | 484 |
| `Disconnected`, then heartbeat and release | Yes | Yes, without the release | 514, and 2,095 without the release |
| Release, `Disconnected`, heartbeat | Only in doubt | Yes | 1,589, and 1,603 with the last two in one turn |
| Release, heartbeat, `Disconnected` | Only in doubt | Yes | 6,397 |
| Heartbeat and release in one turn | **No.** Two calls never run together. | — | Never |
| `Disconnected`, release, heartbeat | **No.** No check begins on a link that is gone. | — | Never |

"Never" is reported as not produced and not as passed. Level 1 has these orders.

## 8. Bounds

| | Limit |
|---|---|
| Requests and attempts | One of both together for each side |
| Automatic starts | At most 5 in any 60 s for each side. Without a reset: 5 for the stream, 10 charged ones and at most 110 in total for control (ADR-0024). |
| Longest wait without a word to the user | 5 minutes. The wait for a reported unlock on an open connection has no limit, and the window shows the lock. |
| Window | Five times in a fixed array. No heap. |
| Deadlines | Up to 72 candidates in the largest case that was found, looked at once for each transition. No allocation. |
| Starts in one transition | One for each side |
| Effects of one transition | The search for the largest batch found 13. The sum of the rules gives 37, and the limit is 96. |
| Loops | None. A transition starts nothing twice, because a start removes its request, and after each transition the next deadline is in the future (P18). |

Sizes and times are in the [performance baseline](performance-baseline.md#step-s5-retries-and-reconnects).

## 9. Tests

| File | What it holds |
|---|---|
| `retry.rs` in `src` | Vectors of the delay, the arithmetic of budget, window, hint, lock and span |
| `retry.rs`, `retry_locks.rs` | The eight contracts, ADR-0014 and ADR-0024 to ADR-0027 with the reducer |
| `retry_review.rs`, `retry_second_review.rs` | What the independent reviews found |
| `ki_36.rs` | The defect KI-36, before and after |
| `three_failures.rs`, `actor_three_failures.rs` | [Section 7](#7-three-failures-at-once) |
| `actor_retry.rs` | The contracts with the actor, the executor and the mock; CR-44; KI-34 |
| `retry_properties.rs` | Properties P1 to P20 with 100,000 cases each, two independent judges, and long replays |
| `simultaneous.rs`, `bounds.rs` | Batches and bounds |

**The judge** (`support/judge.rs`) knows only the inputs and the effects. It calculates the time of every start again in every transition, by the text of the records and not by the code.

## 10. What was checked

| Claim | How | Kind of evidence |
|---|---|---|
| The rules hold | Tests above, mutation tests, three rounds of review by independent AI reviewers | Simulated |
| The times of the starts | The judge, a model in Python and a model of a reviewer from the ADRs alone | Simulated |
| Any behavior of a real backend, receiver or phone | — | `UNVERIFIED` |

Times with a factor of 1.0, attempts that fail at once, in ms after the loss:

| Case | Starts |
|---|---|
| Stream, silent loss, after `Dead`. The request comes 1,000 ms after it. | 1,000, 2,000, 4,000, 8,000, 16,000, then `Failed`. That is 2,000 to 17,000 after the newest evidence. |
| Stream, reported close | 0, 1,000, 3,000, 7,000, 15,000, then `Failed` |
| Control | 500, 1,500, 3,500, 7,500, 15,500, then 60,500, 61,500, 63,500, 67,500, 75,500, then `Failed` |
| Control, locked | 30,000, 60,000, … 270,000 after the first refusal, then the pause at 300,000 |

The second cycle of control begins at 60,500 and not at 45,500, because the window is full until then.

## 11. Decided, and open

The maintainer decided all questions of the design in Master Task 007.5:

| Question | Answer |
|---|---|
| ADR-0024, ADR-0025, ADR-0026 | Accepted |
| A stream attempt that nobody answers | [ADR-0027](adr/0027-stream-attempt-without-a-picture.md) |
| The disconnect at the beginning of a wait (KI-34) | [Section 3](#the-old-link). Closed. |
| KI-36 | Corrected first, in a commit of its own, with a failing test before it |

Open, and not a part of S5:

| Topic | Needed before |
|---|---|
| Every way out of `Unknown` (S6, ADR-0012, ADR-0013) | S6 |
| [KI-37](known-issues.md): evidence that waited in the inbox while nobody polled | A decision with ADR-0023 |
| [KI-38](known-issues.md): a failed release in doubt after the end was reported | S6 |
| KI-30, KI-27 to KI-29, ADR-0022, ADR-0023 | A real backend |
| ADR-0008 | A bridge |

## 12. What the reviews found

Three rounds with 14 independent AI contexts, each with a scope of its own and without the opinion of the author. **That is no human review.** Severity: P0 is an unsafe opening of input or a lost doubt, P1 a broken contract, P2 a defect with a small effect or a gap in the tests, P3 wording. No defect of this list was ever on `main`, because all of them came with the code of S5.

| # | Round | Severity | Found | Result |
|---|---|---|---|---|
| K1 | 2 | **P0** | A click on "retry" and the good answer of a running heartbeat in one batch: the answer of the **old** connection made the next one `Ready`, and input could open before the new connection had answered a check | Fixed. The click ends the wait for that check. Two new invariants look at every transition of every test: `Ready` needs a connection, and a check of its own epoch. |
| A1, G1 | 1 | P1 | A stream that was `Dead` for less than 1,000 ms kept its healthy span, so its budget could be renewed without the proof of ADR-0025 | Fixed |
| C1 | 1 | P1 | KI-36 was only half fixed: events that are lost **during** the refused release still led to an endless wait | Fixed, and a sentence in ADR-0024 |
| E-1 | 1 | P1 | In doubt, the hint of the last release of a dying link was lost | Fixed |
| A2, E-2 | 1 | P2 | The hint of the third `CapabilityChanged` was lost | Fixed |
| E-3 | 1 | P2 | A final error of a release was dropped if the link ended in the same turn, and an attempt followed | Fixed |
| B-1, C2, G2 | 1 | P2 | The cooldown counted from the unlock and not from the failure | Fixed |
| A5 | 1 | P2 | `RetryControl` replaced an attempt that still ran | Fixed |
| A4, A7, D-1, F1 | 1 | P2 | A working link stayed open for ever when only the user could go on, and one in doubt closed too early | Fixed, [the old link](#the-old-link) |
| D-2 | 1 | P2 | A start that was due got no wakeup if the blocking command said that the link is gone. No actor can produce it. | Fixed |
| J-1 | 2 | P2 | The correction of C1 began the 5 minutes again | Fixed |
| J-2, J-3, C3 | 1, 2 | P2, P3 | An unlock from during the refused call kept the 30 s if it was heard after the answer | Fixed |
| K3 | 2 | P2 | In doubt, a final error of the release closed the link on which the end could be reported | Fixed |
| A3 | 1 | P2 | ADR-0027 and ADR-0002 disagreed about a picture that stays broken before the limit | ADR-0027, point 6, says it now |
| L-1 | 2 | P2 | An actor that nobody polls for 2,000 ms ends a healthy stream. The rule is from S1. | [KI-37](known-issues.md), for the maintainer |
| K2 | 2 | P2 | After the reported end of an operation, no second release goes out. Older than S5. | [KI-38](known-issues.md), S6 |
| D-3 | 1 | P3 | After a connect timeout, the state says "closed" up to 800 ms too early | [KI-39](known-issues.md) |
| B-2, G3 | 1 | P3 | After the tenth charge control still waited for an unlock. Without a request number, the stream stayed `Recovering`. | Fixed |
| J-4 | 2 | P3 | One attempt more after `UnsupportedOperation` of a proof | Stays, [section 4](#4-errors-on-their-way-to-the-state) |
| K4 | 2 | P3 | At the end of the 64-bit counter, `Disconnect` comes one event late | Stays |
| A6, A8, N-1, N-2, O-4 | 1, 3 | P3 | Wording of ADR-0014, ADR-0024 and ADR-0027 | Corrected |
| H1 to H5, L-2, L-3, M-1 to M-4, O-1 to O-3, O-5 | 1 to 3 | P2, P3 | Gaps and errors in the tests: rules that no test held, cases that the generators did not reach, a judge that asked the product, five expectations that S5 made wrong | Closed with 45 test functions, a judge that hears batches and late wakeups, and minimum counts |

The third round looked at the corrections of the second one and found no defect in the product.
