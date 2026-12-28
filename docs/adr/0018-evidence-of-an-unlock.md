# ADR-0018: What proves that the phone is unlocked

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4 (decision D6 and ruling B3). [The last section](#details-that-the-implementation-added) lists what the ruling did not say.
- Date: 2026-12-28
- Ruled later, in Master Task 007.4.1 (B3): the core of this record, and the row about new abilities in the last section. A new revision never ends a lock itself. The check that it asks for may, under the conditions of point 4 and with everything else that opening input needs.
- Not ruled: the other rows of the last section
- Amends: [ADR-0003](0003-input-gate-and-release.md), the closing cause `DeviceLocked`
- Classification: Gap in an accepted record

## Original requirement

ADR-0003: `DeviceLocked` ends after an unlock was reported and a health check has passed.

## Evidence of the conflict

Some backends report no events. Some cannot tell in a health check whether the phone is locked: `HealthReport::device_locked` is `None`. ADR-0003 does not say what ends a lock then.

## Decision

1. **Without evidence, a lock never ends by itself** in the session.
2. `None` is never "unlocked".
3. These prove nothing: the name of the device, a connection that succeeds, a new choice of the target, a command that succeeds, and a health check that is good but does not mention the lock.
4. Evidence counts only from the same session, connection, target and request, and only if it is **newer than the lock**. A health report has to be made after its check began and not later than now.
5. What ends a lock:

   | Backend | Evidence |
   |---|---|
   | Reports events | The reported unlock, and then a check that passes and does not say "locked" |
   | Reports events, and the check has to prove something: after lost events, a new connection or new abilities | A check that begins after the lock and says "unlocked" |
   | Reports no events | A check that began after the lock and says "unlocked". Every heartbeat asks. |
   | Reports no events and cannot tell | Nothing in this session |

6. A phone that was left while locked stays locked for the session until such evidence exists (KI-27, KI-28).
7. A lock always counts, whoever says it and however late: also from a check or a read that a newer one has replaced.

## Compatibility impact

No frozen interface changes. A backend that can neither report nor answer keeps input closed after the first lock. **Such a backend must not be offered for general control without another ruling.** KI-27 and KI-28 need a decision before P4.

## Alternatives considered

| Alternative | Why not |
|---|---|
| A good heartbeat ends the lock | A backend can be healthy on a locked phone |
| Ask the user | It would be a second way to confirm the target. It can be proposed for P4. |
| End the lock with a new connection | A new connection says nothing about the screen |

## Required regression tests

`only_evidence_ends_a_lock`, `an_older_report_ends_no_lock`, `cr_16_a_lock_without_events_waits_for_a_heartbeat_that_can_tell`, CR-18 cases 7, 8, 11 and 12, properties P6 and P7.

## Details that the implementation added

| Detail | Reason |
|---|---|
| If a backend reports events and has not reported the unlock yet, "unlocked" in a heartbeat alone does not end the lock | Its own report has to follow, or it is lost, and then the second row applies. **A backend that has a channel but never reports an unlock stays closed until `RetryControl` or another check that has to prove something.** |
| New abilities also ask for such a check, although they have nothing to do with the lock | As since S3. The answer is explicit and newer than the lock, so it is evidence by point 4. To demand the reported unlock here too is possible and keeps input closed for longer. **To be confirmed by the maintainer.** |
| A lock and an unlock were both reported while a call ran, and the call says "locked" | Nobody knows which was first. The lock counts, and a new check finds out. If that check cannot tell, the phone has to be locked and unlocked once more (KI-29). |
| An unlock is reported and no lock is known, or the same unlock again | It means nothing, and a running check goes on. Otherwise a backend that repeats its report could hold every check back. |
| The health check answers with the error `DeviceLocked` | The same as a report that says "locked". The connection works and stays, and the next check asks again. |
| A backend without events refuses a release or a connection because the phone is locked | The connection ends and asks for a new one. Nobody waits for a report that cannot come. S5 decides how often it tries. |
