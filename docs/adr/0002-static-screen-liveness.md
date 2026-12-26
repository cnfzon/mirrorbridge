# ADR-0002: Separate stream liveness from frame age

- Status: Proposed
- Review: Conditional acceptance by the maintainer on 2026-12-26. Revised the same day. Waiting for confirmation.
- Date: 2026-12-26
- Resolves: SR-01
- Classification: Unverified assumption

Conditional acceptance is not acceptance. Until the status is `Accepted`, the frame-age rules of the specification stay in force.

## Original requirement

Input closes when the last frame is 250 ms old (T10), and the stream is rebuilt after 2 s without a frame (T12). After a rotation, input reopens once three frames with the same geometry span at least 50 ms (3.10). The thresholds are `[ASSUMPTION]`. The rule that stale geometry blocks input is mandatory.

## Evidence of the conflict

UxPlay's maintainer states that when the client screen is static, "it stops sending video data" ([issue 465](https://github.com/FDH2/UxPlay/issues/465)). [Issue 328](https://github.com/FDH2/UxPlay/issues/328) describes a stream that drops to 0 FPS because nothing changes on the screen.

A user usually taps a screen that is standing still. Under the current rule, input is closed at that moment, and a healthy stream restarts every few seconds. After a rotation to a static screen, the barrier never completes.

The heartbeats that UxPlay documents are too slow to replace frame age directly. UxPlay's documentation describes a client signal once per second and its own time request every 3 s.

## Proposed change

### 1. Four separate conditions

| Condition | Question | Values | Owner |
|---|---|---|---|
| Transport liveness | Can the iPhone's mirroring session still reach us? | `Alive`, `Dead`, `Unknown` | Receiver adapter reports evidence, `stream` evaluates it |
| Video pipeline health | Has everything we received been decoded and shown? | `Healthy`, `Impaired`, `Unknown` | `stream`, with reports from the decoder and renderer |
| Frame validity | Is the picture on the screen complete, undamaged and from the current stream epoch? | `Valid`, `Invalid` | `stream` |
| Geometry validity | Does the picture match the current geometry? | See [ADR-0005](0005-geometry-sources.md) | `orchestrator` |

Normal input needs `Alive`, `Healthy`, `Valid` and valid geometry at the same time. No condition can stand in for another. The age of a frame alone makes none of them false.

### 2. Liveness evidence

Evidence counts only if it comes from the current iPhone mirroring session, belongs to the current `stream_epoch`, and has a time.

| Accepted | Time used for its age |
|---|---|
| E1. The answer to an active probe, matched to that probe by an identifier | When the probe was **sent** |
| E2. A periodic protocol message that the iPhone sends for this mirroring session | When it arrived |
| E3. A complete video frame of the current stream epoch that was decoded and presented | When its last byte arrived |

| Not accepted | Reason |
|---|---|
| Any received bytes, or part of a frame | They do not show that the picture is current. A partial frame is evidence of a problem. |
| An open socket, or a TCP keepalive | The connection can outlive the mirroring session |
| A running receiver process, or an answer from the receiver itself | Says nothing about the iPhone |
| Audio packets | Prove that something arrives, but not that video does |
| A healthy control backend | It uses another path, and may be another device |

Evidence proves transport liveness and nothing more. Received bytes never open input.

### 3. Evaluation

`[ASSUMPTION]` `[VERIFY_ON_DEVICE]` for every number: probe interval **500 ms**, liveness timeout **1,000 ms**, slow-probe limit 250 ms, stream reconnect 2,000 ms, missing-frame limit 250 ms.

- `Alive`: the receiver supports E1 or E2, and the newest accepted evidence is less than 1,000 ms old.
- `Dead`: the transport reported that it closed, or the receiver supports E1 or E2 and no evidence is newer than 1,000 ms.
- `Unknown`: the receiver supports neither E1 nor E2, or no evidence has been received yet in this epoch. Frames alone (E3) do not turn `Unknown` into `Alive`.

