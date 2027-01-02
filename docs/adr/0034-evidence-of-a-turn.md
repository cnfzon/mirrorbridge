# ADR-0034: When a picture shows a turn of the phone

- Status: Superseded by [ADR-0035](0035-no-input-from-a-picture-before-the-report.md) on 2027-01-01, before it reached `main`. Its decision is not in force. The rest of this page is unchanged, and one of its limits understates the risk, see there.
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

The first and the third come from the monotonic clock of this process ([KI-27](../known-issues.md)), so they can be compared. If a backend gives a time from the future, no picture that has arrived is later than that, so such a time never helps. A direction with such a time opens nothing either, but the state remembers what it said.

## Decision

A picture that arrived after the state had heard of every change counts as before. **That rule does not change**, with one exception on the safe side: after a picture has lost its chance (see below), the next one also has to be newer than what was heard until then.

A picture that arrived before also counts, **only** if all of this holds:

1. Since the last snapshot, the backend has reported exactly one change, on this control connection, and with the time at which it saw it. This report was the **first** sign of a change that came from the backend: no event was lost before it or beside it, none waited unread for a second, and no command had ended with `StaleGeometry`. A connection that has no snapshot yet has no such report at all, because nobody knows what happened while none was there.
2. In this stream epoch, the presented picture itself turned between portrait and landscape, and its visible part is neither empty nor square.
3. The first picture of the new shape arrived **after** the backend had seen the change. The same microsecond is not after. If a reading had already shown another phone, or something else had asked for a new picture, it also arrived after that.
4. No earlier report has used this turn of the picture. One turn explains one report. The first snapshot of a connection uses it up as well, because nobody knows what happened before.
5. The picture has the newest revision, and nothing has asked for a new one after the report.

It does not matter in which order the state hears of these things, or how much later. A report always ends the snapshot and starts the barrier, and all other conditions of the barrier stay: 50 ms of rest, two equal readings, the presentation, the stream eligibility and every check of ADR-0005, point 3.

**The size proves no half turn.** From one landscape direction to the other, or upside down, no shape changes. Condition 2 is not met, so such a turn needs a picture from after the report ([KI-31](../known-issues.md)). The picture never says which landscape direction it is. Only the two readings say that.

**A reading has no such time.** If a reading differs from the one before it, nobody knows when the phone changed. So it asks for another picture, as before, also if the picture on the screen has the right shape already. There is one exception, and it is as old as the barrier: the first reading of a barrier may differ from what was known before, if the picture turned to the same direction.

**Such a picture gives positions once.** It supports one barrier, and only if that barrier ends with two readings that fit it completely. In any other case, positions need a picture that arrived **after everything that the barrier has heard**:

- The readings do not fit the picture, because the window of the phone turns later or in steps, or they are too old for the barrier, or the metrics or the direction are missing. This is so for the relative part of `Both` as well.
- The barrier has begun and begins again for any reason: the window was resized, got another scaling or was minimized, the stream was not proven for a while, or the link ended.
- Only relative input opened with it, and the backend can do positions later.

The reason is always the same. The report explains one turn, and nobody can tell any more whether the phone has turned again since. The next barrier would take the direction of a second turn for the one of the picture.

**The state remembers every answer that it waited for,** from the barrier and from the checks of the connection, also if it cannot use that answer: the window is minimized, the value is too old or from the future, or the answer brings new abilities. Two of these answers show a second turn, and then the picture has lost its chance, if

- they have the same shape but are not equal, for example landscape left and landscape right, or
- the older one still is from the old window, although the turn had been known for 50 ms or more by then, from its picture or from its report.

It does not matter whether the report comes before or after them. A barrier that heard an incomplete answer before the report, or ended without a transform, has used the picture up too. Three things contradict nothing: metrics that came after their limit, because nobody knows when they were read, an answer that nobody waits for any more, because it changes nothing at all (P3 in `properties.rs`), and what another backend has said.

**Relative input depends on no direction,** so a backend that is only `Relative` may use such a picture again. It reads no geometry and does not wait.

## What stays closed

