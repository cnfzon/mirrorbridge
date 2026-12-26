# Compatibility

**No device combination has been verified.** Results from CI, mocks or a cloud machine do not belong on this page.

A result needs the exact versions, a date and a link to the evidence. Leave out UDIDs, serial numbers and Bluetooth addresses.

## Capabilities

| Capability | Windows build | Hardware | iPhone and iOS | Status |
|---|---|---|---|---|
| Bluetooth peripheral role | — | — | Not needed | UNVERIFIED |
| Local HID GATT service | — | — | Not needed | UNVERIFIED |
| BLE pairing, pointer, click, scroll, keyboard | — | — | — | UNVERIFIED |
| H.264 hardware decoding | — | — | Not needed | UNVERIFIED |
| HEVC hardware decoding | — | — | Not needed | UNVERIFIED |
| AirPlay mirroring | — | — | — | UNVERIFIED |
| WDA over USB | — | — | — | UNVERIFIED |
| WDA over Wi-Fi | — | — | — | UNVERIFIED |

## Coverage needed to claim support

This is the minimum matrix from section 5.7 of the specification. `[ASSUMPTION]` Anything untested stays `UNVERIFIED`.

| Dimension | Minimum | Tested |
|---|---|---|
| Windows 11 | Two target builds | 0 |
| GPU | One each from Intel, AMD and NVIDIA, for a claim of full support | 0 |
| Bluetooth adapter | Two with the peripheral role, and one without it | 0 |
| iPhone | Two display sizes | 0 |
| iOS | Two target major versions | 0 |
| Network | 5 GHz, congested, AP isolation | 0 |
| Display scaling | 100%, 125%, 150%, 200% | 0 |
| Rotation | 0°, 90°, 180°, 270°, where the device allows it | 0 |

## Documented limits

These come from upstream documentation, not from our tests. The [feasibility report](feasibility-report.md) has the sources.

- The Bluetooth peripheral role depends on the adapter and driver.
- Appium supports Windows hosts only with physical devices on iOS 18 or later.
- Microsoft's HEVC decoder is documented for at most 4096 × 2304 pixels. We assume that a portrait frame can therefore be at most 2304 pixels high.
- FairPlay-protected video cannot be mirrored.
