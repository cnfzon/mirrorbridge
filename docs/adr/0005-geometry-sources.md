# ADR-0005: Geometry sources and relative-only backends

- Status: Proposed
- Review: Conditional acceptance by the maintainer on 2026-12-26. Revised the same day. Waiting for confirmation.
- Date: 2026-12-26
- Resolves: SR-07, SR-08, SR-16
- Classification: Unverified assumption

Conditional acceptance is not acceptance. Until the status is `Accepted`, the geometry rules of the specification stay in force.

## Original requirement

Each frame carries a `rotation` and a `geometry_epoch` (1.4). `ControlReady` needs valid metrics (T06). After a rotation, the barrier waits for updated device metrics and compares both coordinate systems (3.10).

## Evidence of the conflict

- We found no orientation field in the receivers we checked. The mirroring code in `shairplay` 0.13.0 reads only a length, a type and a timestamp from the packet header. [UxPlay issue 606](https://github.com/FDH2/UxPlay/issues/606) describes a rotation as a change of size, from 996×2160 to 3840×1772. The size does not distinguish the two landscape directions.
- WDA 17.7.1 already adjusts its window size to the interface orientation and passes that orientation with each gesture (`FBElementCommands.m`, `FBW3CActionsSynthesizer.m`). Applying a rotation again would misplace taps. The specification warns about this but does not say how to detect it.
- The same WDA version reports four interface orientations, or "Unknown orientation" (`FBOrientationCommands.m`). It reports the orientation of the device separately, and the two can differ.
- BLE reports no metrics and no rotation (2.7), so a BLE session can satisfy neither T06 nor the barrier.
- Both the stream and the orchestrator change `geometry_epoch`.

## Proposed change

### 1. One owner

The orchestrator is the only writer of `geometry_epoch`. The stream reports a `geometry_revision` for each change it sees, and the orchestrator maps it to an epoch. `FrameMetadata.geometry_epoch` becomes `geometry_revision`.

### 2. Orientation readings

```rust
pub enum Orientation { Portrait, PortraitUpsideDown, LandscapeLeft, LandscapeRight, Unknown }
pub enum Reliability { Verified, Reported, Inferred, None }
```

The values name the **interface** orientation, meaning how the iPhone draws its picture. Adapters must convert, because iOS uses opposite left and right names for the interface and for the device. Each reading also has a source, a time and a revision.

| Source | Can tell | Cannot tell | Reliability |
|---|---|---|---|
| Frame size | Portrait or landscape | 0° or 180°; left or right; anything for a square picture | `Inferred` |
| Orientation from the receiver | Nothing today | — | `None`. None of the examined receivers has it. |
| WDA interface orientation | All four values, or unknown | Whether its touch coordinates follow it | `Reported`. `Verified` only with a passed W4 for the same WDA and iOS versions. |
| WDA device orientation | How the phone is held | How the interface is drawn, for example with rotation lock | `None` for mapping. Never used. |
| BLE | Nothing | Everything | `None` |
| Choice by the user | What the user sees | — | `Reported`, until the next geometry change |

An aspect ratio is not an orientation source.

### 3. Transform validity

`rotation` means the rotation from control coordinates to the displayed picture, as 3.9 defines it. An adapter with upright frames, combined with WDA in interface orientation, is expected to use `R0` in all four orientations. `[VERIFY_ON_DEVICE]`

| Validity | Meaning |
|---|---|
| `Valid` | Every check below passed for the current snapshot |
| `Ambiguous` | Nothing contradicts the transform, but a check is missing or cannot decide |
| `Invalid` | A check failed |

Only `Valid` allows absolute input. `Ambiguous` and `Invalid` never do, and nothing turns them into `Valid` automatically after a wait.

The checks, all required:

1. **Convention verified.** The combination of receiver, WDA version and iOS major version has a recorded pass of test W4 in portrait and both landscape directions. This shows which `rotation` the combination needs, and that left and right, and 0° and 180°, are not swapped. Without this record the result is `Ambiguous`.
2. **Orientation known.** The control side reports one of the four values, read after the latest geometry change. `Unknown` gives `Ambiguous`.
3. **Same class.** Frame and control window are both portrait or both landscape. Otherwise `Invalid`, code `GEO-001`.
4. **Same shape.** The aspect ratios differ by at most 2% `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`. Otherwise `Invalid`. **A match is necessary and never sufficient.**
5. **Stable.** Two control readings, one before and one after the first frame of the new geometry was presented, agree. Otherwise read again within the barrier time.
6. **Orientation covered.** The current orientation was part of the W4 record. Upside-down portrait is not covered by W4, so it is `Ambiguous` until a test exists.

### 4. Telling 0° from 180°, and left from right

- The picture size is the same in both cases, so the stream can never decide this.
- The control side decides it, through checks 1 and 2.
- A turn from one landscape direction directly to the other changes no size, and the stream reports nothing. The change of the control orientation must therefore start the rotation barrier by itself. A backend without such an event is read with every health check, at 1,000 ms intervals. `[ASSUMPTION]`
- A further check may compare a WDA screenshot with the current frame in all four rotations, in memory only. It can lower the validity to `Ambiguous` or `Invalid`, but can never raise it, because symmetric pictures match several rotations. P4B decides whether it is worth its cost.

### 5. Geometry snapshot

The orchestrator publishes one immutable `GeometrySnapshot`. It holds `geometry_epoch`, `stream_epoch`, `geometry_revision`, `control_epoch`, content rectangle, frame size, `rotation`, orientation readings, metrics if present, and the validity.

It is created when the barrier completes, and it takes effect when the UI reports that it presented it. It ends at once, and `geometry_epoch` increases, when any of these changes:

- `geometry_revision`, `stream_epoch` or `control_epoch`
- the control orientation, or the device metrics
- the content rectangle, window size, monitor or DPI
- the crop or frame size

No component may change a snapshot or use values from two of them.

### 6. Gate rules by coordinate mode

| | `Relative` | `Absolute` | `Both` |
|---|---|---|---|
| Metrics for `ControlReady` (T06) | Not required | Required | Not required for `Ready`. Required before the first absolute command. |
| Barrier after a change | Cleanup, discard, one stable presented frame | The same, and a `Valid` transform | As `Relative`. The transform is evaluated separately. |
| `Ambiguous` or `Invalid` transform | No effect | `GeometryPending` stays, input closed | Relative commands allowed. Absolute commands rejected with `StaleGeometry` before any I/O. |
| Unknown orientation | No effect. The user steers by the visible pointer. | Input closed | As the row above |
| Command with a `NormalizedPoint` | Rejected with `UnsupportedOperation` | Needs a `Valid` snapshot | Needs a `Valid` snapshot |
| Missing or failing metrics | No effect | Not `Ready` | Limited to relative commands |

`None` accepts no pointer commands. Keyboard commands need no transform, but they need an open gate.

A backend may report `Both` only if both modes have their own device evidence, as the frozen capability rule 3 requires. Relative commands on a `Both` backend must not depend on the absolute path.

The UI shows when absolute input is unavailable and why. There is no setting to override it.

## Compatibility impact

The mapping functions and test vectors do not change, so P1A does not depend on this record. `FrameMetadata.geometry_epoch` becomes `geometry_revision`. T06, T09, T16 and T17 get a guard that depends on the coordinate mode.

An absolute backend cannot open input until W4 passed for its version combination. This is intended.

## Alternatives considered

- **Accept a matching aspect ratio.** Rejected by the maintainer. It cannot see 180° errors.
- **Guess the direction from the picture.** Not reliable for symmetric content.
- **Let the user choose the direction.** Useful as a correction, but wrong after every turn. It does not replace check 1.
- **Send a test tap and watch the picture.** It would have side effects on the phone.
- **Give BLE invented metrics.** This would present relative movement as absolute positioning.

## Required regression tests

| ID | Situation | Expected |
|---|---|---|
| RT-05-01 | Portrait frame, landscape window | `Invalid`, `GEO-001`, absolute input closed |
| RT-05-02 | Upright landscape frame, landscape window, each direction, verified combination | `Valid` without a second rotation (UT-C12) |
| RT-05-03 | Landscape left and landscape right with identical sizes, no verified record | `Ambiguous`, closed |
| RT-05-04 | Portrait and upside-down portrait with identical sizes | Upside-down is `Ambiguous`, closed |
| RT-05-05 | Direct turn from left to right with no change in the stream | The control reading starts the barrier. No command from the old epoch is sent. |
| RT-05-06 | Matching ratio, but unknown orientation | `Ambiguous`, closed |
| RT-05-07 | Square picture | Class cannot be decided from the stream: `Ambiguous` |
| RT-05-08 | Ratio differs by 1.9%, 2.0% and 2.1% | Passes, passes, `Invalid` |
| RT-05-09 | Orientation read before the change, or two readings that disagree | Not used; `GeometryPending` stays after 500 ms with a diagnostic |
| RT-05-10 | Interface and device orientation differ | Only the interface orientation is used |
| RT-05-11 | Relative backend without metrics | Reaches `Active` and passes the barrier. A `Tap` is rejected. |
| RT-05-12 | `Both` with an `Ambiguous` transform, and with failing metrics | Relative commands work. Absolute commands are rejected before any I/O. |
| RT-05-13 | Each event that ends a snapshot | New epoch, old commands rejected |
| RT-05-14 | Twenty rotations in 10 s (IT-07) | No command from an old epoch |
| RT-05-15 | `Ambiguous` for any length of time | Never becomes `Valid` by waiting |
| RT-05-16 | Stream reports a revision while the orchestrator increments the epoch | Exactly one writer, epochs strictly increase |