With E1, transport is also `Slow` while the newest probe took 250 ms or longer, or has been unanswered for 250 ms. `Slow` is part of `Alive`, so it starts no reconnect, but it closes input. It keeps the original 250 ms protection for a stream whose pictures arrive whole but late.

An answer to a probe from an older stream epoch is dropped. A late answer counts from the time its probe was sent, so it can already be too old when it arrives.

The pipeline is `Impaired` when any of these is true:

- A frame has been partly received for 250 ms.
- The oldest received but not decoded frame is 250 ms old, or the decoder queue is over its limit.
- The decoder failed or is being replaced.
- The renderer failed, or a decoded frame has waited 250 ms to be shown. A frame dropped by the latest-frame-wins rule does not count.
- Frames are known to be missing, from a sequence gap or a broken reference chain. This also makes the frame `Invalid` until a new random access point was decoded and presented.

The pipeline is `Unknown` until the first frame of the epoch was presented, or while a component cannot report its state.

### 4. Resulting behavior

The table applies after the first frame of a stream epoch was presented. Before that, the stream is still handshaking and input is closed. The first matching row wins.

| Transport | Pipeline and frame | Stream state | Input | Reconnect |
|---|---|---|---|---|
| `Dead` | Any | `Stalled`, then `Recovering` | Closed, `StreamStale` | 2,000 ms after the newest evidence, or at once if the transport closed |
| Any | `Impaired` or `Invalid` | `Stalled` | Closed, `StreamStale` | If it lasts 2,000 ms: rebuild the decoder or renderer if that is the failed part, otherwise the stream |
| Any | Pipeline `Unknown` | `Stalled` | Closed, `StreamStale` | As in the row above |
| `Alive`, `Slow` | `Healthy`, `Valid` | `Stalled` | Closed, `StreamStale` | None while it stays `Alive` |
| `Alive` | `Healthy`, `Valid` | `Live`. No new frames for 250 ms is called *quiet* and needs no action. | Open, if no other cause closes it | None |
| `Unknown` | `Healthy`, `Valid`, last frame less than 250 ms old | `Live` | Open, if no other cause closes it | None |
| `Unknown` | `Healthy`, `Valid`, last frame 250 ms old or older | `Stalled` | Closed, `StreamStale` | None automatically, see point 5 |

`Unknown` is never treated as `Alive`.

### 5. Receivers without liveness evidence

If the receiver supports neither E1 nor E2, the fallback is conservative:

- Input keeps the original 250 ms rule. On a static screen it stays closed.
- The missing evidence alone does not restart the stream, because that would restart a healthy stream until the retries run out. A closed transport or an ended receiver process still does.
- The user sees that control is limited and why, and can reconnect by hand. No setting turns the protection off.
- Such a receiver is good enough for mirror-only use. P2 must record it as not suitable for control.

`[ASSUMPTION]` UxPlay falls under this rule today. Its signal once per second is too slow for a 1,000 ms timeout, and `-vrtp` does not pass it on. Test M4 checks this. A receiver with E2 but not E1 cannot detect `Slow`; P2 must decide whether it is suitable for control. A longer timeout may be proposed only with measurements, because it extends the window described under "Remaining risk".

### 6. Reopening after `StreamStale`

- After a loss of evidence, or `Slow`: two probes in a row, both sent after the closure, were answered within 250 ms, and the pipeline was `Healthy` for 250 ms.
- With E2 only: the same, with two messages in a row that arrived after the closure. With neither E1 nor E2: three complete frames in a row, as in the original T11.
- After missing frames, a decoder or renderer failure, or a new stream epoch: in addition, a new complete frame was presented.
- Input created before the gate opened is discarded. When the gate closes, the queue is emptied. In addition, the scheduler rejects any command whose `created_us` is not later than the last opening. This check is separate from the frozen dispatch guard.

### 7. Rotation barrier

The stream part of the barrier is complete when one decoded and presented frame shows the new geometry, 50 ms passed without another geometry change `[ASSUMPTION]`, transport is `Alive` and the pipeline is `Healthy`. With transport `Unknown`, the original rule of three frames stays. ADR-0005 defines the geometry part.

### 8. Changed transitions and tests

