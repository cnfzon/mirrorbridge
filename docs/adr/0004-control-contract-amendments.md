# ADR-0004: Amendments to the control contract

- Status: Proposed
- Date: 2026-12-26
- Resolves: SR-09, SR-14, SR-18
- Classification: Software defect in the contract

## Original requirement

The `ControlBackend` trait is frozen (2.6). One actor owns the backend and runs commands in order. Heartbeats must not be mistaken for failures during a long gesture. Typed text and clipboard contents are never logged (4.4).

## Evidence of the conflict

- `execute`, `health_check` and `release_all` all borrow `&mut self`. During a 5 s gesture none of the others can run, yet the control session is lost after three failed checks at 1 s intervals.
- Section 3.6 requires immediate reaction to an explicit disconnect event. The trait has no way to deliver an event.
- `#[derive(Debug)]` on `ControlCommand`, `CommandEnvelope` and `CommandAck` prints text, keys and clipboard contents.
- `Scroll` has no position. WDA maps scrolling to a gesture, which needs one.
- `Touch` holds a `gesture_id`, and so does its envelope. They can disagree.

## Proposed change

1. **Busy rule, no interface change.** While `execute` runs, the orchestrator pauses heartbeat counting until the command's own timeout. If the timeout passes, the actor drops the future, reports `Delivery::Unknown` and reconnects. Backends must tolerate a dropped future.
2. **Events, additive.** Add a method with a default implementation that returns an optional bounded receiver of `BackendEvent`: disconnected, device locked or unlocked, capabilities changed, geometry changed. A backend without events is polled as before.
3. **Redacted `Debug`.** Implement `Debug` by hand for the three types. Print the variant and text length, never text, key usage or clipboard contents.
4. **Scroll position.** Add `at: Option<NormalizedPoint>` to `Scroll`. BLE ignores it. WDA rejects `None` with `InvalidArgument`.
5. **One gesture ID.** For gesture commands, the envelope's ID must be present and equal to the command's. Otherwise the command is rejected with `InvalidSequence`.

## Compatibility impact

Point 4 changes a frozen type, and point 2 extends a frozen trait. No implementation exists, so nothing breaks now. After P1 the same changes would affect every backend.

## Alternatives considered

- **Use `&self` with internal locking.** Allows concurrent calls, but every backend must then solve ordering itself.
- **Return a separate cancel handle from `execute`.** More precise, but the specification says that WDA may not be able to stop a running gesture anyway.
- **Rely on developers not to log commands.** One mistake would leak a password.

## Required regression tests

- A 5 s gesture causes no control loss. A gesture that exceeds its timeout causes exactly one reconnect and no resend.
- A disconnect event closes input without waiting for a poll.
- The debug output of each type does not contain a known secret string.
- Scroll without a position on a WDA-like mock is rejected before any I/O.
- Mismatched gesture IDs are rejected.
