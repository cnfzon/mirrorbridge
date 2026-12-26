# ADR-0007: AirPlay receiver as an external process

- Status: Proposed
- Review: Deferred by the maintainer on 2026-12-26. To be evaluated again before P2.
- Date: 2026-12-26
- Classification: External configuration requirement

## Maintainer review

The evaluation of an external receiver adapter may continue. The following is **not** approved:

- UxPlay as the only receiver, or as a frozen choice
- Source code of a third-party GPL receiver inside this project
- A third-party receiver packaged with the product

These points must have evidence before P2 starts:

| Point | Evidence needed | Test or source |
|---|---|---|
| Windows deployment | Steps, required services, firewall rules, rights | M1 |
| Receiver compatibility | Target iOS version, 30 minutes of mirroring, rotation | M2, M3 |
| Stream liveness | Which evidence from ADR-0002 the receiver supports | M4 |
| Audio synchronization | Shared time base for audio and video | P2 measurement |
| Video latency | Delay that the process boundary adds | P2 measurement |
| License compatibility | License of the receiver and of its FairPlay code | License review |
| Redistribution constraints | What may be shipped, linked to or only described | License review |
| Alternative receivers | At least one other candidate, with the same criteria | [Feasibility report](../feasibility-report.md#airplay-receivers) |

## Original requirement

The specification leaves the receiver open until upstream and license review. It forbids components with incompatible licenses (5.8). The project's own code is under the MIT License.

## Evidence of the conflict

- UxPlay and RPiPlay are under GPL-3.0. Linking either into MirrorBridge would put the combined binary under the GPL.
- Every mirroring implementation we examined contains FairPlay key code derived from `playfair`. RPiPlay calls its legal status unclear. The Rust crate `shairplay` publishes a rewrite under LGPL-3.0-or-later, says that it is not a clean-room implementation, and needs that code for video.
- The [feasibility report](../feasibility-report.md#airplay-receivers) compares the candidates.

## Proposed change

1. Define a receiver adapter that talks to a separate process over loopback. No GPL code is linked, copied or bundled.
2. For P2 experiments, the user installs UxPlay. Its `-vrtp` option forwards decrypted H.264 or H.265 as RTP, and MirrorBridge decodes and renders it.
3. Before relying on it, P2 checks that the adapter can get what RTP does not carry: connection state, liveness (ADR-0002) and audio timing. If not, propose a small status interface to UxPlay upstream.
4. Any plan to bundle a receiver, or to use `shairplay`, needs its own ADR and qualified legal advice.

## Compatibility impact

It adds a process to supervise and a local hop. `[ASSUMPTION]` The added delay is small compared with the latency budget. P2 measures it. The core sees only the receiver contract, so the receiver can be replaced.

## Alternatives considered

- **Link UxPlay and relicense MirrorBridge under the GPL.** Technically simplest, but it changes the license that the project chose.
- **Use `shairplay` in the process.** Native Rust, but its video support is marked as work in progress, LGPL terms apply to static linking, and the FairPlay question remains.
- **Write a new receiver.** Large effort, with the same FairPlay question.
- **Use WDA's MJPEG stream.** Avoids AirPlay, but only works in developer mode. Worth measuring as a fallback in P4B.

A separate process lowers the license risk but does not settle every question. This record is not legal advice.

## Required regression tests

- Killing the receiver process leads to bounded recovery and no crash.
- Malformed or oversized RTP input is rejected with bounded memory use.
- The adapter accepts data only from loopback.
- The license check in CI fails if a GPL crate enters the dependency tree.
