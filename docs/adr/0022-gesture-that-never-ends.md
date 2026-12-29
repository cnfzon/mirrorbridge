# ADR-0022: A gesture that the user never ends

- Status: Proposed
- Date: 2026-12-28
- Would amend: [ADR-0020](0020-what-goes-before-an-overdue-check.md)
- Classification: Product decision, needed before the first test with a device

## Original requirement

Specification 3.6 wants control to be lost after three missed heartbeats. [ADR-0020](0020-what-goes-before-an-overdue-check.md) lets the movements of a held gesture go first and accepts that the check then has no bound.

## Evidence of the conflict

Virtual time, mock, button held, a movement every 8 ms, checks of 100 ms: no check ended in ten minutes. A backend that only answers questions was locked during such a drag, and nobody knew for 60 s. If the button rests, a check runs normally.

| Backend | During an endless moving drag |
|---|---|
| Reports all events | A lock, a lost link, a lost authorization and a turn count at once. Only a backend that hangs without a report stays unnoticed, and then the command that runs times out. |
| Knows a lock only from `health_check` | The lock stays unnoticed until the gesture pauses or ends, unless a command returns the error `DeviceLocked` |
| Can report neither a lock nor an orientation | Nobody finds out, also after the gesture. [ADR-0018](0018-evidence-of-an-unlock.md) keeps it away from general control. |

## Proposed change

None yet. The maintainer decides before the device phase.

| Option | Effect | Price |
|---|---|---|
| A. As it is | No drag is ever cut | No bound |
| B. A limit for the time in which a gesture may hold back a check, then a release | A bound that can be proven | It cancels a drag that works. The limit would be a new product rule. |
| C. One pause of the movements for a check that is known to be quick | Bound for backends that answer within less than the 50 ms of a movement | Slow backends stay without a bound |
| D. Only backends with events may offer gestures that are held | No blind drag for a lock | WDA has to prove it first `[VERIFY_ON_DEVICE]` |

**Recommendation:** measure the time of a check in M4 and P4 first. Then D as a condition for the capability, and C for the rest.

**Direction of the maintainer, 2026-12-29 (Master Task 007.4.2). The status stays `Proposed`.** Option D is evaluated first. A backend that cannot report events in a way that can be trusted has to show in another way that a held gesture is safe, and only then option C is considered. Until the timing of a real backend is measured, nobody may claim that a held gesture has a reliable upper limit. The schedule of the heartbeat does not change.

## Compatibility impact

None while it is proposed. B changes what the user sees. D changes which capabilities an adapter may declare, not the frozen trait.

## Alternatives considered

Extending the 50 ms of a movement is not an option: the maintainer has ruled that no deadline is extended for a check.

## Required regression tests

A bound for every input, including a button that never goes up; no cut below the limit; the three kinds of backends in the table.
