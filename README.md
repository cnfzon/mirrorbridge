# MirrorBridge

An open-source, low-latency wireless iPhone mirroring and control application for Windows, built with Rust and a modular architecture featuring pluggable streaming and input backends, hardware acceleration, and reproducible testing.

> **Status: Phase 1 (core).** MirrorBridge cannot mirror or control an iPhone yet. The repository contains the specification, the accepted architecture decisions, the roadmap, and four small library crates: shared types, coordinate mapping, the control contract with a mock backend for tests, and the session logic with the actor that runs it. There is no application yet, and the actor has only driven the mock. One Windows PC has passed the first Bluetooth and GPU checks. Nothing has been verified with an iPhone.

## Planned scope

| Mode | How | Status |
|---|---|---|
| Mirror only | AirPlay-compatible receiver | `UNVERIFIED` |
| Standard control | Bluetooth LE mouse and keyboard, through AssistiveTouch | Experimental, `UNVERIFIED` |
| Developer control | WebDriverAgent (WDA), signed and authorized by the user | Experimental, `UNVERIFIED` |

MirrorBridge does not use a jailbreak and does not bypass device authentication, the lock screen or protected content.

## Build

You need [rustup](https://rustup.rs). It installs the toolchain pinned in `rust-toolchain.toml`. On Windows you also need the Visual Studio C++ build tools.

```sh
cargo test --workspace --locked
cargo build --workspace --release --locked
```

## Documentation

| Document | Contents |
|---|---|
| [Specification](docs/specification.md) | The authoritative engineering contract (Traditional Chinese) |
| [Specification review](docs/spec-review.md) | Contradictions, gaps and unverified assumptions |
| [Feasibility report](docs/feasibility-report.md) | Platform limits, open-source research and licensing |
| [Architecture](docs/architecture.md) | Module boundaries and dependency rules |
| [Decision records](docs/adr/) | Accepted decisions and open proposals |
| [Specification amendments](docs/spec-amendments.md) | The contract in force, and the status of every finding |
| [Roadmap](docs/roadmap.md) | Phases P0 to P7 |
| [Phase 1B-2 readiness](docs/phase-1b2-readiness.md) | Plan and entry conditions of the session logic. The [crate README](crates/orchestrator/README.md) describes the result. |
| [Phase 1B-3 plan](docs/phase-1b3-plan.md) | Scope, architecture and exit criteria. All six steps are done ([probes](docs/phase-1b3-s1-design.md), [command queue](docs/phase-1b3-s2-design.md), [actor](docs/phase-1b3-s3-design.md), [heartbeat](docs/phase-1b3-s4-design.md), [retries and reconnects](docs/phase-1b3-s5-design.md), [recovery from a command with an unknown result](docs/phase-1b3-s6-design.md)). The [integration review](docs/phase-1b3-integration-review.md) found defects. The [corrections](docs/phase-1b3-corrections.md) have most of them, and designs for the rest. |
| [Phase 1B-4 plan](docs/phase-1b4-plan.md) | Fault injection, diagnostics and the entry conditions. Not started. |
| [Safety before a device](docs/pre-device-safety.md) | Designs that must be settled before a real backend or iPhone is used |
| [Progress](docs/progress.md) | What is done and what is blocked |
| [Hardware validation](docs/hardware-validation.md) | Tests to run on a Windows PC with an iPhone |
| [BLE HID experiment](docs/experiments/ble-hid-feasibility.md) | Design of the first control prototype |
| [Compatibility](docs/compatibility.md) | Verified and unverified device combinations |
| [Testing](docs/testing.md) | Test levels, commands and evidence rules |
| [Test matrix](docs/testing-matrix.md) | Owner, phase and state of every regression test contract |
| [Performance baseline](docs/performance-baseline.md) | CPU time and memory of the session logic |
| [Known issues](docs/known-issues.md) | Current limits and blockers |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems as described in [SECURITY.md](SECURITY.md).

## License

Original code is available under the [MIT License](LICENSE). Third-party receivers and tools have their own licenses, and several are under the GPL. See the [licensing section](docs/feasibility-report.md#licensing) before you integrate one.

AirPlay, iPhone and iOS are trademarks of Apple Inc. MirrorBridge is not affiliated with Apple.
