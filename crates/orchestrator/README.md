# mirrorbridge-orchestrator

The deterministic core of a session, of phases P1B-2 and P1B-3 (steps S1 and S2). It decides when input is open, which command is sent and when, what has to be released, which geometry is valid and what a session shows. It follows [baseline CB-3](../../docs/spec-amendments.md#contract-baseline-cb-3) and the design records of [P1B-2](../../docs/phase-1b2-design.md), [P1B-3 S1](../../docs/phase-1b3-s1-design.md) and [P1B-3 S2](../../docs/phase-1b3-s2-design.md). The API documentation is in the code: `cargo doc -p mirrorbridge-orchestrator --open`.

It is a library without an executor. Nothing here has been tested with an iPhone, a receiver or a real control backend.

## Interface

```rust
fn reduce(state: &State, event: Event, now_us: u64) -> Transition<State, Effect>;
fn next_deadline(state: &State) -> Option<u64>;
fn admit(state: &State, envelope: &CommandEnvelope, now_us: u64) -> Result<(), Refusal>;
```

`reduce` performs no I/O, reads no clock and creates no random value. The caller performs the effects in their order and reports each result as an event. It sends `Event::Tick` at `next_deadline()`. After every transition it reads `State::results()`, where each result names its command by session and `input_id`, and with `Effect::Dispatch` the command in `State::outgoing()`.

| Module | Responsibility |
|---|---|
| `event`, `effect` | Inputs and outputs, each with its session, epoch and request |
| `state` | The complete state as one value. It has no setter. |
| `reducer` | Identity, time, order of the consequences, connections, teardown |
| `session` | The table of ADR-0006 |
| `liveness` | Evidence, schedule of probes, limits of the pipeline, eligibility and reopening of ADR-0002 |
| `gate` | The set of closing causes and the displayed gate |
| `cleanup` | Release requests and attempts |
| `geometry` | Barrier, snapshot, validity of the transform |
| `control` | The connection, and what one read of the event channel newly shows |
| `admission` | The check directly before a command is sent |
| `queue`, `coalesce`, `pace` | The waiting commands, which of them become one, and the rate |
| `reducer/dispatch` | Submission, the consequences of a command that is not sent, and the decision to send one |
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
4. A doubt excludes `Ready`, and nothing in this phase ends a doubt.
5. Mirror-only has no `ReleasePending`, `DeviceLocked`, `AuthorizationRequired` or `ValidationActive`.
6. Epochs and time never go back. `next_deadline()` is always in the future.
7. The revision of a `SessionSnapshot` increases by one with each visible change and with nothing else.
8. A transition returns at most 16 effects and at most two releases.

## Who opens the gate

Nobody. Each part decides about its own causes, and the gate follows from the set.

| Closing cause | Owner | Set by | Removed by |
|---|---|---|---|
| `ReleasePending` | `cleanup` | The gate closes, or a connection opens | Success of the newest attempt in the newest epoch |
| `DeviceLocked` | `control` | Lock event, health check, error | A health check that passes after the unlock |
| `AuthorizationRequired` | `control` | Lost authorization | The user authorizes again |
| `StreamStale` | `liveness` | Eligibility `Closed`, or a new stream epoch | All reopening conditions of ADR-0002, point 7 |
| `GeometryPending` | `geometry` | Every change of picture, window, phone or connection | A committed snapshot. In `Absolute` mode it must be `Valid`. |
| `ControlUnavailable` | `control` | Any state other than `Ready` | Cleanup and state reading succeed, and there is no doubt |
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

`ReleasePending` is set in every state except `Clean`. A result counts only with the right session, control epoch, cleanup ID and attempt. A failure asks for one reconnect, if its kind allows one, and uses no attempt of the retry budget.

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
| `Running` | Stream lost | `Running`, `Reconnecting` | None. The state asks for one attempt. |
| `Running` | Control lost | `Running`, `Degraded` | None. The state asks for one attempt. The stream is untouched. |
| `Running` | First `UserStop` | `Stopping` | Drop the command, release if input was open, stop the receiver |
| `Stopping` | `Start`, another `UserStop` | `Stopping` | None |
| `Stopping` | Release returned, or 1,000 ms passed | `Stopping` | Disconnect |
| `Stopping` | Everything ended, or 2,000 ms passed | `Stopped` | `CTL-002`, if a release was never confirmed |

The `SessionState` is computed and not stored. Its table is in [ADR-0006](../../docs/adr/0006-session-derivation.md#decision).

## Memory

| Item | Limit |
|---|---|
| `State` | 1,920 bytes on x86-64 Linux |
| Heap in the state | The pressed buttons, fingers and keys, and the waiting commands with their results |
| Waiting commands | 64, with 64 KiB of text and contacts, and 32 pressed keys. Spare capacity of a submitted command is given up. |
| Results of one transition | 65 |
| `Event`, `Effect` | 112 bytes each. Large events are boxed. |
| Probes | 1 requested, and the 4 newest unanswered ones |
| Running commands, doubts, cleanup requests, reconnects for each side | 1 each |
| Heap allocations in one transition | None without effects, gestures and commands. See the [baseline](../../docs/performance-baseline.md#memory). |

The CPU times are in the [performance baseline](../../docs/performance-baseline.md).

## Not in this phase

- Actor, merging of backend events, health checks, delays and budgets of reconnects, grace times, and every way out of a doubt: later steps of P1B-3.
- The ways to confirm a target or a W4 record: P3 and P4B. Until then a product build cannot open the gate at all, because `TargetUnconfirmed` always stays.
- A doubt does not survive the end of the process. [ADR-0008](../../docs/adr/0008-unknown-operation-persistence.md) is only a proposal.

An `Absolute` backend whose first state reading has no metrics stays not `Ready`, until the health checks of P1B-3 read them again.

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
| `benches/reducer.rs` | CPU time |

The [test matrix](../../docs/testing-matrix.md) maps the regression contracts to these tests, and the [test mapping](../../docs/phase-1b2-test-mapping.md) the additional ones.
