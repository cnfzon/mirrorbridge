# ADR-0004: Amendments to the control contract

- Status: Accepted
- Accepted: 2026-12-26, under the maintainer's authorization in Master Task 003, after its conditions were met
- Date: 2026-12-26
- Resolves: SR-09, SR-14, SR-18
- Clarified by: [ADR-0009](0009-event-sender-guarantee.md), on "A sender never waits" in point 7
- Classification: Software defect in the contract

## Original requirement

The `ControlBackend` trait is defined in 2.6. One actor owns the backend and runs commands in order. Heartbeats must not be mistaken for failures during a long gesture. Typed text and clipboard contents are never logged (4.4). Side effects are dispatched at most once (frozen, 2.4).

## Evidence of the conflict

- `execute`, `health_check` and `release_all` all borrow `&mut self`. During a 5 s gesture none of the others can run, yet the control session is lost after three failed checks at 1 s intervals.
- Section 3.6 requires immediate reaction to an explicit disconnect event. The trait has no way to deliver an event.
- `#[derive(Debug)]` on `ControlCommand`, `CommandEnvelope` and `CommandAck` prints text, keys and clipboard contents. `ConnectContext` prints `device_ref`, which can be a device identifier.
- `Scroll` has no position. WDA maps scrolling to a gesture, which needs one.
- `Touch` holds a `gesture_id`, and so does its envelope. They can disagree.

## Decision

### 1. Busy rule

While `execute` runs, the orchestrator pauses the heartbeat count. The command's own timeout takes its place. Events still arrive, because the actor owns their receiver separately (point 6).

`[ASSUMPTION]` The command timeout is the gesture's duration plus 1,500 ms.

A backend that returns no receiver cannot report a lock or a disconnect while it is busy. It may therefore not receive commands with a duration: `Swipe`, `LongPress` and `MultiTouch` are rejected with `UnsupportedOperation`. Its short commands are bounded by their timeout.

### 2. Timeout and cancellation

**Dropping an async future does not guarantee that the remote operation is cancelled.** It only stops waiting. A WDA request that was sent may still run on the iPhone, and a queued BLE report may still be transmitted.

| Situation when `execute` ends early | Delivery |
|---|---|
| The backend can prove that nothing was handed to the operating system or transport | `NotSent` |
| Anything else, including a dropped future | `Unknown` |

An `Unknown` command is never sent again, on this connection or any later one, by any component. Only new input from the user creates a new command. Backends must tolerate a dropped future without panic, and must not start new I/O for it afterwards.

### 3. The actor while `execute` runs

The actor never only awaits `execute`. It waits for whichever comes first: the end of `execute`, a backend event, a stop or invalidation from the reducer, or the timeout. Only the actor calls the backend. It has at most one call with side effects in progress.

Each time it wakes up, it collects **everything** that is ready and applies it in this order:

1. **Completion.** If `execute` has finished, its real result is recorded first, even if a timeout or an event is ready at the same moment. A finished command is never changed to `Unknown`.
2. **Causes**, in this priority: `UserStop`, `Disconnected`, `AuthorizationLost`, `DeviceLocked`, command timeout, capability change, geometry change, stream unsafe.

All causes that are ready are added to the closing causes, not only the first one. The priority decides the reported reason. The shortest grace time of all present causes applies:

| Cause | Grace time for the running command `[ASSUMPTION]` |
|---|---|
| `UserStop`, disconnected, authorization lost, device locked, command timeout | 0 ms |
| Capability change, geometry change, stream unsafe | Until the command ends, at most 500 ms |

A later cause can shorten a running grace time and never extends it. The order in which the operating system wakes the tasks has no effect on the result.

### 4. Order of timeout, cancellation and cleanup

1. The gate closes. The queue is emptied, and the discarded commands are recorded as `NotSent`.
2. The actor waits for the grace time, then drops the future.
3. The command is recorded: its real result if it finished, `NotSent` if the backend proved it, otherwise `Unknown`.
4. The actor calls `release_all()` for the one pending cleanup request of ADR-0003, if the connection is still usable. `[ASSUMPTION]` Timeout 1,000 ms.
5. If the command is `Unknown`, point 5 applies.
6. Input reopens only when no closing cause is left (ADR-0003).

`release_all()` never runs at the same time as `execute`, never enters the command queue, and is never started twice at once. Causes that arrive during cleanup join the pending request and start no second one.

**`UserStop`** keeps the 2 s limit of T20:

| Step | Limit `[ASSUMPTION]` |
|---|---|
| Grace time | 0 ms |
| `release_all()`, or the rest of a cleanup that is already running | 1,000 ms |
| `disconnect()` | 800 ms |
| Reserve | 200 ms |

If the actor does not respond, the session still ends at 2,000 ms and reports `CTL-002`. `UserStop` does not wait for a doubt to end.

### 5. Recovery from an unknown operation

A command recorded as `Unknown` puts control **in doubt**. Control leaves `Ready`, so `ControlUnavailable` keeps input closed even if `release_all()` succeeds. No new command is sent.

Only these three paths end the doubt:

| Path | Requires, in this order |
|---|---|
| **A. Confirmed end** | The backend reports `OperationEnded` with the sequence of that command. `release_all()` succeeds after that. A health check passes. Control returns to `Ready` in the same control epoch. |
| **B. Isolated new session** | The backend declares `OperationIsolation::Verified`. The orchestrator disconnects, increments `control_epoch` and connects again. `release_all()` succeeds, and capabilities, health and metrics are read again. |
| **C. Confirmed by the user** | Neither A nor B is available. The connection is usable, and the longest possible duration of the old command has passed. The user then confirms explicitly that nothing on the phone is moving or pressed. After the confirmation `release_all()` succeeds, and capabilities, health and metrics are read again. |

**None of these ends the doubt:** a timeout, a wait of any length, a dropped future, a successful reconnect, a successful `release_all()`, or a healthy heartbeat.

- The actor waits for path A on the usable connection for at most 2,000 ms after the timeout `[ASSUMPTION]`. After that, or if the connection is lost, it rebuilds the session. A backend without isolation then needs path C.
- `release_all()` is tried once at once, to release what is pressed. If it started before the end was confirmed, it is called again afterwards, because the old command could have pressed something in between. Both calls belong to the same cleanup request and use the same ID.
- While path C waits, the control connection stays open, the session is `Degraded`, and the picture continues. There is no time limit and no use of the retry budget. The user can stop at any time.
- The user's confirmation counts only for the doubt that was shown, matched by its control epoch and command sequence. If the connection changes, the user is asked again.
- The doubt belongs to the **phone**, not to the connection. It survives a switch to another backend. After a switch only path C remains, because the new backend cannot report or isolate an operation of the old one.
- If the rebuild fails, the retry budget of ADR-0006 applies.

```rust
pub enum OperationIsolation { NotGuaranteed, Verified }

fn operation_isolation(&self) -> OperationIsolation { OperationIsolation::NotGuaranteed }
```

`Verified` means that device evidence shows, for this backend and its versions, that an operation of an old session cannot affect a new one. An assumption is not enough. No backend has this evidence today, so every real backend uses path A or C. The mock may declare it for tests. `[VERIFY_ON_DEVICE]` for WDA in P4B. The diagnostic code is `CTL-001`.

### 6. `BackendEvent`

```rust
pub struct BackendEvent {
    pub session_id: u128,
    pub control_epoch: u64,
    pub sequence: u64,
    pub observed_us: u64,
    pub kind: BackendEventKind,
}

pub enum BackendEventKind {
    Disconnected,
    DeviceLocked,
    DeviceUnlocked,
    AuthorizationLost,
    CapabilitiesChanged { capability_revision: u64 },
    GeometryChanged,
    OperationEnded { command_sequence: u64 },
    Notice { diagnostic_code: &'static str },
}
```

The trait gets one additional method. Its default implementation returns `None`, so a backend without events is polled as before.

```rust
fn take_events(&mut self) -> Option<BackendEventReceiver> { None }
```

`OperationEnded` is sent only when the backend **knows** that the remote operation ended, for example from a late answer. It does not change the recorded `Unknown`, because the outcome is still not known.

**Identity.** The backend copies `session_id` and `control_epoch` from the `ConnectContext` of its connection. Every connection attempt and every backend switch increments `control_epoch` first, so this pair identifies one connection of one backend.

**Ownership and lifecycle.**

- The actor calls `take_events` once after each successful `connect`. A second call for the same connection returns `None`.
- The actor owns the receiver, and reads it while `execute` runs. That is why the receiver is separate from the trait's other methods.
- Events seen during `connect` are kept until the receiver is taken.
- `disconnect`, or dropping the backend, closes the sender.

**Replaced backends.** The actor drops the old receiver before the new backend connects. The reducer also compares both identity fields with the current ones. Events that do not match are discarded and counted as `REC-002`, whatever their kind. An old `Disconnected` can therefore not close a new connection, and an old `OperationEnded` cannot end a doubt in a new one.

