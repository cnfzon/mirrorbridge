# Phase 1B-3, step S3: the actor and the executor

Record of what step S3 implements, authorized by Master Task 007.3 on 2026-12-27. It replaces the plan that stood here before. Everything on this page was tested in virtual time with the mock only. **No result says anything about Windows, a receiver or an iPhone.** All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

S3 adds the part that performs effects: batches of events, time limits and grace times, one owner of the state and the backend, a bounded inbox, and a stop with a limit. Not part of it: the heartbeat (S4), starting reconnects (S5), and every way out of a doubt (S6).

## 1. Decisions of the maintainer

| Topic | Ruling in Master Task 007.3 | Where |
|---|---|---|
| Several ready events | Option A, `reduce_batch()`, is accepted | [Section 6](#6-simultaneous-ready-events) |
| RT-04-06 | Stays `PARTIAL`, because "recover" needs S6. No recovery is simulated. | [Section 16](#16-contracts) |
| KI-14 | `NotSent` only if `execute` was never called, or if the backend says so. The contract of `ControlBackend` does not change. | [Section 9](#9-cancellation-and-proof-of-delivery) |
| ADR-0008, -0012, -0013, -0014 | Stay proposed, nothing of them is implemented | — |
| KI-23 | The 50 ms of a movement and D4 stay | [M4](hardware-validation.md#m4-input-measurements) |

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
| Evaluation time | One reading of the clock after the cutoff. All events of the batch are processed at this time. So no event is from the future. |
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
| Between the last look and `execute` | One read of the clock and the call itself lie between them, and nobody can close this gap from outside. The command starts, and the next turn, still in the same poll, drops or limits it. |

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
- ADR-0003 names only `Up`. A lost movement or modifier changes the meaning of the commands behind it, so it counts too. This is stricter.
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
| 1 | End of the running command | Its real result must be heard before a disconnect or the end of a stop |
| 2 | `UserStop` | Highest priority of the causes |
| 3 | `Connected` | The events of its channel belong to it |
| 4 | Snapshot of the backend | Disconnect, authorization, lock, capabilities, geometry |
| 5 to 11 | Lost input, records and versions, window, other decisions of the user, stream, reconnect, other answers of the backend | Everything that can close input |
| 12, 13 | Presented geometry, confirmed target | What can open input comes last |
| 14, 15 | `Tick`, command | Only the last moment of the batch may dispatch |

- **An answer of the user means what the window showed.** A confirmed target and "authorized again" count only if they also fit the state before the batch. So a confirmation never counts for a phone that connects in the same batch, and "authorized again" never for a loss that nobody has seen.
- **Every** cause of the batch enters the set of closing causes. The priority only decides which one is shown.
- At most one dispatch, one cleanup request for each obligation, and none after a disconnect.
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

| Cause | Time left |
|---|---|
| `UserStop`, disconnect, lost authorization, lock | 0 |
| Change of capabilities or geometry, unsafe stream | At most 500 ms |
| **Lost input, lost events of the backend, change of the target, exhausted counter** | At most 500 ms. `[ASSUMPTION]` ADR-0004 does not list them, see [section 17](#17-open-points-for-the-maintainer). |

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

**The last look.** Between the decision and `execute`, the actor looks for news again. If there is some, it takes another turn first. After 4 such looks with news each time, the command is taken back as `NotSent`. So a lock behind a stream of harmless events is never overtaken, and a stream of events cannot hold a command back for ever.

## 10. Calls of the backend

There is one place for each kind of call, and no queue. The table is also in `executor.rs`.

| Turn | Call | Owner and identity | Limit | Given up for | Reports |
|---|---|---|---|---|---|
| 1 | `release_all` | Session, control epoch, cleanup ID, attempt | 1,000 ms | A disconnect that waits, or a lost link | `CleanupFinished` |
| 2 | `disconnect` | Session, control epoch | 800 ms | Nothing. After its limit, the backend itself is dropped, so that nothing of it can go on. | `Disconnected` |
| 3 | `connect` | Session, control epoch, target | 5,000 ms | A disconnect, another connection, a stop | `Connected` or `ConnectFailed` |
| 4 | `execute` | Session, control epoch, sequence | Of the command | Only `DropCommand` | `CommandFinished` |
| 5, 6 | `health_check`, `device_metrics` | Session, control epoch, request ID | 1,500 ms | Everything above | A reading or an error |

- `release_all` and `execute` can never overlap, because only one call exists. A release waits until the command ended or was dropped.
- A connection attempt that is given up may leave half a link. The actor then calls `disconnect` once by itself, also at a stop. Nobody hears of that call.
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
| 100 ms | 949 ms | **No** |
| 250 ms and more | — | Input does not stay open on a working link either |

- The formula is `probe interval + slow-probe limit + 2 × lateness`, because two timers follow each other. So **the budget holds up to 50 ms and has no reserve beyond it.**
- A user who taps during the cut makes it shorter, because a tap asks for a probe.
- A stop, a limit and a grace time are late by one lateness at most.
- One pause of the process delays the closure by its own length at most. Then nothing wrong is sent either, because the time is evaluated before each dispatch.
- The actor reports its lateness for every turn in `Turn::late_us`, without any contents.
- **These numbers follow from the design. They are no measurement of Windows**, whose timers and scheduler are unknown here `[VERIFY_ON_DEVICE]`. No time of an ADR was relaxed.

## 15. Resource bounds

### One turn

| What | Limit | Where it comes from |
|---|---|---|
| Events in a batch | 92 (`MAX_BATCH_EVENTS`) | 79 in the inbox, and at most 12 from the actor: one command, one snapshot, the answers of the calls, one stop. Checked at compile time. |
| Effects | 96 (`MAX_BATCH_EFFECTS`) | **The old limit of 16 does not hold for a batch.** Counted by hand for each kind of effect: 87 for the events and the deadlines of one batch. An adversarial search (`bounds.rs`) found 21 at most. |
| Effects for one event | 16 | Unchanged |
| Results | 65 | The queue, and one new command |
| Dispatches | 1 | Only the last moment dispatches |
| Transitions | 1 | |
| Polls of the running call | 2 | Before and after collecting |
| New calls of the backend | 1 | |
| Deadlines in one transition | 68 in the longest case that was found | A late turn with 64 waiting commands. Each deadline removes itself. |

One poll of the actor has at most 8 turns, and up to 4 more if a command is about to start.

### Memory

| Part | Limit |
|---|---|
| `State`, and the state before it during a transition | 2 × (1,920 bytes, 64 commands of 160 bytes, 65 results of 80 bytes, 64 KiB of variable data) |
| Inbox, events | 79 × 112 bytes. The boxed ones are small and of fixed size. |
| Inbox, commands | 64, and 64 KiB of variable data. The limit is checked before anything is stored, and spare capacity is given up. |
| Channel of the backend | Fixed places (P1B-1) |
| Batch and effects | 92 events twice, and 96 effects: below 32 KB |
| Command that waits in the executor or runs | 1, with 64 KiB of text at most |
| Answers of calls, timer, places | A few events, 1 and 6 |
| The future of the actor | 5,728 bytes with the ports of the benchmark |
| Recording for a replay | None. `Ports::reducing` only shows the input. Whoever records it has to limit it. |

With one text of 64 KiB running, one in the queue and one in the inbox, the measured peak was 262,433 bytes above the running one. **The variable data is the main part**, because a transition copies the queue. The numbers are in the [baseline](performance-baseline.md#actor).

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

| # | Question | Recommendation | Needed |
|---|---|---|---|
| 1 | Which grace time do causes have that ADR-0004 does not list: lost input, lost events, another target, an exhausted counter? | Up to 500 ms, as implemented, because the link is still good and a cut gesture becomes `Unknown` | With this review |
| 2 | Limits of 5,000 ms for `connect` and 1,500 ms for a read | Keep them until P4 measures them | With this review |
| 3 | `InputLost` also for a lost movement and a lost modifier, which is stricter than ADR-0003, G3 | Accept it | With this review |
| 4 | `NotSent` after 4 looks with news each time | Accept it. The window can submit the command again. | With this review |
| 5 | The kind of an error of `execute` is not used (KI-24) | Decide it with the heartbeat, which also has to recognize a lost connection | S4 |
| 6 | [ADR-0014](adr/0014-first-reconnect-after-a-close.md) | Accept option B | Before S5 |
| 7 | A proof from the backend that a dropped command was never sent (KI-14) | An ADR of its own, with the first real backend | P4 |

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
| A5 | P2 | The kind of an error of `execute` is discarded | Open, KI-24 |

Three defects were found by the author's own tests before the review: a dispatched command that survived a cleanup, a release on a lost link, and only one look before `execute`.

## 19. What S4 has to do

- **A heartbeat reads while input is open.** A tap that waits must end the read (the executor does it), and the read begins again. This path exists, has a unit test for the places, and cannot be reached before S4. It needs a test with the actor then.
- Failures belong to the state, so that a replay shows them. The executor only reports `StateRead` with an error.
- A failed `execute` says something about the connection. S3 ignores its kind (KI-24).
- The heartbeat is one more effect and deadline. The table in [section 15](#15-resource-bounds) has to be counted again.
- Never start a reconnect from the actor. S5 sends `AttemptDue`.
