# Compatibility

**No iPhone combination has been verified.** One Windows PC has passed the two Bluetooth checks that need no iPhone. Results from CI, mocks or a cloud machine do not belong on this page.

A result needs the exact versions, a date and a link to the evidence. Leave out UDIDs, serial numbers and Bluetooth addresses.

## Capabilities

| Capability | Windows build | Hardware | iPhone and iOS | Status |
|---|---|---|---|---|
| Bluetooth peripheral role (B1) | 26300.10251 | PC-1 | Not needed | PASS |
| Creation of a local HID GATT service (B2) | 26300.10251 | PC-1 | Not needed | PASS, creation only |
| Publishing and advertising a complete HID service (B3) | — | — | — | UNVERIFIED |
| BLE pairing, pointer, click, scroll, keyboard | — | — | — | UNVERIFIED |
| Listed DXVA decoder modes (G1) | 26300.10251 | PC-1 | Not needed | PARTIAL |
| H.264 hardware decoding (G2) | — | — | Not needed | UNVERIFIED |
| HEVC hardware decoding (G2, G3) | — | — | Not needed | UNVERIFIED |
| AirPlay mirroring | — | — | — | UNVERIFIED |
| WDA over USB | — | — | — | UNVERIFIED |
| WDA over Wi-Fi | — | — | — | UNVERIFIED |

`PARTIAL` means that some of a test's pass criteria have evidence and others were not checked. It does not count as a pass.

## Evidence record 2026-12-26

| Field | Value |
|---|---|
| Evidence source | Reported by the maintainer from their own development PC, "PC-1". Not CI, not a cloud machine. |
| Verification date | 2026-12-26 |
| Verification method | `scripts/probe-windows.ps1 -ProbeGatt` in Windows PowerShell 5.1, which reads settings and creates GATT services without advertising them. For G1 also the "DXVA2 Modes" lines of a `dxdiag` report, supplied as a screenshot. |
| Raw output | Kept by the maintainer and not committed |

### Environment

| Item | Value |
|---|---|
| Windows | Windows 11 26H2, build 26300.10251, AMD64 |
| GPU 1 | NVIDIA GeForce RTX 4060 Laptop GPU, driver 32.0.15.9200 |
| GPU 2 | Intel UHD Graphics, driver 32.0.101.6790 |
| HEVC package | `Microsoft.HEVCVideoExtension` 2.5.55.0 installed |
| Bluetooth | Adapter present, radio on, Low Energy, peripheral role and secure connections supported. The probe does not report the adapter model or driver. |
| Apple Mobile Device Service | Not installed |

### Results

The criteria are those of the [validation plan](hardware-validation.md), unchanged.

| Test | Status | Observed | Remaining unknowns |
|---|---|---|---|
| B1 | PASS | `adapterPresent`, `peripheralRoleSupported`: true. `radioState`: On. | Adapter model and driver; stability while advertising |
| B2 | PASS | `control`, `humanInterface`, `battery`: Success. `deviceInformation`: DisabledByPolicy, as expected. | Whether Windows accepts the HID characteristics, descriptors and advertising; whether iOS accepts the result |
| B3 to B6 | UNVERIFIED | Not run. They need [experiment E1](experiments/ble-hid-feasibility.md). | Pairing, subscription, input, release |
| G1 | PARTIAL | GPUs and drivers identified. Both GPUs list H.264 and HEVC modes, see below. | The maintainer's confirmation of the final status. By the written criterion, "H.264 and HEVC decoder modes are listed", this evidence is enough for `PASS`. |
| G2 to G4 | UNVERIFIED | Not run | Actual decoder, speed, size limits, and which of the two GPUs decodes |
| M1 to M6 | UNVERIFIED | Not run | Everything |
| W1 to W7 | UNVERIFIED | Not run. The Apple service that W2 needs is missing. | Everything |

### Decoder modes for G1

| GPU | H.264 | HEVC |
|---|---|---|
| Intel UHD Graphics | `DXVA2_ModeH264_VLD_NoFGT` | `DXVA2_ModeHEVC_VLD_Main`, `DXVA2_ModeHEVC_VLD_Main10` |
| NVIDIA GeForce RTX 4060 Laptop GPU | `DXVA2_ModeH264_VLD_NoFGT` | `DXVA2_ModeHEVC_VLD_Main`, `DXVA2_ModeHEVC_VLD_Main10` |

Only the modes that matter for mirroring are listed. A listed mode means that the driver offers it. It gives no maximum size or speed, and it does not show that Media Foundation uses it. That is what G2 and G3 test.

What these results do not show:

- Creating a HID service is not HID control. No characteristic was added, nothing was advertised and no iPhone took part.
- `DisabledByPolicy` for the Device Information Service is a documented Windows limit. It does not show that BLE HID is impossible.
- An installed HEVC package does not show that hardware decoding works.

## Coverage needed to claim support

This is the minimum matrix from section 5.7 of the specification. `[ASSUMPTION]` Anything untested stays `UNVERIFIED`.

| Dimension | Minimum | Tested |
|---|---|---|
| Windows 11 | Two target builds | 0. One build has passed B1 and B2 only. |
| GPU | One each from Intel, AMD and NVIDIA, for a claim of full support | 0 |
| Bluetooth adapter | Two with the peripheral role, and one without it | 0. One adapter with the role has passed B1 and B2 only. |
| iPhone | Two display sizes | 0 |
| iOS | Two target major versions | 0 |
| Network | 5 GHz, congested, AP isolation | 0 |
| Display scaling | 100%, 125%, 150%, 200% | 0 |
| Rotation | 0°, 90°, 180°, 270°, where the device allows it | 0 |

## Documented limits

These come from upstream documentation, not from our tests. The [feasibility report](feasibility-report.md) has the sources.

- The Bluetooth peripheral role depends on the adapter and driver.
- Windows does not let applications publish the Device Information Service. PC-1 confirmed this.
- Appium supports Windows hosts only with physical devices on iOS 18 or later.
- Microsoft's HEVC decoder is documented for at most 4096 × 2304 pixels. We assume that a portrait frame can therefore be at most 2304 pixels high.
- FairPlay-protected video cannot be mirrored.
