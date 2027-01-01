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

The state compared the arrival of the picture with the moment at which **it heard** of the turn. The phone turned, the backend saw it, and the only picture arrived 20 ms later. The state heard of both in one turn of its loop, and then the picture did not count, although it was from after the change. Nothing else comes on a static screen, so input stayed closed until the next picture, if there ever was one.

## Four times

| Time | Where it comes from | What it proves |
|---|---|---|
| The backend **saw** the change | `BackendEvent::observed_us`, monotonic | The phone had turned by then. It can have turned earlier, never later. |
| The state **heard** of it | The clock of the transition | Nothing about the phone |
| The picture **arrived** | `Frame::received_us`, monotonic | The phone showed it at that time or before |
| The picture was **presented** | The stream reports only presented pictures | The user can see it |

The first and the third come from the monotonic clock of this process ([KI-27](../known-issues.md)), so they can be compared. If a backend gives a time from the future, no picture that has arrived is later than that, so such a time never helps.

## Decision

A picture that arrived after the state had heard of every change counts as before. **That rule does not change.**

A picture that arrived before also counts, **only** if all of this holds:

1. Since the last snapshot, the backend has reported exactly one change, on this control connection, and with the time at which it saw it. This report was the **first** sign of a change that came from the backend: no event was lost before it or beside it, none waited unread for a second, and no command had ended with `StaleGeometry`.
2. In this stream epoch, the presented picture itself turned between portrait and landscape, and its visible part is neither empty nor square.
3. The first picture of the new shape arrived **after** the backend had seen the change. The same microsecond is not after. If a reading had already shown another phone, or something else had asked for a new picture, it also arrived after that.
4. No earlier report has used this turn of the picture. One turn explains one report.
5. The picture has the newest revision, and nothing has asked for a new one after the report.

It does not matter in which order the state hears of these things, or how much later. A report always ends the snapshot and starts the barrier, and all other conditions of the barrier stay: 50 ms of rest, two equal readings, the presentation, the stream eligibility and every check of ADR-0005, point 3.

**The size proves no half turn.** From one landscape direction to the other, or upside down, no shape changes. Condition 2 is not met, so such a turn needs a picture from after the report ([KI-31](../known-issues.md)). The picture never says which landscape direction it is. Only the two readings say that.

**A reading has no such time.** If a reading differs from the one before it, nobody knows when the phone changed. So it asks for another picture, as before, also if the picture on the screen has the right shape already.

## What stays closed

| Case | Why |
|---|---|
| The picture arrived before the backend saw the change, or at the same microsecond | It can be older than the change |
| Two changes since the last snapshot, lost events, an event that waited for 1,000 ms | One picture cannot show which change it belongs to |
| `StaleGeometry` from a command, or a reading that changed for no known reason | Nobody knows when the phone changed |
| The window of the phone turns later than its picture, and no report says so | The reading that shows it differs from the one before. It can also be a second turn that the picture does not show. |
| The first reading of the barrier is still the old one, and the second one is not | The same. Two readings that contradict each other are a change. |
| A half turn, or left and right | The size cannot tell |
| A square picture, another crop or size of the same shape | It is no turn |
| The first picture of a stream | Nothing to compare it with |
| Another control connection | Its clock reading and its order belong to the old one |
| The picture is known but was not presented | The user does not see it |

## Limits

- **A window that turns later than its picture** needs another picture ([KI-59](../known-issues.md)). That was so before CR-67 too. A first version of this ADR let such a reading "follow" its picture for 2,000 ms. The independent review disproved it: a turn and then a half turn look exactly the same, and the tap would have gone to the wrong end of the phone. So the rule is gone, and RT-02-05 counts such a window as a later change.
- **A second turn that the state has not heard of yet** ([KI-31](../known-issues.md)). If the phone turns once more before the barrier has read it, the snapshot can belong to a picture from before that turn, until the report or the next reading comes. That was possible before, and it is not more frequent now. In 100,000 random stories with the truth about the phone, 69 of 140,309 snapshots had the wrong end, and 71 of 129,276 before this change. 4 s after a turn, the two had the same 10 cases, in which the backend had lost or never sent the report, while input was open in 85,990 cases instead of 74,578.
- **A picture that is still on its way.** If the phone turns twice within the delay of a picture, the picture of the first turn can arrive after the second change was seen. The old rule has the same limit, counted from the moment of hearing instead of seeing. `[VERIFY_ON_DEVICE]` M4 measures the delay.
- **More than four pictures wait in the inbox.** Of two with the same shape, the inbox drops the older one. So the first picture of the new shape can be missing, and a later one counts as the turn. A change that the backend saw between the two then belongs to it, although the picture had turned before. That needs five pictures and the report within one turn of the loop, and the picture still arrived after the change, so it is the limit above once more.
- **A backend clock that is behind** would date a change too early, and a picture from before the change could count. KI-27 requires the clock of the application from every adapter.
- It is a mock phase rule. No real backend and no receiver has been measured.

## Compatibility impact

None for backends and receivers. No contract, no wire format and no time limit changes. The state has three new private fields and one that is replaced, so the printed state differs. The recorded effects of `scenarios.rs` are the same as before.

## Alternatives considered

- **Compare every picture with the time at which the backend saw the change.** Simple, but a picture of the old landscape direction that is on its way would open input with taps at the wrong end of the phone.
- **Count a picture that is heard in the same transition.** The order of two queues would decide about safety.
- **Ask the sender for a new picture.** No such request exists in the receivers that were examined.
- **Wait longer, and then accept the picture.** Time proves nothing (ADR-0005, point 3).
- **Let a later reading follow its picture for a while.** See the first limit.

## Required regression tests

`turn_evidence.rs`: every order of report, revision and picture, in one batch and one after another with pauses of up to 480 ms, in all three modes; one microsecond before, the same and one after; a report that is read up to one second late, and later; every missing piece of evidence; a change that was known before the report; half turns; an impossible crop and a square; an expired stream; another connection and another stream; a second report; six turns in a row; a window that turns later, a first reading that is still the old one, and the half turn that looks like them; two directions within one barrier; a stale command; and the actor with the mock, which hears the report and the picture in one turn. Where input opens, the tests check the transform of three points and a command that is dispatched.

`turn_properties.rs`: 100,000 random stories against the truth about the phone and its pictures. `cr_67_…` in `open_findings.rs` runs with all tests now.
