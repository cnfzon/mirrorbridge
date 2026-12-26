# Known issues

Categories follow the specification: hardware limitation, operating system limitation, external configuration requirement, software defect, unsupported capability, unverified assumption.

| ID | Issue | Category | Effect | Next step |
|---|---|---|---|---|
| KI-01 | An iPhone sends no video while its screen is static. The specification closes input after 250 ms without a frame. | Unverified assumption in the contract | Input would be blocked on most still screens | Settled in the contract by [ADR-0002](adr/0002-static-screen-liveness.md), not implemented. Test M4. |
| KI-02 | Windows reserves the Device Information Service, which the Bluetooth HID profile requires. The target PC returned `DisabledByPolicy` on 2026-12-26. | Operating system limitation (documented and confirmed) | An application cannot set the PnP ID or manufacturer. The effect on iOS is unknown. This does not show that BLE HID is impossible. | Tests B3 to B5 in [E1](experiments/ble-hid-feasibility.md) |
| KI-03 | The known open-source AirPlay mirroring receivers rely on GPL or legally unclear FairPlay code | External configuration requirement | No receiver can be bundled in an MIT binary today | [ADR-0007](adr/0007-receiver-process-boundary.md) is deferred. Evaluate it again before P2. |
| KI-04 | WDA must be built with Xcode and signed. Windows can only install and run the result. | External configuration requirement | WDA control needs a Mac, or a signed build from one | Test W1 |
| KI-05 | The mirrored stream does not tell us which landscape direction the phone is in | Unverified assumption | Tap mapping could be wrong by 180° if the contract is implemented literally | Settled in the contract by [ADR-0005](adr/0005-geometry-sources.md), not implemented. Tests M3 and W4. |
| KI-06 | A portrait stream at native iPhone height can exceed the documented 4096 × 2304 limit of Microsoft's HEVC decoder | Unverified assumption | Decoder failure or software fallback | Request a height of at most 2160 pixels; tests G2 and G3. The HEVC package on the target PC does not settle this. |
| KI-07 | There is no reliable way to prove that the mirrored iPhone and the controlled iPhone are the same | Unsupported capability | Input could reach the wrong device | Explicit user confirmation in P3; see [SR-13](spec-review.md#missing-requirements) |
| KI-08 | The Apple Mobile Device Service is not installed on the target PC | External configuration requirement | The WDA tests cannot start. Mirroring and BLE HID are not affected. | Install Apple's device drivers before W2 |
| KI-09 | The target PC has two GPUs that both list H.264 and HEVC decoder modes. Which one decodes, and how fast, is unknown. | Unverified assumption | We cannot yet choose a GPU for hardware decoding | Tests G2 and G3 |
| KI-10 | UxPlay's documented signals are too slow, or not passed on, to serve as liveness evidence under ADR-0002 | Unverified assumption | Control would stay closed on static screens with an unchanged UxPlay | Test M4; ask upstream for a status output |
| KI-11 | A receiver cannot tell a static screen from an iPhone that answers but no longer sends changed pictures | Unverified assumption | A tap could act on an old picture | Test M4; described as a remaining risk in ADR-0002 |
| KI-12 | A command that timed out may still run on the iPhone. Dropping the request does not stop it. | Operating system limitation | Input stays closed until the end is confirmed, by the backend or by the user | Rules in [ADR-0004](adr/0004-control-contract-amendments.md). P4B looks for evidence that needs no question to the user. |
| KI-13 | A tap on a still screen waits for one answer from the iPhone, and expires after 200 ms | Unverified assumption | Taps could be dropped on a slow network | Measure in M4 and P3 |
| KI-14 | The control trait has no way to prove, after a dropped `execute`, that nothing was sent. ADR-0004 allows `NotSent` only with such a proof. | Unsupported capability | The actor has to record `Unknown`, and input closes although nothing may have happened | Accept it in P1B-3, or propose a trait method in an ADR |

No software defects are known. So far the repository contains only the shared types and the coordinate mapping.
