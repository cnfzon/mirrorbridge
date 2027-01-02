# ADR-0035: A picture from before the report of a turn opens nothing

- Status: Accepted
- Accepted: 2027-01-01, under the maintainer's authorization in Master Task 007.6.3.1, rulings C1, C2 and C4
- Date: 2027-01-01
- Supersedes: the decision of [ADR-0034](0034-evidence-of-a-turn.md). Its history, its four times and its limits stay there as a record.
- Restores: condition 3 of D3 in the [design record of P1B-2](../phase-1b2-design.md), as the state had read it before ADR-0034
- Classification: Safety regression of an accepted record. Findings CR-67A and CR-67B.

Tested with the mock and virtual time only. Where a finger lands on a real iPhone, and how often an iPhone turns without a report or without a picture, is `UNVERIFIED` and `[VERIFY_ON_DEVICE]`.

## Original requirement

One picture from after a turn is enough on a static screen (RT-02-05). And no stale position is ever sent (specification 3.10, [ADR-0005](0005-geometry-sources.md), point 3).

ADR-0034 let a picture count that had arrived **before** the state heard of the turn, if the picture itself had turned after the one change that the backend saw.

## Evidence of the conflict

The phone turns to landscape left and reports it. One picture arrives. The state hears of both in one turn of its loop. Before anything has read the direction, the phone makes a half turn to landscape right. Nobody reports it, and no picture follows. An external review found this story, and it was reproduced on both versions with the toolchain of the project.

| One tap, off the center, after 0.3 s, 4 s and 60 s, in `Absolute` and in `Both` | `36eee6d` | `79a930d`, with ADR-0034 | Now |
|---|---|---|---|
| One turn to the left or to the right, one picture | 0 of 12 sent | 12 of 12 | 0 of 12 |
| **The story above** | 0 of 6 | **6 of 6, to the wrong end** | 0 of 6 |
| The same, and one more picture | 6 of 6 | 6 of 6 | 6 of 6 |

ADR-0034 had named this as a limit "within about 50 ms, within one heartbeat". **That was wrong.** Only the half turn has to come early. The wrong position stays: after 60 s and 60 checks the tap still went out, because every later answer agrees with the one before it.

### Nobody can tell the two stories apart

The same table for one turn to the right, and for a turn to the left with a half turn that nobody reports:

| What the state or the actor can see | One turn to the right | Left, and then a hidden half turn |
|---|---|---|
| The report | One `GeometryChanged`, with its time. No direction. | The same |
| The picture | Size, crop, revision, number, time of arrival | The same. A picture carries no direction (ADR-0005, point 2). |
| The metrics, in both readings of the barrier and in each check | Landscape | The same. Both landscape directions have one size. |
| The direction, in both readings and in each check | Right, with a time after the question | The same |
| Lost events, notices, health, capabilities | Nothing | The same |
| The direction that was known before | Portrait | The same |

`one_turn_and_a_hidden_half_turn_look_the_same` in `stale_picture.rs` compares everything that both of them hear. So no rule can open one of them and refuse the other. Waiting longer, or asking again, gives the same answers once more.

### The exception for relative input does not hold either

Relative input depends on no direction, so a first version of this record let a backend that is only `Relative` still open with such a picture. But a backend can change its abilities within a connection ([specification 2.2](../specification.md)), and then the snapshot, the picture and the report that the exception left behind decide about positions. Three independent reviews each found orders in which they did, and each correction moved the gap:

| Product | Found | Effect |
|---|---|---|
| ADR-0034 (`79a930d`) and the first version (`a6a541e`) | A snapshot without positions used the report up | The first good picture after it gives no positions. Closed for good on a static screen. |
| `e962454` | The first newer picture used the report up, also while the barrier could not use that picture | The same, in three rarer orders |
| `f2f3ae4` | The barrier behind relative input ended at another time than before | **Two orders send a tap to the wrong end**: an older picture, or 5 ms of a stream fault, and then a half turn that nobody reports. Three others stay closed or open too early. |

`79a930d` has one of these two orders as well. None of them happens on `36eee6d`. They are permanent tests now, in `mode_changes.rs`.

## Decision

**A picture counts for a change only if it arrived after the state had heard of that change.** In every mode, and with no exception. The same microsecond is not after.

