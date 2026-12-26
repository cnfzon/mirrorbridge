# Known issues

Categories follow the specification: hardware limitation, operating system limitation, external configuration requirement, software defect, unsupported capability, unverified assumption.

| ID | Issue | Category | Effect | Next step |
|---|---|---|---|---|
| KI-01 | An iPhone sends no video while its screen is static. The specification closes input after 250 ms without a frame. | Unverified assumption in the contract | Input would be blocked on most still screens | Decide [ADR-0002](adr/0002-static-screen-liveness.md); test M4 |
| KI-02 | Windows reserves the Device Information Service, which the Bluetooth HID profile requires | Operating system limitation | BLE HID from the PC may not work with iOS | Tests B2 to B5 |
| KI-03 | The known open-source AirPlay mirroring receivers rely on GPL or legally unclear FairPlay code | External configuration requirement | No receiver can be bundled in an MIT binary today | Decide [ADR-0007](adr/0007-receiver-process-boundary.md) |
| KI-04 | WDA must be built with Xcode and signed. Windows can only install and run the result. | External configuration requirement | WDA control needs a Mac, or a signed build from one | Test W1 |
| KI-05 | The mirrored stream does not tell us which landscape direction the phone is in | Unverified assumption | Tap mapping could be wrong by 180° if the contract is implemented literally | Decide [ADR-0005](adr/0005-geometry-sources.md) |
| KI-06 | A portrait stream at native iPhone height can exceed the documented 4096 × 2304 limit of Microsoft's HEVC decoder | Unverified assumption | Decoder failure or software fallback | Request a height of at most 2160 pixels; tests G2 and G3 |
| KI-07 | There is no reliable way to prove that the mirrored iPhone and the controlled iPhone are the same | Unsupported capability | Input could reach the wrong device | Explicit user confirmation in P3; see [SR-13](spec-review.md#missing-requirements) |

No software defects are known. The repository contains almost no executable code yet.
