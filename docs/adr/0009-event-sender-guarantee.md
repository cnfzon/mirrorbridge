# ADR-0009: What an event sender guarantees

- Status: Proposed
- Date: 2026-12-26
- Resolves: finding CR-07 of the maintainer's review of pull request 5
- Classification: Unclear wording in the contract

## Original requirement

[ADR-0004](0004-control-contract-amendments.md), point 7, describes the event receiver: "The memory of a receiver is therefore fixed. A sender never waits." For a dropped receiver it says: "Sending does nothing, does not block, and returns no error."

## Evidence of the conflict

The channel in `mirrorbridge-control` protects its slots with `std::sync::Mutex`. A sender therefore waits if the reader, or another sender, is in its critical section at that moment. The section copies a fixed amount of data and does no I/O. But the operating system can pause a thread that holds the mutex, so the wait has no strict upper limit.

The sentence allows two readings:

| Reading | Meaning | Implementation today |
|---|---|---|
| A: capacity | A sender never waits for space or for the reader to read | Meets it |
| B: literal | A sender never waits for anything, which means a wait-free or at least a non-blocking channel | Does not meet it |

The sentence follows directly from the fixed slots and the queue that drops its oldest notice, and the record says nothing about threads. That supports reading A. It is still an interpretation, so the maintainer has to decide.

## Proposed change

Adopt reading A and add to point 7: "A sender never waits for capacity or for the receiver to read. It may wait briefly for mutual exclusion. An implementation must keep that critical section free of I/O, foreign code and unbounded work."

## Compatibility impact

None for the code, the public interface or the 122 test contracts. A future adapter must not send from a context that may never block, such as a real-time audio callback. No planned backend does that: Windows delivers Bluetooth events on thread pool threads, and WDA answers arrive in an ordinary task. `[ASSUMPTION]`

## Alternatives considered

- **Reading B with a lock-free queue.** Needs `unsafe` code, which the workspace forbids, or a new dependency. A consistent snapshot of seven slots would also be hard to keep.
- **`try_lock` in the sender.** Never blocks, but has to lose the event or keep it somewhere else when the reader is busy. Losing a lock event is worse than waiting for a short copy.
- **Leave the wording.** Then the record and the code disagree for a literal reader.

## Required regression tests

No new contract. The existing tests cover reading A: RT-04-10 (fixed memory, 10,000 notices), RT-04-13 (dropped receiver) and RT-04-28 (no lost event). The tests in `crates/control/tests/reentrancy.rs` check that no foreign code runs inside a critical section.
