# ADR-0016: When the control connection is checked, and who waits for whom

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4 (decisions D1, D2, D3, D7 and D8). Option B was accepted under conditions, and [the last section](#details-that-the-implementation-added) lists what the ruling did not say.
- Date: 2026-12-28
- Amended by: [ADR-0020](0020-what-goes-before-an-overdue-check.md) (point 7 during a gesture, `CheckIsDue`) and [ADR-0021](0021-evidence-after-the-limit.md) (answers from after the limit), both of 2026-12-28. The text below stays as it was accepted.
- Amended by: [ADR-0032](0032-the-check-that-completes-path-a.md) of 2027-01-01 (point 4, for the one check that completes path A).
- Ruled later, in Master Task 007.4.1: the wait during a held gesture is confirmed as a limit of the phase with a mock only (B2). The other rows of the last section are still details of the implementation.
- Amends: [ADR-0004](0004-control-contract-amendments.md), point 1
- Classification: Gap in an accepted record

## Original requirement

Specification 3.6: a heartbeat every 1,000 ms with a limit of 1,500 ms, and control is lost after three failures in a row. ADR-0004, point 1: no heartbeat while a command runs, and the count of failures pauses.

## Evidence of the conflict

- The limit is longer than the interval, so two checks could overlap.
- Commands come first. At 120 Hz there is one every 8.3 ms. A check that needs longer than the gap between two of them never ends, for as long as the user moves the mouse. A backend that hangs would never be found then.

## Decision

All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

1. **Schedule.** A check is due 1,000 ms after the start of the last one, but never before that one has ended. A connection that opens is checked at once. Nothing is caught up: after a pause of any length, one check is due.
2. **One at a time.** A check is the health check and then the metrics, with 1,500 ms for both together. It never overlaps with another call.
3. **Interruptions.** A command, a release, a disconnect, a connection or a stop interrupts a check. That is no failure and no success, and the check begins again from its start. **The time since when it is due does not change.** Only a check that has ended moves it.
4. **Failures.** Three failed checks in a row end the connection. The first two do not close input. Certain bad news counts at once: a locked phone, `connected = false`, `authenticated = false`, `TransportLost`, `AuthExpired`, `StaleSession`, `PermissionDenied`, `HardwareUnsupported`, `ProtocolMismatch`, and a reported disconnect. A check that has to **prove** something, after a connection or lost events, fails with its first failure. If it only says that the phone is locked, the next check still has to prove it.
5. **Only a good health check resets the count.** A command that succeeds does not.
6. **Abilities.** A newer capability revision means the same as `CapabilitiesChanged`: input closes, one cleanup, and a new check. An older one makes the check a failed one and replaces nothing.
7. **Patience.** A check that has been due for 1,000 ms goes before new commands and movements, unless a gesture is held.
   - No deadline is extended. What waits too long is `NotSent` and is never sent again.
   - The end of something pressed, a cancellation, a release, a disconnect and a stop never wait. They may still interrupt the check.
   - **While a gesture is held, its movements go on.** They live for 50 ms, and one that is lost ends the whole gesture. Holding them back for a check of 60 ms would cancel a drag that works.
   - No second gesture begins while one is held and a check has waited that long. It is refused as `CheckIsDue`.
   - If input closes meanwhile, it opens again only after a check.

## How long a check can wait

From the moment when it is due until it has an answer or has timed out:

| Part | At most |
|---|---|
| Patience | 1,000 ms. Commands may interrupt every check until then. |
| The command that runs then, or the gesture that is held | Its rest. **No limit exists for a gesture that the user never ends.** |
| A read of the geometry barrier that has begun | 1,500 ms. It takes the place of the running command, not of the patience, because it can begin just before the patience ends. |
| The end of a key that is held, for each of at most 32 keys | The command, **and the part of the check that it interrupts, up to 1,500 ms** |
| Releases, at most two | 1,000 ms each, and the same lost part of a check. The first can have begun before the patience ended, and input can open once more after it. After the second, input stays closed until the check. |
| The check itself | 1,500 ms |

Every timer adds its lateness. With nothing held and no release, the sum is the patience, the rest of one command or read, and the check. With commands of some milliseconds that is about 2,500 ms.

The sum is large if the user holds many keys and lets go of each one just before the check would have an answer: 16.3 s with ten keys and checks of 1.4 s, in virtual time. It is finite, because nothing new can be pressed meanwhile. A backend that hangs is found that much later.

News that make a running check useless, such as lost events, start another one. Each of the replaced ones still counts if it fails, so a backend that hangs is found after three of them. A backend that loses events all the time and answers slowly never proves anything, and input stays closed.

## Compatibility impact

No frozen interface changes. While a slow check runs after its patience has ended, commands wait. A backend that needs 1,499 ms for each check costs up to 1,500 ms in every 2,500 ms, and movements in that time expire. A backend that answers within some milliseconds costs nothing that can be noticed.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Commands always win | A user who moves the mouse switches the heartbeat off |
| A command that succeeds counts as a check | It says nothing about a lock, the metrics or the abilities |
| The patience also holds back the movements of a gesture | It cancels drags, see above |
| Input closes with the first failure | Safer, but one lost answer would interrupt the user. The specification says three. |

## Required regression tests

RT-04-01; the count for each outcome; 120 Hz for ten minutes with checks of 2 to 1,500 ms and one that hangs; the bound for movements, taps, keys, drags and overlapping gestures; one check after a sleep of ten minutes. `actor_heartbeat.rs`, `heartbeat.rs`, properties P1 to P5 and P11.

## Details that the implementation added

The maintainer has not ruled about these. Each is the safer or the simpler side, and none contradicts the rulings.

| Detail | Reason |
|---|---|
| `StaleSession` counts as certain bad news (point 4) | The backend works with another connection than the state. As the error of a command it means the same since S3. |
| `CapabilityChanged` and `UnsupportedOperation` from a check close input and ask for a new check. `InvalidArgument`, `InvalidSequence` and `StaleGeometry` count as one failure. | The first two mean the same as from a command. The others make no sense for a check without arguments. |
| The movements of a held gesture go on, so a check has no bound while the user holds one (point 7) | It follows from conditions 2 and 3 of the ruling: no deadline is extended, and no gesture that works is cancelled. **To be confirmed by the maintainer.** |
| If input closes while a check is overdue, it opens again only after a check (point 7) | Otherwise input that closes again and again would hold the check back |
| A good health part resets the count at once, also if its metrics are interrupted later | The question about the connection has been answered |
| An error or a timeout of a replaced check counts as a failure. A report counts for its bad news only, also if it is from another time. | Otherwise news could hide a backend that hangs. A backend that sends reports does not hang. |
| A check that is due waits for a running read of the barrier, but not after its patience | A backend that needs a second for a check would leave no time for the barrier |
| The refusal `CheckIsDue` for a second gesture | Found by the independent review: a finger and a button in turn held every check back. Both can have the same ID and are still two gestures. A key, a tap or a text during a gesture is not refused, because it has an end of its own. |
| The event `CapabilitiesChanged` always closes input, also if a check has adopted that revision already | The event wins over the number. It costs one more check. |
| Checks go on while a result is unknown or a release has failed | Otherwise nobody would notice that the connection is gone |
