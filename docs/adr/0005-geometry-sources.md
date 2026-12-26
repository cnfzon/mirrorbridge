# ADR-0005: Geometry sources and relative-only backends

- Status: Accepted
- Accepted: 2026-12-26, under the maintainer's authorization in Master Task 003, after its conditions were met
- Date: 2026-12-26
- Resolves: SR-07, SR-08, SR-16
- Classification: Unverified assumption

## Original requirement

Each frame carries a `rotation` and a `geometry_epoch` (1.4). `ControlReady` needs valid metrics (T06). After a rotation, the barrier waits for updated device metrics and compares both coordinate systems (3.10).

## Evidence of the conflict

- We found no orientation field in the receivers we checked. The mirroring code in `shairplay` 0.13.0 reads only a length, a type and a timestamp from the packet header. [UxPlay issue 606](https://github.com/FDH2/UxPlay/issues/606) describes a rotation as a change of size, from 996×2160 to 3840×1772. The size does not distinguish the two landscape directions.
- WDA 17.7.1 already adjusts its window size to the interface orientation and passes that orientation with each gesture (`FBElementCommands.m`, `FBW3CActionsSynthesizer.m`). Applying a rotation again would misplace taps. The specification warns about this but does not say how to detect it.
- The same WDA version reports four interface orientations, or "Unknown orientation" (`FBOrientationCommands.m`). It reports the orientation of the device separately, and the two can differ.
- BLE reports no metrics and no rotation (2.7), so a BLE session can satisfy neither T06 nor the barrier.
- Both the stream and the orchestrator change `geometry_epoch`.

## Decision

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
| WDA interface orientation | All four values, or unknown | Whether its touch coordinates follow it | `Reported`. `Verified` only for the orientations that a passed W4 covered, with the same versions. |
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

1. **Orientation verified.** There is a recorded pass of test W4 for **this orientation** and this combination of receiver, WDA version and iOS major version. It shows which `rotation` is needed. Without it the result is `Ambiguous`. Point 5 defines what a record covers.
2. **Orientation known.** The control side reports one of the four values, read after the latest geometry change. `Unknown` gives `Ambiguous`.
3. **Same class.** Frame and control window are both portrait or both landscape. Otherwise `Invalid`, code `GEO-001`.
4. **Same shape.** The aspect ratios differ by at most 2% `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`. Otherwise `Invalid`. **A match is necessary and never sufficient.**
5. **Stable.** Two control readings, one before and one after the first frame of the new geometry was presented, agree. Otherwise read again within the barrier time.

### 4. Telling 0° from 180°, and left from right

- The picture size is the same in both cases, so the stream can never decide this.
- The control side decides it, through checks 1 and 2, and only for orientations that were tested.
- A turn from one landscape direction directly to the other changes no size, and the stream reports nothing. The change of the control orientation must therefore start the rotation barrier by itself. A backend without such an event is read with every health check, at 1,000 ms intervals. `[ASSUMPTION]`
- A further check may compare a WDA screenshot with the current frame in all four rotations, in memory only. It can lower the validity to `Ambiguous` or `Invalid`, but can never raise it, because symmetric pictures match several rotations. P4B decides whether it is worth its cost.

### 5. What a W4 record covers

Evidence is stored for each orientation separately. A direction is verified only if W4 tapped its grid **in that direction**.

| Tested | Verified | Not verified |
|---|---|---|
| Portrait only | Portrait | The other three |
| Portrait and both landscape directions | Those three | `PortraitUpsideDown` |
| All four | All four | — |

- Results are never extended to another direction, not even by calculation from the other three.
- `PortraitUpsideDown` stays `Ambiguous` until W4 passed on a device that shows it. Many iPhones never do.
- A record ends when the receiver version, the WDA version, the iOS major version or the device model class changes. A failed later run also ends it.

### 6. Validation mode

Check 1 needs W4, and W4 needs absolute taps, which check 1 forbids. The **Explicit Calibration / Validation Mode** solves this. It is a separate mode for collecting evidence and is not a way to use the phone.

| State | Meaning |
|---|---|
| `Inactive` | Normal rules. Every session starts here. |
| `Armed` | The user started the mode. Its conditions are being checked. No tap is sent. |
| `Running` | The predefined taps are sent |
| `Finished`, `Aborted` | No more taps. Normal input is still closed. |

**Start.** All of these are required:

- The user starts the mode explicitly, for one orientation. No setting, script or earlier consent can start it.
- The user has confirmed the target device in this session, and `TargetUnconfirmed` ([ADR-0002](0002-static-screen-liveness.md)) is not set.
- A dedicated test surface is in the foreground. It has no links, buttons or input fields, a tap on it has no effect except to show where it landed, and it shows a one-time code. The user compares the code with the mirrored picture. This ties the surface, the picture and the controlled phone together. `[ASSUMPTION]` A static local web page is enough; P4B decides.
- The stream eligibility is `Full` or `Limited`, control is `Ready`, and no closing cause is set except `GeometryPending` and, once armed, `ValidationActive`.
- Only the missing record of check 1 keeps the transform from being `Valid`. If any other check fails or is open, or the transform is `Invalid`, the mode does not start.

**What it may send.** Exactly nine taps for the chosen orientation, at 10%, 50% and 90% of the width and height, in a fixed order. They are constants in the code. The run uses one of the four `rotation` values, `R0` unless the user picks another for a further run. A wrong value makes the taps miss, and W4 fails. The mode has no parameter for a position, text, key, swipe or script, and it does not forward mouse, keyboard or touch input from the user.

**Its own authorization.** When the mode is armed, it adds the closing cause `ValidationActive`. The normal input gate is therefore closed for the whole time. The nine taps do not pass the normal gate. They pass a separate check directly before each dispatch: all start conditions still hold, the state is `Running`, the tap is the next one in the list, the dispatch checks D1, D3 and D4 of ADR-0002 pass, and the frozen dispatch guard and at-most-once rule accept it. This check accepts no other command, and the normal path does not know it. Production eligibility never reads the state of this mode.

**Limits.** 5 s for each tap and 120 s for the run `[ASSUMPTION]`. The user can cancel at any time. A tap is never repeated. A tap with an `Unknown` result aborts the run, and ADR-0004 applies.

**Exit.** The mode aborts on device lock, disconnect, any geometry change or mismatch, a change of the target, `Closed` stream eligibility, the test surface leaving the foreground, a time limit, cancellation, or `UserStop`. If a tap was sent, the end of the run creates one cleanup request, also after a complete run. This is needed although the normal gate was already closed, because the taps went out during that time. Several exit events create only one request.

**After the end.** The mode never opens normal input. `ValidationActive` stays until the user chooses to resume control, in a separate action after the end. Then the normal checks decide, with the new record if W4 passed.

**What it records.** Versions, device model class, orientation, number of taps, number of passes, largest error in points, the `rotation` that was tested, and the date. No screenshot, one-time code, device identifier or content of the phone.

This point is a design contract. P4B implements it. Nothing in P1 to P3 may send a validation tap to a real device.

### 7. Geometry snapshot

The orchestrator publishes one immutable `GeometrySnapshot`. It holds `geometry_epoch`, `stream_epoch`, `geometry_revision`, `control_epoch`, content rectangle, frame size, `rotation`, orientation readings, metrics if present, and the validity. No component may change a snapshot or use values from two of them.

It is created when the barrier completes. It takes effect when the UI acknowledges that it presented the snapshot with this `geometry_epoch`. It ends at once, `geometry_epoch` increases, and the barrier starts when one of these happens:

| Event | Rule |
|---|---|
| `geometry_revision`, `stream_epoch` or `control_epoch` changes | A new snapshot is needed |
| Orientation changes with an identical frame size | The control reading starts the barrier. The stream does not need to report anything. |
| The window moves to a monitor with another DPI | New content rectangle in physical pixels. The old and the new DPI are never mixed. |
| The window is resized while a gesture is active | The gesture is cancelled with one cleanup request, at once. The new snapshot is committed when the size was stable for 50 ms `[ASSUMPTION]`. Later input in the same drag is discarded until a new press. |
| The crop or frame size changes | As above, even if the visible size stays the same |
| Device metrics change | A new snapshot is needed |
| A W4 record is added or ends | The validity must be computed again |
| The control backend is switched | The snapshot and all its metrics and orientation readings are discarded. A snapshot that was still pending is discarded too. The new backend starts without metrics. |

Two cases need a closer rule:

- **Metrics refresh fails.** The old metrics are never used again. On an `Absolute` backend `GeometryPending` stays. A `Both` backend is limited to relative commands. The refresh is repeated at the health check interval. It does not cause a reconnect by itself, because the health check decides that.
- **Late acknowledgement.** An acknowledgement with a `geometry_epoch` other than that of the newest pending snapshot is ignored and counted. It opens nothing.

### 8. Gate rules by coordinate mode

| | `Relative` | `Absolute` | `Both` |
|---|---|---|---|
| Metrics for `ControlReady` (T06) | Not required | Required | Not required for `Ready`. Required before the first absolute command. |
| Barrier after a change | Cleanup, discard, one stable presented frame | The same, and a `Valid` transform | As `Relative`. The transform is evaluated separately. |
| `Ambiguous` or `Invalid` transform | No effect | `GeometryPending` stays, input closed | Relative commands allowed. Absolute commands rejected with `StaleGeometry` before any I/O. |
| Unknown orientation | No effect. The user steers by the visible pointer. | Input closed | As the row above |
| Command with a `NormalizedPoint` | Rejected with `UnsupportedOperation` | Needs a `Valid` snapshot | Needs a `Valid` snapshot |
| Missing or failing metrics | No effect | Not `Ready` | Limited to relative commands |

`None` accepts no pointer commands. Keyboard commands need no transform, but they need an open gate.

A backend may report `Both` only if both modes have their own device evidence, as the frozen capability rule 3 requires. Relative commands on a `Both` backend must not depend on the absolute path. While the barrier runs, `GeometryPending` closes both command types on such a backend. The two are treated differently only after it completed.

The UI shows when absolute input is unavailable and why. There is no setting to override it.

## Compatibility impact

The mapping functions and test vectors do not change, so P1A does not depend on this record. `FrameMetadata.geometry_epoch` becomes `geometry_revision`. T06, T09, T16 and T17 get a guard that depends on the coordinate mode.

It adds the closing cause `ValidationActive` to the list in [ADR-0003](0003-input-gate-and-release.md). It is shown as `Closed`, and its display priority is the lowest. The rule that the gate opens only without any cause stays the same.

An absolute backend cannot open normal input until W4 passed for the current orientation and version combination. This is intended.

## Alternatives considered

- **Accept a matching aspect ratio.** Rejected by the maintainer. It cannot see 180° errors.
- **Guess the direction from the picture.** Not reliable for symmetric content.
- **Let the user choose the direction.** Useful as a correction, but wrong after every turn. It does not replace check 1.
- **Send a test tap during normal use and watch the picture.** It would have side effects on the phone. The validation mode avoids this with a test surface.
- **Loosen check 1 for the first run.** An `Ambiguous` transform would then reach normal input.
- **Run W4 with a separate tool outside the application.** It would not test our own mapping.
- **Treat upside-down as verified after the other three.** Plausible, but not tested.
- **Give BLE invented metrics.** This would present relative movement as absolute positioning.

## Required regression tests

| ID | Situation | Expected |
|---|---|---|
| RT-05-01 | Portrait frame, landscape window | `Invalid`, `GEO-001`, absolute input closed |
| RT-05-02 | Upright landscape frame, landscape window, each direction, verified combination | `Valid` without a second rotation (UT-C12) |
| RT-05-03 | Landscape left and landscape right with identical sizes, no verified record | `Ambiguous`, closed |
| RT-05-04 | Portrait and upside-down portrait with identical sizes, W4 passed in the other three directions | Upside-down is `Ambiguous`, closed |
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
| RT-05-17 | Every subset of tested orientations | Exactly the tested ones can become `Valid` |
| RT-05-18 | Version or model class changes after a pass, or a later run fails, while a `Valid` snapshot is in use | Record no longer counts, the snapshot ends |
| RT-05-19 | Validation mode started with each start condition missing, one at a time | Does not run, no tap is sent |
| RT-05-20 | Mouse, keyboard, text and touch input from the user while the mode is `Armed`, `Running` or ended | Nothing reaches the backend |
| RT-05-21 | Complete run | Nine predefined taps, each once, in order |
| RT-05-22 | Each exit event, and two at once, before the first tap and during a run | Aborted, no further tap. No cleanup request before the first tap, one after it. |
| RT-05-23 | Tap result `Unknown`; time limit for a tap and for the run | Aborted, not repeated |
| RT-05-24 | Run passes, then nothing happens | Normal input stays closed until the user resumes control |
| RT-05-25 | Record of a run with known secrets in the mock | Contains only the listed fields |
| RT-05-26 | Validation tap on the normal path, and a normal command on the validation path | Both rejected |
| RT-05-27 | Orientation changes, frame size identical | Barrier starts, old commands rejected |
| RT-05-28 | Window moves from 100% to 150% scaling and back during a press | One cleanup request, new snapshot, no mixed values |
| RT-05-29 | Resize during a drag | Cancelled at once, later moves of the drag discarded, commit after 50 ms of stability |
| RT-05-30 | Crop changes, visible size identical | New snapshot |
| RT-05-31 | Metrics refresh fails, on `Absolute` and `Both` | `GeometryPending` stays; relative commands only. Old metrics unused, no reconnect. |
| RT-05-32 | Acknowledgement for an older snapshot arrives after a newer one is pending | Ignored, gate stays closed |
| RT-05-33 | `Both`: relative and absolute commands during the barrier, after it with `Valid`, and after it with `Ambiguous` | Both rejected; both allowed; only relative allowed |
| RT-05-34 | Backend switched while a snapshot is pending; its acknowledgement and metrics arrive later | All ignored. The new backend starts without metrics. |
