# ADR-0001: Modular Rust core with replaceable adapters

- Status: Accepted. The specification froze these decisions in v1.0. This record adds none.
- Date: 2026-12-26

## Context

MirrorBridge combines an undocumented streaming protocol, a Bluetooth role that depends on hardware, and an automation tool that depends on Apple signing. Any of them can fail or change without warning. The parts that must be correct, such as input safety, need tests that do not depend on them.

## Decision

- Build a modular monolith: a portable Rust core, a native Windows shell and pluggable adapters.
- Give stream and control independent state machines. Derive the session state from both.
- Put control behind the `ControlBackend` trait, with BLE HID, WDA and mock implementations.
- Make all state changes in a deterministic reducer that receives time and randomness as input.
- Guard input with session, control and geometry epochs, a capability revision and a deadline. Dispatch side effects at most once.
- Support mirror-only operation without any control backend.

## Consequences

- The core can be tested on Linux with virtual time and injected faults.
- A failed control backend degrades the session but leaves the picture running.
- Types have to cross crate boundaries through `contracts`, which adds some mapping code.
- Real devices still need separate validation, because mocks cannot prove platform behavior.

## Source

Specification sections 1.1, 1.3, 2.4, 2.6, 3.1, 3.3, 3.8, and the final review table.
