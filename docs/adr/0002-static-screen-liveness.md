# ADR-0002: Separate stream liveness from frame age

- Status: Accepted
- Accepted: 2026-12-26, under the maintainer's authorization in Master Task 003, after its conditions were met
- Date: 2026-12-26
- Resolves: SR-01
- Classification: Unverified assumption

## Original requirement

Input closes when the last frame is 250 ms old (T10), and the stream is rebuilt after 2 s without a frame (T12). After a rotation, input reopens once three frames with the same geometry span at least 50 ms (3.10). The thresholds are `[ASSUMPTION]`. The rule that stale geometry blocks input is mandatory.

## Evidence of the conflict

UxPlay's maintainer states that when the client screen is static, "it stops sending video data" ([issue 465](https://github.com/FDH2/UxPlay/issues/465)). [Issue 328](https://github.com/FDH2/UxPlay/issues/328) describes a stream that drops to 0 FPS because nothing changes on the screen.

A user usually taps a screen that is standing still. Under the current rule, input is closed at that moment, and a healthy stream restarts every few seconds. After a rotation to a static screen, the barrier never completes.

The heartbeats that UxPlay documents are too slow to replace frame age directly. UxPlay's documentation describes a client signal once per second and its own time request every 3 s.

## Decision

### 1. Separate conditions

| Condition | Question | Values | Owner |
|---|---|---|---|
| Transport evidence | Can the iPhone's mirroring session still reach us? | `Alive`, `Slow`, `Dead`, `Unknown` | The receiver adapter reports evidence, `stream` evaluates it |
| Video pipeline health | Has everything we received been decoded and shown? | `Healthy`, `Impaired`, `Unknown` | `stream`, with reports from the decoder and renderer |
| Frame validity | Is the picture on the screen complete, undamaged and from the current stream epoch? | `Valid`, `Invalid` | `stream` |
| Geometry validity | Does the picture match the current geometry? | See [ADR-0005](0005-geometry-sources.md) | `orchestrator` |

Two results are computed from them. They are different things:

- **Display availability:** `Showing`, `ShowingOld` or `NotShowing`. It decides what the user sees. An old picture stays visible with a warning.
- **Stream input eligibility:** `Full`, `Limited` or `Closed`. It decides whether the stream allows input.

A visible picture never implies that input is allowed.

### 2. Evidence

Evidence counts only if it comes from the current iPhone mirroring session, belongs to the current `stream_epoch`, and has a time.

| Accepted | Time used for its age |
|---|---|
| E1. The answer to an active probe, matched to that probe by an identifier | When the probe was **sent** |
| E2. A periodic protocol message that the iPhone sends for this mirroring session | When it arrived |
| E3. A complete video frame of the current stream epoch that was decoded and presented | When its last byte arrived |

| Never accepted | Reason |
|---|---|
| Any received bytes, or part of a frame | They do not show that the picture is current. A partial frame is a sign of a problem. |
| An open socket, or a TCP keepalive | The connection can outlive the mirroring session |
| A running receiver process, or an answer from the receiver itself | Says nothing about the iPhone |
| Audio packets | Prove that something arrives, but not that video does |
| A healthy control backend | It uses another path, and may be another device |

A receiver declares for each stream epoch whether it supports E1 and E2, and whether it can send a probe on request. The declaration cannot change within the epoch. If a declared mechanism stops working, that is missing evidence and not a missing capability. No component may create evidence that the receiver did not deliver.

### 3. Values

Every number is `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`:

| Name | Value |
|---|---|
| Probe interval | 500 ms |
| Slow-probe threshold | 250 ms |
| Evaluation interval | 100 ms |
| Liveness timeout | 1,000 ms |
| Stream reconnect threshold | 2,000 ms |
| Fresh-frame limit and missing-frame limit | 250 ms, from the specification |

**Transport**, first match:

