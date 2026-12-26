# Phase 1B-2 test mapping

Additional tests for the [design record](phase-1b2-design.md). They are tracked apart from the [122 regression contracts](testing-matrix.md), whose number and text stay the same. **None is implemented, and all are `UNVERIFIED`.**

The first round of 2026-12-26 had 29 entries. The second round narrowed some of them to what no contract covers yet, and added 21.

## Accounting

| Class | Meaning | Entries |
|---|---|---|
| Existing | An accepted contract already covers it. The case becomes a parameter of that contract and is **not** counted. | 8 |
| Additional | Regression test for behavior that no contract covers | 29 |
| Policy | Checks an implementation policy or a constraint of the maintainer | 9 |
| Future | Needs the scheduler or the actor of P1B-3 | 4 |
| Hardware | Can only run on a device | 0 |
| **Total** | | **50** |

42 entries count as tests of their own: 38 for P1B-2 and 4 for P1B-3. No number on this page may be added to the coverage of the 122 contracts.

Hardware must confirm some of the assumptions later. These checks belong to the [validation plan](hardware-validation.md) and are not entries here:

| Assumption | Check |
|---|---|
| A static phone sends no frames and still answers | M4 |
| The current frame and the fresh readings belong together (D3-02, D3-14) | M3, W4 |
| Windows reports a monitor change as assumed (D3-17) | P5, on two monitors with different scaling |
| Relative scrolling does not move the pointer (P14-01) | B5 |
| Nothing stays pressed after a failed release | B6 |

## Entries

All IDs start with `P1B2-`. "Original contract" names the covering contract for the class Existing, and otherwise the closest one and what it leaves open.

