# ADR-0004: Amendments to the control contract

- Status: Proposed
- Review: Conditional acceptance by the maintainer on 2026-12-26. Revised the same day. Waiting for confirmation.
- Date: 2026-12-26
- Resolves: SR-09, SR-14, SR-18
- Classification: Software defect in the contract

Conditional acceptance is not acceptance. Until the status is `Accepted`, the control contract of the specification stays in force.

## Original requirement

The `ControlBackend` trait is defined in 2.6. One actor owns the backend and runs commands in order. Heartbeats must not be mistaken for failures during a long gesture. Typed text and clipboard contents are never logged (4.4). Side effects are dispatched at most once (frozen, 2.4).

## Evidence of the conflict

- `execute`, `health_check` and `release_all` all borrow `&mut self`. During a 5 s gesture none of the others can run, yet the control session is lost after three failed checks at 1 s intervals.
- Section 3.6 requires immediate reaction to an explicit disconnect event. The trait has no way to deliver an event.
- `#[derive(Debug)]` on `ControlCommand`, `CommandEnvelope` and `CommandAck` prints text, keys and clipboard contents. `ConnectContext` prints `device_ref`, which can be a device identifier.
- `Scroll` has no position. WDA maps scrolling to a gesture, which needs one.
- `Touch` holds a `gesture_id`, and so does its envelope. They can disagree.

## Proposed change

### 1. Busy rule

No interface change. While `execute` runs, the orchestrator pauses the heartbeat count. The command's own timeout takes its place. A backend that cannot report events cannot report a lock during this time. This limit is accepted and documented.

`[ASSUMPTION]` The command timeout is the gesture's duration plus 1,500 ms.

### 2. Timeout and cancellation

**Dropping an async future does not guarantee that the remote operation is cancelled.** It only stops waiting. A WDA request that was sent may still run on the iPhone, and a queued BLE report may still be transmitted.

| Situation when `execute` ends early | Delivery |
|---|---|
| The backend can prove that nothing was handed to the operating system or transport | `NotSent` |
| Anything else, including a dropped future | `Unknown` |

An `Unknown` command is never sent again, on this connection or any later one, by any component. Only new input from the user creates a new command. Backends must tolerate a dropped future without panic, and must not start new I/O for it afterwards.

### 3. Order of timeout, cancellation and cleanup

1. The command times out, or a closing cause requires it to stop.
2. The gate closes. The queue is emptied, and the discarded commands are recorded as `NotSent`.
3. The actor waits for the running command for the grace time in point 4, then drops its future.
4. The command is recorded as `Unknown`, unless the backend proved `NotSent` or completed it.
5. The actor calls `release_all()` once on the same connection, if it is still usable. `[ASSUMPTION]` Timeout 1,000 ms.
6. The recovery policy in point 5 decides whether the connection can continue.
7. Input reopens only when no closing cause is left (ADR-0003).

`release_all()` never runs at the same time as `execute`. It never enters the command queue.

### 4. Cleanup while `execute` is busy

| Reason | Grace time for the running command `[ASSUMPTION]` |
|---|---|
| Disconnected, device locked, authorization lost, `UserStop`, or command timeout | 0 ms |
| Stream unsafe, geometry change, capability change | Until the command ends, at most 500 ms |

`UserStop` then has at most 1,000 ms for `release_all()` and the rest of the 2 s limit of T20 for `disconnect()`. If the actor itself does not respond, the session still ends at 2 s and reports `CTL-002`.

### 5. Recovery while an old remote command may still run

A command recorded as `Unknown` makes the control connection **in doubt**. Control leaves `Ready`, so the closing cause `ControlUnavailable` keeps input closed even if `release_all()` succeeds. No new command is sent.

The doubt ends in one of two ways, which section 3.10 of the specification already allows:

1. **Confirmed end.** The backend confirms that the operation ended, and `release_all()` succeeded afterwards. Control returns to `Ready` in the same control epoch.
2. **Rebuilt session.** The orchestrator disconnects, increments `control_epoch`, waits until the old command could no longer be running (its full duration counted from the timeout), and connects again. The new epoch calls `release_all()`, and reads capabilities, health and metrics before `Ready`.

