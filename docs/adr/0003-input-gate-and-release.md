# ADR-0003: Input gate causes and one release path

- Status: Proposed
- Date: 2026-12-26
- Resolves: SR-05, SR-06
- Classification: Software defect in the contract

## Original requirement

`InputGate` is an enum with one value (3.1). The frozen dispatch guard rejects any command with an old epoch, old capability revision or expired deadline (3.8). `ReleaseAll` and `CancelGesture` must work while normal input is closed (3.5).

## Evidence of the conflict

- Suppose the device locks while geometry is pending. The enum can store only one cause. When that cause clears, the reducer has forgotten the other one and may open the gate.
- `ReleaseAll` is a command in an envelope and also a trait method. A release that was queued before a geometry change carries the old epoch, so the guard drops it. A button can then stay pressed (F20, severity 5).

## Proposed change

1. The control state stores a set of closing causes. The gate is open only when the set is empty. The `InputGate` value for the UI is derived from the set by a fixed priority: `ReleasePending`, `DeviceLocked`, `AuthorizationRequired`, `StreamStale`, `GeometryPending`, `Closed`.
2. The orchestrator always calls the trait method `release_all()` for cleanup. It never puts `ControlCommand::ReleaseAll` in the queue.
3. `CancelGesture` is created at dispatch time with the current epochs and revision, so that it passes the unchanged guard. It skips the gate check only.
4. When an `Up` or key-up can no longer pass the guard, the scheduler drops it and requests `release_all()`.

## Compatibility impact

The frozen guard and the `InputGate` type keep their form. The reducer stores more state. `ControlCommand::ReleaseAll` stays for compatibility, but the core does not send it.

## Alternatives considered

- **Exempt release commands from the guard.** Simple, but it weakens a frozen safety check.
- **Add combined enum values.** The number of combinations grows quickly.

## Required regression tests

- For every pair of causes, clearing one keeps the gate closed (property test).
- A geometry change during a drag leads to exactly one `release_all()` and no dispatch of old moves.
- A full queue, an expired deadline and a capability change each still release pressed buttons.