1. `Dead`: the transport reported that it closed. Or the receiver supports E1 or E2, and 1,000 ms passed since the newest evidence, or since the start of the epoch if there was none.
2. `Unknown`: the receiver supports neither E1 nor E2. Or it does, and no E1 or E2 evidence has arrived in this epoch yet.
3. `Slow`: the receiver supports E1, and its newest probe took 250 ms or longer, or has been unanswered for 250 ms.
4. `Alive`: everything else.

E3 renews the age of the evidence. It never turns `Unknown` into `Alive`.

**Pipeline** is `Impaired` when any of these is true:

- A frame has been partly received for 250 ms.
- The oldest received but not decoded frame is 250 ms old, or the decoder queue is over its limit.
- The decoder failed or is being replaced.
- The renderer failed, or a decoded frame has waited 250 ms to be shown. A frame dropped by the latest-frame-wins rule does not count.
- Frames are known to be missing, from a sequence gap or a broken reference chain. This also makes the frame `Invalid` until a new random access point was decoded and presented.

It is `Unknown` until the first frame of the epoch was presented, or while a component cannot report its state.

**Fresh** means that the last presented frame is complete, belongs to the current epoch, and its last byte arrived less than 250 ms ago.

### 4. The decision table

This is the only rule for stream input eligibility. The first matching row wins, and every combination matches one row.

| # | Condition | Eligibility | Stream state | Display | Automatic reconnect |
|---|---|---|---|---|---|
| 1 | Transport `Dead` | `Closed` | `Stalled`, then `Recovering` | `ShowingOld` or `NotShowing` | 2,000 ms after the newest evidence, or at once if the transport closed |
| 2 | No frame of this epoch was presented | `Closed` | `Handshaking` | `NotShowing` | First-frame timeout (ADR-0006) |
| 3 | Pipeline `Impaired` or `Unknown`, or frame `Invalid` | `Closed` | `Stalled` | `ShowingOld` | After 2,000 ms: rebuild the decoder or renderer if that part failed, otherwise the stream |
| 4 | Transport `Slow` | `Closed` | `Stalled` | `ShowingOld` | None while it is not `Dead` |
| 5 | Transport `Alive` | `Full` | `Live` | `Showing` | None |
| 6 | Transport `Unknown`, receiver supports E1 or E2 | `Closed` | `Stalled` | `Showing` if fresh, else `ShowingOld` | None. Becomes `Alive` or `Dead` within 1,000 ms. |
| 7 | Transport `Unknown`, receiver supports neither, frame fresh | `Limited` | `Live` | `Showing` | None |
| 8 | Transport `Unknown`, receiver supports neither, frame not fresh | `Closed` | `Stalled` | `ShowingOld` | None, see point 5 |

In row 5 the frame may be old. A stream without new frames for 250 ms is called *quiet* and needs no action.

`Closed` sets the closing cause `StreamStale` (ADR-0003). `Full` and `Limited` clear it, after the conditions in point 7. Eligibility alone never opens the gate: all other closing causes must be gone too.

### 5. Limited control

`Limited` keeps the original 250 ms rule for receivers without E1 and E2. The user sees "limited control" and the reason. A command is allowed only while **all** of these hold, checked again at dispatch:

- current stream epoch
- the last presented frame is complete and fresh
- pipeline `Healthy`
- geometry valid for that command (ADR-0005)
- control target confirmed: `TargetUnconfirmed` is not set
- no other closing cause

If any of them is missing, input is closed and the session continues as mirror-only. On a static screen this is the normal case, so such a receiver is not suitable for regular control. P2 must record that. No setting turns the protection off.

A missing frame alone does not restart the stream in row 8, because that would restart a healthy stream until the retries run out. A closed transport or an ended receiver process still does. The user can reconnect by hand.

`TargetUnconfirmed` is in force from now on. It is set at session start and whenever the control backend, control device or mirrored device changes. How the user confirms the target is designed in P3 (SR-13). Until that exists, only the mock may clear it.

`[ASSUMPTION]` UxPlay falls under row 7 and 8 today. Its signal once per second is too slow for a 1,000 ms timeout, and `-vrtp` does not pass it on. Test M4 checks this.

