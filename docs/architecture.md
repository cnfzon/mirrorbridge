# Architecture

This page summarizes the architecture and maps it to the repository. The [specification](specification.md) with its [accepted amendments](spec-amendments.md) is authoritative. Where this page differs, they win.

## Overview

MirrorBridge is a modular monolith with replaceable adapters. Streaming and control have independent lifecycles, so losing control leaves the picture running.

```mermaid
flowchart LR
    Phone[iPhone] -->|video, audio| Receiver[Receiver adapter]
    Receiver --> Stream[stream]
    Stream -->|frames| Shell[Desktop shell]
    Stream -->|events| Orch[orchestrator]
    Shell -->|user intent| Orch
    Orch --> Coord[coord]
    Orch --> Control[control]
    Control --> Ble[BLE HID adapter]
    Control --> Wda[WDA adapter]
    Control --> Mock[Mock]
    Ble --> Phone
    Wda --> Phone
```

## Modules

| Module | Responsibility | Must not | Exists | Phase |
|---|---|---|---|---|
| `contracts` | Shared types, errors, clock, commands, capabilities, backend events | Depend on another project crate | Yes, extended by later phases | P0, P1 |
| `coord` | Pure coordinate and rotation functions | Do I/O; use `windows`, `tokio` or `reqwest` | Yes | P1 |
| `control` | `ControlBackend`, commands, capabilities, mock | Depend on `stream` or a renderer | Yes, with the mock as the only backend | P1 |
| `orchestrator` | Reducer, session state, scheduling, recovery | Implement protocols or call GPU APIs | Reducer, gate, cleanup, geometry, admission, the schedule of probes, the command queue with its dispatch policy, the actor that performs the effects, the heartbeat of the control connection, reconnects, and the recovery from an unknown command, see the [crate README](../crates/orchestrator/README.md). [Open findings](phase-1b3-integration-review.md) | P1, P3 |
| `diag` | Diagnostic codes, reports, redaction | Reconnect or change settings | No | P1 |
| `stream` | Jitter buffer, clocks, frame queue | Depend on `control` or the UI | No | P2 |
| `adapters/*` | Receiver, decoder, BLE and WDA integrations | Hold session policy | No | P2, P4 |
| `apps/desktop` | Window, renderer, input capture | Create backends outside bootstrap; change state directly | No | P2, P5 |

A crate is added when it has working content. The repository has no placeholder crates. The mock, and every way to create a confirmed target or an orientation record for a test, are compiled only with the feature `test-fixtures`, which a product build must not enable. CI checks this with `scripts/check-production-isolation.sh`.

## Dependency rules

- `contracts` depends on no other project crate.
- `coord`, `control`, `stream` and `diag` depend only on `contracts`.
- `orchestrator` depends on the core crates and never on an adapter.
- Adapters implement core traits. Only the application's bootstrap code chooses adapters.
- The core builds and tests on Linux. Windows code sits behind `cfg(windows)` in adapters and applications.

CI checks these rules for the existing core crates with `scripts/check-dependencies.sh`. The pull request that adds a crate must add its rule.

## Runtime rules

- The reducer is a pure function from state, event and time to state and effects. An executor performs the effects.
- The session state is computed from the stream state, the control state and the closing causes. Nothing assigns it (ADR-0006).
- Input is open only when the set of closing causes is empty (ADR-0003).
- Cleanup of pressed keys and buttons runs outside the command queue. Each invalidation creates one request (ADR-0003).
- The command queue is part of the reducer's state, with at most 64 entries. A command that is not sent has a result with the reason. The reducer records a dispatch before the executor may start the I/O.
- Each subsystem has its own retry budget and at most one reconnect task (ADR-0006). The budget and the schedule are in the reducer's state, so a replay shows every start. The actor only waits for the next deadline.
- An automatic reconnect starts at the end of a transition, after every event of the batch. So a stop, a lost authorization or a choice of the user always goes first ([design record](phase-1b3-s5-design.md#3-one-start)).
- A connection repeats a release that failed at most twice, and only after new evidence: an unlock (ADR-0031) or a check after a reported end (ADR-0033). Time alone repeats nothing.
- A reconnect ends no doubt, no owed release and no lock, and it sends no command again. A control failure never starts, delays or charges an attempt of the stream.
- The stream's input eligibility comes from one table. A visible picture does not mean that input is allowed (ADR-0002).
- A command that starts a new effect needs recent evidence from the iPhone at dispatch (ADR-0002), and again directly before the call of the backend.
- The actor reacts to events while a command runs. A command with an unknown result is never sent again, and closes input until its end is confirmed (ADR-0004).
- Only the orchestrator changes the geometry epoch. Absolute input needs an orientation that was tested on a device (ADR-0005).
- The validation mode is separate from normal input and never opens it (ADR-0005).
- Everything that is ready at the same time goes into one transition. The end of the running command comes first, and at most one command is sent after all of it.
- One actor owns each control backend. It is a plain future: the shell gives it a clock, a timer and ports, and no backend call may block its thread. Only one backend may send input in a session.
- Stream, control and geometry have separate epochs. The dispatch guard rejects a command from any older one.
- Side effects are dispatched at most once.
- The doubt after an unknown command belongs to the process and not to the session. Stopping or restarting a session does not end it ([design record](phase-1b2-design.md#d4-doubt-across-sessions)).
- A stream reconnect without proof of the same device needs a new confirmation of the target ([design record](phase-1b2-design.md#d2-device-continuity)).
- While a session stops, input stays closed, even if no closing cause is left ([design record](phase-1b2-design.md#p-10-stopping)).
- Every queue is bounded. Decoded frames may be dropped, but compressed frames that others reference may not.

## Undecided

These need a maintainer decision or device evidence. Do not implement them before they are decided.

- Which AirPlay receiver to use, and across which process boundary (ADR-0007, deferred until before P2). No receiver is approved.
- How the user confirms that the mirrored and the controlled iPhone are the same (SR-13). This is designed in P3.
- Which UI framework to use. This is decided in P5.
