# ADR-0002: Separate stream liveness from frame age

- Status: Proposed
- Date: 2026-12-26
- Resolves: SR-01
- Classification: Unverified assumption

## Original requirement

Input closes when the last frame is 250 ms old (T10), and the stream is rebuilt after 2 s without a frame (T12). After a rotation, input reopens once three frames with the same geometry span at least 50 ms (3.10). The thresholds are `[ASSUMPTION]`. The rule that stale geometry blocks input is mandatory.

## Evidence of the conflict

UxPlay's maintainer states that when the client screen is static, "it stops sending video data" ([issue 465](https://github.com/FDH2/UxPlay/issues/465)). [Issue 328](https://github.com/FDH2/UxPlay/issues/328) describes a stream that drops to 0 FPS because nothing changes on the screen.

A user usually taps a screen that is standing still. Under the current rule, input is closed at that moment, and a healthy stream restarts every few seconds. After a rotation to a static screen, the barrier never completes.

The available heartbeats are too slow to replace frame age directly. UxPlay's documentation describes a client signal once per second and its own time request every 3 s.

## Proposed change

1. The receiver reports liveness separately from frames, using evidence such as an answered time request or received bytes.
2. A stream with no new frames but recent liveness evidence is `Live` and quiet. Input stays open.
3. Input closes after 250 ms if frames are known to be missing: a partly received frame, a growing decoder backlog, or a failed probe.
4. Input also closes when the last liveness evidence is older than a limit. `[ASSUMPTION]` 1,000 ms, with active probes every 500 ms. `[VERIFY_ON_DEVICE]`
5. The 2 s stream timeout counts from the last liveness evidence, not from the last frame.
6. The rotation barrier accepts one decoded and presented frame with the new geometry, followed by 50 ms without another geometry change.

## Compatibility impact

It changes the triggers of T10, T11, T12 and T16, and the pass criterion of IT-06. No frozen interface changes. The receiver contract, which does not exist yet, must include liveness.

There is a remaining risk. A silent network stall can go unnoticed for up to the limit in point 4, and a tap in that window acts on an old picture.

## Alternatives considered

- **Keep frame age.** Safe, but input does not work on a still screen.
- **Ignore frame age and trust the transport.** Usable, but a dead connection could go unnoticed for many seconds.
- **Ask the user to confirm each tap on a quiet stream.** Safe, but not usable for normal control.

## Required regression tests

- 10 s without frames and with good probes: the state stays `Live`, input stays open, and nothing reconnects.
- 10 s without frames and with failed probes: input closes within the limit, and one reconnect starts.
- A partly received frame closes input after 250 ms.
- A rotation followed by a static screen reopens input.
- A tap created before the gate closed is not dispatched afterwards.
