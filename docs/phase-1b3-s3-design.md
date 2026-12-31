# Phase 1B-3, step S3: the actor and the executor

Record of what step S3 implements, authorized by Master Task 007.3 on 2026-12-27 and hardened on the same day after an external review (Master Task 007.3.1). It replaces the plan that stood here before. Everything on this page was tested in virtual time with the mock only. **No result says anything about Windows, a receiver or an iPhone.** All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

S3 adds the part that performs effects: batches of events, time limits and grace times, one owner of the state and the backend, a bounded inbox, and a stop with a limit. Not part of it: the heartbeat (S4, see its [record](phase-1b3-s4-design.md)), starting reconnects (S5), and every way out of a doubt (S6).

## 1. Decisions of the maintainer

| Topic | Ruling in Master Task 007.3 | Where |
|---|---|---|
| Several ready events | Option A, `reduce_batch()`, is accepted | [Section 6](#6-simultaneous-ready-events) |
| RT-04-06 | Stays `PARTIAL`, because "recover" needs S6. No recovery is simulated. | [Section 16](#16-contracts) |
| KI-14 | `NotSent` only if `execute` was never called, or if the backend says so. The contract of `ControlBackend` does not change. | [Section 9](#9-cancellation-and-proof-of-delivery) |
| ADR-0008, -0012, -0013, -0014 | Stay proposed, nothing of them is implemented | — |
| KI-23 | The 50 ms of a movement and D4 stay | [M4](hardware-validation.md#m4-input-measurements) |

| Topic | Ruling in Master Task 007.3.1 | Where |
|---|---|---|
| Grace time of causes that ADR-0004 does not list | 0 ms if the cause can hide something worse, at most 500 ms if not. Missing information never leads to the more generous rule. | [Section 8](#8-limits-and-grace-time), [ADR-0015](adr/0015-grace-time-of-unlisted-causes.md), accepted 2026-12-28 |
| Limits of the calls | 5,000 ms for `connect`, 1,500 ms for a whole `ReadState` (health and metrics together), 1,000 ms for a release, 800 ms for a disconnect, 2,000 ms for a stop. Accepted for now, all `[ASSUMPTION]` until P4 measures them. | [Section 10](#10-calls-of-the-backend) |
| `InputLost` | Accepted for a lost `Up`, key-up, end of a touch, modifier, movement, last movement of a drag and necessary `CancelGesture`. No emergency queue. | [Section 4](#4-bounded-inbox) |
| `NotSent` after 4 deferrals | Accepted. Neither the actor nor the window sends such a command again. | [Section 9](#9-cancellation-and-proof-of-delivery) |
| Errors of `execute` (KI-24) | S3 closes input for every kind that forbids the next command. Schedule, counting and metrics are S4, retries are S5. | [Section 10](#errors-of-a-command) |
| ADR-0008, -0012, -0013, -0014 | Stay proposed. The rules for KI-14 stay, and nobody adds a proof from the backend. | — |

## 2. One owner

```mermaid
flowchart LR
    W[Window, receiver, user] -->|bounded inbox| A
    B[ControlBackend] -->|event channel| A
    T[One timer] --> A
    subgraph A[Actor, one future]
      direction TB
      C[Collect] --> R[reduce_batch once] --> E[Executor]
    end
    E -->|one call at a time| B
    E -->|other effects| P[Ports: receiver, window, diagnostics]
```

- `Actor::run()` is one `async fn` that owns the `State`, the backend, the running call and the outgoing command. It needs no runtime, starts no thread and has no `unsafe`. The shell drives it (P5).
- A call borrows the backend in an inner scope. Leaving the scope drops the future and keeps the backend. **The compiler proves that no second call exists at that time.**
- The actor decides nothing about input. Every decision is an event that goes into the reducer. Two exceptions make a command `NotSent` before its start, see [section 9](#9-cancellation-and-proof-of-delivery).
- `Clock`, `Timer` and `Ports` come from outside. The crate still depends on no runtime and no Windows API.

## 3. Terms

| Term | Meaning |
|---|---|
| Actor turn | One pass through the steps below. A poll of the actor has at most 8 turns, then it wakes itself and returns. |
| Ready event | Something that is in the inbox, in the channel of the backend or in the list of answers, or a call that returns `Ready`, when the actor looks |
| Batch | Everything that one turn collects, and the input of one `reduce_batch()` |
| Batch cutoff | The second look at the running call, directly after the inbox and the channel were read. What arrives later belongs to the next turn. |
| Observation time | When something happened, in the event itself: a frame, a probe, a periodic message, an event of the backend. It decides how old evidence is. |
| Evaluation time | One reading of the clock after the cutoff. All events of the batch are processed at this time. The channel is read before the clock, so with one clock no event is from the future. |
| Deadline order | Every deadline up to the evaluation time comes before the events, each at its own time |
| Completion arbitration | If the running command ended, its own limit and its grace time do not count any more, however late the turn is |

**One turn:**

1. Poll the running call.
2. Register every waker, then look for something to do. If there is nothing, set the timer and pause.
3. Collect the inbox, the channel and at most one new command.
4. Poll the running call again. This is the cutoff.
5. Read the clock once.
6. Reduce once.
7. Move the outgoing command out of the state, and perform the effects.

**Events that arrive during a turn.**

| Moment | What happens |
|---|---|
| Before the cutoff, in a source that was not read yet | It belongs to the batch |
| Before the cutoff, in a source that was read already | Its waker is registered, so the actor takes another turn |
| During `reduce_batch` or the effects | The same |
| Between the last look and `execute` | One read of the clock and one check of the state lie between them, and no pause. Nobody can close this gap from outside. The command starts, and the next turn, still in the same poll, drops or limits it. |

**A completion can never be younger than the events next to it.** Without the second poll in step 4, a command that ended just before a stop in the same turn would be recorded as `Unknown`. A review found this (A1).

## 4. Bounded inbox

Every kind of event has places of its own, so no kind can push out another. A sender never waits for room.

| Kind | Places | If they are full |
|---|---|---|
| `UserStop`, lost input, `Fatal`, `Stopped` | 1 | The first one stays. Another one says the same. |
| `TransportClosed`, start, retry, authorized again, confirmed target, presented geometry, reconnect of each side, geometry revision, periodic message, gap in the frames | 1 | The newest one stays |
| Chosen target, area, scaling, records, versions | 2 | The newest one and the last one that was different stay. So a value that goes away and comes back is still a change. |
| Health and report of the pipeline | 2 before, between and after the connected senders | The newest one stays, and the one before it gets every fault that was reported since the last sender |
| Connected sender | 2 | The first two stay. The reducer takes the first sender of a connection. |
| Frames | 4 | One between two others with the same geometry goes. If each shows another geometry, a gap is reported. |
| Probe sent, probe answered | 4 each | The first four stay, because the reducer has four open probes at most. Missing evidence only closes input. |
| Commands | 64, and 64 KiB of variable data | Refused at once with `QueueFull` |

- Three sessions can have events at the same time: the running one, the one that starts, and the one that waits. All other events are refused and counted.
- Commands are only for the running session. Any other one gets `StaleSession` at once, so it always has a result, also if its session never starts. The only accepted commands without a result are those whose session **and** the next one end before the actor takes them. They count as stale and are never sent.
- **No emergency queue for releases.** If the end of a press, a movement or a modifier finds no room, `InputLost` takes its place. It closes input, empties the queue and asks for one release of everything (ADR-0003, G3). This is safe for any number of lost ends and needs one place.
- ADR-0003 names only `Up`. A lost movement or modifier changes the meaning of the commands behind it, so it counts too. This is stricter, and the maintainer accepted it.
- The inbox has one mutex. It is held for a short copy, and no waker runs under it. So the inbox is **not** lock-free and not wait-free, and a sender can wait for the mutex.

## 5. What the backend reports

The channel of P1B-1 keeps the newest value of each kind. The snapshot also has the number of new events and the highest sequence, so a state that was passed on the way is still seen: lock and unlock, authorization lost and restored, geometry there and back.

| Rule | Reason |
|---|---|
| A slot with more news than its value explains counts as a change | The reducer closes input and checks the health |
| An event that nobody read for 1,000 ms counts as a gap | ADR-0004, point 7. A review found that it was missing (A3). |
| A proof of an ended operation that another one replaced proves nothing | KI-16. The doubt stays. |
| News that arrived while `connect` ran belong to the new connection | They are processed after `Connected`. A review found that they were lost (C-1). |

## 6. Simultaneous ready events

### The problem

ADR-0004, point 3, asks for the completion first, and then for **all** causes that are ready. `reduce` may dispatch after each event. So the completion of command A frees the place, and command B would be dispatched before the reducer hears of the lock that was ready at the same moment. The test `single_transitions_would_dispatch_between_ready_events` still shows it.

### The solution

`reduce_batch(&State, events, now)` is one transition for all of them. `reduce` is the same function with one event, so there is one state machine and no test changed its meaning.

The events are sorted by their source, whatever the order in which the actor found them. The sort is stable.

| Order | Event | Why here |
|---|---|---|
| 0 | `Start` | A session has to exist. If an old session still lives, everything of the old one comes before it. |
| 1 | End of the running command, or a connection that was not made (CR-54) | The real result must be heard before a disconnect or the end of a stop. Without a call, a stop has nothing to close. |
| 2 | `UserStop` | Highest priority of the causes |
| 3 | `Connected`, a connection that failed because the phone is locked, or the late start of a receiver (CR-52) | The events of the channel belong to the connection, and those of a stream to its receiver |
| 4 | Snapshot of the backend | Disconnect, authorization, lock, capabilities, geometry |
| 5 | A health check or a release that says "locked" | Before the choices of the user, so the lock is remembered for the next target. It counts also if the link has ended or nobody waits for the answer. |
| 6 | Lost input | A place of its own, so the order of the effects does not depend on the order in which the actor found the events |
| 7 to 12 | Records and versions, window, other decisions of the user, stream, reconnect, other answers of the backend | Everything that can close input |
| 13, 14 | Presented geometry, confirmed target | What can open input comes last |
| 15, 16 | `Tick`, command | Only the last moment of the batch may dispatch |

- **An answer of the user means what the window showed.** A confirmed target and "authorized again" count only if they also fit the state before the batch. So a confirmation never counts for a phone that connects in the same batch, and "authorized again" never for a loss that nobody has seen.
- **Every** cause of the batch enters the set of closing causes. The priority only decides which one is shown.
- At most one dispatch, one cleanup request for each obligation, and none after a disconnect.
- **Another backend connects only at the end of the batch.** Until then, everything in the batch is about the old one, and the next one may have to know it: a locked phone, or one that turned.
- No dispatch is ever taken back. It is not made before everything is known.
- A replay needs only the recorded batches and times.

### Is a batch as safe as one event after another?

`actor_together.rs` plays every sequence of three events out of 33 twice: apart and in one batch, each through the real actor. It starts from an open session, from one without a sender and from one without authorization, which makes 107,811 sequences. 50,000 random sequences of four to nine events follow. In none of them does the batch leave input open where the single events close it.

One combination is left out on purpose, because apart it is another story: the user answers a lost authorization, and then the link is lost. Apart, the loss hits the new connection. In one batch, the new connection does not exist yet, so the loss belongs to the old one.

Before the fixes of the first review, 137 of the sequences from an open session failed. Before the fixes of the second one, two without a sender and some of the longer ones failed.

## 7. Completion first

- With the end of the running command in the batch, neither its limit nor its grace time counts, also if the turn is late by any time.
- All other deadlines keep their time, so input still closes at the right moment.
- After a drop, no completion can arrive any more.
- `CommandFinished` counts only with the session, the control epoch and the sequence of the running command.

## 8. Limits and grace time

A running command has one time at which it is given up. It is set at the dispatch to `duration + 1,500 ms` (`ControlCommand::timeout_ms`, ADR-0004, point 1), and afterwards it can only become earlier.

| Cause | Time left for the running command |
|---|---|
| `UserStop`, disconnect, lost authorization, lock | 0 (ADR-0004) |
| Another target, a phone that is not proven to be the same, a counter at its end, control that failed or needs the user | 0 |
| Input was lost **while something can be pressed**: a key, a button or a finger is down, or the command itself presses, lets go or draws a gesture | 0 |
| Events of the backend are lost, and nobody knows which | 0 |
| Change of capabilities or geometry, unsafe stream | At most 500 ms (ADR-0004) |
| Input was lost while nothing can be pressed. An event was read late, but none is missing. | At most 500 ms |
| A cause that no row names | 0 |

The rows without a source are [ADR-0015](adr/0015-grace-time-of-unlisted-causes.md), accepted on 2026-12-28. All times are `[ASSUMPTION]`.

Six times are kept apart, and none of them changes another one:

| Time | Starts | Length |
|---|---|---|
| Deadline of a command in the queue | When the command was created | 50 ms for a movement, 200 ms, or 2,000 ms for text |
| Limit of the running command | At its dispatch | Its duration and 1,500 ms |
| Grace time | When input closes | 0 or 500 ms |
| Limit of a release, a disconnect, a connection or a read | When the call begins | [Section 10](#10-calls-of-the-backend) |
| Limit of a stop | When the actor takes the stop | 2,000 ms |
| Wait for a new probe (D4) | When the command would be sent | 200 ms after its creation at most |

- A later cause can shorten the time and never extend it (RT-04-23). The limit of the command can end the grace time earlier.
- When the time is over, one transition closes input, empties the queue, drops the command and asks for one release. The result follows from the actor.
- It is one of the deadlines of `next_deadline()`, so nothing has to be cancelled.

## 9. Cancellation and proof of delivery

| Moment | What is known | Delivery |
|---|---|---|
| Input closed, or the command expired, before `execute` was called | Nothing ran | `NotSent` |
| `execute` was called, its future was never polled | A backend may act in the call itself | `Unknown` |
| Polled at least once, no result | Anything can have happened | `Unknown` |
| The backend returned a result, also in the same turn as the drop | Its own statement | As stated |
| An answer with another identity | A defect of the backend | `Unknown`, and `InternalDefect` |

- `Current::is_started` becomes true directly before the first poll of the block that calls `execute`. Until then, the actor can still take the command back.
- Dropping a future stops only the local work. It is no cancellation on the phone.
- An `Unknown` command is never sent again. It starts a doubt, and nothing in S3 ends one.

**The last look.** Directly before `execute`, the actor looks into the channel of the backend and into the inbox. Then it reads the clock once and asks the state whether this command may still start. No pause lies between this reading and the call.

Since step S6, the actor also asks the backend once for each command how long it can act (`longest_operation`, [ADR-0013](adr/0013-user-confirmed-recovery.md)). That is code of the backend, so it comes **before** the last look, and only about a command that could start at that moment. The first version of S6 asked after the last look (CR-55, [record](phase-1b3-s6-design.md#cr-55-the-question-about-the-limit)).

1. If there is news, the actor takes another turn first. It does so **4 times at most for one command**. If the fifth look finds news again, the command is taken back as `NotSent` with the reason `Unsettled`. So a lock behind a stream of harmless events is never overtaken, and a stream of events cannot hold a command back for ever. The deadline of the command is not extended.
2. Without news, the state checks everything again with the time of this moment: session, connection, epochs, revision, sequence, deadline, the gate, the stream (D1 to D3), the position, and the recent evidence (D4).
3. If a check fails, the command is `NotSent`, and `Ports::withheld` tells the window the reason. Nothing sends it again. Its identity is never used again, and only a new input of the user makes a new command. What was already pressed is released.

**D4 at the last look.** Until the external review, the reducer checked the evidence only when it dispatched, and the actor did not check it again (CR-15).

| Command | Fresh frame, or an answered probe that was sent less than 250 ms ago | Neither, and the receiver can be asked | Neither, and the receiver cannot be asked |
|---|---|---|---|
| Starts something: tap, press, key-down, touch down, scroll, swipe, long press, several fingers, text, clipboard | Starts | `NotSent`, `NoRecentEvidence` | The table of ADR-0002 decides (D3) |
| Movement, `Up`, key-up, `CancelGesture` | Starts | Starts, as long as the gate allows it | The same |
| `release_all`, `disconnect` | Runs | Runs | Runs |

- Exactly 250 ms is not recent.
- These are **no** evidence: a probe that was sent and not answered, an answer of an old epoch, a periodic message, a transport that is alive, and an old frame that is shown again.
- **What remains.** Between the reading of the clock and the first byte of the backend, the system can stop the thread. The way from the reading to the call took 264 ns in the median, 474 ns at P99 and 23 µs at most, in five runs with 10,000 samples each on a cloud VM. An earlier run had one sample of 30 µs. That is an observation and no bound. The same holds for news that arrive after the look into the channels, also while the clock is read ([KI-43](known-issues.md)). `[VERIFY_ON_DEVICE]` in P4: a backend should compare `deadline_us` with the same clock directly before it writes.

## 10. Calls of the backend

There is one place for each kind of call, and no queue. The table is also in `executor.rs`. All limits are provisional and `[ASSUMPTION]`, see [section 1](#1-decisions-of-the-maintainer).

| Turn | Call | Owner and identity | Limit | Given up for | Reports |
|---|---|---|---|---|---|
| 1 | `release_all` | Session, control epoch, cleanup ID, attempt | 1,000 ms | A disconnect that waits, or a lost link | `CleanupFinished` |
| 2 | `disconnect` | Session, control epoch | 800 ms | Nothing. After its limit, the backend itself is dropped, so that nothing of it can go on. | `Disconnected`, always |
| 3 | `connect` | Session, control epoch, target | 5,000 ms | A disconnect, another connection, a stop | `Connected` or `ConnectFailed`, with the time of the call since CR-52. `ConnectWithheld` if an automatic start came too late for its call ([CR-54](phase-1b3-s5-design.md#the-last-look-before-the-call-cr-54)). |
| 4 | `execute` | Session, control epoch, sequence | Of the command | Only `DropCommand` | `CommandFinished` |
| 5 | `ReadState`: `health_check`, then `device_metrics` | Session, control epoch, request ID | 1,500 ms for both together | Everything above | A reading or an error |
| 6 | `ReadGeometry`: `device_metrics` | Session, control epoch, request ID | 1,500 ms of its own | Everything above | A reading or an error |

- `release_all` and `execute` can never overlap, because only one call exists. A release waits until the command ended or was dropped.
- A connection attempt that is given up may leave half a link. Until step S5 the actor then called `disconnect` by itself, and nobody heard of that call. That broke two rules of S5 ([CR-52](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52)). Since then, only the state closes a link, also after a timeout, and it hears the end. If `connect` was never called for that link, the actor answers without a call.
- A release or a read on a link that is gone is not called, and one that runs ends at once.

**All effects:**

| Effect | Performed by | Valid as long as | If it cannot be performed | Side effect |
|---|---|---|---|---|
| `Dispatch` | Executor, place 4 | The envelope has the same identity, input is open, the deadline has not passed | `NotSent`, and `InternalDefect` for a wrong identity | Input on the phone, once |
| `DropCommand` | Executor | The command waits or runs | `InternalDefect` | Drops the future |
| `Release` | Executor, place 1 | The link exists | `CleanupFinished` with an error | Releases everything |
| `Disconnect`, `Connect` | Executor, places 2 and 3 | Until a newer epoch | `ConnectFailed`. A failed disconnect still ends the link. | Opens or closes the link |
| `ReadState`, `ReadGeometry` | Executor, places 5 and 6 | Until a newer request | An error in the reading | None on the phone |
| `StartReceiver`, `StopReceiver`, `RebuildDecoder`, `RebuildRenderer`, `SendProbe`, `PresentGeometry`, `Report` | `Ports::perform` | The stream epoch in the effect | The port reports it as an event, or never answers. The deadlines of the reducer cover that. | Outside of this crate |

### Errors of a command

`execute` returns an error with a kind and a delivery. **The delivery decides about the command, and the kind decides about the connection.** Both count in the same transition as the end of the command, so no other command is dispatched in between. Before the external review, the kind was ignored, and the next command was sent in all 32 cases of the reproduction, even to a phone that had just said that it is locked (CR-16).

| Kind | Next command | Control | Checked again | Who goes on | Opens again by itself |
|---|---|---|---|---|---|
| `Transient`, `Timeout`, `Cancelled` | Allowed | `Ready` | No | Nobody has to | Yes |
| `InvalidArgument` | Allowed | `Ready`, `InternalDefect` | No | Nobody has to | Yes |
| `InvalidSequence` | Refused | `Ready`, `InternalDefect` | No | — | After the release |
| `StaleGeometry` | Refused | `Ready`, `GeometryPending` | The geometry | — | **After a picture that is newer than the error.** A still screen stays closed. |
| `CapabilityChanged`, `UnsupportedOperation` | Refused | `Recovering` | The state | — | After a good check |
| `Internal` | Refused | `Recovering`, `InternalDefect` | The state | — | After a good check |
| `DeviceLocked` | Refused | `Ready`, `DeviceLocked` | After an unlock | User unlocks | After a proof, see below |
| `AuthExpired` | Refused | `Unauthorized` | No | User authorizes | No |
| `PermissionDenied` | Refused | `Failed` | No | User tries again | No |
| `HardwareUnsupported`, `ProtocolMismatch` | Refused | `Unsupported` | No | User tries again or chooses another target | No |
| `TransportLost` | Refused | `Recovering`, attempt needed | No | S5 or the user connects | No |
| `StaleSession` | Refused | `Recovering`, `InternalDefect`, attempt needed | No | S5 or the user connects | No |

| Delivery | What it adds to every row |
|---|---|
| `NotSent` | Nothing. "Allowed" means that input stays open and the next command goes out. |
| `Submitted`, `BackendAcknowledged` | Nobody knows which part the phone did. Input closes, the queue is emptied, and one release runs, also for the rows with "Allowed". |
| `Unknown` | The same, and a doubt (`CTL-001`). `Ready` becomes `Recovering`. **No kind of error, no check and no new connection ends the doubt.** Input stays closed until S6 or a new process. |

- **Whenever input closes:** the queue is emptied, each waiting command is `NotSent`, and there is one release for one obligation. The tests check all 16 kinds with all 4 deliveries, with and without events of the backend, and compare the number of releases, attempts and connections.
- **The link still gets a release if its own command calls it dead** (specification 3.5, case A). It is tried once, with its limit of 1,000 ms, and the connection ends after it. Nobody else could let go of what is pressed.
- **Contradictions.** `InvalidArgument`, `InvalidSequence`, `StaleSession` and `Internal` can only come from a defect, because the state checks all of that before. They are reported as `InternalDefect`. A kind that means "refused before anything happened" together with `Unknown` contradicts itself. The delivery wins, so the doubt stays. No combination is thrown away, and none is read in the more generous way.
- **A lock** ends only with a proof: a health check that says "not locked", or a reported unlock that the backend saw after the lock, and a good check after it. A check that cannot tell is not enough. A backend without events can be asked again with `RetryControl`.
- **Every answer can show a lock:** a command, a release, a connection, and a health check, also a late one or one with another fault. Nothing else of a late answer counts.
- **Which was first, the lock or the unlock?** A reported lock has a time. An answer has none, so its lock counts as of now, and an unlock that was seen in the same moment or before does not end it. But a health check and a release say when they **began**. If an unlock was seen since then, it may be the newer one, and no other one would follow. So nobody waits for one: a new check, or the next connection, finds out. A backend that cannot tell stays closed until it reports the next unlock.
- **A lock on a dead link** does not wait for an unlock either, because nobody would report it.
- **One clock.** `observed_us` is the monotonic clock of the application. An unlock with a time from the future shows that the backend uses another one. It ends no lock, and only a health check does. A clock that is behind keeps input closed longer. If a clock is ahead **and** its report is late by more than that, the time looks right, and nobody can notice it. An adapter must not do this. `[VERIFY_ON_DEVICE]` in P4.
- **A new session forgets the lock.** Its first connection checks the phone again, and a backend that cannot tell starts open. See [open point 9](#17-open-points-for-the-maintainer).
- **Once the user left a locked phone, every later target of this session needs such a proof.** Nobody hears of an unlock of a phone that was left, and a target need not name its phone. A target whose backend can never tell stays closed until a new session. This is on purpose the stricter way, see [section 17](#17-open-points-for-the-maintainer).
- `Report` has no field for the kind, and `retry_after_ms` is not used. S5 needs it (KI-24).

**Four things that are easy to confuse:**

| Term | Meaning |
|---|---|
| Cleanup obligation | Something could still be pressed: `ReleasePending` is set |
| Cleanup request | One `cleanup_id` for one obligation |
| Cleanup attempt | A further try of the same request, after a command in doubt has ended (ADR-0004) |
| Call of `release_all` | At most one for each attempt, and none if the link is gone or a disconnect came first |

## 11. `UserStop` with a limit

| Time after the stop | What |
|---|---|
| 0 | The queue is emptied, the receiver gets `StopReceiver`, the command is dropped and recorded, `release_all` starts |
| Up to 1,000 ms | Without an answer, the release is given up |
| Up to 1,800 ms | `disconnect` has 800 ms |
| 2,000 ms | The session ends, whatever is missing. An unconfirmed release is reported as `CTL-002`. |

- The time counts from the turn that takes the stop out of the inbox. The inbox has no clock.
- If the last sender is gone, the actor stops the session by itself.
- A release that already runs is used. A doubt stays. A start is accepted only in the turn that ends the old session or later. Before that it is ignored, as P1B-2 decided (P10-02), so the window has to send it after the end.
- **A backend that blocks the thread stops the actor, and no future can interrupt that.** The limit of 2,000 ms does not hold then. The contract of the trait forbids blocking, and the shell needs a watchdog (P5).
- After a pause of the whole process, all of these limits can be over at once. The session then ends in the first turn.

## 12. The outgoing command

- `State::take_outgoing()` moves the command out. A second call gives `None`. The actor calls it in every turn, before anybody else sees the state.
- The envelope runs only with an effect `Dispatch` of the same identity. Without a match, it is dropped, and `InternalDefect` is reported.
- It is an output and no input of `reduce`, so taking it does not change a replay. A test compares both.
- The text of a command exists once outside the state. It is moved and never copied on this way.

## 13. Progress and starvation

- **Every command ends.** It has a limit, so `CommandFinished` always comes. The doubt after `Unknown` stays until S6.
- **No source starves.** Each turn takes everything but the commands, of which it takes one. The order in a batch is fixed, so a flood of one kind cannot delay another one.
- **No time limit starves.** Every turn looks at the clock, also if the timer never fires.
- **The actor does not run hot.** After 8 turns it wakes itself and returns. An idle hour needs at most 8 polls for each probe.
- **No wakeup is lost.** The wakers are registered before the last look. The test rig polls once more after every pause and fails if there was something to do.

## 14. Time budget

The lateness of the timer was injected in virtual time (`actor_timing.rs`). The network is cut at 57 different moments between two probes, on a quiet screen, and the longest time until input closes counts.

| Lateness of every timer | Longest time until input closes | Within 850 ms |
|---|---|---|
| 0 ms | 750 ms | Yes |
| 1, 5, 10, 20, 40, 47, 49 ms | 750 ms + 2 × lateness, up to 848 ms | Yes |
| 50 ms | 850 ms | Exactly |
| 51 ms | 852 ms | **No** |
| 100 ms | 950 ms (longest one that was observed: 949 ms) | **No** |
| 250 ms and more | — | Input does not stay open on a working link either |

- The formula is `probe interval + slow-probe limit + 2 × lateness`, because two timers follow each other: 500 ms until the next probe, which starts late, and 250 ms until it counts as slow, which is noticed late. The values in the table are this **mathematical bound**. The search met it exactly in every row but the one of 100 ms, where the 57 moments of the cut do not contain the worst one. So **the budget holds up to 50 ms and has no reserve beyond it.**
- A user who taps during the cut makes it shorter, because a tap asks for a probe.
- A stop, a limit and a grace time are late by one lateness at most.
- One pause of the process delays the closure by its own length at most. Then nothing wrong is sent either, because the time is evaluated before each dispatch.
- The actor reports its lateness for every turn in `Turn::late_us`, without any contents.
- **These numbers follow from the design. They are no measurement of Windows**, whose timers and scheduler are unknown here `[VERIFY_ON_DEVICE]`. No time of an ADR was relaxed.

## 15. Resource bounds

Three numbers must not be mixed up: the **limit** that the code enforces, the **bound** that follows from the design, and the **highest value that a search has seen**. The last one proves nothing about the maximum.

### One poll

| What | Limit | Where it comes from |
|---|---|---|
| Turns in one poll | 8 (`MAX_TURNS`) | Checked at every place at which the actor could go on, and also between the deferrals of a command. Before the external review the deferrals were not counted, and a stream of news gave 1,003 turns in one poll (AD-2). |
| Calls of the backend begun or polled in one poll | 16 | 2 polls of the running call in each turn |
| Deferrals of one command | 4 (`MAX_LOOKS`) | [Section 9](#9-cancellation-and-proof-of-delivery). They count as turns. |

After 8 turns the actor wakes itself and returns. The state at that moment is complete: every event that was taken out has been processed, and every effect was performed or has its place. Input, limits and grace times are checked again at the start of the next turn, whenever that is.

### One turn

| What | Limit in the code | Derived bound | Highest seen | Where it comes from |
|---|---|---|---|---|
| Events in a batch | 92 (`MAX_BATCH_EVENTS`) | 86, and 85 before CR-52 | 86, forced in a test | 79 in the inbox, 1 command, 1 snapshot, 2 answers, the late start of a receiver, 1 stop, 1 `Tick`. 6 are in reserve. Checked at compile time. |
| Effects | 96 (`MAX_BATCH_EFFECTS`) | 37 | 13 | Sum of the bounds of each kind (`bounds.rs`). An adversarial search over full batches found 13 at most. Older versions found 21, because every choice of a target in one batch connected. Now only the last one does. |
| Effects for one event | 16 (`MAX_EFFECTS`) | — | 10 | Unchanged |
| Results | 65 | 65 | 65 | The queue, and one new command |
| Dispatches | 1 | 1 | 1 | Only the last moment dispatches |
| Transitions | 1 | 1 | 1 | |
| Waiting commands in the state | 64 (`MAX_QUEUED`), 64 KiB (`MAX_QUEUED_BYTES`) | The same | Both reached | P1B-3 S2, CR-13 |
| Events in the inbox | 79 (`MAX_WAITING`) | 79 | 79 | One place for each kind |
| Deadlines in one transition | No fixed limit | Each one removes itself or moves behind the time of the transition | 68 | A late turn with 64 waiting commands |

### Memory

Measured with a counting allocator outside the repository, in bytes. "Bound" is calculated.

| Kind | What | Value |
|---|---|---|
| Stack and fixed size | `State`, `Event`, `Effect`, `CommandEnvelope`, `Transition` | 2,048, 112, 112, 128, 2,080 |
| | Future of the actor with the ports of the benchmark | 6,016 |
| | Inbox without events, event channel | 304, 2,832 |
| Logical payload | Variable data at the same time: one command that runs or waits in the executor, the queue, the queue of the new state during a transition, the inbox, and the command that the turn has just taken | **Bound: 5 × 65,536 = 327,680** |
| Retained capacity | Spare capacity of a text or a list | None. It is given up when the inbox takes the command (CR-13). |
| Incremental peak of one poll | 64 KiB run, 64 KiB in the queue, 64 KiB in the inbox | 197,488 above the start of the poll |
| | The same, and the inbox is filled again by its senders | 263,152 |
| | 64 taps in the queue and 64 in the inbox, no texts | 39,376 |
| Total peak of the core | Everything at once: a running text, 64 texts in the queue, a full inbox, a full batch | 306,688 above one running command, 372,224 above an idle actor |
| | **Bound** | About 440 KB: the payload and about 110 KB for the fixed parts, two queues, results, events and effects. The overhead of the allocator is not included. |
| Caller | A command that was refused, and the input that is waiting to be sent | Belongs to the caller. The inbox never keeps a refused one. |
| Backend | The command that `execute` got, and its own buffers | One command. The mock keeps a trace that grows, which a real backend must not do. |

The first version of this page gave 262,433 bytes for three texts. That number contained a copy that the test rig made itself. **The variable data is the main part**, because a transition copies the queue. More numbers are in the [baseline](performance-baseline.md#actor).

## 16. Contracts

| Contract | State | Tests in `crates/orchestrator/tests/` | Limit |
|---|---|---|---|
| RT-03-10 | PASS | `actor_stop.rs`: `rt_03_10_case_11_…`, `rt_03_10_case_13_…` | The receiver counts too: without `Stopped` the session also ends at 2,000 ms |
| RT-04-03 | PASS | `actor_races.rs`: `rt_04_03_…`, `actor_defects.rs`: `rt_04_03_…` (2) | 13 events at every place of the actor's code at which something can arrive |
| RT-04-06 | **PARTIAL** | `actor_grace.rs`: `rt_04_06_…`, `grace.rs`: `rt_04_06_…` | Closing, discarding, dropping, recording and releasing are tested in this order. "Recover" needs S6. |
| RT-04-07 | PASS | `actor_grace.rs`: `rt_04_07_…` (3), `grace.rs`: `rt_04_07_…` | |
| RT-04-08 | PASS | `actor_stop.rs`: `case_01_…`, `case_03_…`, `case_08_…` | Requests are counted, not calls |
| RT-04-22 | PASS | `batch.rs`: `rt_04_22_…` (2), `actor_simultaneous.rs`: `rt_04_22_…` | All 1,957 ordered subsets of the six events of the ADR, with a judge of its own. Also all ordered subsets of all nine: lost authorization, changed capabilities and an unsafe stream too. |
| RT-04-23 | PASS | `actor_grace.rs`: `rt_04_23_…` (2), `grace.rs`: `rt_04_23_…` (2) | |

The mock and virtual time give this evidence. No device was involved.

## 17. Open points for the maintainer

The maintainer answered the first five points of an earlier list on 2026-12-27, see [section 1](#1-decisions-of-the-maintainer). Master Task 007.4 of 2026-12-28 answered points 1 to 4 and 6 of this one:

| # | Ruling |
|---|---|
| 1 | Accepted |
| 2 | 0 ms stays, and so does the deadline of 50 ms for a movement. Without a proof of its delivery the command is `Unknown`. Nothing is sent again. M4 measures how often it happens. |
| 3 | Input stays closed in this session. The name of the phone, a successful reconnect, a new choice of the target and an ordinary heartbeat are no proof of an unlock. KI-27 and KI-28 need a decision before P4, and until then no backend that can neither tell nor report a lock is offered for control. |
| 4 | Kept. An old picture that is presented again, the same metrics, the same geometry revision and a working connection are no proof of a new picture. |
| 6 | All eight are decided, see the [record of S4](phase-1b3-s4-design.md) |

The whole list:

| # | Question | Recommendation | Needed |
|---|---|---|---|
| 1 | [ADR-0015](adr/0015-grace-time-of-unlisted-causes.md), the wording of the ruling about grace times | Accept it | With this review |
| 2 | **An end that is lost in the queue while its press is down leaves 0 ms.** A slow drag, whose last movement expires after 50 ms and takes its end with it, then ends as `Unknown`, and only a new process opens input again before S6. | Keep it, because the ruling says so for a lost end of a drag. If M4 shows that this happens to real users, allow the grace time for an end that the state itself discards. | With this review, or after M4 |
| 3 | **After a locked phone was left, a target whose backend cannot tell the lock stays closed** until an unlock is reported or a new session starts | Keep it. The alternative is to trust the name of the phone, which a target need not have. | With this review |
| 4 | `StaleGeometry` also needs a new picture if the phone shows the right one already, because nobody can tell | Keep it. On a still screen the user has to move something. | With this review |
| 5 | A target without a name proves that it is not locked. Its link is lost, and the next connection of the same target cannot tell. The proof still counts. | Keep it for the same target. Whether it is still the same phone is the question of KI-07. | P3 |
| 6 | The [eight decisions](phase-1b3-s4-design.md#1-decisions-of-the-maintainer) for the heartbeat | In that document | Decided |
| 7 | [ADR-0014](adr/0014-first-reconnect-after-a-close.md) | Accept option B | Before S5 |
| 8 | A proof from the backend that a dropped command was never sent (KI-14) | An ADR of its own, with the first real backend | P4 |
| 9 | **A new session forgets a known lock.** The first check of the new connection decides, and a backend that cannot tell starts open. The phone itself refuses input while it is locked, but nobody has verified that for a real backend. | Keep it, and offer no backend that can neither tell nor report a lock (ADR-0003). `[VERIFY_ON_DEVICE]` | Before P4 |

## 18. What the review found

Seven AI contexts, each without the notes of the author, read the code or tried to break it. **This is no human review.** An eighth one read the fixes, and found six more defects, two of them serious. A ninth one read the fixes of those. It found no regression and no way to open input, but one older defect that keeps input closed (I-1). Every confirmed defect was reproduced by a test that failed before the fix. The sequences are in `actor_review.rs`.

| Finding | Severity | Before | Now |
|---|---|---|---|
| D-1, C-2 | P1 | A confirmation for target A next to the choice of B opened input to B. The reducer of P1B-2 had this too. Only test fixtures can confirm a target today. | The confirmation is ignored while the target changes, and a change removes it |
| C-1 | P1 | A lost authorization or a changed geometry during `connect` was lost | Processed after `Connected` |
| D-2, D-3, D-4, D-5 | P1 | The inbox could hide a sender without proof, a fault between two good reports, an impaired pipeline behind an unknown one, and a target that was chosen and taken back | New rules, see [section 4](#4-bounded-inbox) |
| B-P1 | P1 | After a connection attempt that ran out of time, the next one could wait for ever | An ended call without an answer makes room at once |
| E-1 | P1 | A stop after such an attempt left half a link open | `disconnect` is always called |
| A1 | P1 | A command that ended just before a stop in the same turn became `Unknown` | Second poll at the cutoff |
| A2 | P1 | `execute` could start although a lock was waiting, after several looks | The command is taken back |
| A3 | P1 | The rule of 1,000 ms of ADR-0004, point 7, was missing | Implemented |
| B, C-3, D-6, E-2, E-3 | P2 | A command after the last sender was gone; a start lost in the batch that ends the old session; commands of an old session that take room; a dead release that delays the next session; a release that begins too late | Fixed |
| F-1, F-4 | P1, P2 | The judge of the property tests added up lateness and accepted a late return and a failed cleanup | The judge is stricter now |
| H-F1 | **P0** | A fix of the first round put "authorized again" before the snapshot. A lock in the same batch then belonged to the old connection and was lost. If the backend does not know its lock at the next check, input opened on a locked phone. | The normal order, and the answer has to fit the state before the batch |
| H-F2 | **P0** | A confirmation next to a sender or a backend that connects in the same batch counted for the new phone | The same rule |
| H-F3 | P1 | A fault after the sender was added to a report from before it, where the reducer ignores it | Places before, between and after the senders |
| H-F4 | P2 | A `disconnect` for which no backend exists kept its place, so the actor would have spun. No way there is known. | The place is always cleared |
| H-F5 | P2 | A command for a session whose start was replaced had no result | Commands only for the running session |
| H-F6 | P3 | An old snapshot could count as a gap | Only a newer one can |
| I-1 | P2 | The user unlocks the phone while the state is being read. The answer still said "locked", and nothing asked again, so input stayed closed until the phone was locked and unlocked once more. The reducer of P1B-2 had this too. | An unlock makes a running check start again |
| I-2 | P3 | Commands of a session get no result if two sessions end before the actor took them | Documented, see [section 4](#4-bounded-inbox) |
| I-3 | P3 | This page said that a start waits for the old session | Corrected |
| A5 | P2 | The kind of an error of `execute` is discarded | Fixed with CR-16, see below. The rest is KI-24. |

Three defects were found by the author's own tests before the review: a dispatched command that survived a cleanup, a release on a lost link, and only one look before `execute`.

### The external review of Master Task 007.3.1

The maintainer named three findings. Each was judged on its own, with a test before any fix.

| Finding | Verdict | Before | Now |
|---|---|---|---|
| **CR-15**, D4 is not checked again between the dispatch and `execute` | **Confirmed defect**, P0 | With a pause between the two, 50 of 77 cases around the limit started something new with evidence of 250 ms or more | 0 of 77. The last look asks the state again, D4 included (`actor_authorization.rs`). |
| **CR-16**, the kind of an error of `execute` is ignored | **Confirmed defect**, P1 | In 32 of 32 cases the next command went out although the error forbade it | [Matrix](#errors-of-a-command) of 64 combinations (`actor_errors.rs`) |
| **CR-17**, what 4 looks mean | **Documentation defect**. The code did what the ruling asks for. | The text said "4 looks". There are five, and the fifth one takes the command back. | Text and 9 kinds of news in `actor_looks.rs` |

Two more defects were found while the three were examined:

| Finding | Severity | Before | Now |
|---|---|---|---|
| AD-1 | P1 | "Not authorized" of the old backend could reach the state after the user had chosen another one, and blocked the new one | It ends with the backend that said it |
| AD-2 | P1 | Deferrals were not counted as turns: 1,003 turns and 2,003 calls in one poll | 8 and 16 at most (`actor_poll.rs`) |

**Nine rounds of AI review followed. They are no human review.** Each round read the fixes of the round before.

| Round | Finding | Severity | Now |
|---|---|---|---|
| 1 | IR-1: a lock was forgotten when the user changed the backend of the same phone | P1 | Remembered, see round 3 |
| 1 | IR-2: a command that was never started left a doubt for ever, if the connection was replaced at that moment | P1 | A new connection waits for the word of the actor |
| 1 | IR-3: a slow drag loses its end with 0 ms | — | Not changed, open point 2 |
| 1 | IR-4: no release after `TransportLost` or `StaleSession` | P1 | One release is tried |
| 1 | IR-5: `RetryControl` was refused for ever while a check waited for a failed release | P1 | Accepted |
| 1 | IR-6: a lock without events had no way out | P1 | `RetryControl` asks again |
| 1 | IR-7: `StaleGeometry` closed a still screen until the picture moved | P2 | Its fix was wrong, see round 2. Open point 4. |
| 1 | IR-8: events of old sessions could hold back a deadline | P2 | The actor adds a `Tick` if a deadline is due |
| 1 | IR-9: "try again" counted for a failure that arrived in the same moment | P3 | It has to fit what the window showed |
| 2 | **The fix of IR-7 let `StaleGeometry` open with an old picture after a second turn** | **P0** | A new picture is always needed |
| 2 | The memory for locks forgot a phone after A, B, A | P1 | See round 3 |
| 2 | Whether an end was urgent depended on the order in which it was lost | P1 | Always urgent if its press is down |
| 3 | The proof of one phone without a name ended the lock of another one | P1 | No memory for single phones any more. One rule for the whole session, see [errors of a command](#errors-of-a-command). |
| 4 | An unlock that a backend saw before the lock or before the change of the target opened input | P1 | Every lock has a time |
| 4 | A health check that says "locked" was dropped if the user left in the same batch | P2 | The lock counts, and nothing else of the answer |
| 4 | A turn was forgotten if the link ended in the same read | P2 | Counts for the next connection |
| 4 | A connection that lost its authorization while it was made became ready. The actor never reports this order. | P3 | It stays `Unauthorized` |
| 5 | "Locked" was lost if the answer was late, was replaced by a newer check, came with another fault, or came in the same batch as the choice of another target | P1 | Every answer that shows a lock counts before the user's choice. An answer from before the unlock does not. |
| 5 | A lock and an older unlock in one read opened input | P1 | The later time of the two reports counts, and not their order |
| 5 | One test of round 4 could not fail, because each report used a new channel | — | One channel for each connection, as in a backend |
| 6 | The answer of an old check locked the phone for ever, although it was unlocked since | P1 | A check says when it began |
| 6 | The last news of the old backend were lost if another one was chosen in the same turn | P2 | Another backend connects only at the end of the batch |
| 7 | A release that says "locked" waited for an unlock that had been reported already, in the same turn or before | P1 | A release says when it began, and the next connection finds out |
| 7 | A lock with a time ahead of the clock could not be ended | P2 | Its fix was wrong, see round 8 |
| 8 | **The fix of round 7 let an old unlock open input if the clock of the backend is ahead by 600 ms or more** | P1 | An unlock from the future ends no lock |
| 8 | An unlock from the future ended a lock that an answer had shown | P2 | The same |
| 8 | A dead link whose last release says "locked" waited for an unlock | P2 | Nobody waits |
| 9 | After an unlock from the future, a late "locked" waited for ever, although the backend can tell | P2 | A new check finds out |
| 9 | Two tests had been lost in round 8, one of them for a lost authorization | P2 | Back, and stricter |

Round 9 found no P0 and no P1. Its two findings were fixed with the change that the reviewer had tried, and no tenth round read that last change. Tests of `fix_review.rs` failed before each of these fixes. The reviews also found gaps in the judges of the tests. All of them are closed: the judge now knows the kinds of errors, the commands that never started, the ends that were lost with their movement, and the time at which each call began.

**Random phones.** The reviewers of rounds 7 to 9 wrote two models, outside the repository, with phones that lock and unlock, several backends, late reports and changes of the target. With one clock, no case of the last runs opened input on a phone that was known to be locked: 640,000 and 500,000 cases on the final code. With a wrong clock, 4 of 200,000 cases did before the last change, all of them of the kind that nobody can notice, see [errors of a command](#errors-of-a-command).

One thing was tried and taken back: the first version of the judge said that a command that finishes during a poll must be heard in the same poll. That is wrong if it finishes after the last look. The rule now holds only for what finished between two polls.

## 19. What S4 has to do

Done, see the [record of S4](phase-1b3-s4-design.md). It also found two defects of S3: CR-18 (a lock or a lost link was dropped if the metrics failed too) and CR-27 (an end that was reported again and again repeated the release). Both are fixed there. The sizes and numbers of this page are those of S3.
