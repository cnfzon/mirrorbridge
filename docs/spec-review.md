# Specification review

Review of [WIN-IOS-MIRROR-SPEC-001 v1.0](specification.md), done in Phase 0. The specification itself is unchanged. Problems with frozen or normative behavior have an [ADR](adr/README.md). ADR-0002 to ADR-0006 are accepted since 2026-12-26. The current status of each finding is in the [traceability matrix](spec-amendments.md#traceability-of-findings).

## Verdict

The main structure is sound: separate stream and control lifecycles, a deterministic reducer, epochs, and at-most-once dispatch. The coordinate formulas and the reference vector are correct. We copied the specification's 16 Rust blocks into one scratch crate, and they compiled with Rust 1.100.1 and `async-trait` 0.1.92.

Three problems needed a decision before the state machine is built. All three are now decided in [baseline CB-3](spec-amendments.md#contract-baseline-cb-3):

1. **Input closes on a static screen (SR-01).** An iPhone stops sending video when nothing changes, and the specification treats 250 ms without a frame as a stall.
2. **Recovery can wait forever (SR-02).** After a stream reconnects, the table waits for a control event that a healthy control session never sends.
3. **BLE can never become active (SR-07).** The transition to `Active` requires device metrics, which BLE cannot provide.

## Contradictions

| ID | Finding | Sections | Resolution |
|---|---|---|---|
| SR-01 | Frame age is used as proof of a stall. UxPlay's maintainer [reports](https://github.com/FDH2/UxPlay/issues/465) that an iPhone sends no new frames until something changes. T10 would close input on a still screen, and T12 would restart a healthy stream after 2 s. The rotation barrier has the same flaw, because it waits for three more frames. | 1.4, 3.4, 3.5, 3.10 | [ADR-0002](adr/0002-static-screen-liveness.md) |
| SR-02 | Case B says that a healthy control session must survive a stream failure. After reconnecting, T04 still moves to `ControlPairing`, and T06 waits for `ControlReady`. A session that stayed ready sends no such event. | 3.4, 3.5 | [ADR-0006](adr/0006-session-derivation.md) |
| SR-03 | Session state is frozen as derived, but T14 and T15 set `Degraded` directly. Read literally, an authorization failure during `Reconnecting` would override the priority order in 3.2. | 3.1, 3.2, 3.4 | ADR-0006 |
| SR-04 | After five failures, 3.6 starts a 30 s cooldown, which implies another automatic attempt. The same section and T18 make exhaustion final until the user retries. | 3.4, 3.6 | ADR-0006 |
| SR-05 | `InputGate` holds one value, but causes overlap. If the phone is locked while geometry is pending, clearing one cause must not open the gate. | 3.1, 3.2 | [ADR-0003](adr/0003-input-gate-and-release.md) |
| SR-06 | Release exists twice: as the trait method `release_all()` and as `ControlCommand::ReleaseAll`. The command passes through the dispatch guard, which can reject it after an epoch change. Section 3.5 says that cleanup must not be blocked. | 2.3, 2.6, 3.5, 3.8 | ADR-0003 |
| SR-07 | T06 requires valid metrics, and the rotation barrier waits for them. The capability table says that BLE reports neither metrics nor rotation. | 2.7, 3.4, 3.10 | [ADR-0005](adr/0005-geometry-sources.md) |
| SR-08 | `geometry_epoch` has two writers. The stream stamps it on each frame, and the orchestrator increments it. | 1.4, 3.10 | ADR-0005 |
| SR-09 | `ControlCommand` and `CommandAck` derive `Debug` and contain typed text and clipboard contents. One debug log line would break the privacy contract in 4.4. | 2.3, 2.4, 4.4 | [ADR-0004](adr/0004-control-contract-amendments.md) |
| SR-10 | The suggested layout does not fit the dependency rules. `ControlError` is in `contracts` and needs `Delivery`, which is in `control`. The UI depends only on `contracts` but consumes `SessionSnapshot` and `FrameHandle`. | 1.2, 1.3, 2.5 | The layout is an `[ASSUMPTION]`. P1 puts these types in `contracts`. |
| SR-11 | The input latency target is below 8.3 ms at P95. At a BLE rate of 60 Hz, a merged move waits up to 16.7 ms, so P95 is about 15.8 ms before any other delay. | 3.7, 5.5 | Set the target per dispatch rate after P4A measurements |

## Missing requirements

| ID | Finding | Resolution |
|---|---|---|
| SR-12 | There is no trait for the receiver or decoder, and `StreamEvent` is undefined. Only control has a contract. | Define both at the start of P2, after ADR-0002 and ADR-0007 |
| SR-13 | F23 and IT-17 forbid sending input to a device other than the mirrored one, but no mechanism links the identities. AirPlay, Bluetooth and WDA each use a different identifier. | The user confirms the pairing in each session, and input stays closed until then. Design it in P3. `[VERIFY_ON_DEVICE]` whether any identifier can be matched. |
| SR-14 | Every trait method takes `&mut self`. During a gesture of up to 5,000 ms, no health check or cancellation can run, while three failed checks at 1,000 ms intervals mean disconnected. Backends also cannot report a disconnect, lock or capability change by themselves. | ADR-0004 |
| SR-15 | The first-frame timeout has no transition. Stream loss during `ControlPairing` has none either. The derivation table omits several reachable combinations, such as `Live` with a locked device. | ADR-0006 |
| SR-16 | Nothing defines where `FrameMetadata.rotation` comes from. | ADR-0005 |
| SR-17 | Six error kinds have no recovery strategy: `InvalidArgument`, `InvalidSequence`, `CapabilityChanged`, `Timeout`, `Cancelled`, `Internal`. | P1 documents them. Default: do not resend the command. |
| SR-18 | `Scroll` has no position, which a WDA gesture needs. `Touch` and its envelope can carry different gesture IDs. The table merges "Absolute Move", but the matching command is `Touch` with phase `Move`. | ADR-0004 |
| SR-19 | The dispatch guard needs `sequence > last_sequence`, but the first value is undefined. A sequence starting at 0 with `last_sequence = 0` is never sent. | P1 starts at 1 and adds a test |
| SR-20 | Audio drift between 80 and 200 ms that lasts less than 500 ms has no defined behavior. | P2 keeps adjusting the presentation time |

## Unverified assumptions and hardware limits

| Assumption | Why it matters | Test |
|---|---|---|
| Windows lets an application publish the HID service | Without it, BLE HID from the PC is impossible | B2 |
| iOS accepts a HID device whose Device Information Service belongs to Windows | The profile requires a PnP ID in that service, and Windows reserves the service | B3, B4 |
| A third-party receiver works with the current iOS version | Apple does not document the protocol | M1, M2 |
| The receiver can detect a stall quickly while no frames arrive | ADR-0002 depends on it | M4 |
| WDA works over Wi-Fi from Windows | The specification wants wireless control | W3 |
| WDA coordinates follow the current interface orientation | Decides whether a rotation is applied | W4 |
| Mirroring, audio and WDA can run together | WDA mode needs all three | W5 |
| The PC decodes the stream within budget | Fixture frames of 1170 × 2532 exceed the documented HEVC height limit of 2304 | G2, G3 |
| 163,216 coordinate cases passed, as section 3.9 states | The repository had no evidence for it at the time of the review | Passed in P1A, see [testing](testing.md#coordinate-tests-of-the-specification) |

The test IDs are defined in the [hardware validation plan](hardware-validation.md).

## Areas with no finding

- The rotation formulas are inverses of each other, and UT-C02 to UT-C04 match them. The reference vector gives (78, 590).
- Coalescing rules agree with the ordering and overflow rules.
- `may_dispatch` checks every identity field that the envelope carries.
- The boundary between the Rust core and the Windows shell is consistent, apart from the type placement in SR-10.