Waiting alone never ends the doubt. If the rebuild fails, the normal control retry budget applies (ADR-0006). Whether a new WDA session really ends the old gesture is `[VERIFY_ON_DEVICE]`. If that cannot be shown, the user must confirm the state of the phone before input opens. The diagnostic code is `CTL-001`.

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
    Notice { diagnostic_code: &'static str },
}
```

The trait gets one additional method. Its default implementation returns `None`, so a backend without events is polled as before.

```rust
fn take_events(&mut self) -> Option<BackendEventReceiver> { None }
```

**Identity.** The backend copies `session_id` and `control_epoch` from the `ConnectContext` of its connection. Every connection attempt and every backend switch increments `control_epoch` first, so this pair identifies one connection of one backend. `sequence` increases by one within it.

**Ownership and lifecycle.**

- The actor calls `take_events` once after each successful `connect`. A second call for the same connection returns `None`.
- The actor owns the receiver, and can read it while `execute` runs. That is why the receiver is separate from the trait's other methods.
- Events seen during `connect` are kept until the receiver is taken.
- `disconnect`, or dropping the backend, closes the sender. A receiver that closes without `Disconnected` is treated as `Disconnected`.
- If the actor drops the receiver, the backend goes on without blocking and without an error.

**Replaced backends.** The actor drops the old receiver before the new backend connects. The reducer also compares both identity fields with the current ones. Events that do not match are discarded and counted as `REC-002`, whatever their kind. An old `Disconnected` can therefore not close a new connection.

### 7. Bounded delivery without silent loss

- State changes do not use a queue that can overflow. The receiver has one fixed slot for each kind: connection, lock, authorization, capabilities, geometry. A slot holds the latest value and a counter of changes.
- The counter shows changes that were overwritten. If a lock and an unlock happen between two reads, the counter has moved by two. The orchestrator then acts as if it had seen the lock: it closes the gate, cleans up, and checks health again.
- Only `Notice` uses a queue, with 32 places `[ASSUMPTION]`. When it is full, the oldest notice is dropped and a drop counter increases. The counter appears in the diagnostics.
- A sender never waits. No path has an unbounded queue.
- If the actor cannot process a slot for 1,000 ms `[ASSUMPTION]`, or finds a gap in `sequence` that the counters do not explain, it closes the gate and reads health, capabilities and metrics again.

### 8. Redaction

- `Debug` never prints: typed text, key usages, clipboard contents, `device_ref`, or coordinates. Coordinates matter because taps on the on-screen keyboard reveal what was typed. The length of a text is not printed either, because it reveals the length of a password.
- `ControlCommand`, `Contact`, `CommandEnvelope`, `CommandAck` and `ConnectContext` implement `Debug` by hand. They print the variant, sequence, epochs and times only.
- Types that contain them, such as queue entries, reducer events, effects and transition logs, may derive `Debug`, because the inner types redact themselves. A sensitive raw value may not be stored outside these types.
- The same types implement neither `Display` nor serialization, except for test fixtures behind the `test-fixtures` feature.
- Adapter errors and `Diagnostic.evidence` must not include request or response bodies.

### 9. Scroll position

Add `at: Option<NormalizedPoint>` to `Scroll`. A relative backend ignores it. An absolute backend rejects `None` with `InvalidArgument` before any I/O.

### 10. One gesture ID

For gesture commands, the envelope's ID must be present and equal to the command's. Otherwise the command is rejected with `InvalidSequence`.

## Compatibility impact

Points 6 and 9 change the trait and a command type from sections 2.3 and 2.6. No implementation exists, so nothing breaks now. After P1 the same changes would affect every backend. The frozen rules for capabilities, at-most-once dispatch and the dispatch guard do not change.

## Alternatives considered

- **Use `&self` with internal locking.** Allows concurrent calls, but every backend must then solve ordering itself.
- **Return a cancel handle from `execute`.** More precise, but the specification says that WDA may not be able to stop a running gesture. It would suggest a guarantee that does not exist.
- **One bounded queue for all events.** Simple, but a burst could push out a lock or disconnect event.
- **Reopen after a fixed wait.** Simple, but section 3.10 requires a confirmed end or a rebuilt session.
- **Rely on developers not to log commands.** One mistake would leak a password.

## Required regression tests

All use the mock backend and a virtual clock.

| ID | Situation | Expected |
|---|---|---|
| RT-04-01 | 5 s gesture with heartbeats at 1 s | Control is not lost |
| RT-04-02 | Command exceeds its timeout and has already run remotely | `Unknown`, one reconnect, executed exactly once in the mock's log |
| RT-04-03 | Future dropped before and after the first I/O | `NotSent` only with proof, otherwise `Unknown` |
| RT-04-04 | Old command still running remotely while the user taps again | No dispatch until the end is confirmed or the session is rebuilt |
| RT-04-05 | `release_all()` succeeds and time passes, but the end is neither confirmed nor the session rebuilt | Input stays closed |
| RT-04-06 | Order of events in a timeout | Close, discard, drop, record, release, recover, in this order |
| RT-04-07 | Lock during `execute`; geometry change during `execute` | Dropped at once; dropped after at most 500 ms. One `release_all()` each, never at the same time as `execute`. |
| RT-04-08 | `UserStop` during a 5 s gesture | `Disconnected` within 2 s |
| RT-04-09 | `Disconnected` event while idle and while busy | Input closes without waiting for a poll |
| RT-04-10 | 10,000 notices, then lock and disconnect | Both take effect, memory stays bounded, drops are counted |
| RT-04-11 | Lock and unlock between two reads | Treated as a lock: one cleanup and a new health check |
| RT-04-12 | Every event kind with an old session, or an old epoch after a backend switch | Discarded and counted |
| RT-04-13 | Receiver taken twice; receiver dropped; sender closed without an event | `None`; backend continues; treated as `Disconnected` |
| RT-04-14 | Debug output of every type that contains a command, nested up to the reducer event | Contains no known secret text, key, coordinate, clipboard content or `device_ref` |
| RT-04-15 | Scroll without a position on an absolute mock | Rejected before any I/O |
| RT-04-16 | Missing or different gesture ID | `InvalidSequence` |