### 6. Monitoring and dispatch

**Periodic monitoring** runs every 100 ms, and at once when the stream reports an event. It sets the gate and the display. It protects against long problems, but its result can be up to one interval old.

**Dispatch-time authorization** runs directly before a command is sent. It can only refuse a command, and never opens the gate.

| Step | Rule |
|---|---|
| D1 | All pending stream and control events are processed first. If the last evaluation is older than 100 ms, a new one runs with the current time. A delayed event loop can therefore not use an old result. |
| D2 | The gate is open, and the command was created after it last opened |
| D3 | The table in point 4 is evaluated again with the current time, and gives `Full` or `Limited` |
| D4 | For the commands listed below, the evidence must be recent: a fresh frame, or an answered probe that was sent less than 250 ms ago |
| D5 | The frozen dispatch guard, the capabilities and the gesture order pass |

D4 applies to every command that starts a new effect: `Tap`, `PointerButton` down, key down, `Text`, `Swipe`, `LongPress`, `MultiTouch`, `Touch` down, `Scroll`, and clipboard access. `MoveRelative` and `Touch` move use D1 to D3 and D5, because they belong to an effect that has already started or have none.

If D4 lacks recent evidence:

- **The receiver can probe on request.** One probe is sent, or the one already under way is used. There is never more than one waiting probe. The command waits until the answer arrives, at most until its own deadline and at most 250 ms. Its deadline is **never extended**. Then D1 to D5 run again.
- **It cannot.** With `Alive`, the periodic evidence is accepted, and the longer time budget in point 8 applies. With `Unknown`, D3 has already required a fresh frame.

While a command waits:

- Later commands wait behind it, so the order is kept. The queue keeps its limit.
- If the command expires, or the gate closes, it is discarded and recorded as `NotSent`. It is not sent again. The rest of its gesture, or the matching key-up, is discarded with it. Nothing was pressed, so no cleanup is needed for it.
- Nothing blocks the actor. Waiting is a state of the reducer, and the answer is an event.

`Up`, key-up, `CancelGesture` and `release_all()` never wait for evidence and are never refused by D1 to D4.

**Assessment.** For a quiet screen, D4 costs one round trip for each new effect. `[ASSUMPTION]` A few milliseconds to some tens on a good Wi-Fi network. In return, a tap needs an answer to a probe sent less than 250 ms earlier, which restores the original limit for the most dangerous commands. The cost is accepted. M4 and the P3 benchmarks measure it. If too many taps expire in practice, the 200 ms tap limit needs its own ADR and is not changed here.

### 7. Reopening

`StreamStale` is removed only when the table gives `Full` or `Limited`, **and**:

| Reason for the closure | Additional condition |
|---|---|
| `Slow` or `Dead`, E1 | Two probes in a row, both sent after the closure, answered within 250 ms. Pipeline `Healthy` for 250 ms. |
| `Dead`, only E2 | Two messages in a row that arrived after the closure. Pipeline `Healthy` for 250 ms. |
| Frame not fresh, neither E1 nor E2 | Three complete frames in a row presented after the closure, as in the original T11 |
| Pipeline or frame problem, or a new stream epoch | In addition to the row for the receiver: a new complete frame was presented after the closure |

