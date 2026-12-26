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
- Proposed ADR-0009 about what an event sender guarantees.
