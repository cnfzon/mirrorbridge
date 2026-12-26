# ADR-0009: What an event sender guarantees

- Status: Accepted
- Accepted: 2026-12-26 by the maintainer, reading A with constraints
- Date: 2026-12-26
- Clarifies: [ADR-0004](0004-control-contract-amendments.md), point 7
- Resolves: finding CR-07 of the maintainer's review of pull request 5
- Classification: Unclear wording in the contract

## Original requirement

[ADR-0004](0004-control-contract-amendments.md), point 7, describes the event receiver: "The memory of a receiver is therefore fixed. A sender never waits." For a dropped receiver it says: "Sending does nothing, does not block, and returns no error."

## Evidence of the conflict

The channel in `mirrorbridge-control` protects its slots with `std::sync::Mutex`. A sender therefore waits if the reader, or another sender, is in its critical section at that moment. The section copies a fixed amount of data and does no I/O. But the operating system can pause a thread that holds the mutex, so the wait has no strict upper limit.

The sentence allows two readings:

| Reading | Meaning | Implementation |
|---|---|---|
| A: capacity | A sender never waits for space or for the reader to read | Meets it |
| B: literal | A sender never waits for anything, which means a wait-free or at least a non-blocking channel | Does not meet it |

The sentence follows directly from the fixed slots and the queue that drops its oldest notice, and the record says nothing about threads. That supports reading A. It was still an interpretation, so the maintainer had to decide.

## Decision

Reading A applies. The proposal was to adopt it and to allow a brief wait for mutual exclusion. The maintainer accepted it with these exact terms.

| Question | Guarantee |
|---|---|
| Memory | Bounded |
| Waiting for queue capacity | Never |
| Waiting for the receiver to read or acknowledge | Never |
| Waiting for the mutex | Permitted |
| Upper limit for that wait | None is guaranteed |

A critical section must not contain:

1. I/O
2. External callbacks
3. Operations on a waker that could call back: cloning, waking or dropping it
4. Unbounded work
5. Blocking network operations
6. Calls to a backend

The channel must not be described as lock-free, wait-free or strictly non-blocking. It must not be used directly from a real-time callback that may never block.

This applies to the event channel only. It changes no other part of ADR-0004, whose text stays as it was accepted.

### The implementation against these terms

Checked in `crates/control/src/events.rs`. Every critical section copies a fixed number of slots and at most 32 notices.

| Operation | What it does with the waker |
|---|---|
| Send, forward, report a loss, close, drop the sender | Moves it out under the mutex, wakes it afterwards |
| Wait for a change | Clones it before the mutex, drops the replaced one afterwards |
| Drop the receiver | Moves it out under the mutex, drops it afterwards |

## Compatibility impact

None for the code, the public interface or the 122 test contracts. No planned backend sends from a real-time callback: Windows delivers Bluetooth events on thread pool threads, and WDA answers arrive in an ordinary task. `[ASSUMPTION]`

## Alternatives considered

- **Reading B with a lock-free queue.** Needs `unsafe` code, which the workspace forbids, or a new dependency. A consistent snapshot of seven slots would also be hard to keep.
- **`try_lock` in the sender.** Never blocks, but has to lose the event or keep it somewhere else when the reader is busy. Losing a lock event is worse than waiting for a short copy.
- **Leave the wording.** Then the record and the code would disagree for a literal reader.

## Required regression tests

No new contract. The existing tests cover reading A: RT-04-10 (fixed memory, 10,000 notices), RT-04-13 (dropped receiver) and RT-04-28 (no lost event). The tests in `crates/control/tests/reentrancy.rs` check that no foreign code runs inside a critical section.
