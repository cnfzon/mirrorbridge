# Phase 1B-3, step S5: retries and reconnects

Implemented under Master Task 007.5 on 2026-12-29, and corrected on 2026-12-30 under Master Task 007.5.1 ([the call and not the decision](#the-call-and-not-the-decision-cr-52)) and Master Task 007.5.2 ([the last look before the call](#the-last-look-before-the-call-cr-54)). This page describes the code as it is. It replaces the design of Master Task 007.4.2, which is in the history of this file. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, and everything here was shown with a mock and a virtual clock, so nothing is evidence about a real phone.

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
| 9 | Window | A start at `t` needs fewer than five starts in `(t - 60 s, t]`. An entry that is exactly 60 s old does not count. **A start is the call of `connect()`, or of the application that starts the receiver,** and not the moment at which the state asked for it ([CR-52](#the-call-and-not-the-decision-cr-52)). | RT-06-13 |
| 10 | Cooldown | Control only: 30 s after the end of attempt 5. Attempt 6 waits for the latest of cooldown, window and delay. | ADR-0006 |
| 11 | Healthy for 30 s | A span between proofs, [section 5](#5-healthy-for-30-s) | ADR-0025 |
| 12 | Locked phone | A pace of 30 s from start to start, not charged. A start is the call here too. After 5 minutes or 11 refusals, only the user goes on. The 5 minutes also end a start whose call has not begun ([CR-54](#the-last-look-before-the-call-cr-54)). | ADR-0024 |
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
3. **At the end of the transition, after every event,** the attempt starts if `earliest <= now` and the side still needs it. For control, no command and no release may run, no other target may wait, and the old link must have closed. **The stream never waits for control:** its start may go out while a release hangs. The start writes `now` into the window and returns `Connect` or `StartReceiver`. The answer of `connect()` brings the time of the call, and moves that entry and the beginning of the pace to it.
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
- **A connection that the user wants waits for it too.** `RetryControl` and `SelectControl` return `Disconnect`, and `Connect` with the next epoch follows after `Disconnected`. Until 2027-01-01, both came at once. The actor makes one call at a time, so the backend was called at the same moment as now. But the state had left the old epoch already, and dropped a turn that the old link reported in between (CR-70, [record](phase-1b3-corrections.md#cr-70-a-report-of-the-link-that-the-user-leaves)).
- When `disconnect()` has answered or is given up, the actor reads the channel once more, and the state hears that report before `Disconnected`.
- A stop during `Closing` waits for the same answer, within its own 2,000 ms.
- The stream does not wait at all.
- `Disconnect` clears neither `ReleasePending` nor `Unknown`.

**A link that works closes too, if only the user can go on,** because the user needs another one. That happens after a final error. It stays for its last release.

**Two links stay open:** one on which control waits for a reported unlock, and one that works and on which the end of an operation in doubt can still be reported, for a backend with events.

**After a connect timeout,** nobody knows what the backend holds, so the link stays `Open` for the state and closes like any other one that failed. The next automatic start waits for `Disconnected`, for at most 800 ms. The delay still counts from the timeout, so it is not added to the 800 ms.

**A `Disconnect` for a connection that the backend was never called for** gets its answer from the actor at once, and the backend hears nothing. That happens if the user stops or selects again while the old link still closes. Otherwise the backend would get two calls in a row for one link.

### The call and not the decision (CR-52)

ADR-0006 limits how often MirrorBridge connects, and ADR-0024 how soon it asks a locked phone again. Both are about what the backend and the phone notice, which is the call of `connect()`. An external review of 2026-12-30 showed two runs of the actor that broke them, and both were reproduced on `7eb4061` before anything was changed:

| | Rule | On `7eb4061` | Now |
|---|---|---|---|
| CR-52A | At most five automatic starts in any 60 s | Six calls, the first and the sixth 59.7655 s apart | 60 s |
| CR-52B | 30 s between two starts while the phone is locked and nobody reports an unlock | Two calls 29.7655 s apart | 30 s |

**The cause.** When `connect()` ran out of time, the actor told the state "it failed" at once, and closed what was left with a `disconnect()` of its own. The state did not know of that call. So it took the link for closed and started the next attempt after its delay of 400 to 600 ms. `Connect` then waited in the actor until `disconnect()` had returned, up to 800 ms after the timeout. The window and the pace began with the decision, up to 400 ms before the call.

The run of the review, with the seed `0x4D420B35` and a `disconnect()` that needs 750 ms. Times in ms of the virtual clock. The attempt after the timeout is the first automatic one:

| Moment | `7eb4061` | Now |
|---|---|---|
| `connect()` of the first connection | 1,001.000 | 1,001.000 |
| Its limit of 5,000 ms. The failure from which the delay counts. | 6,001.000 | 6,001.000 |
| `disconnect()` is called | 6,001.000, unknown to the state | 6,001.000, by the state |
| The delay of 515.500 ms is over | 6,516.500 | 6,516.500 |
| The state starts attempt 1 | **6,516.500** | 6,751.000 |
| `disconnect()` returns | 6,751.000 | 6,751.000 |
| `connect()` is called | **6,751.000** | 6,751.000 |
| Entry in the window, beginning of the pace | **6,516.500** | 6,751.000 |
| CR-52A: attempt 6 calls `connect()` | 66,516.500, after 59,765.500 | 66,751.000, after 60,000.000 |
| CR-52B: the next call after a refusal by the lock | 36,516.500, after 29,765.500 | 36,751.000, after 30,000.000 |

`actor_starts.rs` holds both runs with ten durations of `disconnect()` and three seeds, and `actor_start_properties.rs` calculates each call of random runs again, from the text of the records and from the calls alone.

**The limit of the defect.** It needed a `disconnect()` that takes longer than the delay of the first attempt: 515.500 ms with this seed. With 515.501 ms the sixth call came 1 µs too early, and with a fast `disconnect()` never. Later attempts have a delay of 800 ms or more. The tests of `7eb4061` missed it for two reasons: the ones for RT-06-13 always closed a link at once, and the judge of the random sequences counted the effects of the reducer and not the calls of the backend.

**What was compared.**

| Way | What it repairs | What stays wrong |
|---|---|---|
| 1. The state sees that the link closes | Both runs above, a session that said `Stopped` too early, a second `disconnect()` for one link | The user starts at once: `Disconnect` and `Connect` go out together, so a refusal still began the 30 s with the click. The same for the first connection of a new session, and for a thread that sleeps between the decision and the call. |
| 2. The actor reports when it called | All times, also with a click, a new session, a late thread, and for the receiver of the stream | The state still says "closed" while the link closes |
| Not considered: another display, 800 ms added to every start, later retries, coarser tests, the time of the effect | — | They hide the defect or change accepted rules |

**Both are built, because each covers what the other one leaves open.** Way 1 removes code: the actor has no `disconnect()` of its own any more. Way 2 is one number in the two answers that `connect()` has anyway. A receiver has no answer of its own, so its start needs one new event, `ReceiverStarted`, and only if time has passed since the decision.

- **One owner.** Only the state decides that a link closes and when an attempt starts. The actor only says when it called.
- **One answer for each attempt.** `Connected` and `ConnectFailed` carry `called_us`. They count only while the state connects, and only for this session and epoch. So a repeated, late or old answer changes nothing.
- **One entry, one charge.** The time moves the entry that the attempt already has, and never adds one. A charge comes with the first result, as before.
- **Never backwards, never from the future.** The state uses the latest of its own start and `called_us`, and at most the present.
- **The clock is read after the first poll of `connect()`,** so the backend was called before that time. A gap that the state counts is never longer than the real one.
- **An attempt of control that ends without an answer** does not matter: only a choice of the user or a stop ends it early. The first empties the window, and the second ends the session. After a lost authorization the attempt runs to its end, and nothing follows it.
- **If there is no backend to call,** the attempt still counts, from the moment at which that was known. Otherwise a missing backend would allow more attempts than a failing one.
- `next_deadline()` has no new candidate, no counter is new, and the inbox did not grow. The actor keeps at most three answers for its next turn, one more than before, so the largest batch has 86 events of 92.

**The event `ReceiverStarted`.** The first correction left the stream out, because the actor starts a receiver in the same turn. A review showed that a thread can sleep there as well: with 300 ms before the first of six starts, the application was called six times within 59.7 s.

| Question | Answer | Test |
|---|---|---|
| Identity | The session and the epoch of the stream. Each start has an epoch of its own. | `cr_52_the_window_of_the_stream_counts_from_the_reported_start` |
| Stale, or too late | An older epoch or session changes nothing. After the end of the stream, during a stop and after the session, the report starts nothing. | `cr_52_only_the_first_report_of_the_newest_receiver_counts`, `cr_52_the_report_of_a_receiver_that_nobody_needs_any_more` |
| Repeated | The first report moves the one entry of that start, and no later one does. An entry can only move forward. | The same |
| From the future, or from before the decision | At most the present, and at least the decision | The same |
| A start that was no automatic one | Has no entry, gets none, and does not move the entry of an earlier start | `cr_52_a_receiver_that_is_no_automatic_start_has_no_place_in_the_window`, `cr_52_a_receiver_that_begins_again_does_not_move_an_older_start` |
| Lost | It is made and taken within the actor and passes no queue that can be full. Only the newest one waits. | `a_receiver_that_started_late_is_reported_once` in `src/actor.rs` |
| From outside | The inbox refuses it, like the answers of the backend | `only_the_actor_creates_some_events` in `src/inbox.rs` |
| A counter that runs out | It has none. The epoch and the number of starts are those that S5 had. | `retry_calls.rs`, `retry.rs` |

**A stop** had the same kind of gap. While `disconnect()` ran for a session that stops, the backend could report on its channel that the link had closed. The state took that for the end and said `Stopped` before the call had returned. The next `connect()` still waited, so no limit broke. Now only the return of `disconnect()`, or its limit of 800 ms, ends the closing, whoever asked for it.

What this means for the neighbours of the rule:

| Question | Before | Result |
|---|---|---|
| Is an unlock newer than a refusal? | An unlock between the click and the call counted as newer than the refusal, although the phone had refused after it | **Confirmed, corrected.** It is compared with the time of the call. |
| The pace after a click, or in the first connection of a session | Began with the click | **Confirmed, corrected** |
| `Stopped` and a new session while the link closes | `Stopped` came up to 800 ms before the backend was free | **Confirmed, corrected.** The stop waits for `Disconnected`, within its 2,000 ms. |
| Two calls of `disconnect()` for one link | After a stop during the closing, and after several changes of the target | **Confirmed, corrected** |
| The end of a pause of 5 minutes | Could begin with a decision | **Not reproduced.** The 5 minutes count from the first refusal, which no attempt that hung can precede. |
| The limit of `connect()` itself | 5,000 ms | **Not affected.** It counts from the look at the clock directly before the call. |
| Times in the retry status | Up to 400 ms too early for this attempt | **Confirmed, corrected** |
| The window of the stream | Began with the decision, also if the thread slept before it called the application | **Confirmed by the review of the first correction, corrected** |
| `Stopped` after a report of the backend that the link is gone | Came before `disconnect()` had returned | **Confirmed by the same review, corrected** |
| The limit of 5,000 ms for the first picture | Counts from the decision | **Stays.** The maintainer decided on 2026-12-30 that it counts from the decision in step S5 ([ADR-0027](adr/0027-stream-attempt-without-a-picture.md#from-when-the-5000-ms-count)). After a sleep the receiver has less time for its first sender, never more. See [KI-40](known-issues.md). |
| A `Timeout` that the backend itself returns | Closed nothing | It is closed now like one of the actor: the kind cannot say whose limit it was, and a second `disconnect()` of a closed link does nothing. It also ends an attempt that never reached the backend, and then the actor answers without a call. |
| A thread that sleeps between the decision and the call | Nothing noticed it | The time counts from the call now. The first version of this table accepted that the call itself still happens, also if the 5 minutes of a locked phone have passed. **That was wrong:** see the next part. A stop that waits in the inbox still does not prevent the call, see [KI-40](known-issues.md). |

### The last look before the call (CR-54)

ADR-0024, rule 5: 5 minutes after the first refusal by a locked phone, nothing starts by itself any more. The state checked that when it decided a start. Until the call of `connect()`, the thread of the actor could sleep, and nobody checked it again. KI-40 named this case and took it for harmless. An external review of 2026-12-30 showed that it breaks the rule, and its two tests failed on `e4c729b` before anything was changed.

The runs of the review: the seed `0x4D420B35`, a first connection that hangs, and then a phone that refuses each call after 1 ms. The last start is due 1 ms before the end. Then the thread sleeps before the call. Times are after the first refusal.

| | Start | The thread sleeps for | Calls on `e4c729b`, the last one at | Calls now, the last one at |
|---|---|---|---|---|
| CR-54A | The 11th at the pace of 30 s | 0 µs | 11, 299.999000 s | 11, 299.999000 s |
| | | 999 µs | 11, 299.999999 s | 11, 299.999999 s |
| | | 1,000 µs | **11, 300.000000 s** | 10, 269.999000 s |
| | | 1,001 µs | **11, 300.000001 s** | 10, 269.999000 s |
| | | 100,000 µs | **11, 300.099000 s** | 10, 269.999000 s |
| CR-54B | The 2nd, with `retry_after_ms = 299999` | 0 µs | 2, 299.999000 s | 2, 299.999000 s |
| | | 999 µs | 2, 299.999999 s | 2, 299.999999 s |
| | | 1,000 µs | **2, 300.000000 s** | 1, −0.001000 s |
| | | 1,001 µs | **2, 300.000001 s** | 1, −0.001000 s |
| | | 100,000 µs | **2, 300.099000 s** | 1, −0.001000 s |

**From the decision to the backend.** Everything after step 1 happens in one turn of the actor, in this order:

| # | Step | Can the start still be cancelled? | What is recorded by then |
|---|---|---|---|
| 1 | The state decides at the time of its batch and creates `Effect::Connect` | Yes. It checks the 5 minutes, the 11 refusals, the window, the pace, the cooldown and the hint, and a stop of the same batch goes first. | The entry in the window and the number of the start, both with the time of the decision. The attempt runs, the epoch is new, control is `Recovering`. |
| 2 | The actor puts the call in its place and may give up its turn for a moment | Yes | The same |
| 3 | `Ports::backend`, if there is none, and `Ports::device_ref`. Code of the application, so it can take any time. | Yes | The same |
| 4 | **The last look.** One reading of the clock. The actor asks the state whether the call may begin at this time. | **Here, since CR-54** | The same. The limit of 5,000 ms for the call counts from this reading, as before. |
| 5 | The call is created and polled for the first time. The backend runs its first instruction. | No. No reading of the clock lies between 4 and 5, and a test holds that. | The same |
| 6 | The actor reads the clock after the first poll | No, the call has begun and may end | `called_us`, for the window and the pace (CR-52). The state hears it with the answer. |

**What the look does.** `State::may_connect` asks `Retry::may_call`, which uses the same function `is_over` as the decision. So there is one rule and one place for it, and the actor knows no limit. If the answer is no, the actor frees the place of the call and reports `ConnectWithheld`. The state then takes the start back, says that no link exists, and lets its schedule decide again. That finds the end of the 5 minutes and leaves everything to the user.

| Question | Answer |
|---|---|
| The window | The entry goes. The older entries stay. The one that had to leave for it was 60 s old at the decision. |
| The number of automatic starts | One less, so the random delays go on as if the start had never been |
| Attempts, cycle, refusals | Unchanged: no call, no failure |
| The link | None, so nobody calls `disconnect()` |
| A stop, another target or `RetryControl` in the same batch | The missing call goes first. The stop then finds nothing to close and ends the session at once. The new target starts at once. The retry is refused, because the window still showed an attempt that ran (as in S5), and the next click works. |
| `Unknown` and `ReleasePending` | Stay. No command is sent. |
| The stream | Hears nothing of it |
| The answer is lost, or comes twice | It is made and taken within the actor, like those of CR-52. It counts once, for the newest epoch, while the state connects. The inbox refuses it from outside. |
| A loop | None. The state plans nothing more, so there is no time to wait for. |

**What was compared.**

| Way | Why not |
|---|---|
| The actor calculates the 5 minutes itself | A second copy of the rule |
| The state decides 1 ms or more earlier | Ends starts that are allowed, and any number is a guess |
| The actor gives the batch of events another turn before each call | Changes the order of the actor for every call, and the sleep can come after that too |
| Report it as `ConnectFailed` | No backend was called: it would cost an attempt, a refusal or a place in the window |

**What stays.** Between step 4 and the first instruction of the backend, the operating system can stop the thread. `cr_54_the_last_look_cannot_see_what_comes_after_it` shows it: the call begins late, once, and its answer ends the row. A look after that would have the same gap behind it. This is no promise of hard real time, and nobody has measured the gap on Windows. The beginning of the 5 minutes has a gap of the same kind: they count from the moment at which the state hears of the first refusal, because no earlier time is known (`ki_40_the_five_minutes_begin_when_the_refusal_is_heard`). See [KI-40](known-issues.md).

**A stop after the decision** has three cases, and the tests `ki_40_…` show each of them with every place from step 1 to step 5:

| The stop | Call | Then |
|---|---|---|
| Is in the batch of the decision | None | The session ends at once |
| Is in the inbox at the last look. The actor could see it, and does not look. | One | The next turn hears it, gives the call up, closes the link and ends the session. No input. |
| Comes after that look | One | The same. Nobody could see it. |

The second case is accepted in step S5 (KI-40).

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
| What S6 adds | Nothing | A [way out of the doubt](phase-1b3-s6-design.md) (ADR-0012, ADR-0013, ADR-0028) |

A test that asks for `Ready` in path B would ask for a defect, so both paths are tested by name.

**The actor cannot produce every order.** It makes one call at a time, a waiting release goes before a check, and the channel is read once in each turn before the answers. The tests have three levels, and none replaces another:

1. **Reducer** (`three_failures.rs`): all six orders, in one batch and one by one, in three modes, both paths, and each signal just before and after the start. Injected. It shows that the rules hold, and nothing about the actor.
2. **Actor and mock** (`actor_three_failures.rs`): one story for each order that an actor can produce, from the real loss of the heartbeat to the end of path A or B.
3. **Random stories with the actor** (the same file): 100,000 runs write down which orders occurred. Each of the three signals is present in a part of the stories only, so most stories have fewer than three.

**Everything that the 100,000 stories showed,** seed `0x4D420B35`, before and after the correction of CR-52 the same. `=` means one turn of the actor, "heartbeat" the third failed check, "release" a release that failed, and "gone" the event `Disconnected`.

| Signals | Order | Stories | Level 2 | Note |
|---|---|---|---|---|
| Three | Heartbeat, gone, release | 11,402 | Yes | The answer of the release is stale |
| | Release, heartbeat, gone | 6,397 | Yes | Only in doubt: only that keeps the link after a failed release |
| | Release, then gone and heartbeat in one turn | 1,603 | Yes | Only in doubt |
| | Release, gone, heartbeat | 1,589 | Yes | Only in doubt |
| | Heartbeat, release, gone | 1,481 | Yes | The link is closing already |
| | Gone and heartbeat in one turn, then release | 514 | Level 3 only | Level 2 has the first two |
| | Gone, heartbeat, release | 484 | Level 3 only | Both answers are stale |
| | Heartbeat, then gone and release in one turn | 4 | Yes | One instant |
| | **Sum** | **23,474** | | |
| Two | Heartbeat, release | 15,218 | Yes | |
| | Release, heartbeat | 14,703 | Yes | Only in doubt |
| | Release, gone | 11,188 | Yes | |
| | Gone, heartbeat | 2,181 | Yes | |
| | Gone, release | 2,166 | Yes | |
| | Gone and heartbeat in one turn | 2,095 | Yes | |
| | Heartbeat, gone | 1,015 | Level 3 only | |
| | Gone and release in one turn | 45 | Yes | |
| | **Sum** | **48,611** | | |
| One | Gone | 17,149 | — | Other tests: `actor_retry.rs` |
| | Release | 4,581 | — | `rt_03_09_…` |
| | Heartbeat | 4,240 | — | `actor_heartbeat.rs` |
| | **Sum** | **25,970** | | |
| None | The connection stays | 1,945 | — | Nothing may start, and the test checks that |

**What an earlier table left out.** Until 2026-12-30 this place listed eight orders with 37,089 stories, and named two more in the text. One of the eight, "heartbeat, release" with 15,218, has only two signals. The other 62,911 stories were not reported, although the test had printed them. They are all in the table above. No story failed, and the rules of this section were checked in every one, whatever its order.

**So the scope of P1B2-P08-02 is this:** 23,474 of the 100,000 stories had all three signals. Six orders of three signals exist without counting ties. The actor produced five of them, and the ties "gone = heartbeat" and "gone = release" with the third signal.

| Never produced by an actor | Why | Where it is tested |
|---|---|---|
| Heartbeat and release in one turn | Two calls never run together | Level 1 |
| Gone, release, heartbeat | No check begins on a link that is gone | Level 1 |

"Never" is reported as not produced and not as passed. The test fails if one of the two ever occurs, because then this table would be wrong.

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
| `actor_starts.rs`, `retry_calls.rs`, `actor_start_properties.rs` | CR-52 and CR-54: every limit from the calls that the backend and the application saw |
| `retry_properties.rs` | Properties P1 to P20 with 100,000 cases each, two independent judges, and long replays |
| `simultaneous.rs`, `bounds.rs` | Batches and bounds |

**The judge** of `retry_properties.rs` (`support/judge.rs`) knows only the inputs and the effects. Effects are not calls, which is how CR-52 stayed hidden, so `actor_start_properties.rs` has judges of its own that read the calls. The first one calculates the time of every start again in every transition, by the text of the records and not by the code.

## 10. What was checked

| Claim | How | Kind of evidence |
|---|---|---|
| The rules hold | Tests above, mutation tests, three rounds of review by independent AI reviewers, an external review, three more AI reviewers of its correction, and a second external review | Simulated |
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

Open when S5 ended, and not a part of it. The two rows for S6 are [done](phase-1b3-s6-design.md):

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
| D-3 | 1 | P3, **wrongly**. The external review showed that it broke two contracts, so it was P1. | After a connect timeout, the state says "closed" up to 800 ms too early | Accepted then as KI-39. Fixed with [CR-52](#the-call-and-not-the-decision-cr-52). |
| B-2, G3 | 1 | P3 | After the tenth charge control still waited for an unlock. Without a request number, the stream stayed `Recovering`. | Fixed |
| J-4 | 2 | P3 | One attempt more after `UnsupportedOperation` of a proof | Stays, [section 4](#4-errors-on-their-way-to-the-state) |
| K4 | 2 | P3 | At the end of the 64-bit counter, `Disconnect` comes one event late | Stays |
| A6, A8, N-1, N-2, O-4 | 1, 3 | P3 | Wording of ADR-0014, ADR-0024 and ADR-0027 | Corrected |
| H1 to H5, L-2, L-3, M-1 to M-4, O-1 to O-3, O-5 | 1 to 3 | P2, P3 | Gaps and errors in the tests: rules that no test held, cases that the generators did not reach, a judge that asked the product, five expectations that S5 made wrong | Closed with 45 test functions, a judge that hears batches and late wakeups, and minimum counts |

The third round looked at the corrections of the second one and found no defect in the product. **All three rounds missed CR-52.** They saw its cause (D-3) and did not follow it to the calls of the backend.

### After the external review

The maintainer had the pull request reviewed outside this project. That review found CR-52A and CR-52B with tests of its own. Three more independent AI contexts then read the correction, one after the other. **They are no human review either.** The first one read the correction, and each of the others the fix of what the one before had found. The third one found no defect in the code, and three sentences on this page that were not exact. All three P2 have a test that fails without the fix.

| # | Severity | Found | Result |
|---|---|---|---|
| P2-1 | P2 | The window of the stream counted from the decision. With a thread that slept, six receivers could start within 59.7 s. Older than the correction. | Fixed with `ReceiverStarted` |
| P2-2 | P2 | A report of the backend that the link is gone ended a stop before `disconnect()` had returned. Older than the correction. | Fixed |
| P3-1 | P3 | A `Timeout` from the backend itself is closed too, and no text said so | Stays, and is written in [the table](#the-call-and-not-the-decision-cr-52) |
| P3-2 | P3 | A comment in `actor.rs` named only one of two reasons for a `Disconnect` without a call | Corrected |
| P2-3 | P2, new with the fix of P2-1 | A receiver that waits for the user again is no automatic start, but the report about it moved the entry of an earlier one that had not been late. The sixth start came too late, never too early. | Fixed |

The second reviewer wrote a random test with the real actor and a judge that reads the record of the calls. It finds P2-1 and P2-2 on the version before their fix. With the fix of P2-3 it found nothing in 80,000 cases. It is not in the repository, because `actor_start_properties.rs` holds the same rules.

### After the second external review

The maintainer had the corrected pull request reviewed outside this project once more. That review confirmed the correction of CR-52 and found one more defect.

| # | Severity | Found | Result |
|---|---|---|---|
| CR-54A, CR-54B | P1 | An automatic `connect()` could begin at the end of the 5 minutes of a locked phone or later. **KI-40 described exactly that and called it harmless.** | Fixed, [the last look](#the-last-look-before-the-call-cr-54) |

No independent AI context has read this last correction. Its author checked it with the tests of the review, new tests, random runs and [mutants](testing.md#mutation-tests-of-the-end-of-the-five-minutes-cr-54).
