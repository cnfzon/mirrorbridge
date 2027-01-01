# mirrorbridge-orchestrator

The deterministic core of a session and the actor that runs it, of phases P1B-2 and P1B-3 (steps S1 to S6). The core decides when input is open, which command is sent and when, what has to be released, which geometry is valid and what a session shows. It follows [baseline CB-3](../../docs/spec-amendments.md#contract-baseline-cb-3) and the design records of [P1B-2](../../docs/phase-1b2-design.md), [P1B-3 S1](../../docs/phase-1b3-s1-design.md), [S2](../../docs/phase-1b3-s2-design.md), [S3](../../docs/phase-1b3-s3-design.md), [S4](../../docs/phase-1b3-s4-design.md), [S5](../../docs/phase-1b3-s5-design.md) and [S6](../../docs/phase-1b3-s6-design.md). The API documentation is in the code: `cargo doc -p mirrorbridge-orchestrator --open`.

It is a library without a runtime, a window or a real backend. Everything was tested in virtual time with the mock, and nothing with an iPhone, a receiver or a real control backend.

## Interface

```rust
fn reduce(state: &State, event: Event, now_us: u64) -> Transition<State, Effect>;
fn reduce_batch(state: &State, events: impl IntoIterator<Item = Event>, now_us: u64) -> Transition<State, Effect>;
fn next_deadline(state: &State) -> Option<u64>;
fn admit(state: &State, envelope: &CommandEnvelope, now_us: u64) -> Result<(), Refusal>;
```

`reduce` performs no I/O, reads no clock and creates no random value. The caller performs the effects in their order and reports each result as an event. It sends `Event::Tick` at `next_deadline()`, and `Event::ReceiverStarted` if a receiver started later than its effect. After every transition it reads `State::results()`, where each result names its command by session and `input_id`, and with `Effect::Dispatch` the command in `State::outgoing()`.

| Module | Responsibility |
|---|---|
| `event`, `effect` | Inputs and outputs, each with its session, epoch and request |
| `state` | The complete state as one value. It has no setter. |
| `reducer` | Identity, time, order of the consequences, connections, teardown |
| `session` | The table of ADR-0006 |
| `liveness` | Evidence, schedule of probes, limits of the pipeline, eligibility and reopening of ADR-0002 |
| `gate` | The set of closing causes and the displayed gate |
| `cleanup` | Release requests and attempts |
| `recovery`, `reducer/recovery` | What is left of the past on a phone: the doubt, the release that is owed, the question to the user, and the three ways out (S6) |
| `repeat`, `reducer/repeat` | A release that failed and is repeated on its own connection, at most twice, after an unlock (ADR-0031) or a reported end (ADR-0033) |
| `retry` | Budget and schedule of the reconnects of one side (S5) |
| `geometry` | Barrier, snapshot, validity of the transform |
| `control` | The connection, and what one read of the event channel newly shows |
| `heartbeat` | When the next check of the connection is due, since when it waits, and the failures in a row |
| `admission` | The check directly before a command is sent |
| `queue`, `coalesce`, `pace` | The waiting commands, which of them become one, and the rate |
| `reducer/dispatch` | Submission, the consequences of a command that is not sent, and the decision to send one |
| `actor` | One owner of the state and the backend: collects, reduces, performs |
| `inbox` | The bounded way in, for the window, the receiver and the scheduler |
| `executor` | The places of the calls that wait for the backend, and their order |
| `evidence` | Confirmed target, same device, W4 records. Only tests can create them. |

## One transition

| Question | Rule |
|---|---|
| Event with a wrong session, epoch or request | Changes the counter `stale` and nothing else, not even the time. Only a new command of the last session also gets its result, once. |
| Event that fits but has no meaning now, such as a repetition | Counted as `ignored`. The time advances. |
| Deadlines that have passed | Processed first, each at its own time. A caller that is late gets the same result as a punctual one. |
| Deadline and event at the same moment | The deadline comes first. The event is compared with the state after it. |
| Time that goes back | Replaced by the time of the last event |
| Order inside one step | Event, stream, geometry, closing causes, cleanup, control, teardown |
| Dispatch | At most one command, only after the event, and only if the gate is still open |
| Request to a stream that ended later in the same transition | Removed: a probe and the rebuild of a part. A release, a stop and a disconnect are never removed. |
| Several news in one `EventSnapshot` | End of an operation, lock, lost authorization, disconnect, unlock, capabilities, geometry |
| Order of the effects | Drop a command, release, disconnect, stop and start the receiver, rebuild a part, request a probe, connect, reads, presentation, reports |
| A counter ends | Never wraps. Control becomes `Failed`, input stays closed for the life of the process, and no session can start. Mirroring goes on until it needs a new number. |

## Invariants

The test support checks all of them after every transition of every test and every random case.

1. The gate is open only if no closing cause is set and the lifecycle is `Running`. Then control is `Ready`, the stream eligibility is not `Closed`, a snapshot is committed and the session is `Active`.
2. A running session with control is `Active` exactly when its gate is open. A mirror-only session never opens it.
3. `ControlUnavailable` is set exactly when control is not `Ready`, and `AuthorizationRequired` exactly when it is `Unauthorized`. `StreamStale` is set whenever the stream is not `Live`.
4. A doubt excludes `Ready`, and only the [three paths](../../docs/phase-1b3-s6-design.md) of ADR-0004 end a doubt.
5. Mirror-only has no `ReleasePending`, `DeviceLocked`, `AuthorizationRequired` or `ValidationActive`.
6. Epochs and time never go back. `next_deadline()` is always in the future.
7. The revision of a `SessionSnapshot` increases by one with each visible change and with nothing else.
8. A transition with one event returns at most 16 effects and at most two releases. A batch returns at most 96 effects.

## Who opens the gate

Nobody. Each part decides about its own causes, and the gate follows from the set.

| Closing cause | Owner | Set by | Removed by |
|---|---|---|---|
| `ReleasePending` | `cleanup` | The gate closes, or a connection opens | Success of the newest attempt in the newest epoch |
| `DeviceLocked` | `control` | Lock event, health check, error, also a late one | Evidence that is newer than the lock, see [ADR-0018](../../docs/adr/0018-evidence-of-an-unlock.md) |
| `AuthorizationRequired` | `control` | Lost authorization | The user authorizes again |
| `StreamStale` | `liveness` | Eligibility `Closed`, or a new stream epoch | All reopening conditions of ADR-0002, point 7 |
| `GeometryPending` | `geometry` | Every change of picture, window, phone or connection | A committed snapshot. In `Absolute` mode it must be `Valid`. |
| `ControlUnavailable` | `control` | Any state other than `Ready`, for example after three failed checks | Cleanup and state reading succeed, and there is no doubt |
| `TargetUnconfirmed` | `control` | New session, other target, sender without proof | Confirmation for the current session and epochs |
| `ValidationActive` | P4B | Nothing in this phase | — |

## Cleanup

```mermaid
stateDiagram-v2
    [*] --> Clean
    Clean --> Pending: gate closes, connection usable / Release
    Clean --> WaitsForEpoch: gate closes with the connection
    Pending --> Pending: old command ended / attempt + 1, Release after the running call
    Pending --> Clean: newest attempt succeeds
    Pending --> WaitsForEpoch: newest attempt fails, or connection lost
    WaitsForEpoch --> Pending: new epoch connected / new ID, Release
    Clean --> Pending: new epoch connected / Release
```

`ReleasePending` is set in every state except `Clean`. A result counts only with the right session, control epoch, cleanup ID and attempt. A failure asks for one reconnect, if its kind allows one.

## Geometry barrier

```mermaid
sequenceDiagram
    participant W as Window or phone
    participant R as Reducer
    participant U as UI
    participant B as Backend
    W->>R: change (resize, DPI, turn, connection)
    R->>R: GeometryPending, new geometry epoch, old snapshot gone
    R->>B: Release, if input was open
    Note over R: 50 ms without another change
    Note over R: frame that may be used, stream eligible
    opt mode with absolute coordinates
        R->>B: ReadGeometry (first)
        B-->>R: metrics, orientation
    end
    R->>U: PresentGeometry (layout, frame, all epochs)
    U-->>R: GeometryPresented (same epochs, same or newer frame)
    opt mode with absolute coordinates
        R->>B: ReadGeometry (second)
        B-->>R: must equal the first
    end
    R->>R: commit the snapshot, remove GeometryPending only
```

Any further change starts at the top with a new epoch. An acknowledgement is no evidence that the stream lives. [D3](../../docs/phase-1b2-design.md#d3-presenting-the-current-frame-again) lists which changes need a new frame. A picture with an older geometry revision that appears after the commit also ends the snapshot. Only a picture with the current revision completes the barrier.

## Lifecycle

| From | Event | To | Effects |
|---|---|---|---|
| `Stopped` | `Start` with a new ID | `Running` | Start the receiver |
| `Running` | First picture, control wanted | `Running`, control `Pairing` | Connect |
| `Running` | Stream lost | `Running`, `Reconnecting` | One `StartReceiver` at its time, see [retries](#retries) |
| `Running` | Control lost | `Running`, `Degraded` | `Disconnect` if the link is still open, and one `Connect` at its time. The stream is untouched. |
| `Running` | First `UserStop` | `Stopping` | Drop the command, release if input was open, stop the receiver |
| `Stopping` | `Start`, another `UserStop` | `Stopping` | None |
| `Stopping` | Release returned, or 1,000 ms passed | `Stopping` | Disconnect |
| `Stopping` | Everything ended, or 2,000 ms passed | `Stopped` | `CTL-002`, if a release was never confirmed |

The `SessionState` is computed and not stored. Its table is in [ADR-0006](../../docs/adr/0006-session-derivation.md#decision).

## Retries

`retry.rs` holds one budget and one schedule for each side. The [record of step S5](../../docs/phase-1b3-s5-design.md) has the reasons, the formula of the random delay and the order of events in one batch.

| Topic | Rule |
|---|---|
| Delays | 500, 1,000, 2,000, 4,000 and 8,000 ms, times 0.8 to 1.2. The factor follows from the seed in `Event::Start`, the side and the number of the start. After a reported close, the first reconnect of the stream has no delay. |
| Attempts | Five for the stream. Two cycles of five for control, with 30 s between them. Then only the user goes on. |
| Window | At most five automatic starts in any 60 s for each side. The call of `connect` or the start of the receiver counts, and not the moment at which the state asked for it. If it was later, the actor reports the time. |
| Charge | Once for each attempt, with its first result |
| Full again | After 30 s between two proofs of health, never by time alone |
| Locked phone | A refusal costs no attempt. The next call is 30 s after the last one. After 5 minutes or 11 refusals, only the user goes on. |
| Hint of the backend | No start before `retry_after_ms`. Above 5 minutes, only the user goes on. |
| First picture | 5,000 ms. Then the stream waits in `Discovering` for the iPhone. |
| The user | `RetryControl` starts at once with a full budget, unless an attempt still runs |
| What a reconnect never does | End a doubt, an owed release or a lock, or send a command again |

`State::retry_status()` shows both schedules. Nothing outside the reducer can change them.

## The actor

`Actor::run()` is a plain future. The shell polls it and gives it three things: a `Clock`, a `Timer` and `Ports`. The reasons and all details are in the [record of step S3](../../docs/phase-1b3-s3-design.md).

| Topic | Rule |
|---|---|
| Ownership | The actor owns the `State`, the backend, the running call and the command on its way out. Nobody else can call the backend. |
| Batch | Everything that is ready goes into one `reduce_batch()`. The end of the running command comes first, then everything that closes input, then what can open it. At most one command is sent, after all of it. |
| Inbox | A fixed number of places for each kind of event, 82 in all, and 64 commands with 64 KiB of contents. It has one mutex, so it is not lock-free. |
| Lost events | An event that is replaced never hides a change that closes input. A refused end of a press becomes `InputLost`, which closes input and releases everything. A refused command has its result at once. |
| Calls of the backend | One at a time: release, disconnect, connect, command, reads. Each has a limit. After a connect timeout, or if the event channel closes without a report, the state closes what may be left of the link. An object whose `disconnect()` failed is never used again. |
| Cancellation | Dropping a call ends only the waiting. `NotSent` needs a proof: `execute` was never called, or the backend says so. Everything else is `Unknown`, and is never sent again. |
| Cleanup | One request for each obligation. It waits until the command ended or was dropped. |
| Grace time | 0 for a stop, a lost link, a lost authorization, a lock, and everything that can hide something worse. At most 500 ms for a change of the abilities, of the geometry or of the stream, and for lost input while nothing can be pressed. A later cause can only shorten it. |
| Last look | Directly before `execute`, the state checks the command again with the time of this moment, also the evidence of D4. News before that wait for the next turn, four times at most. Then the command is `NotSent`. |
| Errors of a command | The delivery decides about the command, and the kind about the connection, in one transition. No error ends a doubt. See the [matrix](../../docs/phase-1b3-s3-design.md#errors-of-a-command). |
| Heartbeat | One check each second, 1,500 ms for its two parts. A command interrupts it, but not for ever: after 1,000 ms it goes before new commands, unless a gesture is held. See [ADR-0016](../../docs/adr/0016-heartbeat-schedule.md). |
| One poll | 8 turns at most, with 16 calls that are begun or polled |
| `UserStop` | Ends after 2,000 ms at the latest, also if the backend never answers. **Not if the backend blocks the thread.** |
| Effects of an old epoch | Not performed, unless they release or stop something |
| Time | Input closes within 850 ms if no timer is late by more than 50 ms. Whether Windows can do that is `UNVERIFIED`. |

**What the shell has to do:**

- Poll `run()` again whenever its waker is called, and wake it at the time of the `Timer`.
- Never call the inbox while it holds a lock of its own.
- Read every result, and show a command that was not sent.
- Watch the thread of the actor, because a backend that blocks it stops everything.

## Memory

| Item | Limit |
|---|---|
| `State` | 3,136 bytes on x86-64 Linux |
| Heap in the state | The pressed buttons, fingers and keys, and the waiting commands with their results |
| Waiting commands | 64, with 64 KiB of text and contacts, and 32 pressed keys. Spare capacity of a submitted command is given up. |
| Results of one transition | 65 |
| One batch | 92 events and 96 effects |
| Inbox | 82 events, and 64 commands with 64 KiB of text and contacts |
| `Event`, `Effect` | 144 and 128 bytes. Large events are boxed. |
| Probes | 1 requested, and the 4 newest unanswered ones |
| Running commands, doubts, releases that are owed, questions to the user, cleanup requests, reconnects for each side | 1 each |
| Heap allocations in one transition | None without effects, gestures and commands. See the [baseline](../../docs/performance-baseline.md#memory). |

The CPU times are in the [performance baseline](../../docs/performance-baseline.md).

## Not in this phase

- The dialog that asks the user about a doubt or a release (P5). The state says what has to be asked and what an answer needs.
- The ways to confirm a target or a W4 record: P3 and P4B. Until then a product build cannot open the gate at all, because `TargetUnconfirmed` always stays.
- A doubt and a release that is owed do not survive the end of the process. [ADR-0008](../../docs/adr/0008-unknown-operation-persistence.md) is only a proposal.

An `Absolute` backend whose first state reading has no metrics stays not `Ready` until a heartbeat reads them.

## Tests

| File | Contents |
|---|---|
| `tests/session.rs` | Derivation, all 57,344 inputs, order of closing causes |
| `tests/stream.rs` | Eligibility table and reopening |
| `tests/events.rs` | Identity, event snapshots, mirror-only |
| `tests/cleanup.rs` | Release requests, attempts, kinds of failures |
| `tests/geometry.rs` | Validity, barrier, admission |
| `tests/lifecycle.rs` | Recovery, authorization, stop, doubt across sessions |
| `tests/late_evidence.rs` | Pictures with an older geometry, late answers to probes (CR-10, CR-11) |
| `tests/stream_model.rs` | The ten contracts of P1B-3 S1, with the model in `support/stream_model.rs` |
| `tests/probes.rs` | Schedule, limits and faults of the probes, one microsecond around each limit |
| `tests/probe_properties.rs` | Random sequences for the probes, and a long replay |
| `tests/dispatch.rs` | The ten contracts of P1B-3 S2, and the consequences of commands that are not sent |
| `tests/queue.rs` | Limits, merging, deadlines and rate, one microsecond around each limit |
| `tests/queue_review.rs` | The findings of the review of S2 |
| `tests/external_review.rs` | CR-12 to CR-14: identity of results, memory of the queue, requests to a stream that is gone |
| `tests/review_properties.rs` | The same three rules with random sequences over several sessions |
| `tests/simulated_round_trips.rs` | KI-23 in virtual time. A simulation and no measurement. |
| `tests/simultaneous.rs` | A probe that is due in the moment of a stop |
| `tests/queue_properties.rs` | Random sequences for the queue, long runs, a fast mouse. The judge is in `support/desk.rs`. |
| `tests/redaction.rs` | `Debug` output of everything that can hold a command |
| `tests/mock_backend.rs` | The reducer drives the mock backend |
| `tests/scenarios.rs` | Combined failures, end of counters, recorded trace |
| `tests/properties.rs` | Random sequences, 100,000 cases for each property |
| `tests/batch.rs`, `tests/grace.rs`, `tests/bounds.rs` | Batches, limits and grace times without the actor, and the largest batches |
| `tests/actor.rs`, `tests/actor_*.rs` | The actor. The [list](../../docs/testing.md#tests-of-p1b-3-step-s3) says what each file does. The rig is `support/rig.rs`, the judge `support/world.rs`. |
| `tests/heartbeat.rs` | The heartbeat without the actor (S4). With it: `actor_heartbeat.rs`, `actor_metrics.rs`, `actor_lost_events.rs`, `actor_health.rs`. |
| `tests/actor_metrics_errors.rs` | Every error of the metrics call, from every place that asks (ADR-0019) |
| `tests/actor_gestures.rs` | What goes before an overdue check while something is held, up to ten minutes (ADR-0020) |
| `tests/actor_deadline.rs` | Answers from around and after the limit, late metrics, turns during the barrier (ADR-0021) |
| `tests/safety_properties.rs` | S1 to S4, the rules of these three records with random sequences |
| `tests/heartbeat_properties.rs` | P1 to P16. The judge is `support/pulse.rs`. |
| `tests/retry.rs`, `tests/retry_locks.rs` | The contracts of S5, ADR-0014 and ADR-0024 to ADR-0027 |
| `tests/actor_retry.rs` | The same with the actor and the mock |
| `tests/three_failures.rs`, `tests/actor_three_failures.rs` | P1B2-P08-02: a lost heartbeat, a failed release and a disconnect at once |
| `tests/retry_review.rs`, `tests/retry_second_review.rs`, `tests/ki_36.rs` | What the reviews of S5 found, and KI-36 |
| `tests/actor_starts.rs`, `tests/retry_calls.rs` | The limits of the reconnects, from the calls that the backend saw (CR-52, CR-54) |
| `tests/actor_start_properties.rs` | The same with random runs of the actor, and two judges that read only the calls |
| `tests/retry_properties.rs` | P1 to P20 and long replays. The judge is `support/judge.rs`, the random world `support/line.rs`. |
| `tests/recovery.rs`, `tests/actor_recovery.rs` | The contracts of S6, and the entries of ADR-0012, ADR-0013 and ADR-0028, without and with the actor |
| `tests/ki_18_ki_38.rs` | KI-18 and KI-38. All six tests failed before S6. |
| `tests/release_owner.rs`, `tests/old_link.rs` | Who owes a release after every way to close input (CR-57), and links that end without being closed (ADR-0030) |
| `tests/lock_wait.rs`, `tests/release_retries.rs`, `tests/path_a_checks.rs` | A release that waits for the unlock (ADR-0031), one that is repeated after a reported end (ADR-0033), and the check after it (ADR-0032) |
| `tests/stale_picture.rs`, `tests/mode_changes.rs` | No picture from before the report of a turn opens input (ADR-0035), with the actor and a phone whose true direction the test knows, and around a time with only relative input |
| `tests/turn_evidence.rs`, `tests/turn_properties.rs`, `tests/turn_once_properties.rs` | The same for every order of report, reading and picture, and against two models of the phone |
| `tests/corrections_together.rs` | The corrections of Master Task 007.6.3 against each other |
| `tests/contract_gaps.rs`, `tests/open_findings.rs` | Parts of contracts that the audit missed, and one test for each finding. Open ones are `#[ignore]`d and fail. |
| `tests/recovery_properties.rs`, `tests/actor_recovery_properties.rs` | Random runs for S6. The judge is `support/past.rs`. The books of `support/ledger.rs` watch every test of the crate. |
| `benches/reducer.rs`, `benches/actor.rs`, `benches/retry.rs`, `benches/recovery.rs` | CPU time |

The [test matrix](../../docs/testing-matrix.md) maps the regression contracts to these tests, and the [test mapping](../../docs/phase-1b2-test-mapping.md) the additional ones.