| Case | Why |
|---|---|
| The picture arrived before the backend saw the change, or at the same microsecond | It can be older than the change |
| Two changes since the last snapshot, lost events, an event that waited for 1,000 ms | One picture cannot show which change it belongs to |
| `StaleGeometry` from a command, or a reading that changed for no known reason | Nobody knows when the phone changed |
| The window of the phone turns later than its picture, and no report says so | The reading that shows it differs from the one before. It can also be a second turn that the picture does not show. |
| The first reading of the barrier is still the old one, and the second one is not | The same. Two readings that contradict each other are a change. |
| The picture counts by its turn, but a reading has no metrics or no direction, or the direction has no tested transform, also in `Both` | What is missing can hide a second turn. The next picture counts. |
| The picture counts by its turn, and two answers contradict each other, also if only one slow turn is the reason | Nobody can tell a turn in steps from two turns. The next picture counts. |
| The picture counts by its turn, and the window is resized, or the stream or the link is lost, between the first reading and the snapshot | The picture had its one chance, see above. On a static screen, positions wait for the next one. |
| A half turn, or left and right | The size cannot tell |
| A square picture, another crop or size of the same shape | It is no turn |
| The first picture of a stream | Nothing to compare it with |
| Another control connection | Its clock reading and its order belong to the old one. And the phone can have turned while nobody listened, so a report also counts only after the first snapshot of its own connection. |
| The picture is known but was not presented | The user does not see it |

## Limits

