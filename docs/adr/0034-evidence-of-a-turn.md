# ADR-0034: When a picture shows a turn of the phone

- Status: Accepted
- Accepted: 2027-01-01, under the maintainer's authorization in Master Task 007.6.3, ruling B6
- Date: 2027-01-01
- Clarifies: [ADR-0005](0005-geometry-sources.md), points 3, 4 and 7, [ADR-0002](0002-static-screen-liveness.md), RT-02-05, and condition 3 of D3 in the [design record of P1B-2](../phase-1b2-design.md)
- Classification: Gap between accepted records. Finding CR-67.

The rule was tested with the mock and virtual time only. Whether an iPhone sends one picture after a turn, and when, is `[VERIFY_ON_DEVICE]` (M4).

## Original requirement

After a turn, the barrier needs a picture from after the change (D3, condition 3). One such picture is enough on a static screen with a healthy sender (RT-02-05).

## Evidence of the conflict

The state compared the arrival of the picture with the moment at which **it heard** of the turn. The phone turned, the backend saw it, and the only picture arrived 20 ms later. The state heard of both in one turn of its loop, and then the picture did not count, although it was from after the change. Nothing else comes on a static screen, so input stayed closed for ever. The same happened when the window of the phone turned a little later than the picture, and when the first reading of the barrier was still the old one.

## Four times

| Time | Where it comes from | What it proves |
|---|---|---|
| The backend **saw** the change | `BackendEvent::observed_us`, monotonic | The phone had turned by then. It can have turned earlier, never later. |
| The state **heard** of it | The clock of the transition | Nothing about the phone |
| The picture **arrived** | `Frame::received_us`, monotonic | The phone showed it at that time or before |
| The picture was **presented** | The stream reports only presented pictures | The user can see it |

The first and the third come from the monotonic clock of this process, so they can be compared. A time that is later than the transition comes from another clock and is not used.

## Decision

A picture that arrived after the state had heard of every change counts as before. **That rule does not change.**

A picture that arrived before also counts, **only** if all of this holds:

1. Since the last snapshot, the state has heard of exactly one change, on this control connection, and it has the time at which the backend saw it. Nothing was lost, and nothing waited unread for a second.
2. In this stream epoch, the presented picture itself turned between portrait and landscape, and its visible part is neither empty nor square.
3. The first picture of the new shape arrived **after** the backend had seen the change. The same microsecond is not after.
4. No earlier report has used this turn of the picture. One turn explains one report.
5. The picture has the newest revision, and nothing else asked for a new one.

It does not matter in which order the state hears of these things, or how much later. A report always ends the snapshot and starts the barrier, and all other conditions of the barrier stay: 50 ms of rest, two equal readings, the presentation, the stream eligibility and every check of ADR-0005, point 3.

**The size proves no half turn.** From one landscape direction to the other, or upside down, no shape changes. Condition 2 is not met, so such a turn needs a picture from after the report ([KI-31](../known-issues.md)). The picture never says which landscape direction it is. Only the two readings say that.

### A reading that follows its picture

Without a report, or beside it, a reading can still be from before the turn. Until now, a later reading that differed always asked for another picture. It no longer does, if all of this holds:

1. The answer has the size of the window, and every value that changed went from the shape before the turn of the picture to the shape after it.
2. The call that brought the new value began after the first picture of the new shape had arrived, and less than 2,000 ms after it. `[ASSUMPTION]` That is twice the interval at which a backend without events is read (ADR-0005, point 4).

Then the barrier starts again with the same picture, and two new readings have to agree. Any other change, back or between two directions, needs a new picture as before. Metrics that came after the limit of their read have no time of their own, so they stay under the old rule ([ADR-0021](0021-evidence-after-the-limit.md)).

## What stays closed

| Case | Why |
|---|---|
| The picture arrived before the backend saw the change, or at the same microsecond | It can be older than the change |
| Two changes since the last snapshot, lost events, an event that waited for 1,000 ms | One picture cannot show which change it belongs to |
| `StaleGeometry` from a command, or a reading that changed for no known reason | Nobody knows when the phone changed |
| A half turn, or left and right | The size cannot tell |
| A square picture, another crop or size of the same shape | It is no turn |
| The first picture of a stream | Nothing to compare it with |
| Another control connection | Its clock reading and its order belong to the old one |
| The picture is known but was not presented | The user does not see it |

## Limits

- **A picture that is still on its way.** If the phone turns twice within the delay of a picture, the picture of the first turn can arrive after the second change was seen. Input could then open with a picture that is too old, until the next one arrives. The old rule has the same limit, counted from the moment of hearing instead of seeing. `[VERIFY_ON_DEVICE]` M4 measures the delay.
- **The picture of a half turn is lost** and the backend has no event for it, within 2,000 ms after a turn that the picture did show. Then the reading follows its picture, and the old one stays. Before, the same could happen within the barrier of that turn. A backend that reports its changes is not affected.
- It is a mock phase rule. No real backend and no receiver has been measured.

## Compatibility impact

None for backends and receivers. No contract, no wire format and no existing time limit changes. The 2,000 ms are new. The state has three new private fields, so the printed state differs. The recorded effects of `scenarios.rs` are the same as before.

## Alternatives considered

- **Compare every picture with the time at which the backend saw the change.** Simple, but a picture of the old landscape direction that is on its way would open input with taps at the wrong end of the phone.
- **Count a picture that is heard in the same transition.** The order of two queues would decide about safety.
- **Ask the sender for a new picture.** No such request exists in the receivers that were examined.
- **Wait longer, and then accept the picture.** Time proves nothing (ADR-0005, point 3).

## Required regression tests

`turn_evidence.rs`, each in all three modes: every order of report, revision and picture, in one batch and one after another with pauses of up to 480 ms; one microsecond before, the same and one after; a report that is read up to one second late, and later; every missing piece of evidence; half turns; an impossible crop; an expired stream; another connection and another stream; a second report; six turns in a row; a window that turns later; a first reading that is still the old one; a window that goes back; two directions within one barrier; and the actor with the mock. Where input opens, the tests check the transform of three points and a command that is dispatched.

`turn_properties.rs`: 100,000 random stories against the truth about the phone and its pictures. `cr_67_…` in `open_findings.rs` runs with all tests now.