| ID | Situation | Expected | Fixture | Class | Original contract | Phase | Status |
|---|---|---|---|---|---|---|---|
| D1-01 | Metrics with each `Rotation`, but no orientation reading | `Ambiguous`, absolute input closed | Scripted metrics | Additional | RT-05-03, -06 vary the reading only | P1B-2 | UNVERIFIED |
| D1-02 | Reading with reliability `None` or `Inferred` | Not used; `Ambiguous` | Scripted readings | Additional | RT-05-10 covers the device orientation | P1B-2 | UNVERIFIED |
| D2-01 | Stream reconnect with a proof | `TargetUnconfirmed` is not set again | Proof from the mock | Additional | — | P1B-2 | UNVERIFIED |
| D2-02 | Stream reconnect without a proof | `TargetUnconfirmed` set, stream `Live`, input closed | Reconnect without a proof | Additional | — | P1B-2 | UNVERIFIED |
| D2-03 | Same address, name, resolution and picture, alone and together | Same as D2-02 | Lookalike device data | Additional | — | P1B-2 | UNVERIFIED |
| D2-04 | Confirmation for an older session, stream epoch or control epoch | Ignored | Old confirmations | Existing | RT-06-10, as a further callback | P1B-2 | UNVERIFIED |
| D3-01 | `Relative`, control reconnects on a static screen | Barrier completes without a new frame | Static screen | Additional | RT-02-05 needs a new frame | P1B-2 | UNVERIFIED |
| D3-02 | The same with `Absolute` and two equal, fresh readings | Barrier completes, transform `Valid` | Static screen, readings, W4 record in the mock | Additional | — | P1B-2 | UNVERIFIED |
| D3-03 | Barrier completes while other closing causes are set | Only `GeometryPending` is removed | Every set of causes | Existing | RT-03-01 | P1B-2 | UNVERIFIED |
| D3-04 | Conditions 2 to 7 of D3 broken, one at a time | No commit | One fixture for each condition | Additional | — | P1B-2 | UNVERIFIED |
| D3-05 | Phone turned to the other landscape direction while control was away | Current frame refused | Reading differs from the last snapshot | Additional | RT-05-05, -27 cover the start of the barrier | P1B-2 | UNVERIFIED |
| D3-06 | Frame presented again many times | Receive time, age, evidence and timeouts unchanged; `StreamStale` not removed | Static screen, clock | Additional | — | P1B-2 | UNVERIFIED |
| D3-07 | `Slow`, `Dead` or an `Invalid` frame between request and acknowledgement | No commit. Starts again when `Full`, or needs a new frame in a new stream epoch. | Scripted stream evidence | Additional | — | P1B-2 | UNVERIFIED |
| D3-08 | Acknowledgement of the old barrier before the new snapshot was published | Ignored and counted | Old acknowledgement, 50 ms not over | Additional | RT-05-32 covers the time after publishing | P1B-2 | UNVERIFIED |
| D3-09 | Correct epochs, but a frame that is too old or of another geometry revision; a newer frame | Ignored; accepted | Moving picture | Additional | RT-06-10 covers session and epochs | P1B-2 | UNVERIFIED |
| D3-10 | Two older acknowledgements arrive late, in both orders | Ignored | Two reconnects | Existing | RT-05-32 | P1B-2 | UNVERIFIED |
| D3-11 | The same acknowledgement again after a new barrier started | Ignored | Repeated acknowledgement | Existing | RT-05-32 | P1B-2 | UNVERIFIED |
| D3-12 | Acknowledgement missing, then 501 ms late | Diagnostic at 500 ms, input closed; then committed if all conditions hold | Clock | Policy | Spec 3.10 | P1B-2 | UNVERIFIED |
| D3-13 | Barrier completed with the current frame, then a tap without recent evidence | Refused or waits by ADR-0002, D4 | Dispatch policy | Future | RT-02-14, -17 | P1B-3 | UNVERIFIED |
| D3-14 | First control connection on a static screen, `Relative` and `Absolute` | Barrier completes without a new frame. `TargetUnconfirmed` still closes input until confirmed. | Mirroring for 10 s, then control | Additional | RT-05-11 does not fix the picture | P1B-2 | UNVERIFIED |
| D3-15 | Window resize on a static screen, no gesture | New snapshot after 50 ms without a new frame | Static screen, viewport events | Additional | RT-05-29 covers a drag | P1B-2 | UNVERIFIED |
| D3-16 | DPI change in place on a static screen | New physical rectangle, no mixed values, no new frame | Static screen, DPI event | Additional | RT-05-28 covers a press | P1B-2 | UNVERIFIED |
| D3-17 | Window moves to a monitor with another DPI and back within 50 ms, size and DPI events in both orders | One commit with the last values | Two virtual monitors | Additional | RT-05-28 covers a press | P1B-2 | UNVERIFIED |
| D3-18 | 20 resizes, 10 ms apart | One cleanup request, one commit 50 ms after the last one, epochs strictly increase | Viewport events, clock | Additional | RT-05-29 has one resize | P1B-2 | UNVERIFIED |
| D3-19 | DPI change before publishing, after publishing, and after the UI presented | Pending snapshot discarded, its acknowledgement ignored, last DPI committed | DPI event at three moments | Additional | RT-05-34 covers a backend switch | P1B-2 | UNVERIFIED |
| D3-20 | Phone turns, then a resize, DPI change or reconnect before the new frame arrives | Still waits for the new frame | Turn without a frame | Additional | — | P1B-2 | UNVERIFIED |
| D3-21 | Phone turns between the two readings of a barrier that uses the current frame | No commit; new frame needed | Two different readings | Additional | RT-05-09 covers the readings only | P1B-2 | UNVERIFIED |
| D4-01 | Property: any order of stop, restart, reconnect, backend switch, new epoch and time | Doubt stays, input closed | Random event sequences | Additional | RT-04-05, -21 stay in one session | P1B-2 | UNVERIFIED |
| D4-02 | Late answer to the command after a restart | Record stays `Unknown` | Old answer | Existing | RT-06-10 | P1B-2 | UNVERIFIED |
| D4-03 | New session with another, an unproven and no device identity | Input closed, mirroring works | Three device cases | Additional | — | P1B-2 | UNVERIFIED |
| D4-04 | Commands offered while a doubt exists | None accepted | Doubt from an old session | Existing | RT-04-04 | P1B-3 | UNVERIFIED |
| D4-05 | `OperationEnded` from the old session in a new one | Discarded, doubt stays | Old event | Existing | RT-04-12, -17 | P1B-2 | UNVERIFIED |
| D4-06 | Paths B and C in a later session, and each missing condition | Only a complete path ends the doubt | Actor, `Verified` mock | Future | RT-04-18, -19 stay in one session | P1B-3 | UNVERIFIED |
| D4-07 | `Debug` output of a doubt | No device reference or command content | Known secrets | Additional | RT-04-14 covers commands | P1B-2 | UNVERIFIED |
| CL-01 | Cleanup success with a wrong session, epoch or cleanup ID | Ignored and counted | Old results | Existing | RT-03-07 | P1B-2 | UNVERIFIED |
| CL-02 | Attempt 1 succeeds after attempt 2 was requested | `ReleasePending` stays until attempt 2 succeeds | Two attempts | Additional | RT-03-07 has no attempt | P1B-2 | UNVERIFIED |
| CL-03 | Attempt 1 fails late, attempt 2 succeeds, in both orders | The late failure has no effect | Two attempts | Additional | — | P1B-2 | UNVERIFIED |
| P08-01 | Cleanup fails with each error kind | Control state and reconnect as in the table of P-08; no attempt used; `ReleasePending` stays; stream unchanged | Scripted cleanup errors | Policy | RT-X-03 covers the lock | P1B-2 | UNVERIFIED |
| P08-02 | Cleanup failure, heartbeat loss and `Disconnected` for one connection, in every order | One reconnect needed. The original command is not sent again. | Failure signals | Policy | ADR-0006, "One task" | P1B-2 | UNVERIFIED |
| P08-03 | Cleanup fails after every reconnect; control never `Ready` for 30 s | Ten starts, at most 5 in 60 s, then `Failed`. Each start counts once. | Scheduler, clock, seed | Future | RT-06-07, -13 have other causes | P1B-3 | UNVERIFIED |
| P08-04 | First cleanup fails while in doubt | Only the rebuild of ADR-0004 starts, counted once | Actor | Future | RT-04-05 | P1B-3 | UNVERIFIED |
| P10-01 | `UserStop` repeated at random times during the teardown | One deadline, one set of effects | Clock | Policy | RT-04-08 has one stop | P1B-2 | UNVERIFIED |
| P10-02 | `Start` during `Stopping`, and after `Stopped` | Refused; new session ID | Backend that answers late | Policy | — | P1B-2 | UNVERIFIED |
| P10-03 | Closing causes added and removed in any order during `Stopping` | Gate never open, also with an empty set | Random event sequences | Additional | RT-03-01 has no stop | P1B-2 | UNVERIFIED |
| P10-04 | Teardown ends early; one part of it never ends | `Disconnected` at once; at exactly 2,000 ms and not before | Each part missing once | Policy | RT-03-10 covers the backend | P1B-2 | UNVERIFIED |
| P10-05 | Stop with a confirmed, an unconfirmed and no cleanup, and in mirror-only mode | `CTL-002` only for the unconfirmed one | Four sessions | Policy | RT-03-10 covers the unconfirmed one | P1B-2 | UNVERIFIED |
| P13-01 | `Debug` output of a `SessionSnapshot` | No session ID and no secret | Known secrets | Policy | RT-04-14 covers commands | P1B-2 | UNVERIFIED |
| P13-02 | Random events with and without a visible change | `revision` increases exactly with a visible change | Random event sequences | Policy | — | P1B-2 | UNVERIFIED |
| P13-03 | Every reachable snapshot | An open gate implies `Running`, control `Ready`, eligibility not `Closed`, state `Active` | Inputs of RT-06-01 | Additional | RT-06-01 checks the state only | P1B-2 | UNVERIFIED |
| P14-01 | `Scroll` with a position on a `Relative` backend | One relative scroll, no pointer movement | Mock that records how it scrolled | Additional | RT-04-15 checks acceptance only | P1B-2 | UNVERIFIED |