### 7. The event receiver

**Slots.** State changes do not use a queue that can overflow. The receiver has one fixed slot for each of six groups: connection, lock, authorization, capabilities, geometry, operation. A slot holds the latest event and a counter of changes. Only `Notice` uses a queue, with 32 places `[ASSUMPTION]`. When it is full, the oldest notice is dropped and a drop counter increases. The memory of a receiver is therefore fixed. A sender never waits.

| Case | Rule |
|---|---|
| Initial state | Every slot is `NotObserved` with counter 0. That means "no information", and not "unlocked" or "connected". The first state comes from the health check after `connect`. |
| First sequence | 1, in each control epoch. The receiver starts with 0 as the last sequence it has seen. |
| Reading | One read takes a consistent snapshot of all slots, counters and notices, and marks them as seen. An event that arrives during the read is in this snapshot or wakes the actor again. No wakeup is lost. |
| Several changes between two reads | The counter moved by more than one. If a lock, disconnect or authorization loss could be among them, the actor acts as if it had happened: it closes the gate, cleans up, and checks health again. The latest value decides the state after that. |
| Counter or sequence at its maximum | Counters are `u64` and never wrap. If an increment is not possible, the sender closes. That is treated as `Disconnected`, and the new epoch starts at 1. |
| Closed sender | The last values and notices can still be read, and are processed first. After that a closed sender without `Disconnected` is treated as `Disconnected`. |
| Dropped receiver | The backend continues. Sending does nothing, does not block, and returns no error. |
| Event from an earlier control epoch | Discarded, `REC-002` |
| Sequence gap | The last sequence must equal the number of received, overwritten and dropped events. If it does not, an event was lost. The gate closes, and health, capabilities and metrics are read again, after the running command if there is one. If that fails, control is lost. |
| Slot not processed for 1,000 ms `[ASSUMPTION]` | Like a sequence gap |

The final state of a slot is never lost. Notices never share space with state changes, so any number of them cannot displace a lock or a disconnect.

### 8. Redaction

These values never appear in `Debug`, logs, traces, errors, diagnostics, or metrics:

| Value | Where it occurs |
|---|---|
| Typed text, and its length | `Text`, `CommandEnvelope`, queue entries. The length would reveal the length of a password. |
| Clipboard contents, and their length | `ClipboardWrite`, the result of `ClipboardRead`, `CommandAck` |
| Key usages and modifiers | `Key` |
| Coordinates | `Tap`, `Touch`, `Swipe`, `LongPress`, `MultiTouch`, `Contact`, `Scroll`, `MoveRelative`. Taps on the on-screen keyboard reveal what was typed. |
| Device identifiers | `ConnectContext.device_ref`, adapter errors, addresses, host names |
| Raw request and response bodies | Adapter errors, `Diagnostic.evidence` |

- The types that hold these values implement `Debug` by hand. They print the variant, sequence, epochs and times only.
- Types that contain them, such as queue entries, reducer events, effects and transition logs, may derive `Debug`, because the inner types redact themselves. A sensitive raw value may not be stored outside these types.
- The same types implement neither `Display` nor serialization, except for test fixtures behind the `test-fixtures` feature.
- An adapter converts a foreign error into an error code before it leaves the adapter. It does not keep the original message.

### 9. Scroll position

Add `at: Option<NormalizedPoint>` to `Scroll`. A relative backend ignores it. An absolute backend rejects `None` with `InvalidArgument` before any I/O.

### 10. Gesture identity

Only two commands contain a gesture ID themselves. Only there can the two IDs be compared.

| Command | `gesture_id` in the command | Envelope | Check before any I/O |
|---|---|---|---|
| `Touch`, `CancelGesture` | Yes | Present | Both are equal |
| `Swipe`, `LongPress`, `MultiTouch` | No | Present | Present. There is nothing to compare. |
| `PointerButton`, and `MoveRelative` while a button is down | No | Present | The same ID from down to up |
| `MoveRelative` without a button, `Tap`, `Key`, `Text`, `Scroll`, clipboard commands, `ReleaseAll` | No | `None` | It is `None` |

A violation is rejected with `InvalidSequence`.

## Compatibility impact

Points 5, 6 and 9 change the trait and a command type from sections 2.3 and 2.6: two methods with default implementations, the event types, and the field `Scroll.at`. No implementation exists, so nothing breaks now. After P1 the same changes would affect every backend. The frozen rules for capabilities, at-most-once dispatch and the dispatch guard do not change.

Path C can interrupt the user often if a WDA command times out frequently. This is accepted until P4B has evidence for path A or B.

