# mirrorbridge-coord

Pure coordinate mapping between a Windows window and the iPhone screen. It implements section 3.9 of the [specification](../../docs/specification.md). The conventions are in the [crate documentation](src/lib.rs).

## Rules for callers

- Pass window positions relative to the client area, not to the desktop.
- Apply the DPI once: `dip_to_device` for DIP input, `physical_to_device` for physical pixels.
- For integer pixel positions, use `PhysicalPoint::pixel_center`. Otherwise the first pixel of a right or bottom black bar counts as the edge of the picture.
- Build the transform from the rectangle in which the picture is really drawn. A renderer that rounds the result of `aspect_fit` must pass its rounded rectangle.
- Build a new transform after every change of DPI, viewport, picture size or rotation. This crate does not detect outdated input.

## Design choices

- **Checked entry points.** Every public function that takes a coordinate checks it, including `forward_rotation` and `inverse_rotation`. The specification shows `inverse_rotation` without an error result. The formulas are the same, but NaN or an out-of-range value returns a `CoordError`, so it cannot become a device position.
- **Edge tolerance.** A position on the black bars is rejected and never moved into the picture. The only exception is floating-point rounding. On each axis, a position counts as the edge if its distance from the rectangle is at most

  `4 * f64::EPSILON * max(|start|, |end|)` px

  where `start` and `end` are the edges on that axis. This is not a fixed distance. It is about `1.7e-12` px for an edge at 1920 px, and at most about `1.2e-10` px, at the coordinate limit of 131,072 px. Without it, some positions exactly on the edge would be rejected after a DIP conversion.
- **Limits.** `[ASSUMPTION]` Rectangles are at least 1 px wide and high and lie within ±131,072 px. This keeps the normalized error below `1e-9`.
- **Whole points.** `[ASSUMPTION]` A device size must be a whole number of points, because the specification defines a discrete grid.

## Tests

```sh
cargo test -p mirrorbridge-coord --locked -- --nocapture
```

| Specification | Test | State |
|---|---|---|
| UT-C01 to UT-C08, UT-C10, UT-C11 | `tests/spec_cases.rs` | Implemented |
| UT-C09, geometry epoch mismatch | None | `NOT_APPLICABLE` here. The orchestrator must check the epoch, and it does not exist yet |
| UT-C12, mapping with `R0` does not rotate again | `tests/spec_cases.rs` | Implemented |
| UT-C12, detecting the orientation of a backend | None | Not implemented. It belongs to the orchestrator and the backend adapter, see [ADR-0005](../../docs/adr/0005-geometry-sources.md) |
| 163,216 fixed cases | `tests/fixed_grid.rs` | Implemented |
| At least 100,000 random cases, fixed seed | `tests/properties.rs` | Five properties with 100,000 cases each, seed `0x4d420001` |

The tests prove the mathematics. Tap accuracy on an iPhone is `UNVERIFIED`. `[VERIFY_ON_DEVICE]`

## Benchmark

```sh
cargo bench -p mirrorbridge-coord --locked
```

The benchmark times batches of 1,000 mappings on the path from DIP to device point.

| Term | Meaning |
|---|---|
| Batch median, batch maximum | Statistics of the time for a whole batch |
| Mean per mapping | Batch median divided by 1,000. An average, not a latency |
| Single-mapping latency, P95, P99 | Not measured. One mapping is too short to time on its own, and a batch statistic is not a percentile of single mappings |

Cloud VM baseline, 2026-12-26. Shared Linux x86_64 VM with 4 vCPU, Intel Xeon 2.30 GHz, rustc 1.100.1, `bench` profile (optimized), `std::time::Instant`. Each rotation ran 20,000 batches after 2,000 warm-up batches. The ranges cover the four rotations.

| Version | Batch median | Batch maximum | Mean per mapping |
|---|---|---|---|
| First version | 22.4 to 26.4 µs | 93.8 to 657.0 µs | 22.4 to 26.4 ns |
| With checked rotation | 24.2 to 29.5 µs | 135.4 to 301.0 µs | 24.2 to 29.5 ns |

The batch maximum is an upper bound for each mapping in the timed batches, so all of them stayed below 1 ms on this host. This does not verify the P99 budget of the specification. All results on the target Windows PC are `UNVERIFIED`. `[VERIFY_ON_DEVICE]`
