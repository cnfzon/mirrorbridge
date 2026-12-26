# mirrorbridge-control

The contract between MirrorBridge and its control backends, for phase P1B-1. It follows [baseline CB-3](../../docs/spec-amendments.md#contract-baseline-cb-3). The API documentation is in the code: `cargo doc -p mirrorbridge-control --features test-fixtures --open`.

It contains no real backend. Nothing here has been tested with an iPhone.

## What belongs where

| Place | Contents |
|---|---|
| `contracts` | Data that several modules exchange: commands, envelope, answer, errors, capabilities, events, metrics. Checks that need only the value itself. |
| `control` | The trait, the event channel, and the checks that need the abilities or the gestures of a connection |
| `control::mock` | Virtual clock, scripts, faults, trace. Only with the feature `test-fixtures`. |
| Orchestrator, later | Session state, input gate, deadline, geometry epoch, increasing sequence, evidence, retries, recovery from an unknown result |
| Platform adapters, later | Bluetooth and HTTP calls, conversion of foreign errors into codes |

## Life of a backend

1. `connect` with a new `control_epoch`. The event channel exists from the start of the attempt.
2. `take_events` once. The actor reads the receiver while `execute` runs.
3. `execute`, `health_check`, `device_metrics` and `release_all`, one at a time.
4. `disconnect`, which also closes the channel. The next `connect` needs a higher epoch.

Dropping a future stops the waiting and not the phone. The actor records such a command as `Unknown`.

**Why `async-trait`.** Async methods in a trait cannot be called through `dyn` in Rust 1.100, and the application must be able to replace a backend while it runs. The macro turns each async method into a boxed future. That costs one small allocation for each call, which is nothing next to a radio or network round trip. It adds no runtime. Writing the boxed futures by hand would give the same result with more code.

## Checks before any I/O

| Level | Where | Examples |
|---|---|---|
| Arguments and gesture ID | `CommandEnvelope::validate` | Range, duration, life of each finger, sequence 0 |
| Abilities | `BackendPolicy::check` | Support, coordinate mode, number of fingers, events |
| Gestures of the connection | `CommandValidator` | Session, epoch, revision, move without down, wrong gesture ID |
| May it be sent now | Orchestrator, not here | Gate, deadline, geometry epoch, repeated sequence |

The contract leaves some cases open. We chose the strict reading:

- `Swipe`, `LongPress` and `MultiTouch` need a backend with atomic gestures, and `Touch` one with continuous gestures.
- All buttons that are down at the same time belong to one gesture with one ID.
- `CancelGesture` for a gesture that is not active is refused with `InvalidSequence`.
- `Text` needs `unicode_text`, even for ASCII, because key codes depend on the keyboard layout.
- `max_contacts` limits the number of different fingers in a `MultiTouch`.

## Event channel

One mutex protects fixed slots for the six groups of state and a queue of 32 notices. A reader gets everything in one consistent snapshot. Sending never waits.

| Case | Shown as |
|---|---|
| A newer state replaced an unread one | `new_events` above 1 |
| The notice queue was full | `dropped_notices` |
| Events never arrived | `lost_events`, reported by the adapter with `report_lost` |
| The channel closed without `Disconnected` | `connection_ended()` |
| An event belongs to another connection | Slot `stale` |

The slot `stale` is an addition to the six slots of ADR-0004. Without it, an old event could replace the current lock state. The consumer still has to compare the identity and count the event as `REC-002`.

A mutex is enough, because every critical section is short and calls no foreign code. A lock-free design would need `unsafe` code or a further dependency.

## Mock

```rust
let clock = VirtualClock::new();
let mut script = MockScript::default();
script.commands.insert(
    (1, 1), // control epoch, sequence
    CommandScript { answer: Answer::Lost, ..CommandScript::default() },
);
let (mut backend, handle) = MockBackend::new(script, &clock);

clock.block_on(backend.connect(context))?;
let result = clock.block_on(backend.execute(command)); // Timeout, Unknown
assert_eq!(handle.counters().remote_executions, 1);
```

- `MockScript` sets latency, seed, abilities, results of each call and faults at a given time. `MockHandle::inject` causes a fault now.
- `VirtualClock::poll_until` runs a future up to a moment, so that a test can drop it there.
- `trace()` lists each step of a command separately: received, accepted, dispatched, submitted, executed, answered.
- The mock carries out repeated and expired commands, and counts them. It would otherwise hide mistakes of the orchestrator.

## Tests

| Tests | File |
|---|---|
| CT-01 to CT-10, for any backend | [`tests/contract/mod.rs`](tests/contract/mod.rs), run with the mock in `contract_mock.rs` |
| Regression tests of ADR-0004 | [Test matrix](../../docs/testing-matrix.md) |
| Properties, 100,000 cases each | [`tests/properties.rs`](tests/properties.rs), fixed seed `0x4D420B01` |

| Property | Largest case |
|---|---|
| Invalid input causes no panic and is never accepted | 8 commands |
| An unsupported command causes no side effect | 1 command |
| Only the current session, epoch and revision are accepted | 1 command |
| The same scenario gives the same trace | 5 calls, 3 faults, 4 scripted commands |
| The channel accounts for every event | 60 steps |

`rt_04_28` runs all 126 orders of nine channel operations. Each operation is one critical section, so threads cannot produce other orders. It does not check the mutex itself. The test with two real threads is a stress test and proves nothing.

## Limits

- The trait has no way to ask for a proof after a future was dropped. The actor therefore has to record `Unknown`, even if nothing was sent.
- `OperationEnded` has one slot. If two operations end between two reads, only the last one is visible, and `new_events` shows that one was missed.
- All time limits are `[ASSUMPTION]`.
