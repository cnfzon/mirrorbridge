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
| `contracts` | Shared types, errors, clock | Depend on another project crate | Partly | P0, P1 |
| `coord` | Pure coordinate and rotation functions | Do I/O; use `windows`, `tokio` or `reqwest` | No | P1 |
| `control` | `ControlBackend`, commands, capabilities, mock | Depend on `stream` or a renderer | No | P1 |
| `orchestrator` | Reducer, session state, scheduling, recovery | Implement protocols or call GPU APIs | No | P1, P3 |
| `diag` | Diagnostic codes, reports, redaction | Reconnect or change settings | No | P1 |
| `stream` | Jitter buffer, clocks, frame queue | Depend on `control` or the UI | No | P2 |
| `adapters/*` | Receiver, decoder, BLE and WDA integrations | Hold session policy | No | P2, P4 |
| `apps/desktop` | Window, renderer, input capture | Create backends outside bootstrap; change state directly | No | P2, P5 |

A crate is added when it has working content. The repository has no placeholder crates.

## Dependency rules

- `contracts` depends on no other project crate.
- `coord`, `control`, `stream` and `diag` depend only on `contracts`.
- `orchestrator` depends on the core crates and never on an adapter.
- Adapters implement core traits. Only the application's bootstrap code chooses adapters.
- The core builds and tests on Linux. Windows code sits behind `cfg(windows)` in adapters and applications.

P1 adds a CI check of these rules, based on `cargo metadata`, together with the second crate. With one crate there is nothing to check.

## Runtime rules

- The reducer is a pure function from state, event and time to state and effects. An executor performs the effects.
- The session state is computed from the stream state, the control state and the closing causes. Nothing assigns it (ADR-0006).
- Input is open only when the set of closing causes is empty (ADR-0003).
- Cleanup of pressed keys and buttons runs outside the command queue. Each invalidation creates one request (ADR-0003).
- Each subsystem has its own retry budget and at most one reconnect task (ADR-0006).
- One actor owns each control backend. Only one backend may send input in a session.
- Stream, control and geometry have separate epochs. The dispatch guard rejects a command from any older one.
- Side effects are dispatched at most once.
- Every queue is bounded. Decoded frames may be dropped, but compressed frames that others reference may not.

## Undecided

These need a maintainer decision or device evidence. The [decision records](adr/README.md) have the details. Do not implement them before they are accepted.

- How to tell a static iPhone screen from a stalled stream (ADR-0002, revised, waiting for confirmation).
- Backend events, timeouts and recovery while a command may still run (ADR-0004, revised, waiting for confirmation).
- Orientation sources and when an absolute position can be trusted (ADR-0005, revised, waiting for confirmation).
- Which AirPlay receiver to use, and across which process boundary (ADR-0007, deferred until before P2). No receiver is approved.
- Which UI framework to use. This is decided in P5.