A late answer to a probe that was sent before the closure, or in an older epoch, changes nothing. [Clarified below.](#clarification-of-point-7) Input created before the reopening is discarded: the queue is emptied when the gate closes, and D2 rejects the rest.

#### Clarification of point 7

Added on 2026-12-27 with [ADR-0011](0011-late-probe-answers.md), option 1. The text above is unchanged.

"Changes nothing" refers to the conditions of this point. The answer adds no step towards the reopening and removes no closing cause. As evidence it counts by points 2 to 4, with the time when its probe was sent. An answer from an older epoch is discarded completely.

"The closure" is always the last one. A probe that was sent after an earlier closure and before the last one counts as sent before the closure.

### 8. Time budget

These are budgets for finding a fault **under ideal scheduling**. They were calculated and not measured. They are no guarantee for a real device.

| Case | Budget | Sum |
|---|---|---|
| Network cut, E1 | 850 ms | probe interval 500 + slow-probe threshold 250 + evaluation 100 |
| Network cut, only E2 | 1,100 ms | liveness timeout 1,000 + evaluation 100 |
| Network cut, new effect with a probe on request | 250 ms | D4 |
| Neither E1 nor E2 | 350 ms, and 250 ms at dispatch | fresh-frame limit 250 + evaluation 100 |

What makes them longer or useless in practice:

| Influence | Effect | Handling |
|---|---|---|
| Scheduler delay | Adds directly to every budget. A busy PC can delay the evaluation and the sending of probes. | D1 evaluates again at dispatch. The actual intervals are recorded in the diagnostics. |
| Receiver buffering | Frames that were buffered before the cut can still look fresh | The arrival time of the last byte counts, not the time of presentation. Buffering before our receiver is invisible to us. |
| Probe availability | Without probes on request, D4 cannot help. Without E1, `Slow` cannot be detected. | The receiver's declaration. P2 decides whether an E2-only receiver is suitable for control. |
| Encoder failure on the iPhone | **Not detected at all.** See below. | None in the stream |

**Limit of transport evidence.** An answered probe shows that the mirroring session on the iPhone answers. It does not show that the encoder still sends changed pictures. If the encoder stops while the session keeps answering, the stream looks exactly like a static screen, for any length of time. No rule in this record can tell them apart. `[VERIFY_ON_DEVICE]` in M4.

### 9. Rotation barrier

The stream part of the barrier is complete when one decoded and presented frame shows the new geometry, 50 ms passed without another geometry change `[ASSUMPTION]`, and the table gives `Full`. With `Limited`, the original rule stays: three frames with the same geometry over at least 50 ms. ADR-0005 defines the geometry part.

### 10. Changed transitions, tests and failure modes

| ID | Original | Now |
|---|---|---|
| T10 | `FrameStale` at 250 ms closes input | Eligibility becomes `Closed`. Closes input, keeps control. |
| T11 | Three good frames | Point 7 |
| T12 | No valid picture for 2 s | The reconnect column in point 4. A quiet stream never triggers it. |
| T16, T17 | Lock, drain, sync, with a wait for three frames | Same, with point 9 |
| 3.5, case B | Steps at 250 ms, 500 ms and 2,000 ms by frame age | The same steps, counted from the start of the `Closed` condition |
| 3.6, stream heartbeat | By frame freshness | Point 6 |
| UT-I12 | Stream stale: no normal command is sent | Unchanged. Stale means `Closed`. |
| IT-03 | 300 ms latency for 3 s pauses input | Unchanged. `Slow` or a frame that is not fresh detects it. Not testable with an E2-only receiver, which must then be recorded as `FAIL` for control. |
| IT-06 | Picture stops for 5 s, input blocked after 250 ms | Three cases. **a:** frames cut off in transit: blocked at 250 ms plus one evaluation. **b:** network cut on a quiet screen: blocked within the budget in point 8, and no new effect is sent without D4. **c:** static screen, probes answered: not blocked, no reconnect. |
| F05 `STR-002`, F04 `STR-001` | Decoder overload or failure | In addition, eligibility `Closed` by row 3 |
| F07 `STR-004` | Picture older than 250 ms | Rows 1, 3, 4, 6 and 8. A quiet stream in row 5 is not a failure. |
| F22 `REC-002` | Event from an old epoch | Also covers probe answers from an old epoch |

## Compatibility impact

It changes the triggers of T10, T11, T12 and T16, and splits IT-06. No frozen interface changes. The new checks run before the frozen dispatch guard and do not replace it. The receiver contract, which P2 defines, must include the evidence and the declaration in point 2.

## Alternatives considered

- **Keep frame age.** Safe, but input does not work on a still screen.
- **Ignore frame age and trust the transport.** Usable, but a dead connection could go unnoticed for many seconds.
- **Treat any received bytes as liveness.** Rejected by the maintainer. Bytes do not show that the picture is current.
- **Close input always when transport is `Unknown`.** Simplest, but takes away the original behavior on moving pictures. The maintainer accepted the limited fallback instead.
- **Probe before every command, moves included.** Would add a round trip to pointer movement.
- **Only monitor, without a check at dispatch.** A delayed event loop could then act on an old result.
- **Ask the user to confirm each tap on a quiet stream.** Safe, but not usable for normal control.

## Required regression tests

All tests use a virtual clock and a scripted receiver. They check the logic. They are no evidence for real timing.

| ID | Situation | Expected |
|---|---|---|
| RT-02-01 | Static, healthy picture for 10 s, every probe answered | `Full`, `Live`, input open, no reconnect |
| RT-02-02 | Complete network interruption on a quiet screen, with ideal scheduling | `Closed` within 850 ms with E1, 1,100 ms with E2. One reconnect starts 2,000 ms after the newest evidence. |
| RT-02-03 | Probes answered, but the decoder makes no progress | `Closed` after 250 ms plus one evaluation. Control stays connected. |
| RT-02-04 | Partly received frame; decoder backlog; decoder failure; renderer stalled; sequence gap: one case each, transport `Alive` | `Closed` by row 3, and the right part is rebuilt |
| RT-02-05 | Rotation, one frame, then a static screen | Input reopens after the barrier with `Full`. Without E1 and E2 it stays closed. |
| RT-02-06 | Answer to a probe from before the closure, from an old stream epoch, or later than 1,000 ms | Does not open the gate or keep it open |
| RT-02-07 | Tap created before the gate closed; gate reopens before the tap's deadline | Tap is never dispatched |
| RT-02-08 | Receiver without E1 and E2, static screen for 60 s | `Closed`, no automatic reconnect, reason shown |
| RT-02-09 | Bytes, audio, TCP keepalives and a healthy control backend, but no accepted evidence | `Closed` |
| RT-02-10 | Frames missing, then probes answered again | `Closed` until a new complete frame was presented |
| RT-02-11 | Latency of 300 ms for 3 s, all frames complete (IT-03) | `Slow`, `Closed`, no reconnect, reopens after two fast answers |
| RT-02-12 | Every combination of transport, support, pipeline, frame and freshness (exhaustive) | Exactly one row of the table applies |
| RT-02-13 | Receiver without E1 and E2, fresh complete frame; then each condition in point 5 missing, one at a time | `Limited` and allowed; then refused in every case |
| RT-02-14 | Receiver without E1 and E2, frame 249 ms and 250 ms old at dispatch | Allowed; refused |
| RT-02-15 | Receiver with E1, new epoch, frames arrive before the first answer | `Closed` by row 6, never `Limited` |
| RT-02-16 | Event loop stops for 1,500 ms while the network is cut, then a queued tap is processed | D1 finds `Dead` first. Tap refused. |
| RT-02-17 | Quiet screen, tap needs a probe; answer after 40 ms | One probe, tap dispatched once |
| RT-02-18 | The same, but the answer arrives after the tap's deadline | Tap recorded as `NotSent`, never sent. Its deadline did not change. The late answer does not send it. |
| RT-02-19 | Down waits for a probe and expires; Move and Up follow | The whole gesture is discarded, nothing reaches the backend, no cleanup |
| RT-02-20 | Cleanup and `Up` become necessary while another command waits for a probe | Both proceed at once |
| RT-02-21 | Ten taps while a probe is under way | One probe, order kept, queue limit kept |
| RT-02-22 | Recovery after `Dead`: first answer, second answer, then a new tap | Stays closed, opens, tap dispatched |
| RT-02-23 | iPhone answers probes, encoder stopped | Behaves like RT-02-01. The test documents the known limit. |