## Scenarios requested for D3

| Scenario | Test of its own | Existing contract |
|---|---|---|
| Initial control connection on a static screen | D3-14 | — |
| Control reconnect on a static screen | D3-01, D3-02 | — |
| Resize on a static screen | D3-15 | — |
| DPI change on a static screen | D3-16 | — |
| DPI change by a move to another monitor | D3-17 | RT-05-28, during a press |
| Resize during an active gesture | None needed | RT-05-29 |
| Several resizes in a row | D3-18 | — |
| DPI change while a barrier is pending | D3-19 | — |
| Delayed acknowledgement | D3-12 | RT-05-32, if a newer snapshot is pending |
| Acknowledgements out of order | D3-08 | RT-05-32, with D3-10 and D3-11 as parameters |
| Stale stream epoch | None needed | RT-06-10 |
| Stale geometry epoch | D3-08 | RT-05-32 |
| Liveness expires during the presentation | D3-07 | — |
| Phone turns during the presentation | D3-21 | RT-05-09, for the readings |

D3-20 is not in the request. Without it, a resize shortly after a turn could commit a picture from before the turn.

## Fixtures of existing contracts

The expected results stay the same.

| Contract | What the fixture must provide |
|---|---|
| RT-06-02, -04, -05 | A proof of the same device from the mock, or a new confirmation |
| RT-05-18, -30, -34 | A new frame after the change |
| RT-05-28, -29 | A static and a moving picture. A new frame is no longer needed. |
| RT-05-11, -12, -33 | A `Scroll` with and without a position ([ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md)) |
| RT-06-09 | Lifecycle `Stopping` as a further reachable state |
