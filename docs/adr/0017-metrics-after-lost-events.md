# ADR-0017: A failure of the metrics is not a failure of the connection

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4 (decisions D4 and D5). [The last section](#details-that-the-implementation-added) lists what the ruling did not say.
- Date: 2026-12-28
- Amended by: [ADR-0019](0019-errors-of-the-metrics-call.md) of 2026-12-28 (ruling B1). It replaces the row about `PermissionDenied`, `HardwareUnsupported` and `ProtocolMismatch` in the last section. The text below stays as it was accepted.
- Not ruled: the row about the video frame in the last section
- Amends: [ADR-0004](0004-control-contract-amendments.md), point 7
- Clarifies: [ADR-0005](0005-geometry-sources.md), points 7 and 8
- Classification: Contradiction between two accepted records

## Original requirement

ADR-0004, point 7, about lost events: "health, capabilities and metrics are read again", and if that fails, control is lost. ADR-0005, points 7 and 8: if the metrics cannot be refreshed, the old ones are never used again, relative commands go on, and nothing reconnects.

## Evidence of the conflict

After lost events, the first record ends the connection for a failure that the second one tolerates. Step S3 followed the first one everywhere (KI-25). It also reported both parts of a check as one result, so a failure of the metrics hid what the health part had found (CR-18).

## Decision

1. **ADR-0005 decides about the metrics, also after lost events.** Point 7 of ADR-0004 now reads: "Health and capabilities are read again. If that fails once, control is lost. The metrics are read again too, and ADR-0005 decides about their failure."
2. **One failure ends the snapshot.** An error, a missing or an invalid value and a timeout are the same. The old metrics are never used again, also not for a command that waits. No failure is counted, and nothing reconnects.
3. **What goes on** depends on the mode:

   | Mode | Without metrics |
   |---|---|
   | `Relative` | Everything. The metrics are not even read. |
   | `Absolute` | Nothing. `GeometryPending` stays. |
   | `Both` | Closed for one barrier, then relative commands. A position is refused. A scroll with a position never becomes one without. |

4. **Every check tries again.** Metrics that return start the barrier again, also if they are the same as before (KI-26). The snapshot of the barrier counts, and not the answer of the check.
5. **The health part counts by itself.** The state hears it before the metrics are read. Whatever happens to the metrics, a lock, a dead link and a lost authorization count at once, and no new command starts in between.

## Compatibility impact

The frozen `ControlBackend` does not change. `StateReading::metrics` is `None` after a failure, and there is one more event, `HealthChecked`. A backend whose metrics fail every second time closes input for one barrier each time.

If the metrics hang until the limit, a check needs 1,500 ms each time. On `Both`, movements then run for about 1,000 of every 2,500 ms.

## Alternatives considered

| Alternative | Why not |
|---|---|
| End the connection, as ADR-0004 says | A phone that is merely turning would cost a reconnect, and the next connection has the same problem |
| Keep the old metrics for some failures | A position could then land in the wrong place |
| Read health and metrics in two independent schedules | Two calls would wait for the same backend, and nobody would know which phone state they describe |

## Required regression tests

RT-05-31 and RT-04-26; CR-18, cases 1 to 12; KI-25; KI-26. `actor_metrics.rs`, `actor_lost_events.rs`, `actor_health.rs`, properties P6, P8 and P9.

## Details that the implementation added

| Detail | Reason |
|---|---|
| `TransportLost`, `AuthExpired`, `StaleSession` and `DeviceLocked` of the metrics call are about the connection or the phone, and count as such. That includes the reads of the barrier, also if a newer one has replaced them. | They say more than "no metrics". Step S3 dropped them, and input could open on a locked phone (CR-24). |
| `PermissionDenied`, `HardwareUnsupported` and `ProtocolMismatch` of the metrics call mean missing metrics only | A backend may be allowed to send input and not to read the size. **The ruling lists these kinds without saying which call it means, so the maintainer may want the stricter reading.** |
| Metrics that are lost need no new video frame. Metrics that changed do. | Nothing says that the picture changed, and a static screen sends no frame |