## Alternatives considered

- **Use `&self` with internal locking.** Allows concurrent calls, but every backend must then solve ordering itself.
- **Return a cancel handle from `execute`.** More precise, but the specification says that WDA may not be able to stop a running gesture. It would suggest a guarantee that does not exist.
- **One bounded queue for all events.** Simple, but a burst could push out a lock or disconnect event.
- **Reopen after a fixed wait, or after any reconnect.** Simple, but it proves nothing about the phone. Rejected by the maintainer.
- **Stay closed for ever without path A or B.** Safest, but control would be lost for the session after one timeout. The user can see the phone and can decide.
- **Rely on developers not to log commands.** One mistake would leak a password.

## Required regression tests

All use the mock backend and a virtual clock.

| ID | Situation | Expected |
|---|---|---|
| RT-04-01 | 5 s gesture with heartbeats at 1 s | Control is not lost |
| RT-04-02 | Command exceeds its timeout and has already run remotely | `Unknown`, executed exactly once in the mock's log |
| RT-04-03 | Future dropped before and after the first I/O | `NotSent` only with proof, otherwise `Unknown` |
| RT-04-04 | In doubt: user taps again | No dispatch until path A, B or C is complete |
| RT-04-05 | In doubt: time passes, `release_all()` succeeds, heartbeats pass, and a reconnect succeeds without isolation | Input stays closed after each of them |
| RT-04-06 | Order of events in a timeout | Close, discard, drop, record, release, recover, in this order |
| RT-04-07 | Lock during `execute`; geometry change during `execute` | Dropped at once; dropped after at most 500 ms. One cleanup request each, never at the same time as `execute`. |
| RT-04-08 | `UserStop` during a 5 s gesture, during cleanup, and in doubt | `Disconnected` within 2 s, no second cleanup |
| RT-04-09 | `Disconnected` event while idle and while busy | Input closes without waiting for a poll or for `execute` |
| RT-04-10 | 10,000 notices, then lock and disconnect | Both take effect, memory stays fixed, drops are counted |
| RT-04-11 | Lock and unlock between two reads | Treated as a lock: one cleanup and a new health check |
| RT-04-12 | Every event kind with an old session, or an old epoch after a backend switch | Discarded and counted |
| RT-04-13 | Receiver taken twice; receiver dropped; sender closed without an event | `None`; backend continues; treated as `Disconnected` |
| RT-04-14 | `Debug` output of every command variant, alone and nested in envelope, queue entry, reducer event, effect and transition log | Contains no known secret text, length, key, coordinate, clipboard content or `device_ref` |
| RT-04-15 | Scroll without a position on an absolute mock | Rejected before any I/O |
| RT-04-16 | Every command of point 10 with a correct, missing, unexpected and, where one exists, different ID | Accepted, or `InvalidSequence`, as in the table |
| RT-04-17 | Path A: `OperationEnded` for the right command, for another sequence, and from an old epoch | Only the first ends the doubt, and only after a cleanup that started later |
| RT-04-18 | Path B with `Verified` and with `NotGuaranteed` | Opens after cleanup and validation; waits for path C |
| RT-04-19 | Path C: confirmation too early, for an old doubt, and correct but with a failing cleanup or health check | Stays closed in each case |
| RT-04-20 | Path C waits for one hour | No retry used, stream unaffected, session `Degraded` |
| RT-04-21 | Backend switch while in doubt | Doubt stays, only path C ends it |
| RT-04-22 | Every subset of completion, timeout, lock, disconnect, stop and geometry change ready at the same time, in every arrival order | Same result for every order. A completed command keeps its result. One cleanup. |
| RT-04-23 | Geometry change, then a lock 100 ms later, while busy | Grace time ends at the lock |
| RT-04-24 | New receiver without events | All slots `NotObserved`, and nothing is derived from them |
| RT-04-25 | Sequence and counter at `u64::MAX` | Sender closes, treated as `Disconnected`, no wrap |
| RT-04-26 | Sequence gap while idle and while busy | Gate closes, state is read again, after `execute` if busy |
| RT-04-27 | Lock and disconnect directly before the sender closes | Both are processed |
| RT-04-28 | Event sent during a read (exhaustive interleaving) | In the snapshot or wakes the actor again |
| RT-04-29 | Backend without a receiver gets `Swipe`, `LongPress`, `MultiTouch` | `UnsupportedOperation` before any I/O |
| RT-04-30 | Adapter error with a device identifier and a response body in its text | Neither appears in the error, the diagnostics or the log |