- The state compares no time at which the backend saw a change with the arrival of a picture.
- No shape, no reading, no number of equal readings and no length of time replaces that picture.
- `Both` has one geometry and one gate for its positions and for its relative part, so both stay closed until the picture comes. The gate could not keep a position back while it lets the rest through.
- `Relative` waits as well. That costs a wait and buys that no position can ever depend on what happened without positions.
- A command that was refused is not sent later. The user sends a new one.
- An `Up`, a release, a cleanup and `UserStop` never wait for a picture. That did not change.

`geometry.rs` is the file of `36eee6d` again, byte by byte. What ADR-0034 had added around it is gone too: the time of a report in the news of a connection, the memory of every answer, and the rule that a picture gives positions once. Those checks guarded the shortcut, and there is nothing left for them to guard. The rules that were there before stay: two answers of one barrier that contradict each other, a check that reads another phone, lost events and `StaleGeometry` each ask for a new picture.

## What it costs

- **RT-02-05 is `PARTIAL` again.** If the state hears of a turn no earlier than of its only picture, input stays closed until the next picture. On a static screen that can take for ever, and no time limit ends it. If the state hears of the turn first, one picture is enough, as the contract asks.
- In the random model of `turn_properties.rs`, with 100,000 stories and the same seed, 45,357 of 70,900 reported or silent turns on a static screen need another picture. With ADR-0034 it was 39,954 of 74,526. The numbers belong to the model and say nothing about a phone.
- How often a real backend reports a turn later than its picture arrives is unknown. `[VERIFY_ON_DEVICE]`, M4 and P4B.

## What it does not solve

These are the same on `36eee6d`, with ADR-0034 and now:

- **A half turn that nobody reports, after a picture that did count** ([KI-33](../known-issues.md)). A tap goes to the wrong end. No later check prevents it if nothing had read the new direction before the half turn.
- **A state that has read both directions and still opens** (CR-68, [KI-62](../known-issues.md)), and **a backend that answers a check with a direction from before the question** (CR-69, [KI-63](../known-issues.md)).
- **A turn that is reported while `connect()` runs, if that attempt fails** (CR-71, [KI-65](../known-issues.md)). Nobody reads that report, so for the state it is a turn that nobody reported.

So the conditions for [real input at a position](../pre-device-safety.md#3-turns-that-nobody-reports-ki-33) stay as they are.

## Compatibility impact

None for backends, receivers, contracts and the wire. No time limit changes. The effects of the recorded scenario are the same, and its state has the value from before CR-67 again.

## Alternatives considered

- **Keep the rule of ADR-0034 and add evidence.** There is none, see the table above.
- **Keep it for turns that the next checks confirm.** They confirm the wrong direction too.
- **Say that a backend never loses a turn.** No backend exists that could prove it, and the contract has no such promise.
- **Open the relative part of `Both`.** The snapshot and the gate are one for the whole backend. [CR-62](../phase-1b3-corrections.md#cr-62-an-old-orientation-and-a-both-backend) has the design for that, with a condition of its own.
- **Correct the exception for relative input once more.** A reviewer's patch of 15 lines passed the tests. It keeps two meanings of "the barrier is done". And the relative backend that is planned, BLE HID, reports no rotation at all (ADR-0005), so it has nothing to gain from it.
- **New evidence, as a proposal only** ([PP-24](../spec-amendments.md#pending-proposals)). Two things could prove the direction of a picture: a receiver that reports the rotation or the capture time of each picture, or a backend that numbers its geometry and puts the same number on a report and on every reading, so that a turn that nobody reported shows as a gap. Both are new contracts between crates, and no examined receiver or backend has them.

## Required regression tests

| Test file | What it holds |
|---|---|
| `stale_picture.rs` | The story above with the actor and a phone whose true direction the test knows: left and right exchanged, off the center, 0 ms to 60 s, 60 checks, `Full` and `Limited`, one batch and several, a reconnect and a barrier that begins again. Snapshot, gate, result of the command and call of the backend, for **every** command with a position. The same session refuses, gets a picture and sends new commands to the right place, and nothing old is sent. Releases and `UserStop` without a picture. |
| `mode_changes.rs` | The five orders around a time with only relative input |
| `turn_evidence.rs` | Every case of ADR-0034. Where it had opened input, it waits for the next picture now and is right with it. |
| `turn_properties.rs`, `turn_once_properties.rs` | 100,000 and 25,000 random stories: no snapshot from a picture that is not newer than every report, in any mode, and one more picture always opens input with the right geometry |
| `cr_67_…` in `open_findings.rs` | The contract as it was written. It fails, and the test says so (`should_panic`), so that nobody takes it for a `PASS`. |
