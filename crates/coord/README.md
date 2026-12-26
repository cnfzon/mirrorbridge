# mirrorbridge-coord

Pure coordinate mapping between a Windows window and the iPhone screen. It implements section 3.9 of the [specification](../../docs/specification.md). The conventions are in the [crate documentation](src/lib.rs).

## Rules for callers

- Pass window positions relative to the client area, not to the desktop.
- Apply the DPI once: `dip_to_device` for DIP input, `physical_to_device` for physical pixels.
- For integer pixel positions, use `PhysicalPoint::pixel_center`. Otherwise the first pixel of a right or bottom black bar counts as the edge of the picture.
- Build the transform from the rectangle in which the picture is really drawn. A renderer that rounds the result of `aspect_fit` must pass its rounded rectangle.
- Build a new transform after every change of DPI, viewport, picture size or rotation. This crate does not detect outdated input.

## Design choices

- **Edge tolerance.** A position on the black bars is rejected and never moved into the picture. The only exception is floating-point rounding: a position less than `1.2e-10` px outside the picture counts as its edge. Without it, some positions exactly on the edge would be rejected after a DIP conversion.
- **Limits.** `[ASSUMPTION]` Rectangles are at least 1 px wide and high and lie within ±131,072 px. This keeps the normalized error below `1e-9`.
- **Whole points.** A device size must be a whole number of points, because the specification defines a discrete grid.

## Tests

```sh
cargo test -p mirrorbridge-coord --locked -- --nocapture
```

| Specification | Test | State |
|---|---|---|
| UT-C01 to UT-C08, UT-C10, UT-C11 | `tests/spec_cases.rs` | Implemented |
| UT-C09, geometry epoch mismatch | None | `BLOCKED` by [ADR-0005](../../docs/adr/0005-geometry-sources.md), which decides who owns the epoch |
| UT-C12, no second rotation | `tests/spec_cases.rs` | Only the mapping with `R0`. Detecting the orientation of a backend is `BLOCKED` by ADR-0005 |
| 163,216 fixed cases | `tests/fixed_grid.rs` | Implemented |
| At least 100,000 random cases, fixed seed | `tests/properties.rs` | Four properties with 100,000 cases each, seed `0x4d420001` |

The tests prove the mathematics. Tap accuracy on an iPhone is `UNVERIFIED`. `[VERIFY_ON_DEVICE]`

## Benchmark

```sh
cargo bench -p mirrorbridge-coord --locked
```

First baseline, 2026-12-26, for the path from DIP to device point:

| Item | Value |
|---|---|
| Host | Shared cloud VM, Linux x86_64, 4 vCPU, Intel Xeon 2.30 GHz. Not the target PC. |
| Build | `bench` profile (optimized), rustc 1.100.1 |
| Method | 20,000 batches of 1,000 mappings per rotation, after 2,000 warm-up batches, timed with `std::time::Instant` |
| Median batch, mean per mapping | 22.4 ns to 26.4 ns, depending on the rotation |
| Slowest whole batch | 657 µs |

P95 and P99 of a single mapping are not reported, because one mapping is too short to time on its own. Each mapping took less than the slowest batch of 1,000, so every one stayed below the 1 ms hard gate on this host. The 0.1 ms target for P99 and all results on the target PC are `UNVERIFIED`.
