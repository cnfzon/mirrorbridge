# ADR-0029: A target confirmation needs a picture of this sender

- Status: Proposed
- Date: 2027-01-01
- Would amend: [ADR-0002](0002-static-screen-liveness.md), point 5, and decision D2 of the [P1B-2 design](../phase-1b2-design.md#d2-device-continuity)
- Classification: Gap ([KI-44](../known-issues.md), [CR-59](../phase-1b3-integration-review.md#cr-59-a-second-sender))

The maintainer chose the strict direction on 2026-12-31 (Master Task 007.6.2, A3): no confirmation of the target before the first valid picture was really presented. This record works it out. **It is not accepted, and nothing of it is implemented.**

## Original requirement

- ADR-0002, point 5: "`TargetUnconfirmed` […] is set at session start and whenever the control backend, control device or mirrored device changes. How the user confirms the target is designed in P3 (SR-13). Until that exists, only the mock may clear it."
- D2: after a stream reconnect, the cause is set again unless the same device is proven.
- [ADR-0013](0013-user-confirmed-recovery.md), condition 5 and point 7: the question about the past needs a target that the user confirmed for the stream epoch and the control epoch of now.

None of them says what the user must have seen.

## Evidence of the gap

The state accepts a confirmation if its epochs are the current ones, control is connected and **a sender is connected**. It never asks for a picture. Observed on `5429b51` with the scripted reducer, in virtual time. `Relative`, `Absolute` and `Both` gave the same results in every row.

| # | Situation | Today |
|---|---|---|
| 1 | First sender of the session, no frame yet | Refused, but only by chance: control connects after the first picture, and the confirmation needs control |
| 2 | Frame received and not presented | As 1 in a new session, as 3 after a reconnect |
| 3 | **Reconnect, another sender without a proof, no picture of it** | **Accepted.** When its first picture comes, input opens at once. The user has never seen this phone before input is possible. |
| 4 | The old picture stays on the screen after a reconnect | The view says `NotShowing` as soon as the new sender is there. A confirmation counts for the **new** phone, and the user may still look at the old one. |
| 5 | First picture comes late, or not within 5,000 ms | As 3. After the limit, a new stream epoch makes the confirmation stale (ADR-0027). |
| 6 | First frame invalid: empty crop, or a size outside the frame | The frame is ignored. As 3. |
| 7 | Geometry pending, window minimized, no W4 record | Accepted. Right for the missing mapping, and wrong for a window that shows nothing. |
| 8 | Confirmation for an old stream or control epoch | Refused as stale |
| 9 | Control reconnects to the same target | The confirmation stays for the gate. The question about the past needs a new one. |
| 10 | Switch to another backend | The confirmation ends |
| 11 | Confirmation in one turn of the loop with the sender or its first frame | Refused. An answer has to fit the state before the turn, too. |
| 12 | Picture there, connection slow or dead | Accepted, and the gate stays closed by `StreamStale` |
| 13 | **Second sender in the same epoch, without a close** | **Ignored.** The confirmation stays and input stays open (CR-59). |
| 14 | **Path C in situation 3** | **The question appears and its answer ends the doubt while nothing is shown.** "This is the affected phone" was said about a phone that nobody saw. |

Failing tests: `ki_44_a_phone_without_a_picture_cannot_be_confirmed`, `ki_44_no_question_about_the_past_without_a_picture` and `cr_59_a_second_sender_needs_its_own_confirmation` in `crates/orchestrator/tests/open_findings.rs`.

No production code can create a `TargetConfirmation` today, so nobody is affected yet.

## Proposed change

### 1. What counts as seen

A picture of the sender counts as **seen** when `FramePresented` was accepted for a valid frame of the current stream epoch, after the newest `SenderConnected`. Receiving, decoding or keeping an old picture is not enough.

### 2. What a confirmation names

`TargetConfirmation` gets one more field, the **frame ID** of the picture that the window showed when the user confirmed. It counts only if all of this holds:

| Condition | Today |
|---|---|
| Session, stream epoch and control epoch are the current ones | Yes |
| Control is connected, and no switch is under way | Yes |
| The named frame is not older than the first valid picture of the sender that is connected now, and not newer than the last one presented | New |
| The table of ADR-0002 does not match rows 1 to 4 (dead, no picture, broken, slow) | New |
| The window has an area for the picture | New |

Otherwise it is ignored and counted. Nothing is kept for later: the user confirms again. The rule that an answer has to fit the state before **and** after its turn stays.

A static screen is no obstacle. The picture may be old, as long as no row from 1 to 4 matches. So a receiver without E1 and E2 can be confirmed as well (row 8).

### 3. A second sender without a close

`SenderConnected` while a sender is connected:

- **Without a proof,** the confirmation ends at once, with the 0 ms that [ADR-0015](0015-grace-time-of-unlisted-causes.md) gives a new sender. The pictures of the first sender do not count for it.
- **With a proof,** nothing changes.
- It does not move the limit of ADR-0027, as that record says.

The port contract of P2 should demand `TransportClosed` between two senders. This rule is for an adapter that fails to do so.

### 4. The state says when it is possible

The snapshot gets the newest frame ID that can be confirmed, or `None` with the reason. The window offers the button only beside that picture. So the window and the state never disagree, and the window needs no rule of its own.

### 5. Path C

No new condition. Condition 5 of ADR-0013 asks for a confirmation in the current epochs, and that now implies a picture. A second sender ends the confirmation and so withdraws the question. `Obstacle::NoPicture` gets the meaning of its name: today it only says that no sender is connected.

## Options

| | A. Only the window | B. The state asks for a picture | **C. B, and the confirmation names the picture** | D. Only when nothing else closes input | E. A second sender begins a new epoch |
|---|---|---|---|---|---|
| Situations 2 to 6 | Open in the state | Closed | Closed | Closed | Open |
| 13, second sender | Open | Closed, with point 3 | Closed | Closed, with point 3 | Closed |
| A click for the first phone arrives after the first picture of the second | Open | **Open** | Closed | **Open** | Closed |
| 14, path C | Open | Closed | Closed | **Path C can never begin,** because the doubt itself closes input | Open |
| Change | None | One condition | One field, one condition | Breaks ADR-0013 | The receiver starts again, and the user has to begin the mirroring again |
| If the window has a defect | Nothing stops it | Stopped | Stopped | Stopped | Partly |

**Recommendation: C.** A contradicts the direction of the maintainer, because it leaves the rule to one caller. B leaves the race in the third row. D makes path C impossible. E costs the user a new mirroring each time.

## Effect on other records

| Record | Effect |
|---|---|
| ADR-0002 | Point 5 gets the definition of point 1 and the rule of point 3. The table and the gate do not change. |
| ADR-0005 | None. A confirmation needs no mapping, so it is possible while `GeometryPending` is set. `Absolute` still waits for its transform afterwards. The three modes behave alike. |
| ADR-0012, ADR-0013 | The text stays. Condition 5 becomes stronger by itself, also for a pending release that the user confirms. |
| ADR-0015 | Its row for a new sender also covers a second one |
| ADR-0027 | None. The 5,000 ms do not move. |

## Compatibility impact

- **Code:** one field in `TargetConfirmation`, which only the feature `test-fixtures` can create, the ID of the first valid frame of the sender in the state of the stream, one new value in the snapshot. No frozen trait changes.
- **The inbox of the actor** keeps the first two senders of a turn and drops a third one. It has to keep one without a proof, or a change of the phone is lost.
- **Existing tests:** a throw-away version of option B ran against the 61 test programs that are no property tests. Four tests in three of them failed:
  - Two in `actor_together.rs` are right to fail. A new sender, a confirmation and a frame in **one** turn opened input, which the same events in three turns do not. That is the gap of option B that the frame ID closes. The other sequence showed the limit of the inbox above.
  - One in `recovery.rs` and the recorded trace in `scenarios.rs` connect a second sender without a close. They need the confirmation again.
  - The judge of the actor's properties does not know that a second sender ends a command. P6, P11 and P14 need that rule.
- **User:** no additional click. After a reconnect, the button appears with the first picture, which comes within 5 s or not at all. While the connection is slow, the button is off. A click that arrives in that moment has to be repeated.
- **Proof of the same device:** the confirmation stays as today, also before the first picture. The gate stays closed without a picture anyway.

## Open questions

| # | Question | Recommendation |
|---|---|---|
| 1 | Refuse in rows 1 and 4 (dead, slow)? The phone is the same, and the gate is closed anyway. | Yes. It costs a second click and keeps one simple rule: what the state does not trust, the user does not confirm. |
| 2 | Refuse while the window has no area? | Yes. Nothing is visible. |
| 3 | Does the evidence of the first sender (probes, frames) count for a second one? | No, but decide it with the port contract of P2. It needs a receiver to test it. |
| 4 | May the first frame of an epoch be one that needs other frames? The state accepts it today. | The port contract of P2 should forbid it. |

What an iPhone and a receiver really do when another phone connects is `[VERIFY_ON_DEVICE]` (M4). How the button looks, and what it says, belongs to P3 and P5 (SR-13).

## Required regression tests

Mock and virtual time, in all three modes unless a mode is named. Counted apart from the 122 contracts. "Refused" means: ignored, counted, `TargetUnconfirmed` stays, and nothing opens afterwards without another confirmation.

| ID | Situation | Expected |
|---|---|---|
| A29-01 | Sender connected, no frame, control connected (after a reconnect) | Refused. The first picture later does not open input. |
| A29-02 | Frame waits for the decoder, then for the renderer, and is not presented | Refused |
| A29-03 | Reconnect, old picture still on the screen, confirmation with its frame ID | Refused, before and after the new sender |
| A29-04 | First picture after 1 µs, 4,999,999 µs and never | Accepted only after the picture. Never: refused, and stale after the new epoch. |
| A29-05 | First frame with an empty crop, outside its frame, from the future, with a repeated ID | Refused until a valid one is presented |
| A29-06 | Frames missing since the first picture | Refused until the next valid picture |
| A29-07 | Barrier running; no W4 record; transform `Ambiguous` or `Invalid` | Accepted. `Absolute` stays closed by `GeometryPending`, `Relative` and `Both` open. |
| A29-08 | Window without an area, and with one again | Refused, accepted |
| A29-09 | Each row of the table of ADR-0002 | Rows 1 to 4 refused, 5 to 8 accepted |
| A29-10 | Static screen for one hour, probes answered | Accepted |
| A29-11 | Receiver without E1 and E2, old picture | Accepted, and input opens only while a fresh frame exists |
| A29-12 | Old stream epoch, old control epoch, old session | Stale, counted |
| A29-13 | Control reconnects to the same target; backend switch | The confirmation stays for the gate; it ends |
| A29-14 | Second sender without a proof, with open input, a waiting command, a running command and a held button | `TargetUnconfirmed` at once, one cleanup, nothing sent, the command follows ADR-0015 |
| A29-15 | Second sender with a proof | Nothing changes |
| A29-16 | Second sender, its first picture, then a confirmation with a frame ID of the first sender | Refused. With the new ID: accepted. |
| A29-17 | Confirmation, first frame and second sender in every order, alone and in one turn | Never less strict in one turn. No order confirms a phone without its picture. |
| A29-18 | Frame ID one before the first valid picture, equal to it, equal to the last one, one after it, `u64::MAX` | Refused, accepted, accepted, refused, refused |
| A29-19 | Path C after a reconnect, without a picture, with one, and with a second sender while the question is open | No question; question; question withdrawn, answer stale |
| A29-20 | The same for an obligation of ADR-0012 | The same |
| A29-21 | The value in the snapshot in all rows above | Equal to what the state accepts |
| A29-22 | The actor with the mock: reconnect, late picture, click before and after it | As A29-01 and -04 |
| A29-23 | Property: random events with several senders | Whenever input is open, a valid picture of the connected sender was presented before the confirmation that counts, or the same device was proven |
| A29-24 | Mutants: each new condition removed alone, the order of the two senders swapped, the flag kept across a sender, an epoch and a session | All killed |

A29-23 needs a judge of its own, which keeps its own list of senders, pictures and confirmations.
