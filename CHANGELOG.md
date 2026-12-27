# Changelog

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The project will use [Semantic Versioning](https://semver.org) from its first release.

## [Unreleased]

### Added

- Engineering specification `WIN-IOS-MIRROR-SPEC-001`, with a review and ADR proposals.
- Feasibility report, roadmap and hardware validation plan.
- Rust workspace with the `mirrorbridge-contracts` crate.
- Continuous integration on Linux and Windows.
- `mirrorbridge-control` crate: control backend trait, bounded backend events, command validation, and a deterministic mock backend for tests.
- Shared control types in `mirrorbridge-contracts`. Points and movements in `contracts` and `coord` no longer show their values in `Debug`.
- Read-only Windows capability probe script.
- Specification amendments with the contract baseline and a status for every review finding.
- First hardware results from a Windows PC, and the design of the BLE HID feasibility experiment.
- Accepted ADR-0002 to ADR-0006, and contract baseline CB-3.
- Plan for GPU decoding and rendering benchmarks.
- `mirrorbridge-coord` crate: coordinate mapping between the window and the iPhone screen.
- Dependency rule check for the core crates in CI.
- `EventSnapshot::proves_end_of`, which tells whether a snapshot newly proves the end of one command.
- Design record for phase P1B-2, and proposed ADR-0008 about an unknown operation after a restart.
- ADR-0009, accepted: an event sender never waits for capacity or for the reader, but may wait for a mutex.
- ADR-0010, accepted: the position of a scroll depends on the coordinate mode of the backend.
- `mirrorbridge-orchestrator` crate: a deterministic reducer for session state, input gate, cleanup, geometry barrier and command admission. It has no executor and no connection to a device.
- Session state enums, `SessionSnapshot`, `Orientation` and `Reliability` in `mirrorbridge-contracts`.
- The mock backend records how a command moved the pointer and scrolled.
- CI check that a product build contains neither the mock nor a way to create test evidence.
- Plan for phase P1B-3, and proposed ADR-0011 to ADR-0013 about late probe answers, the origin of a pending release, and recovery confirmed by the user.
- ADR-0011, accepted: the evidence of a late probe answer has the age of the sending.
- Orchestrator: schedule of liveness probes, limits of the video pipeline by facts and their times, requests to rebuild the decoder, the renderer or the stream, and a deterministic stream model for tests.
- Orchestrator: a bounded command queue with merging, deadlines, a rate limit, the dispatch policy of ADR-0002, and probes on demand. Every submitted command gets one result.
- Design of the actor and the executor (step S3, not implemented), and proposed ADR-0014 about the first reconnect after a reported close.

### Changed

- Orchestrator: a result names its command by session and number (`InputIdentity`). A command of a session that nobody knows gets no result.
- Orchestrator: `ProbeSent` and `PeriodicMessage` carry the time at which it happened. A time in the future is refused.
- Orchestrator: only the queue can record a dispatch. `ControlEvent::CommandDispatched` exists only for tests.

### Fixed

- Orchestrator: a waiting command no longer keeps the spare capacity of its text or contacts (CR-13).
- Orchestrator: no request for a probe or a rebuild remains for a stream that ended in the same transition (CR-14).
- Orchestrator: a picture with an older geometry than the confirmed one now closes input until the current picture is back.
- Orchestrator: a probe that was sent after an earlier closure of the input no longer counts for the reopening after a later one.
- Orchestrator: a periodic message that is reported twice counts once for the reopening.
- Orchestrator: a probe that is due together with a stop of the receiver is no longer requested.