| ID | Original | Proposed |
|---|---|---|
| T10 | `FrameStale` at 250 ms closes input | `StreamUnsafe`: `Dead`, `Slow`, `Impaired`, `Invalid`, or `Unknown` with a frame 250 ms old. Closes input, keeps control. |
| T11 | Three good frames | The conditions in point 6 |
| T12 | No valid picture for 2 s | The reconnect column in point 4. A quiet stream never triggers it. |
| T16 | Lock, drain, sync, with a wait for three frames | Same, with the conditions in point 7 |
| 3.5, case B | Steps at 250 ms, 500 ms and 2,000 ms by frame age | The same steps, counted from the start of the unsafe condition |
| 3.6, stream heartbeat | By frame freshness | Evaluation every 100 ms from the four conditions |
| UT-I12 | Stream stale: no normal command is sent | Unchanged, with the new meaning of stale |
| IT-03 | 300 ms latency for 3 s pauses input | Unchanged. `Slow` detects it with E1. |
| IT-06 | Picture stops for 5 s, input blocked after 250 ms | Split. **a:** frames cut off in transit: blocked after 250 ms. **b:** network cut on a quiet screen: blocked within 850 ms with E1, 1,100 ms with E2. **c:** static screen, probes answered: not blocked, no reconnect. |
| F07 `STR-004` | Picture older than 250 ms | Any row in point 4 with `Stalled` |

## Compatibility impact

It changes the triggers of T10, T11, T12 and T16, and the pass criteria of IT-06. No frozen interface changes. The receiver contract, which does not exist yet, must include liveness evidence and state which kinds it supports.

### Remaining risk

- After a silent network failure on a quiet screen, input can stay open for up to 850 ms with E1 (one probe interval, the slow-probe limit and one evaluation step of 100 ms), or 1,100 ms with E2. The original rule allows 250 ms. A tap in that window acts on an old picture.
- If the iPhone answers probes but its encoder has stopped sending changed pictures, the receiver cannot tell this from a static screen. No evidence listed here detects it. `[VERIFY_ON_DEVICE]` in M4.

## Alternatives considered

- **Keep frame age.** Safe, but input does not work on a still screen.
- **Ignore frame age and trust the transport.** Usable, but a dead connection could go unnoticed for many seconds.
- **Treat any received bytes as liveness.** Rejected by the maintainer. Bytes do not show that the picture is current.
- **Ask the user to confirm each tap on a quiet stream.** Safe, but not usable for normal control.

## Required regression tests

All tests use a virtual clock and a scripted receiver.

| ID | Situation | Expected |
|---|---|---|
| RT-02-01 | Static screen for 10 s, every probe answered | `Live`, input open, no reconnect |
| RT-02-02 | Complete network interruption on a quiet screen | Input closed within 850 ms with E1, 1,100 ms with E2. One reconnect starts 2,000 ms after the newest evidence. |
| RT-02-03 | Probes answered, but the decoder makes no progress | Input closed after 250 ms although transport is `Alive`. Control stays connected. |
| RT-02-04 | Partly received frame; decoder backlog; decoder failure; renderer failure; sequence gap: one case each | Input closed, and the right part is rebuilt |
| RT-02-05 | Rotation, one frame, then a static screen | Input reopens after the barrier. With transport `Unknown` it stays closed. |
| RT-02-06 | Answer to a probe from before the closure, from an old stream epoch, or later than 1,000 ms | Does not open or keep open the gate |
| RT-02-07 | Tap created before the gate closed; gate reopens before the tap's deadline | Tap is never dispatched |
| RT-02-08 | Receiver without E1 and E2, static screen for 60 s | Input closed after 250 ms, no automatic reconnect, reason shown |
| RT-02-09 | Bytes, audio and TCP keepalives arrive, but no accepted evidence | Input closed |
| RT-02-10 | Frames missing, then probes answered again | Input stays closed until a new complete frame was presented |
| RT-02-11 | Latency of 300 ms for 3 s, all frames complete (IT-03) | Input closed while probes are slow, no reconnect, reopens after two fast answers |
