# ADR-0003: Input gate causes and one release path

- Status: Accepted
- Accepted: 2026-12-26, by the maintainer, with the guarantees below
- Date: 2026-12-26
- Resolves: SR-05, SR-06
- Classification: Software defect in the contract

## Original requirement

`InputGate` is an enum with one value (3.1). The frozen dispatch guard rejects any command with an old epoch, old capability revision or expired deadline (3.8). `ReleaseAll` and `CancelGesture` must work while normal input is closed (3.5).

## Evidence of the conflict

- Suppose the device locks while geometry is pending. The enum can store only one cause. When that cause clears, the reducer has forgotten the other one and may open the gate.
- `ReleaseAll` is a command in an envelope and also a trait method. A release that was queued before a geometry change carries the old epoch, so the guard drops it. A button can then stay pressed (F20, severity 5).

## Decision

1. The control state stores a set of closing causes. The gate is open only when the set is empty. The `InputGate` value for the UI is derived from the set by a fixed priority: `ReleasePending`, `DeviceLocked`, `AuthorizationRequired`, `StreamStale`, `GeometryPending`, `Closed`.
2. The orchestrator always calls the trait method `release_all()` for cleanup. It never puts `ControlCommand::ReleaseAll` in the queue.
3. `CancelGesture` is created at dispatch time with the current epochs and revision, so that it passes the unchanged guard. It skips the gate check only.
4. When an `Up` or key-up can no longer pass the guard, the scheduler drops it and requests `release_all()`.

### Guarantees

The maintainer accepted this record on the condition that all of these hold.

| # | Guarantee | How it is met |
|---|---|---|
| G1 | The gate opens only when no closing cause remains | The gate is computed from the set. No event can set it to `Open`. |
| G2 | Ordinary events cannot override `ReleasePending` | Each cause is removed only by its own event. `ReleasePending` is removed only when the matching cleanup succeeded. |
| G3 | A full queue cannot leave a key pressed | Cleanup is an effect outside the command queue and uses no queue slot. If an `Up` does not fit, the scheduler cancels the gesture and requests cleanup. |
| G4 | A geometry change cannot block the release of an old press | Cleanup carries no coordinates and no geometry epoch. The dispatch guard does not apply to it. |
| G5 | Cleanup is idempotent | `release_all()` may run any number of times with the same result, also when nothing is pressed |
| G6 | Sessions and epochs stay separate | A cleanup result counts only if its session, control epoch and cleanup ID match the pending request |
| G7 | One invalidation causes one logical cleanup request | See below |

### Closing causes

| Cause | Added by | Removed by | `InputGate` value shown |
|---|---|---|---|
| `ReleasePending` | An invalidation, or a new control epoch | Matching cleanup success | `ReleasePending` |
| `DeviceLocked` | Lock reported | Unlock, then a new health check | `DeviceLocked` |
| `AuthorizationRequired` | Authorization failure | New authorization by the user | `AuthorizationRequired` |
| `StreamStale` | The stream becomes unsafe | The stream is safe again | `StreamStale` |
| `GeometryPending` | Geometry change | Geometry committed and presented | `GeometryPending` |
| `ControlUnavailable` | Control is not `Ready` | Control is `Ready` | `Closed` |
| `TargetUnconfirmed` | Reserved for SR-13. P3 designs it. | The user confirms the target | `Closed` |

The table is in display priority. The order affects only what the user sees and never whether the gate is open.

### Logical cleanup

- An **invalidation** is an event that closes an open gate, or that ends a gesture early while the gate is open.
- It creates one cleanup request with a new ID, and adds `ReleasePending`.
- Events that arrive while the gate is already closed add their cause but no new request. Nothing was dispatched since the last one, so there is nothing new to release.
- Within one request, the backend may first receive `CancelGesture`, if it supports it, and then `release_all()`. This is still one request.
- If cleanup fails or its control epoch ends, `ReleasePending` stays. The next control epoch makes its own request before control becomes `Ready`. The old result is then ignored.
- In mirror-only mode there is no backend and no request.
- `UserStop` ends the session even if cleanup failed, within the 2 s limit of T20. The diagnostics report an unconfirmed release as `CTL-002`.

ADR-0004 proposes what happens when a cleanup is needed while `execute` is running.

## Compatibility impact

The frozen guard and the `InputGate` type keep their form. The reducer stores more state. `ControlCommand::ReleaseAll` stays for compatibility, but the core does not send it.

## Alternatives considered

- **Exempt release commands from the guard.** Simple, but it weakens a frozen safety check.
- **Add combined enum values.** The number of combinations grows quickly.

## Required regression tests

| ID | Situation | Expected |
|---|---|---|
| RT-03-01 | Property test: any set of causes, removed in any order | The gate is open only after the last one is gone |
| RT-03-02 | Every ordinary event while `ReleasePending` is set | `ReleasePending` stays |
| RT-03-03 | Geometry change during a drag | One cleanup request, and no old move is dispatched |
| RT-03-04 | Full queue while a button is pressed, then `Up` | The gesture is cancelled, one cleanup runs, nothing stays pressed |
| RT-03-05 | Expired deadline, and capability change, each during a press | One cleanup each |
| RT-03-06 | Cleanup runs twice, and runs with nothing pressed | Same final state, no error |
| RT-03-07 | Cleanup success from an old session, an old control epoch or with another ID | Ignored; the gate stays closed |
| RT-03-08 | Lock, stream loss and geometry change arrive one after another during one press | One cleanup request. All three causes are in the set next to `ReleasePending`. |
| RT-03-09 | Cleanup fails and control reconnects | The new epoch cleans up before `Ready`. Input never opens in between. |
| RT-03-10 | `UserStop` with a backend that never answers | `Disconnected` within 2 s, unconfirmed release reported |
| RT-03-11 | Displayed gate value for every pair of causes | Follows the priority; the open or closed result does not depend on it |
