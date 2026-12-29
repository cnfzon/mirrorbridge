# ADR-0023: Good evidence that was made in time and heard much later

- Status: Proposed
- Date: 2026-12-28
- Would amend: [ADR-0021](0021-evidence-after-the-limit.md), point 2
- Classification: Contract ambiguity

## Original requirement

ADR-0004, point 3, lets a finished answer count, however late it is heard. ADR-0021 asks only when a report was **made**.

## Evidence of the conflict

A check begins, the report is made after 5 ms, and the computer sleeps for ten minutes. When the actor wakes, the report is good: it is from this check and from within its limit. But it says how the phone was ten minutes ago. It resets the count of failures.

What limits the effect today: a check is due at once after the sleep, the picture has to prove itself again (ADR-0002), and events of the backend that were missed count as lost if the channel says so. On a relative backend without events, the old report is the only thing that speaks for the connection for the time of one check.

In the modes with positions, the health part of a check that is heard after the limit leaves no time for the metrics. So such a check never gives metrics, and the next one does.

## Proposed change

None yet. Options:

| Option | Effect | Price |
|---|---|---|
| A. As it is | Follows ADR-0004 to the letter | One old report can count after a sleep |
| B. A report also has to be younger than a limit when it is heard, for example 1,500 ms | An old report proves nothing | One more failure after each long pause of the process. Three pauses in a row end the connection. |
| C. A long gap between two turns of the actor asks for a new proof | Covers every kind of old evidence | A new rule for the clock, also for tests |

**Recommendation:** A until a real backend exists, then decide between A and C with measurements of sleep and resume on Windows `[VERIFY_ON_DEVICE]`.

**Direction of the maintainer, 2026-12-29 (Master Task 007.4.2). The status stays `Proposed`.** Option C is evaluated first, before a real backend: after a long suspend of Windows, or a long time in which nobody polled the actor, new positive evidence is required. It must never drop the real result of a command that finished, ignore a lock, a lost link or a lost authorization, send an `Unknown` command again, clear `ReleasePending`, or open input without new evidence. The [plan](../pre-device-safety.md#1-suspend-and-resume-adr-0023) has the design and the tests.

## Compatibility impact

None while it is proposed.

## Alternatives considered

Dropping every answer that is heard after the limit would also drop results of commands. That contradicts ADR-0004.

## Required regression tests

A sleep of 1 s, 10 s and ten minutes during a check, in three modes, with zero to two failures before, with and without events.
