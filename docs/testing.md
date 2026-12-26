# Testing

## Commands

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
./scripts/check-dependencies.sh
```

CI runs all five on Linux. The last one needs `bash` and `jq`. On Windows it runs Clippy, the tests, the release build and a smoke test of the probe script.

The specification also lists test runs with `--no-default-features` and `--features test-fixtures`. CI runs both on Linux. The feature `test-fixtures` of `mirrorbridge-control` contains the mock backend. The crate's own tests turn it on by themselves. A further Clippy run checks the libraries without it, as a product uses them.

## Levels

| Level | Type | Where | Status |
|---|---|---|---|
| L0 | Format, lint, build | CI | PASS |
| L1 | Unit tests | CI | PASS for `contracts`, `control` and `coord`. All levels together: 173 test functions. |
| L2 | Property-based tests | CI | PASS: 5 properties for `coord` and 11 for `control`, 100,000 cases each, and one fixed grid of 163,216 cases |
| L3 | Backend contract tests | CI, mock backend | PASS for CT-01 to CT-10 with the mock. No real backend exists. |
| L4 | Fault injection | CI, virtual clock | PASS for the faults of the mock. Complete in P3. |
| L5 | Windows integration | Windows PC | From P2 |
| L6 | Physical device smoke tests | Windows PC and iPhone | From P2, see the [plan](hardware-validation.md) |
| L7 | Performance and soak | Fixed test bench | P6 |

The full test matrices (UT, CT, IT and the device checklist) are in [part five of the specification](specification.md#交付物五fable-52-max-驗收契約與測試矩陣). Use those IDs in test names or comments, so that coverage can be traced.

## Coordinate tests of the specification

| Tests | Implemented | Passing | Device-verified |
|---|---|---|---|
| UT-C01 to UT-C08, UT-C10, UT-C11 | Yes, in `coord` | Yes | No, needs W4 |
| UT-C12 | Mapping part only | Mapping part only | No, needs W4 |
| UT-C09 | No. Belongs to the orchestrator, P1B. | No | No |

The [crate README](../crates/coord/README.md) maps each ID to its test.

## Regression test contracts

The ADRs define additional tests with the prefix `RT`, followed by the ADR number. The ADR has the situation and the expected result. A contract is a promise to write the test and never evidence that it passed.

| Tests | Record | Subject | Phase | Defined | Implemented | Executed | Passing | Device-verified |
|---|---|---|---|---|---|---|---|---|
| RT-02-01 to -23 | [ADR-0002](adr/0002-static-screen-liveness.md#required-regression-tests) | Stream liveness and dispatch | P1B, P2, P3 | 23 | 0 | 0 | 0 | 0 |
| RT-03-01 to -11 | [ADR-0003](adr/0003-input-gate-and-release.md#required-regression-tests) | Input gate and cleanup | P1B, P3 | 11 | 0 (1 partly) | 0 | 0 | 0 |
| RT-04-01 to -30 | [ADR-0004](adr/0004-control-contract-amendments.md#required-regression-tests) | Control contract | P1B | 30 | 7 (14 partly) | 7 | 7 | 0 |
| RT-05-01 to -34 | [ADR-0005](adr/0005-geometry-sources.md#required-regression-tests) | Geometry and validation mode | P1B, P4B | 34 | 0 | 0 | 0 | 0 |
| RT-06-01 to -15 | [ADR-0006](adr/0006-session-derivation.md#required-regression-tests) | Session and retries | P1B, P3 | 15 | 0 | 0 | 0 | 0 |
| RT-X-01 to -09 | [Rules across records](spec-amendments.md#rules-across-several-records) | Combined situations | P1B, P3 | 9 | 0 | 0 | 0 | 0 |
| **Total** | | | | **122** | **7** (15 partly) | **7** | **7** | **0** |

The [test matrix](testing-matrix.md) has the owner, phase and state of each contract. A partly implemented contract is not counted as implemented, executed or passing. All others are `UNVERIFIED`. The table includes the tests of [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5), which reach `main` only when it is merged. ADR-0002 splits IT-06 into three cases and keeps the criterion of IT-03.

The [test mapping](phase-1b2-test-mapping.md) defines 42 further tests with the prefix `P1B2`, and 8 cases that existing contracts already cover. They are counted separately and none is implemented.

## GPU benchmark plan for P2

This is a plan. Nothing here is implemented, and every result is `UNVERIFIED`. It extends tests G2 to G4 in the [validation plan](hardware-validation.md#g-gpu-and-decoding).

| ID | Decode | Render | Cross-adapter copy | Status |
|---|---|---|---|---|
| GB-1 | Intel | Intel | No | UNVERIFIED |
| GB-2 | NVIDIA | NVIDIA | No | UNVERIFIED |
| GB-3 | NVIDIA | Intel | Yes | UNVERIFIED |
| GB-4 | Intel | NVIDIA | Yes | UNVERIFIED |
| GB-5 | CPU | Intel, and NVIDIA as a second run | Upload from memory | UNVERIFIED |

- A combination that cannot be built or that the driver refuses is recorded as `NOT_APPLICABLE` or `BLOCKED`, with the reason. It is not replaced by another one.
- Record which GPU drives the display. On a laptop, Windows may add a copy of its own when the renderer runs on the other GPU.
- Use the same recorded H.264 and HEVC clips for every combination, at 996 × 2160 and 1170 × 2532. Use three runs of at least 1,000 frames.

| Measurement | Method `[ASSUMPTION]` |
|---|---|
| Decode latency | From handing over the compressed frame to the finished texture, confirmed by the GPU |
| Presentation latency | From the finished texture to the presentation time that the swap chain reports |
| Cross-adapter transfer cost | Time and bytes of the copy, measured separately |
| GPU utilization | For each GPU, video engine and 3D engine separately |
| CPU utilization | Of the process, and of the whole system |
| Frame drops | By cause: decoder, latest-frame-wins, presentation |
| Power | Only where the driver or battery reports it. Otherwise `NOT_APPLICABLE`. |

Report P50, P95, P99 and the maximum. Also record that hardware decoding was really in use, because a listed mode (G1) does not prove it. The results decide the default GPU for decoding, and whether the user needs a setting.

## Evidence rules

- `PASS` needs a command, or a manual procedure, and its actual output.
- `UNVERIFIED` means that nobody has run the test. It is not a soft pass.
- A mock proves the logic of the core. It proves nothing about iOS, Bluetooth or WDA.
- The hosted Windows runner proves that code builds and scripts start. Its hardware results are meaningless.
- Report P50, P95, P99 and the maximum for performance, never only an average. Pipeline latency inside Windows is not end-to-end latency.
- Save the failing seed or the smallest failing case as a regression test.
