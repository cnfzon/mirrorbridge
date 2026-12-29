# ADR-0019: What an error of the metrics call means

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4.1 (ruling B1). [The last section](#details-that-the-ruling-did-not-name) lists what the ruling left to the implementation.
- Date: 2026-12-28
- Amends: [ADR-0017](0017-metrics-after-lost-events.md), its additional detail about `PermissionDenied`, `HardwareUnsupported` and `ProtocolMismatch`, and the words "an error" in point 2
- Clarifies: [ADR-0005](0005-geometry-sources.md), point 7
- Classification: Correction of an accepted record

## Original requirement

Specification 2.5 gives every error kind a meaning. ADR-0005, point 7: if the metrics cannot be refreshed, the old ones are never used again, relative commands go on, and nothing reconnects.

## Evidence of the conflict

ADR-0017 treated every error of `device_metrics` that is not about the link, the authorization or the lock as "no metrics". So a backend that answered `HardwareUnsupported` or `ProtocolMismatch` kept receiving relative commands in the mode `Both`, although specification 2.5 disables such a backend (CR-33, reproduced).

## Decision

The kind of an error decides, and not the call that found it. "Metrics" below means the call from a heartbeat, from a check that has to prove something, from the geometry barrier, and from a barrier that a newer one has replaced.

| Kind | Meaning for the metrics call | Next automatic step |
|---|---|---|
| `AuthExpired` | `Unauthorized`. A good heartbeat never clears it. | None. Only the user. |
| `PermissionDenied` | Control is `Failed`. Nothing in the contract says that only the metrics are meant. | None. Only the user. |
| `HardwareUnsupported`, `ProtocolMismatch` | Control is `Unsupported` | None. Only the user. |
| `TransportLost`, `StaleSession` | The connection is over. `StaleSession` is also reported as a defect. | One attempt is requested |
| `DeviceLocked` | The phone is locked, at once, also from a read that was replaced | The next heartbeat asks again |
| `CapabilityChanged` | Input closes, and a check reads the abilities | That check |
| `UnsupportedOperation` | Only the metrics are missing (ADR-0005) | The next heartbeat asks again |
| `Transient`, `Timeout`, `Cancelled`, `Internal` | The same | The same |
| `InvalidArgument`, `InvalidSequence`, `StaleGeometry` | The same. A question without arguments, order or position cannot cause them. | The same |
| `None` or a senseless value | The same | The same |

The code lists every kind without a default branch, so a new one needs a decision.

Whatever only the user can solve also counts if the connection ended in the same moment, because the next connection could not work either. An answer of an old control epoch never changes a newer connection.

## Compatibility impact

The frozen `ControlBackend` does not change. **A backend that may send input but not read the size must answer `UnsupportedOperation` or `Ok(None)`, and not `PermissionDenied`.** If a platform cannot tell the two apart, a new field or kind needs an ADR of its own.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Only the metrics are missing, as before | Commands go on to a backend that has said that it cannot work |
| Close positions only, for `PermissionDenied` | It assumes a limited permission that no type expresses |

## Required regression tests

`actor_metrics_errors.rs`: 16 kinds, both modes with positions, four sources, with and without events; an old connection; a doubt and a pending release; a command, a stop, another backend and a disconnect in the same batch. Property S1.

## Details that the ruling did not name

| Detail | Reason |
|---|---|
| `CapabilityChanged` during a proof does not end the connection. The next heartbeat has to prove it. | The connection works. Ending it would connect again and again for as long as the abilities change. If the health part itself never ends, three failures in a row end the connection. |
| No read of the barrier that still waits is made after an error that needs the user | Its answer could change nothing |