- **A window that turns later than its picture** needs another picture ([KI-59](../known-issues.md)). It did so before, too. The picture has to arrive after the last reading that did not fit. Before this ADR, one that arrived between the report and that reading could be enough, because no barrier had begun yet and nobody knew such a reading. In 130,000 random stories on both versions, input was closed at the end in 85 cases in which it had been open before, and open in 4,435 cases in which it had been closed.
- A first version of this ADR let such a reading "follow" its picture for 2,000 ms. The independent review disproved it: a turn and then a half turn look exactly the same, and the tap would have gone to the wrong end of the phone. So the rule is gone, and RT-02-05 counts such a window as a later change. Later versions let the picture count again after a barrier that had led to nothing, opened the relative part of `Both` without a direction, or forgot an answer that they could not use. The fifth to the eighth review disproved them: a half turn that nobody reported could hide in between, and then a tap went to the wrong end. Input had stayed closed in these cases before this ADR. That is why the picture counts for positions only once.
- **One turn can look like two.** If a check that is on its way answers in the middle of the turn, with the new size but the old rotation, or with the old window after 50 ms, the picture of the turn has lost its chance, and so has every other one that arrived before that answer. The same happens to one that arrived after the report but before the last answer of a barrier that began again, and after a phone was in portrait for a while with a backend that tells no direction there. The barrier then waits for the next picture, where the old rule sometimes opened at once. This is the price for not guessing. It only matters on a static screen that sends nothing at the end of the turn. `[VERIFY_ON_DEVICE]` with M4.
- **A second turn that the state has not heard of yet** ([KI-31](../known-issues.md)). If the phone turns once more before the barrier has read it, the snapshot can belong to a picture from before that turn, until the report or the next reading comes. That was possible before, and it is not more frequent now. In 100,000 random stories with the truth about the phone, 69 of 139,141 snapshots had the wrong end, and 71 of 129,276 before this change. 4 s after a turn, the two had the same 10 cases, in which the backend had lost or never sent the report, while input was open in 85,748 cases instead of 74,578. That comparison is a reviewer's own model (`review_r3_truth.rs`), which runs on both versions and is no part of the repository. `turn_properties.rs` counts the same thing in another way.
- **A half turn that nobody reports, seen by two readings of different barriers** (CR-68, [KI-62](../known-issues.md)). Within one barrier, two readings that contradict each other ask for a new picture. If the barrier begins again between them, because the window was resized or control connected again, the old report still explains the second one. That is older than this ADR and does not concern a picture that counts by its turn. The fourth review found it, and its [correction](../phase-1b3-corrections.md#cr-68-a-report-that-explains-two-readings) is proposed only.
- **A turn that the backend does not report.** [Real input at a position](../pre-device-safety.md) requires a backend that reports `GeometryChanged`, and the channel reports every event that it loses. If one turn is missing without a word and its picture was not presented, a half turn after it looks like the first change. Then a picture from between the two counts, although it shows the wrong end. Before this ADR, it only did so if it arrived after the report was heard. One heartbeat between the two turns, at most 1 s, is enough to prevent it. Nobody can find such a gap from the events. The same holds for a half turn without a report that comes after the picture, but **before the state has heard the new direction** from an answer that it waited for: within about 50 ms, within one heartbeat if no barrier can begin, or a little longer if the first answer was lost because its barrier had ended. Before this ADR, input stayed closed there. After that answer, no such half turn opens positions. `turn_once_properties.rs` checks that in 25,000 random stories, and it counts the others. `[VERIFY_ON_DEVICE]` for each real backend.
- **A picture that is still on its way.** If the phone turns twice within the delay of a picture, the picture of the first turn can arrive after the second change was seen. The old rule has the same limit, counted from the moment of hearing instead of seeing. `[VERIFY_ON_DEVICE]` M4 measures the delay.
- **A second sender in the same stream epoch** (CR-59, which waits for [ADR-0029](0029-confirmation-needs-a-presented-picture.md)). If its first picture has another shape than the last one of the first sender, that looks like a turn, and it could explain a report. Today the whole session then operates a phone that nobody confirmed, with or without a turn. So this needs the correction of CR-59 and no rule of its own.
- **More than four pictures wait in the inbox.** Of two with the same shape, the inbox drops the older one. So the first picture of the new shape can be missing, and a later one counts as the turn. A change that the backend saw between the two then belongs to it, although the picture had turned before. That needs five pictures and the report within one turn of the loop, and the picture still arrived after the change, so it is the limit above once more.
- **A backend clock that is behind** would date a change too early, and a picture from before the change could count. KI-27 requires the clock of the application from every adapter.
- It is a mock phase rule. No real backend and no receiver has been measured.

## Compatibility impact

None for backends and receivers. No contract, no wire format and no time limit changes. The state has private fields of its own for this, so the printed state differs. The recorded effects of `scenarios.rs` are the same as before.

## Alternatives considered

- **Compare every picture with the time at which the backend saw the change.** Simple, but a picture of the old landscape direction that is on its way would open input with taps at the wrong end of the phone.
- **Count a picture that is heard in the same transition.** The order of two queues would decide about safety.
- **Ask the sender for a new picture.** No such request exists in the receivers that were examined.
- **Wait longer, and then accept the picture.** Time proves nothing (ADR-0005, point 3).
- **Let a later reading follow its picture for a while.** See the first limit.

## Required regression tests

`turn_evidence.rs`: every order of report, revision and picture, in one batch and one after another with pauses of up to 480 ms, in all three modes; one microsecond before, the same and one after; a report that is read up to one second late, and later; every missing piece of evidence; a change that was known before the report; half turns; an impossible crop and a square; an expired stream; another connection and another stream; a second report; six turns in a row; a heartbeat that read the turn before the report; a report on a new connection; a window that turns later, a first reading that is still the old one, the half turn that looks like them, and the next picture after each of them; a window that turns in steps, and values that are missing for a moment, each with and without a next picture, in `Absolute` and in `Both`; a half turn behind such missing values, with and without a new connection; a `Both` backend without directions, whose relative part opens with the next picture and starts no other barrier after that; a link that ends with the second reading; a barrier that begins again after each kind of first reading, for four reasons; relative input after such a barrier; positions that a relative backend gets later, with and without a new connection; checks that see a second turn while the window is minimized, and while only relative input waits for its picture; a second turn after each kind of answer that nobody could use, among them one from the future and one from before the report; two directions, or a barrier without a direction, before the report; late metrics before the report and after it; what another backend said; a picture from the same microsecond as the last answer; two directions within one barrier; a stale command; and the actor with the mock, which hears the report and the picture in one turn. Where input opens, the tests check the transform of three points and a command that is dispatched.

`turn_properties.rs`: 100,000 random stories against the truth about the phone and its pictures. After the last turn of each, one more picture has to open input with the right geometry. `turn_once_properties.rs`: 25,000 random stories with resized and minimized windows, missing values, lost links, an unproven stream, slow answers and a half turn that nobody reports. `cr_67_…` in `open_findings.rs` runs with all tests now.
