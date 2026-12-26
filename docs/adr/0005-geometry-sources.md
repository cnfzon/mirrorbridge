# ADR-0005: Geometry sources and relative-only backends

- Status: Proposed
- Date: 2026-12-26
- Resolves: SR-07, SR-08, SR-16
- Classification: Unverified assumption

## Original requirement

Each frame carries a `rotation` and a `geometry_epoch` (1.4). `ControlReady` needs valid metrics (T06). After a rotation, the barrier waits for updated device metrics and compares both coordinate systems (3.10).

## Evidence of the conflict

- We found no orientation field in the receivers we checked. The mirroring code in `shairplay` 0.13.0 reads only a length, a type and a timestamp from the packet header. [UxPlay issue 606](https://github.com/FDH2/UxPlay/issues/606) describes a rotation as a change of size, from 996×2160 to 3840×1772. The size does not distinguish the two landscape directions.
- WDA 17.7.1 already adjusts its window size to the interface orientation and passes that orientation with each gesture (`FBElementCommands.m`, `FBW3CActionsSynthesizer.m`). Applying a rotation again would misplace taps. The specification warns about this but does not say how to detect it.
- BLE reports no metrics and no rotation (2.7), so a BLE session can satisfy neither T06 nor the barrier.
- Both the stream and the orchestrator change `geometry_epoch`.

## Proposed change

1. The orchestrator is the only writer of `geometry_epoch`. The stream reports a `geometry_revision` for each change it sees, and the orchestrator maps it to an epoch.
2. `rotation` means the rotation between the control coordinates and the displayed picture, as 3.9 defines it. An adapter that delivers upright frames, combined with WDA in interface orientation, uses `R0`. `[VERIFY_ON_DEVICE]`
3. Before input opens on an absolute backend, the core checks that the frame and the WDA window have the same orientation and nearly the same aspect ratio. `[ASSUMPTION]` 2% tolerance. A mismatch keeps the gate closed with `GEO-001`.
4. Metrics are required only when `coordinate_mode` is `Absolute` or `Both`. For `Relative`, T06 and the barrier skip metrics but still release buttons and drop old commands.

## Compatibility impact

The mapping functions and test vectors do not change. `FrameMetadata.geometry_epoch` becomes `geometry_revision`. T06, T09, T16 and T17 get a guard that depends on the coordinate mode.

## Alternatives considered

- **Guess the direction from the picture.** Not reliable for symmetric content.
- **Let the user choose the direction.** Useful as a manual correction, but wrong after every turn.
- **Give BLE invented metrics.** This would present relative movement as absolute positioning.

## Required regression tests

- Portrait frames with a landscape window keep the gate closed.
- Upright landscape frames with a landscape window map without a second rotation (UT-C12), for both directions.
- A relative-only backend reaches `Active` without metrics and passes the barrier.
- Twenty rotations in 10 s dispatch no command from an old epoch (IT-07).
