# ADR-0029: A target confirmation needs a picture of this sender

- Status: Proposed
- Date: 2027-01-01
- Would amend: [ADR-0002](0002-static-screen-liveness.md), point 5, and decision D2 of the [P1B-2 design](../phase-1b2-design.md#d2-device-continuity)
- Classification: Gap ([KI-44](../known-issues.md), [CR-59](../phase-1b3-integration-review.md#cr-59-a-second-sender))

The maintainer chose the strict direction on 2026-12-31 (Master Task 007.6.2, A3): no confirmation of the target before the first valid picture was really presented. This record works it out. **It is not accepted, and nothing of it is implemented.**

On 2027-01-01 the maintainer supported option C in principle and kept the record `Proposed` (Master Task 007.6.3, C1): a range of frame IDs does not prove that a picture was shown. The [supplement](#supplement-the-proof-that-a-picture-was-shown) replaces the frame ID of point 2. Where the two differ, the supplement is the proposal.

Later on the same day the maintainer confirmed the **direction** of that supplement, a generation of the source together with a receipt of the presentation (Master Task 007.6.3.1, C6). The record stays `Proposed`. The meaning of acceptance in the core has to be settled before step 3 of P1B-4, and the real contract of the port together with P2.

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

## Supplement: the proof that a picture was shown

Added on 2027-01-01 under Master Task 007.6.3, C1. `Proposed`, not implemented.

### What is wrong with a frame ID

1. **A range proves nothing about its inside.** Frames 10 and 12 were presented, and 11 was dropped by the renderer. A confirmation that names 11 passes "not older than the first, not newer than the last". The contract never promised that every frame is presented.
2. **The state does not hear of every presented picture.** The inbox keeps few of them, so a list of the last IDs refuses good clicks on a moving picture and still needs a limit.
3. **A bare ID names no phone.** IDs increase within a stream epoch. Nothing says what a receiver does when a second sender connects in the same epoch: it can count on or begin again. A late picture of the first sender can also be presented after the second one has connected. Today's `Frame` has no field that tells the two apart, so the state would take it for a picture of the new phone.

### What is proposed instead

**A. The receiver numbers its senders.** `SenderConnected`, every frame, every probe report and every periodic message carry a **source generation**. It begins with 1 in each stream epoch and goes up by one with each sender that connects, whether the old one was closed or not. The receiver takes it from the connection that the bytes came through, never from an address, a name or a size. A receiver that cannot do that has to report `TransportClosed` between two senders, which ends the epoch. It then has one sender in each epoch and always sends generation 1. If it does neither, it does not fulfil the port contract of P2. Within one generation, frame IDs increase. Across generations they say nothing.

**B. The renderer gives a receipt.** When a frame was really presented, the renderer creates a `PresentationReceipt`: session, stream epoch, source generation, frame ID and time. It has no public constructor, like `TargetConfirmation` today, and only the code that presents can make one. So no receipt for frame 11 exists, and nobody can compute one. `FramePresented` carries the same receipt to the state.

**C. The window hands over the receipt of the picture that was on the screen when the user clicked.** `TargetConfirmation` holds that receipt and the control epoch that the window showed beside it. It counts only if all of this holds, before and after the turn in which it is heard:

| Condition | Against |
|---|---|
| The session, the stream epoch and the source generation of the receipt are the current ones | Another phone, an old stream, a late picture, IDs that begin again |
| The control epoch is the current one, control is connected, and no switch is under way | Another controlled phone |
| The table of ADR-0002 does not match rows 1 to 4 | A picture that nobody trusts any more |
| The window has a visible area | A click that did not come from a visible picture |

The ID in the receipt is not compared with other IDs. It is there for the diagnostics.

**What stays bounded:** one receipt in a confirmation, one generation and one first picture in the state. No list grows, and no history is searched.

**What the receipt does not prove.** It proves that the renderer handed the picture over for presentation. Whether the user looked at it, and whether another window covered it, nobody can know. Whether "presented" means the call or the moment on the glass belongs to P2. `[VERIFY_ON_DEVICE]`

### The special cases

| Case | Rule |
|---|---|
| A late picture of an old generation, received but not presented | Ignored and counted. It is no evidence for the liveness, the geometry or a confirmation of the new sender. |
| A late picture of an old generation that **was presented** | The same, and the eligibility is `None` from then on, because the user sees another phone than the one that would be operated. So input closes with `StreamStale`, and one cleanup follows. It ends with the next presented picture of the current generation. |
| Three senders in one turn | The inbox keeps the newest generation, how many senders connected since the last turn, and whether **every** one of them came with a proof that it is the phone before it. One without a proof is enough to end the confirmation. So the place for a second sender is replaced by a count and a flag, and nothing can be dropped unseen. |
| A number that jumps | It goes up by more than the senders that were reported. So one of them was never reported, and the newest counts as a sender without a proof. Three reported senders that all have a proof are no jump. |
| A confirmation and a new sender in one turn | Refused in either order, because it has to fit the state after the turn |
| The window has no visible area | Refused. Minimized or empty at the moment of the click counts, not when it is heard: the window makes no confirmation then. The state also refuses if the area is gone when it hears of it. |
| A new sender with a proof | The **confirmation** stays. The evidence does not: the new generation begins without a picture and without a probe, like a new epoch. So input closes until its first valid picture was presented, and for an absolute position until the barrier has ended. A click that is on its way names the old generation and is refused. It costs one more click and keeps one rule. |
| Probes and messages of the sender before | Requested probes end, their answers are ignored by ID, and periodic messages need the generation, because they have no ID. |
| The IDs of the frames and the geometry | The rule that an ID has to increase begins again with each generation. The first sender's snapshot ends, the geometry epoch goes up, and the barrier needs a presented picture of the new generation. |
| The question of path C is on the screen | A new generation without a proof ends the confirmation, and with it the question. An answer to it is stale. |
| The question was answered, and the release or the check still runs | The check after the answer already needs the confirmation of now (ADR-0013, point 7). Without it the answer is used up, and the doubt stays. |
| No generation at all, for example from an adapter of today | No confirmation is possible. Nothing may guess from an ID, a size or a picture which phone it is. |

### Alternatives for the proof

| | Range of IDs | The last N IDs | A token of the state for the first picture | **Receipt** |
|---|---|---|---|---|
| Frame 11 that was never shown | Accepted | Refused, if the state heard of 10 and 12 | Not noticed | Cannot be named |
| The user still sees the picture of the old phone | Accepted, if the IDs fit | The same | Accepted, because the token is about the state and not about the screen | Refused |
| Moving picture, and the state heard only the newest frame | Good clicks are refused | Good clicks are refused | Accepted | Accepted |
| Memory | 2 IDs | N IDs | 1 token | 1 receipt |

### Check by a model

A separate model, which uses no code of the product, went through every order of up to 8 steps: another sender, a picture that is presented, one that is not, a late one of the old sender, a click, and a turn of the state. Each was run with IDs that count on and with IDs that begin again, and with a window that names the right picture and one that wrongly names the newest picture that arrived.

| Rule | Window names the picture on the screen | Window names the newest one that arrived |
|---|---|---|
| Range of IDs | 11,906 to 14,327 clicks wrongly accepted, for example: new sender, late picture, click | 7,104 to 9,332 |
| Range with the generation | 0, and 6,878 good clicks refused | 616, and 5,765 good ones refused |
| Last 4 IDs with the generation | 0, and 7,094 good clicks refused | 242, and 5,961 good ones refused |
| Receipt | **0, and no good click refused** (30,377 accepted) | **0, and no good click refused** (23,833) |

The generation removes the mistakes about the phone, and only the receipt also removes the pictures that were never shown. This is a check of the idea and **no test of an implementation**. The counts depend on the steps that were chosen. "No good click refused" holds for clicks that the state hears after the turn with the first picture of the sender. If it hears both in one turn, the click is refused, because it has to fit the state before the turn as well.

### What the receipt leaves open

Two independent reviews (AI, no human review) looked for gaps in this supplement. The second one found ten places in which the first answers contradicted each other or left something out, and they are corrected here. These points need an answer before an implementation:

| # | Gap | Proposed answer |
|---|---|---|
| 1 | **Somebody clicks for the picture that was there a moment ago.** The receipt names the picture at the click, and the user reacts some tenths of a second later. | The button becomes active only after pictures of this generation have been on the screen for a minimum time. The window alone is not enough for that: the confirmation carries the time of the click, and the state checks it against the time at which the first picture of this generation was presented. The value is `[ASSUMPTION]` and a question for the maintainer. |
| 2 | **A late picture of the old phone is really presented** after the new one has connected. Ignoring it as evidence is not enough: the user now sees the old phone and would operate the new one. | The renderer does not present a picture of an older generation. If it reports one, input closes, see the special cases. **Without this rule, the supplement must not be built.** |
| 3 | **The control epoch in a confirmation is the word of the window.** A window that reads it only at the time of sending confirms a phone that the user never saw beside the picture. | The window takes picture and control epoch together from one snapshot, and the confirmation names the revision of that snapshot. The state remembers one number: the revision of the first snapshot that showed the current stream epoch, generation and control epoch together. An older revision is refused. |
| 4 | **The private constructor.** Rust hides a constructor within one crate. The renderer, the contracts and the state are different crates, so somebody has to be able to make a receipt. | One owned capability to present, created once at the start and given to the renderer. Other code has none. If the renderer is built again, the old one gives it back when it has ended, and the new one gets it. Two renderers never have it at once. It is a protection against mistakes and not against an attack. |
| 5 | The generation of a receipt | Copied from the frame that was presented, never from what the state thinks is current |
| 6 | An old receipt of the same generation, or from before the renderer was rebuilt | Valid, because the phone is the same. The liveness conditions decide about the rest. |
| 7 | **Other events without a generation:** `GeometryRevised`, `FramesMissing` and `TransportClosed` of the old sender | They are about a sender, so they need it too. Otherwise a late `TransportClosed` of the old sender ends the new one, and a late revision asks the barrier for a picture that never comes. `Fatal`, `PipelineChanged` and `PipelineReported` are about the receiver, the decoder or the renderer. They have no generation and count whichever sender is there. |
| 8 | Receivers that number their probes themselves | The answer needs the generation, as a periodic message does |
| 9 | What the state remembers about the picture: its shape and its newest revision | Forgotten with each new generation |

### What this needs

- A field in the port contract of P2, and a receiver that can fill it. Whether the candidates can tell two senders apart is `UNVERIFIED`.
- A decision whether the receipt is a type of `contracts` or of the renderer. It must not make `stream` and `control` depend on each other.
- The option "a second sender always begins a new epoch" stays possible as the fallback of A. It costs the user a new start of the mirroring.

### More regression tests

A29-01 to A29-24 stay as they are. Where they say "frame ID", a receipt with that ID is meant. "Nothing changes" in A29-15 is about the confirmation. A29-18 then tests that no receipt can be made for an ID that was not presented.

| ID | Situation | Expected |
|---|---|---|
| A29-25 | Second sender in the same epoch, and its frame IDs begin again with 1. Click with a receipt of the first sender whose ID also exists for the second. | Refused. With the receipt of the second: accepted. |
| A29-26 | The same with IDs that count on | The same |
| A29-27 | A late picture of the first sender arrives after the second one has connected, and is not presented; before and after the first picture of the second | No evidence, no geometry, no confirmation. No receipt exists. |
| A29-28 | Three senders between two turns: no proof at the first, the second or the third, and proofs at all | The confirmation ends, except in the last case, which is no jump of the number |
| A29-29 | The same with open input, and with a command that runs | Input closes in this turn, one cleanup |
| A29-30 | Confirmation and new sender in one turn, both orders, with and without a proof | Refused in all four |
| A29-31 | Minimized, covered, area of zero, monitor removed, at the click and at the hearing | Refused if the window has no area at one of the two. Covered: documented limit. |
| A29-32 | New sender with a proof, click on its way with the old generation, its first picture, then a new click | The confirmation stays, input closes until the first picture, the first click is refused, the second accepted |
| A29-33 | Probe of the first sender, requested, sent and answered before and after the second one connects | Never evidence for the second |
| A29-34 | Periodic message of the first sender after the second one connected | The same |
| A29-35 | The question of path C is shown, and then a second sender comes; the answer in the same turn and later | Question withdrawn, answer stale, the doubt stays |
| A29-36 | The question was answered; the second sender comes before the release, during it, after it, and during the check | The answer is used up, the doubt stays |
| A29-37 | The same with a proof of the same phone | The confirmation stays. The check of path C waits for the first picture of the new generation and then goes on. |
| A29-38 | Frames 10 and 12 presented, 11 received and dropped; click while 10 is on the screen and the state has heard of 12 only | Accepted with the receipt of 10. No receipt for 11 exists. |
| A29-39 | A receiver without generations, and one that always sends 1 and ends the epoch between two senders | No confirmation is possible, with the reason in the snapshot; works as today |
| A29-40 | Generation that goes back, stays or jumps | Back: ignored. The same number twice: a defect of the adapter, treated as a new sender without a proof. Up by more than the senders that were reported: the same. |
| A29-41 | A picture of the old generation is presented while input is open for the new one, before its first picture, and while path C asks | `StreamStale` at once, one cleanup, no question. It opens only with a presented picture of the current generation. A receipt of the old one is refused. |
| A29-42 | `GeometryRevised`, `FramesMissing` and `TransportClosed` of the old generation after the new sender; `Fatal`, `PipelineChanged` and `PipelineReported` at the same time | The first three are ignored and counted. The others count as today. |
| A29-43 | The first picture of the new sender has the other direction, and a turn is reported right before or after it | The change of the sender is no turn of the phone |
| A29-44 | A click within the minimum time, at its end and after it, also from a window that does not check it | Refused, accepted, accepted |
| A29-45 | The control connection changes between the snapshot that the window shows and the click, and the window names the new epoch with the old revision | Refused |
| A29-46 | The renderer is built again: a receipt from before, a picture from after, and the old renderer reports late | Valid; valid; its picture counts by its generation |
| A29-47 | The second sender has the same size and direction, and its frame IDs begin again or go on | New geometry epoch, a barrier of its own, no command with the old epoch is sent |

## Effect on other records

| Record | Effect |
|---|---|
| ADR-0002 | Point 5 gets the definition of point 1 and the rule of point 3. With the supplement, the table gets one more row: a presented picture of an older generation gives `None`. |
| ADR-0005 | A confirmation needs no mapping, so it is possible while `GeometryPending` is set. `Absolute` still waits for its transform afterwards. With the supplement, a new generation ends the snapshot and begins a barrier, like a new stream epoch. |
| [ADR-0035](0035-no-input-from-a-picture-before-the-report.md) | None. A picture of an old generation is no picture, and one of the new generation has to be newer than every report as well. |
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
