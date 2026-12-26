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

### Rules and their basis

The contract leaves some cases open. There we chose the strict reading, and the maintainer [accepted that](../../docs/spec-amendments.md#decisions-on-open-points-of-p1b-1) for now. "Policy" means that no document demands the rule. A new backend may show that such a rule is too strict. It can then be relaxed without breaking a caller.

| Rule | Basis | Accepted and refused cases, in `tests/validation.rs` | Effect on a later backend |
|---|---|---|---|
| `Swipe`, `LongPress`, `MultiTouch` need atomic gestures, `Touch` needs continuous ones | Policy, from the meaning of `GestureMode` in the specification, 2.2 | `the_gesture_mode_decides_about_gestures` | WDA is atomic. A backend that can do both declares `Both`. |
| `Swipe`, `LongPress`, `MultiTouch` need event reporting | ADR-0004, point 1 | `rt_04_29_…` | A backend without events is limited to short commands |
| One ID from the first button down to the last button up | ADR-0004, point 10, for one button. Policy for several at once. | `rt_04_16_one_pointer_gesture_…` | A mouse report holds all buttons together, so this fits BLE HID |
| `CancelGesture` for an inactive gesture is `InvalidSequence` | Policy | `only_an_active_gesture_can_be_cancelled` | A late cancel is refused without I/O. `release_all()` stays available. |
| `Text` needs `unicode_text`, also for ASCII | Policy, because key codes depend on the keyboard layout. Specification, section on silent replacement. | `ascii_text_also_needs_unicode_text` | A backend with keys only gets `Key`. An own ability for ASCII would need an ADR. |
| `max_contacts` limits the different fingers in a `MultiTouch`, and the fingers that are down with `Touch` | Policy. The field has no definition. | `the_number_of_fingers_is_limited`, `fingers_are_counted_by_id_in_a_multi_touch` | A caller can reuse a finger number after it went up |
| More than one finger with `Touch` needs `multi_touch` | Policy, so that steps are no way around the ability | `the_number_of_fingers_is_limited` | — |
| `Experimental` abilities are refused until the user turns them on | Frozen rule 2 in the specification, 2.2 | `each_command_needs_its_own_ability` | Every ability of a new backend starts this way |

**Open question.** A caller can build a swipe or a long press from `Touch` steps on a backend that offers neither, and also without events. The contract does not forbid it, because every step is a short command with its own time limit, and a health check fits between two steps. We did not add a rule without a basis. A test records the behavior, and [KI-15](../../docs/known-issues.md) asks for a decision before a backend with continuous gestures exists.

## Event channel

One mutex protects fixed slots for the six groups of state and a queue of 32 notices. A reader gets everything in one consistent snapshot.

| Property | Holds? |
|---|---|
| Fixed memory, bounded queue | Yes |
| A sender waits for space, or for the reader to read | Never |
| A sender waits for the mutex | Possible, while another thread copies a fixed amount of data |
| Lock-free or wait-free | No |

[ADR-0009](../../docs/adr/0009-event-sender-guarantee.md) settles that "a sender never waits" in ADR-0004 means the second row. The wait for the mutex has no guaranteed upper limit, so do not send from a real-time callback that may never block.

Do not send while you hold a lock of your own. Sending, closing and dropping the sender wake the reader, and a waker is foreign code that may call back.

| Case | Shown as |
|---|---|
| A newer state replaced an unread one | `new_events` above 1 |
| The notice queue was full | `dropped_notices` |
| Events never arrived | `lost_events`, reported by the adapter with `report_lost` |
| The channel closed without `Disconnected` | `connection_ended()` |
| An event belongs to another connection | Slot `stale` |

The slot `stale` is a compatible extension of the six slots of ADR-0004, [accepted by the maintainer](../../docs/spec-amendments.md#decisions-on-open-points-of-p1b-1). Without it, an old event could replace the current lock state. The consumer still has to compare the identity and count the event as `REC-002`.

### Evidence that an operation ended

`EventSnapshot::proves_end_of(command)` is `true` only if this snapshot contains a **new** `OperationEnded` that names exactly this command and connection. These are never evidence:

- an event that an earlier read has seen, even though `latest` still shows it
- an event in the slot `stale`
- the end of another command, or an end that was overwritten
- a gap in the sequence

The method answers one question of ADR-0004, path A. Cleanup, health check and reopening the input belong to the orchestrator and are not implemented. The recorded result stays `Unknown`.

## Mock

```rust
let clock = VirtualClock::new();
let mut script = MockScript::default();
script.commands.insert(
    command.identity(), // session, control epoch, sequence
    CommandScript { answer: Answer::Lost, ..CommandScript::default() },
);
let (mut backend, handle) = MockBackend::new(script, &clock);

clock.block_on(backend.connect(context))?;
let result = clock.block_on(backend.execute(command)); // Timeout, Unknown
assert_eq!(handle.counters().remote_executions, 1);
```

- `MockScript` sets latency, seed, abilities, results of each call and faults at a given time. `MockHandle::inject` causes a fault now.
- `VirtualClock::poll_until` runs a future up to a moment, so that a test can drop it there.
- `trace()` lists each step of a command separately: received, accepted, dispatched, submitted, executed, answered. It also shows whether a command moved the pointer, and whether a scroll was relative or at a position. It never shows the position.
- The mock carries out repeated and expired commands, and counts them. It would otherwise hide mistakes of the orchestrator.
- `VirtualClock` never runs backwards, also if a timer advances it again. Timers run once, in the order of their time and creation. Only a test that advances the clock from one thread is repeatable.
- The mock wakes and drops wakers after it has released its lock, so a waker may use the mock.

**Who refuses a repeated identity.** The orchestrator gives every session a new ID and every connection a new, higher `control_epoch`. The mock refuses only an epoch that is not above the last one of the same session. If a caller goes from session A to B and back to A with an old epoch, the mock connects. A repeated command then counts in `duplicate_dispatches`. Late answers of the first connection still do not reach the new one, like callbacks that hold the channel of their own connection. None of this replaces the checks of the orchestrator.

## Tests

| Tests | File |
|---|---|
| CT-01 to CT-10, for any backend | [`tests/contract/mod.rs`](tests/contract/mod.rs), run with the mock in `contract_mock.rs` |
| Regression tests of ADR-0004 | [Test matrix](../../docs/testing-matrix.md) |
| Wakers that call back into the mock | [`tests/reentrancy.rs`](tests/reentrancy.rs) |
| Virtual clock | [`tests/clock.rs`](tests/clock.rs) |
| Properties, 100,000 cases each | [`tests/properties.rs`](tests/properties.rs), fixed seed `0x4D420B01` |

| Property | Largest case |
|---|---|
| Invalid input causes no panic and is never accepted | 8 commands |
| An unsupported command causes no side effect | 1 command |
| Only the current session, epoch and revision are accepted | 1 command |
| The same scenario gives the same trace | 5 calls, 3 faults, 4 scripted commands |
| The channel accounts for every event | 60 steps |
| Virtual time never moves back | 8 steps, and 5 timers with 3 steps each |
| Every timer runs once or is cancelled before | Same |
| Timers begin in the order of time and creation | Same |
| Events of other connections change only the slot `stale` | 40 steps |
| Only the latest new `OperationEnded` is evidence, for one command | 40 steps |
| A command dropped at any moment causes no new I/O and runs at most once | 1 command, 1 fault |

`rt_04_28` runs all 126 orders of nine channel operations. Each operation is one critical section, so threads cannot produce other orders. It does not check the mutex itself. The test with two real threads is a stress test and proves nothing.

## Limits

- The trait has no way to ask for a proof after a future was dropped. The actor therefore has to record `Unknown`, even if nothing was sent.
- `OperationEnded` has one slot. If two operations end between two reads, only the last one is visible, and `new_events` shows that one was missed (KI-16).
- The tests cannot observe the clone of a waker, because that needs `unsafe`. The code clones before it locks.
- All time limits are `[ASSUMPTION]`.
