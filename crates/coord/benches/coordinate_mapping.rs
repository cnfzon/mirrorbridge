//! Baseline benchmark of the DIP-to-device-point path.
//!
//! One mapping takes nanoseconds, which is close to the resolution and overhead
//! of the clock. The benchmark therefore times whole batches, and every number is
//! about a batch:
//!
//! - The batch median and maximum are statistics of the time for a whole batch.
//! - The mean per mapping is the batch median divided by the batch size.
//!
//! The latency of a single mapping, and so its P95 and P99, is not measured. The
//! batch maximum is only an upper bound for the mappings in the timed batches.
//!
//! Run with `cargo bench -p mirrorbridge-coord --locked`.

use std::hint::black_box;
use std::process::Command;
use std::time::Instant;

use mirrorbridge_contracts::{DevicePoint, Rotation};
use mirrorbridge_coord::{
    aspect_fit, CoordError, CoordinateTransform, DipPoint, Dpi, LogicalGrid, PhysicalRect,
    PixelSize,
};

const BATCH: usize = 1_000;
const BATCHES: usize = 20_000;
const WARM_UP_BATCHES: usize = 2_000;

fn main() {
    println!(
        "profile:  {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "bench (optimized)"
        }
    );
    println!("compiler: {}", compiler());
    println!(
        "host:     {} {}, {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cpu()
    );
    println!("method:   {BATCHES} batches of {BATCH} mappings, std::time::Instant per batch");

    for (name, rotation) in [
        ("R0", Rotation::R0),
        ("R90", Rotation::R90),
        ("R180", Rotation::R180),
        ("R270", Rotation::R270),
    ] {
        run(name, rotation);
    }
}

fn run(name: &str, rotation: Rotation) {
    let viewport = PhysicalRect::new(0.0, 0.0, 1920.0, 1080.0).unwrap();
    let size = PixelSize {
        width_px: 1170,
        height_px: 2532,
    };
    let content = aspect_fit(&viewport, size).unwrap();
    let transform = CoordinateTransform::new(Dpi::new(144).unwrap(), content, rotation);
    let grid = LogicalGrid::new(390.0, 844.0).unwrap();

    // Positions inside the picture, because a rejection returns early.
    let points: Vec<DipPoint> = (0..BATCH)
        .map(|i| DipPoint {
            x_dip: (480 + i * 37 % 320) as f64,
            y_dip: (i * 101 % 720) as f64,
        })
        .collect();
    assert!(points.iter().all(|p| map(&transform, &grid, *p).is_ok()));

    let mut batch_ns: Vec<u128> = Vec::with_capacity(BATCHES);
    for i in 0..WARM_UP_BATCHES + BATCHES {
        let start = Instant::now();
        for p in &points {
            let _ = black_box(map(black_box(&transform), black_box(&grid), black_box(*p)));
        }
        let elapsed = start.elapsed().as_nanos();
        if i >= WARM_UP_BATCHES {
            batch_ns.push(elapsed);
        }
    }
    batch_ns.sort_unstable();
    let median_ns = batch_ns[BATCHES / 2] as f64;
    println!(
        "{name:<5} batch median {:.2} us, batch maximum {:.1} us, mean per mapping {:.2} ns",
        median_ns / 1_000.0,
        batch_ns[BATCHES - 1] as f64 / 1_000.0,
        median_ns / BATCH as f64,
    );
}

fn map(
    t: &CoordinateTransform,
    grid: &LogicalGrid,
    p: DipPoint,
) -> Result<DevicePoint, CoordError> {
    grid.to_device_point(t.dip_to_device(p)?)
}

fn compiler() -> String {
    Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map_or_else(|| "unknown".into(), |s| s.trim().into())
}

fn cpu() -> String {
    std::env::var("PROCESSOR_IDENTIFIER")
        .ok()
        .or_else(|| {
            let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
            let line = info.lines().find(|l| l.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().into())
        })
        .unwrap_or_else(|| "unknown CPU".into())
}
