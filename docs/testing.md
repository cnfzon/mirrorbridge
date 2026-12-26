# Testing

## Commands

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

CI runs all four on Linux. On Windows it runs Clippy, the tests, the release build and a smoke test of the probe script.

The specification also lists test runs with `--no-default-features` and `--features test-fixtures`. No crate has a feature yet, so these runs are `NOT_APPLICABLE`. The pull request that adds the first feature must add them to CI.

## Levels

| Level | Type | Where | Status |
|---|---|---|---|
| L0 | Format, lint, build | CI | PASS |
| L1 | Unit tests | CI | Three tests of coordinate validation |
| L2 | Property-based tests | CI | From P1 |
| L3 | Backend contract tests | CI, mock backend | From P1 |
| L4 | Fault injection | CI, virtual clock | From P1, complete in P3 |
| L5 | Windows integration | Windows PC | From P2 |
| L6 | Physical device smoke tests | Windows PC and iPhone | From P2, see the [plan](hardware-validation.md) |
| L7 | Performance and soak | Fixed test bench | P6 |

The full test matrices (UT, CT, IT and the device checklist) are in [part five of the specification](specification.md#交付物五fable-52-max-驗收契約與測試矩陣). Use those IDs in test names or comments, so that coverage can be traced.

## Regression test contracts

The ADRs define additional tests with the prefix `RT`, followed by the ADR number. The ADR has the situation and the expected result. A contract is a promise to write the test and never evidence that it passed.

| Tests | Record | Subject | Phase | May be implemented | Status |
|---|---|---|---|---|---|
| RT-02-01 to RT-02-11 | [ADR-0002](adr/0002-static-screen-liveness.md#required-regression-tests) | Stream liveness | P1B, P2 | After acceptance | UNVERIFIED |
| RT-03-01 to RT-03-11 | [ADR-0003](adr/0003-input-gate-and-release.md#required-regression-tests) | Input gate and cleanup | P1B, P3 | In P1B | UNVERIFIED |
| RT-04-01 to RT-04-16 | [ADR-0004](adr/0004-control-contract-amendments.md#required-regression-tests) | Control contract | P1B | After acceptance | UNVERIFIED |
| RT-05-01 to RT-05-16 | [ADR-0005](adr/0005-geometry-sources.md#required-regression-tests) | Geometry | P1B, P4B | After acceptance | UNVERIFIED |
| RT-06-01 to RT-06-15 | [ADR-0006](adr/0006-session-derivation.md#required-regression-tests) | Session and retries | P1B, P3 | In P1B | UNVERIFIED |

If ADR-0002 is accepted, IT-06 is split into three cases. Until then, the original criteria apply.

## Evidence rules

- `PASS` needs a command, or a manual procedure, and its actual output.
- `UNVERIFIED` means that nobody has run the test. It is not a soft pass.
- A mock proves the logic of the core. It proves nothing about iOS, Bluetooth or WDA.
- The hosted Windows runner proves that code builds and scripts start. Its hardware results are meaningless.
- Report P50, P95, P99 and the maximum for performance, never only an average. Pipeline latency inside Windows is not end-to-end latency.
- Save the failing seed or the smallest failing case as a regression test.
