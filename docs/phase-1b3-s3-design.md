# Phase 1B-3, step S3: design of the actor and the executor

**Design only. S3 is not authorized, and nothing on this page is implemented.** Written on 2026-12-27 for Master Task 007.2.1, after the external review of S2. It changes no accepted record. Names of types are proposals. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

S3 adds the part that performs effects: one actor, one executor for calls of the backend, grace times, and a stop with a limit. Not part of it: the heartbeat (S4), starting reconnects (S5), and every way out of a doubt (S6).

## 1. Verdict

| Question | Answer |
|---|---|
| Can S3 be built on the reducer of S2? | Yes, with four additions to the core: a batch, a grace time in the state, a way to take the outgoing command, and `DropCommand` also when a grace time or a time limit ends |
| What must be decided first? | The [points for the maintainer](#17-open-points-for-the-maintainer). The batch is the important one. |
| What would go wrong without the batch? | A command could be recorded as sent although a lock was already waiting to be read. [Section 6](#6-simultaneous-ready-events) shows it with the real reducer. |

## 2. One owner

```mermaid
flowchart LR
    W[Window, receiver, user] -->|bounded inbox| A
    B[ControlBackend] -->|event channel| A
    T[One timer] --> A
    subgraph A[Actor, one future]
      direction TB
      C[Collect] --> R[Reduce once] --> E[Executor]
    end
    E -->|one call at a time| B
    E -->|other effects| P[Ports: receiver, window, diagnostics]
```

- One future owns the `State`, the backend and the running call. Nobody else has a reference to them, so no lock is needed and `&mut self` of the backend proves that one call runs.
- The actor decides nothing about input. Every decision is an event that goes into the reducer.
- It is a plain `Future` without a runtime. The desktop shell drives it.
- **Order in one turn:** collect, read the clock, reduce once, perform the effects, poll the running call and the timer. A new call is polled in the same turn, so it starts without another wake-up.

## 3. Clock and timer

| Port | Contract |
|---|---|
| `Clock::now_us()` | The `MonotonicClock` of `contracts`. Never goes backwards. |
| `Timer::set(at_us)` | One timer. It replaces the last time, and wakes the actor at or after it. |

- The only source of times is `next_deadline(&state)`. The grace time and the limits of the calls belong to it too, see [section 8](#8-grace-time).
- The clock is read **after** the events, because the reducer refuses an event from the future.
- A timer that fires early is harmless: `Tick` finds no deadline, and the timer is set again.

## 4. Bounded inbox

Every sender has its own slots, so none can push out another. A slot of the kind "latest" keeps the newest value. The sender never waits for capacity (ADR-0009).

| Slot | Kind | Bound | If it is full |
|---|---|---|---|
| `UserStop` | Flag | 1 | Already set |
| Other user events | Latest of each kind | 4 | The newer choice wins |
| Backend events | Channel of P1B-1 (`EventSnapshot`) | Fixed slots | As in ADR-0004, point 6 |
| Result of the running call | Value | 1 | Impossible, one call runs |
| Area, scaling, presented geometry, confirmed target | Latest of each kind | 4 | The newer value wins |
| Stream: connected, closed, fatal, stopped, gap, geometry revision | Latest of each kind, with the stream epoch | 6 | The newer value wins. A closed or fatal flag of an epoch is never replaced by something weaker. |
| Stream: pipeline report, periodic message | Latest | 2 | The newer value wins |
| Stream: frames | Latest 3 in order | 3 | The oldest goes. `Limited` counts three frames, so a single slot could keep input closed for ever. |
| Stream: probe sent, probe answered | In order | 4 + 4 | Impossible, because at most 4 probes are open (S1). A further one is counted as dropped. |
| Commands | In order | 64, and 64 KiB of variable data | `NotSent(QueueFull)` directly to the window, without the reducer |

**Bytes count too.** CR-13 showed that the queue of the reducer is bounded only for what it has accepted. A text of 1 GiB in the inbox would exist before the reducer can refuse it. The inbox therefore checks the size **before** it stores a command, with the same limit, and gives up spare capacity in the same way. The window should limit the size before it builds the command.

A command that the inbox refuses has used its `input_id`. The window sees one result for it, as for every other command.

## 5. The running call

```rust
enum Running {
    Idle,
    // The future borrows the backend, so both live in one self-contained task slot.
    Busy { purpose: Purpose, started: bool, call: BoxedCall },
}
enum Purpose { Execute(CommandIdentity), Release(Call), Read(..), Connect(..), Disconnect(..) }
```

`async_trait` gives a boxed future that borrows the backend. Owning both without `unsafe` (the workspace forbids it) is possible in one way: the call is an `async` block that **owns** the `Box<dyn ControlBackend>` and returns it together with the result.

**Consequence.** Dropping such a call would also drop the backend. S3 must be able to drop the inner future and keep the backend. Two candidates, to be tried first in S3:

| | How | For | Against |
|---|---|---|---|
| **1** | One `async fn` drives both: it holds `&mut backend`, and an inner loop polls `call`, inbox, channel and timer with `poll_fn`. Leaving the inner scope drops only the call. | Safe Rust, no additional allocation, the borrow checker proves the single owner | The whole actor is one function with an inner loop |
| 2 | The owning block above also gets a signal "give up", and returns the backend | The actor stays a plain struct | A backend that ignores its own future cannot be interrupted before the block is polled |

Recommended: 1.

## 6. Simultaneous ready events

### The problem

ADR-0004, point 3, asks for the completion first, and then for **all** causes that are ready. The reducer takes one event at a time, and may dispatch after each of them. So the completion of command A frees the place, and command B is dispatched before the reducer hears of the lock that was ready at the same moment.

Checked on 2026-12-27 with the real reducer, in a throwaway test outside the repository. A tap runs, a key-down waits, and all events of the set are ready at the same time:

| Ready set | Orders | Different results | Orders in which the waiting command is dispatched |
|---|---|---|---|
| Completion, lock | 2 | 2 | 1: completion first |
| Completion, geometry change | 2 | 2 | 1: completion first |
| Completion, `UserStop` | 2 | 2 | 1: completion first |
| Completion, disconnect | 2 | 2 | 1: completion first |
| Completion, lock, geometry change, `UserStop` | 24 | 4 | 6: all that begin with the completion |

So the order that the ADR requires is exactly the one that dispatches. This is no defect of S2, where every event has its own moment. It **is** a defect if S3 calls today's `reduce` once for each ready event. RT-04-22 would fail.

The actor cannot repair it afterwards. The command has a sequence, the books count it as pressed, and the window was told `Dispatched`. If the actor reports `NotSent`, one more cleanup follows. If it reports nothing, everything waits for ever.

### The options

| | Option | For | Against |
|---|---|---|---|
| **A** | **Batch: `reduce_batch(&State, events, now)`** | One transition, one output, one dispatch. The reducer already has the needed switch: only its last moment may dispatch. A replay records exactly what the actor saw. | The bound of the effects must be proven again |
| B | A flag "do not dispatch" on each event except the last | Small change | A wrong flag is a silent defect, and several outputs have to be put together. Results of the first transitions are lost if the actor forgets one. |
| C | Two functions: `absorb(event)` without a dispatch, and `decide(now)` | Clear types, and no wrong flag | Two kinds of transitions. Every existing test and replay uses `reduce`. A decision that is forgotten stops all input. |
| D | Causes first, completion last | No change of the core | Contradicts ADR-0004. After a disconnect or at the end of a stop, the real result would find no running command and be lost as `Unknown`. |
| E | Dispatch at once, and take it back in the actor | No change of the core | Wrong results, needless cleanups, see above |

**Recommended: A.** `reduce(state, event, now)` stays and means a batch with one event, so no test changes its meaning.

### Rules of the batch

1. First all deadlines that are due, each at its own time, as today.
2. Then the events, all at `now`, in this order: completion; `UserStop`; the backend snapshot (it already contains disconnect, authorization, lock, capabilities and geometry in the order of the ADR); stream events; window and user events; at most **one** new command.
3. The core sorts the events itself, by a total order over the kinds. The order in which the actor collected them cannot matter then, also if the actor has a mistake.
4. No dispatch before the last event was applied. A command timeout is a deadline of the state, so rule 1 would put it before a completion of the same moment. **The reducer must therefore look for a completion in the batch first**, see [section 7](#7-completion-first).
5. At the end, `is_of_use` removes requests for a stream that is gone, as it does today for several deadlines.

| Bound | With a batch |
|---|---|
| Events | At most the number of slots in section 4 |
| Dispatches | 1 |
| Results | 65, because of the limit of one command. More commands wait for the next turn, which follows at once. |
| Effects | To be proven in S3. Each kind of effect can be made at most once for each epoch, and a batch changes an epoch at most once for each cause. The bound of 16 is **not** claimed here. |

### Required properties for S3

- For every subset of the ready events and every order of collecting them: same state, same effects, same results (RT-04-22).
- The real result of the completion is always recorded.
- No dispatch if any event of the batch closes input.
- Every closing cause of the batch is in the set, and the reason that is shown follows the priority.
- One cleanup request at most.

## 7. Completion first

- The actor polls the running call **before** it collects anything else, once in each turn. If it is ready, its result is in the batch.
- Within the batch, the completion is applied at `now`, but before every deadline that belongs to the same command: its time limit and its grace time. A deadline of `t` and a completion that is found at `t + 3 ms` in the same turn give the real result.
- All other deadlines keep their place, so that input still closes at the right time.
- After the drop of a call, no completion can arrive any more. The two cases exclude each other, because the actor either polls the call to its end or drops it.
- `CommandFinished` carries session, control epoch and sequence. The reducer takes it only for the running command. A late one is stale and changes nothing. This exists since P1B-2.

## 8. Grace time

The state gets one value for the running command: `drop_at_us: Option<u64>`.

| Event while a command runs | `drop_at_us` |
|---|---|
| `UserStop`, disconnect, lost authorization, lock | `now` |
| Its time limit: its duration plus 1,500 ms (ADR-0004, point 1; `ControlCommand::timeout_ms`) | The limit itself, set at the dispatch |
| Capability change, geometry change, stream unsafe | `now + 500 ms` |

- It is only ever replaced by an **earlier** time. That is the whole rule of ADR-0004, "a later cause can shorten and never extend it", and RT-04-23.
- When it is due, the reducer returns `DropCommand`. Today only a stop and a lost connection do.
- It is one of the deadlines of `next_deadline()`, so nothing has to be cancelled.

## 9. Cancellation and proof of delivery

The [ruling on KI-14](spec-amendments.md#ruling-on-ki-14-for-step-s3) applied to every moment of a call:

| Moment of the drop | What is known | Delivery |
|---|---|---|
| The command is in `State::outgoing()` or in the executor, and `execute` was not called | Nothing ran | `NotSent` |
| `execute` was called, its future was **never polled** | A Rust future does nothing before its first poll, and `async_trait` boxes a lazy `async` block. But a backend may write the method by hand and act in the call itself. | `Unknown`. `NotSent` only if the contract of `ControlBackend` forbids work before the first poll, which needs an ADR. |
| Polled at least once, no result | Anything can have happened | `Unknown` |
| The backend returned an error with a delivery | The backend's own statement | As stated |
| The result is ready in the same turn as the drop | It finished | The real result |
| The connection ended during the call | No proof | `Unknown` |

`Running::started` is set directly before `execute` is called. That makes the first row exact, and it is the only `NotSent` that the actor may state by itself.

A `NotSent` from the actor for a press causes a cleanup, because the books of the state count it as pressed. That is correct and costs one release.

## 10. Effects: order and serialization

The executor has one place for each kind, and not a queue:

| Place | Filled by | If it is already filled |
|---|---|---|
| Release | `Release` | The newer call replaces a waiting one. One that runs goes on, and the reducer repeats it if needed. |
| Disconnect | `Disconnect` | Same epoch: nothing. |
| Connect | `Connect` | The newer epoch replaces it |
| State, geometry | `ReadState`, `ReadGeometry` | The newer request replaces it. The old answer would be stale. |
| Command | `Dispatch` | Impossible |

The next call is taken in this order: **release, disconnect, connect, dispatch, state, geometry**. An old read can therefore never delay a release that waits.

- A `Release` waits until `execute` has ended or was dropped, as ADR-0004 requires. The state sees to it that this happens within the grace time.
- An effect of the backend with an old control epoch is dropped, except `Disconnect`.
- `StopReceiver`, `StartReceiver`, rebuilds, `SendProbe`, `PresentGeometry` and `Report` go to ports that never block. They need no place.

**A read that runs when a release comes.** In S3 this happens only while input is closed: a read starts after a connection, a geometry change or a doubt about the state, and each of them closes input. Nothing new is pressed then. S3 still has to handle it, for example a stop during a health check. The read is dropped, because it changes nothing on the phone. Its answer must not be reported as an error, or the reducer would start to rebuild the control connection. S4 brings heartbeats while input is open and needs this rule for every tap.

**A dispatch while a read runs.** The same argument: input is closed while a read is needed. That is a claim about the whole reducer and **not proven**. S3 has to add it to the property tests. If it does not hold, the reducer needs to know that a call runs, so that a command does not wait in the executor past its deadline. The executor checks the deadline again directly before `execute`, and reports `NotSent` if it has passed.

## 11. `UserStop` with a limit

| Time after the stop | Who | What |
|---|---|---|
| 0 | Reducer | `DropCommand`, `StopReceiver`; the queue is emptied |
| 0 | Executor | Drops the call, reports `NotSent` or `Unknown`, calls `release_all()` |
| Up to 1,000 ms | Reducer, `release_until_us` | Without an answer, `Disconnect` is ordered |
| Up to 1,800 ms | Executor | `disconnect()` has 800 ms |
| 2,000 ms | Reducer, `deadline_us` | The session ends. An open release is reported as `CTL-002`. |

- When the limit of the release is over, the executor drops that call, or `disconnect()` could never start. This is new: today the reducer orders the disconnect, and nobody drops the release.
- After the session ended, the executor drops whatever still runs. The next session connects again with a new epoch.
- A release that is running when the stop comes is used, and no second one starts (RT-04-08). The 1,000 ms count from the stop.
- **A backend that blocks the thread** cannot be interrupted by any future. The state would be right, but the actor would not run. The contract forbids blocking. A watchdog in the desktop shell (P5) has to end the session for the user if the actor does not answer within 2,000 ms.

## 12. The outgoing command

| Requirement | Solution |
|---|---|
| Used once | `State::take_outgoing(&mut self) -> Option<CommandEnvelope>` moves it out. A second call gives `None`. |
| Not lost | The actor takes it in the same turn, before anything else can call `reduce`. A debug check fails if `reduce` meets a command that nobody took. |
| Not repeated | `Dispatch(identity)` and the envelope must have the same identity. Without a match, nothing is executed, and the actor reports `NotSent` and a defect. |
| Not executed after other events | With a batch, no event of the same turn can come between. Everything that arrives later meets a running command. |
| No second copy of a text | Moving instead of cloning. With 64 KiB of text, a clone would also double what a crash dump contains. |

The output is no input of `reduce`, so taking it does not change a replay. A test has to show that two runs, with and without taking, give the same trace.

Three identities stay separate, as in the review of CR-12:

| Identity | Fields | Purpose |
|---|---|---|
| Input | session, `input_id` | From the window to exactly one result |
| Dispatch | session, epochs, sequence | One I/O operation, and its `CommandFinished` |
| Cleanup | session, control epoch, `cleanup_id`, attempt | One call of `release_all()` |

## 13. Progress and starvation

- **Every command ends.** A dispatched command has a time limit, so `CommandFinished` always comes, at the latest after the drop. This removes the endless wait of KI-19 for the queue and the release. The doubt stays.
- **Nothing starves.** Each turn takes everything that is ready, so no sender waits for another one. Only commands wait for the next turn, and the queue has its own limit.
- **The actor does not run hot.** If events are still ready after a turn, it wakes itself once and returns, so other tasks run too.
- **Back pressure.** Nobody waits for the actor. A full slot drops something according to section 4, visibly and counted.
- **Time.** A turn is limited: a bounded batch, one transition (below 0.1 ms in the [baseline](performance-baseline.md) for a full queue, on Linux), and effects that do not block.

## 14. Time budget

S1 found that every delay adds directly to the time until input closes: 850 ms in ideal conditions, `500 + 250 + 100`. The S2 contract asks for less than 50 ms in total for everything that the design does not count.

| Part | Budget | Basis |
|---|---|---|
| Resolution of the timer | 16 ms | `[ASSUMPTION]` The classic Windows timer works in steps of up to about 15.6 ms. [`timeBeginPeriod`](https://learn.microsoft.com/en-us/windows/win32/api/timeapi/nf-timeapi-timebeginperiod) or a high-resolution waitable timer makes them smaller, which P5 decides. |
| Lateness of the scheduler | 15 ms | `[ASSUMPTION]` Normal load. No upper limit exists on Windows. |
| Waiting in the inbox | 5 ms | One turn that was already running |
| Poll of the backend | 5 ms | A backend may not block. Not enforced. |
| `reduce` | 1 ms | Measured far below, on Linux only |
| Until the effect starts | 5 ms | Ports that do not block |
| **Sum** | **47 ms** | **Below 50 ms, without a reserve worth the name** |

- This is a budget and **no guarantee** for Windows or an iPhone. A PC under load will exceed it.
- What a late turn costs: input closes later, but nothing wrong is sent. D1 evaluates the stream again in every transition, before each dispatch, with the current time.
- S3 can test the logic with an artificial delay in virtual time. The real numbers need P5 and a Windows PC. The actor should record the lateness of each wake-up as a number without contents.

## 15. Privacy

- The actor holds the only copy of a text outside the state. Its `Debug` output shows the purpose of a call and never the command.
- Reports carry codes, counts, times and identities. Never a text, a key, a length, a coordinate, a device or an error text of the transport (ADR-0004, point 10).
- Results for the window go to the window and not into the log.
- The size of a refused command is not reported either, because the length of a password is a secret (CR2-01).

## 16. Contracts of the step

None of them is `PASS` because of this page. The [test matrix](testing-matrix.md) lists RT-04-03, -07 and -22 as partly implemented since P1B-1, for the backend's part.

### RT-03-10

| | |
|---|---|
| Source | [ADR-0003](adr/0003-input-gate-and-release.md#required-regression-tests); T20; ADR-0004, point 4 |
| Preconditions | Control connected, input open |
| Initial state | A button is held, no command runs |
| Events | `UserStop`. Nothing else ever arrives. |
| Expected effects | `StopReceiver`, one `Release`; after 1,000 ms `Disconnect`; at 2,000 ms `Report(ReleaseUnconfirmed)` |
| Expected delivery | None is open. Waiting commands are `NotSent(GateClosed)`. |
| Mock | `release_all`, `disconnect`: `Hang` |
| Safety invariant | The session is `Disconnected` at 2,000 ms at the latest, and no new input is sent after the stop |
| Test file | `actor_stop.rs` |
| Open | Does the receiver count? If it does not report `Stopped`, the session also ends at 2,000 ms. Proposed: a second case. |

### RT-04-03

| | |
|---|---|
| Source | ADR-0004, point 2; ruling on KI-14 |
| Preconditions | Input open, one command |
| Initial state | (a) the command is taken, `execute` was not called; (b) `execute` runs, before the mock's I/O; (c) after it |
| Events | A stop at each of the moments |
| Expected effects | `DropCommand`, one `Release` |
| Expected delivery | (a) `NotSent`; (b) and (c) `Unknown` |
| Mock | A trace of the I/O. Its own proof for (b) stays unused, because the trait cannot carry it. |
| Safety invariant | Never `NotSent` for a command that the mock received |
| Test file | `actor_drop.rs`, next to `mock.rs` of P1B-1 |
| Open | With a batch, can (a) happen at all? Only if the executor finds the deadline over or a call still running. If S3 proves that it cannot, (a) becomes a unit test of the executor. |

### RT-04-06

| | |
|---|---|
| Source | ADR-0004, point 4 |
| Preconditions | Input open, two commands: one runs, one waits |
| Initial state | The first one runs and never answers |
| Events | The time limit of the command |
| Expected effects | In this order: the gate closes, the queue is emptied, `DropCommand`, result recorded, `Release`, recovery |
| Expected delivery | Running: `Unknown`. Waiting: `NotSent(GateClosed)`. |
| Mock | `execute`: `Hang` |
| Safety invariant | `release_all()` starts after the future was dropped, never before |
| Test file | `actor_timeout.rs` |
| Open | The last word of the contract, "recover", needs S6. S3 can show everything up to the release, so the contract would be `PARTIAL` until then. The mock also ends a call at the same limit, so the actor meets both at the same moment. The answer of the backend comes first then. |

### RT-04-07

| | |
|---|---|
| Source | ADR-0004, points 3 and 4 |
| Preconditions | Input open |
| Initial state | A `LongPress` of 5 s runs |
| Events | (a) `DeviceLocked`; (b) `GeometryChanged` |
| Expected effects | (a) `DropCommand` in the same transition; (b) `DropCommand` 500 ms later, or none if the command ends before. One `Release` each, after that. |
| Expected delivery | `Unknown` after a drop; the real result if it ended within the grace time |
| Mock | An operation of 5 s, and the two faults |
| Safety invariant | `execute` and `release_all` never overlap; one cleanup request |
| Test file | `actor_grace.rs` |
| Open | None |

### RT-04-08

| | |
|---|---|
| Source | ADR-0004, point 4, "UserStop" |
| Preconditions | A session with control |
| Initial state | (a) a gesture of 5 s runs; (b) a release runs since 300 ms; (c) a doubt exists |
| Events | `UserStop` |
| Expected effects | (a) `DropCommand`, one `Release`; (b) no second `Release`; (c) no wait for the doubt |
| Expected delivery | (a) `Unknown` |
| Mock | A long operation, a slow release, a lost answer |
| Safety invariant | `Disconnected` within 2,000 ms, one cleanup request at most, the doubt stays |
| Test file | `actor_stop.rs` |
| Open | (b) if the running release was superseded by `repeat()`, a second **call** of the same request is correct. The contract speaks of a second cleanup, so requests are counted and not calls. |

### RT-04-22

| | |
|---|---|
| Source | ADR-0004, point 3 |
| Preconditions | Input open, one command runs, one waits |
| Initial state | Everything of a subset is ready before the actor is polled |
| Events | All 64 subsets of completion, timeout, lock, disconnect, stop and geometry change, in every order of arrival (at most 720) |
| Expected effects | The same for every order. No `Dispatch` if anything closes input. At most one `Release`, and none after a disconnect. |
| Expected delivery | With completion: its result. Otherwise `Unknown` after a drop. Waiting: `NotSent(GateClosed)`, or `Dispatched` if only the completion was ready. |
| Mock | An answer at the same virtual microsecond as each fault |
| Safety invariant | A command that finished never becomes `Unknown` |
| Test file | `actor_simultaneous.rs`, and a property of `reduce_batch` |
| Open | Needs the decision about the batch. The geometry change alone does not drop at once, so "same result" includes the grace time. |

### RT-04-23

| | |
|---|---|
| Source | ADR-0004, point 3, "a later cause can shorten a running grace time" |
| Preconditions | Input open |
| Initial state | A gesture of 5 s runs |
| Events | `GeometryChanged` at 0, `DeviceLocked` at 100 ms |
| Expected effects | `DropCommand` at 100 ms and not at 500 ms. One cleanup request, from the geometry change. |
| Expected delivery | `Unknown` |
| Mock | The two faults at their times |
| Safety invariant | `drop_at_us` never increases |
| Test file | `actor_grace.rs`, and a property over random sequences of causes |
| Open | None |

## 17. Open points for the maintainer

| # | Question | Recommendation | Needed |
|---|---|---|---|
| 1 | Batch of events in one transition | Option A. It changes the internal interface of the reducer and no contract. | Before S3 |
| 2 | May the contract of `ControlBackend` forbid work before the first poll? | Yes, in a later ADR together with a proof from the backend (KI-14). S3 works without it. | Later |
| 3 | RT-04-06 stays `PARTIAL` after S3 | Accept it, because recovery is S6 | With S3 |
| 4 | [ADR-0014](adr/0014-first-reconnect-after-a-close.md) | Accept option B | Before S5 |

## 18. Order of work, if S3 is authorized

1. `reduce_batch` with the property "every order gives the same", without an actor.
2. `drop_at_us` and the time limit in the state.
3. `take_outgoing`.
4. The executor with its places, against the mock.
5. The actor with inbox and timer, polled step by step in virtual time.
6. The seven contracts, then random sequences with artificial delays.

Steps 1 to 3 change the reducer and can be reviewed without the actor.
