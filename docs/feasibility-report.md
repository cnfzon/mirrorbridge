# Feasibility report

Phase 0, 2026-12-26. This report uses official documentation, upstream repositories and published package sources.

**Updated on 2026-12-26** with the first results from the target PC and a correction to the Bluetooth section. Nothing has been tested with an iPhone.

## Conclusion

| Path | Assessment | Main obstacle |
|---|---|---|
| Mirroring through an AirPlay-compatible receiver | Feasible, with conditions | GPL licensing, unclear FairPlay status, undocumented protocol |
| Control through WDA | Feasible for developers | Needs a signed build made with Xcode; Wi-Fi from Windows is unproven |
| Control through BLE HID from the PC | Plausible, unproven on our hardware | The iPhone's acceptance is untested. Windows reserves a service that the HID profile requires. |
| Hardware decoding | Likely | Depends on the GPU, driver and HEVC extension |
| Portable Rust core | Feasible | Needs decisions on the contract problems in the [review](spec-review.md) |

The Bluetooth probe has passed on the target PC (tests B1 and B2). The main question about the standard control mode is now whether the iPhone accepts the service. [Experiment E1](experiments/ble-hid-feasibility.md) is designed to answer it.

## Results from the target PC

The [evidence record](compatibility.md#evidence-record-2026-12-26) has the source, date, method and remaining unknowns.

| Area | Result | What it changes |
|---|---|---|
| Bluetooth role (B1) | PASS | The adapter does not rule out BLE HID |
| HID service creation (B2) | PASS | Windows does not block the HID UUID. Characteristics, advertising and iOS remain untested. |
| Device Information Service | `DisabledByPolicy` | Confirms a known platform limit. It does not decide whether BLE HID works. |
| GPU (G1) | PASS | Two GPUs are present, and the drivers of both list H.264 and HEVC decoder modes. Actual decoding is not tested. |
| HEVC package | Installed | Removes one possible obstacle. Hardware decoding stays `UNVERIFIED`. |
| Apple Mobile Device Service | Not installed | The WDA tests need Apple's drivers first |

## Repository audit

State on 2026-12-26, before this change:

| Item | Finding |
|---|---|
| Repository | Public, created the same day, not a fork |
| Default branch | `main`, one commit (`1835f66`) |
| Files | `.gitignore` (Rust template), `LICENSE` (MIT), `README.md` (title and description) |
| GitHub Actions | None |
| Existing architecture | None. There was no implementation to preserve. |
| Development environment | Linux x86-64 cloud container with Rust 1.100.1, Cargo, Clippy and rustfmt. No Windows, Bluetooth, GPU or iPhone. |

The specification was not on GitHub. It came from an uncommitted file in the maintainer's local clone. Only its line endings changed, from CRLF to LF. SHA-256 of the original: `80199bb7478299ffc7486cdcf4534ba996e281bd550cc7b6fe7b3c0d8fe1c808`.

## AirPlay receivers

| | [UxPlay](https://github.com/FDH2/UxPlay) | [RPiPlay](https://github.com/FD-/RPiPlay) | [AirPlayServer](https://github.com/xenos1337/AirPlayServer) | [shairplay (Rust)](https://docs.rs/crate/shairplay/latest) |
|---|---|---|---|---|
| License | GPL-3.0 | GPL-3.0; parts LGPL-2.1+ and MIT | MIT, but includes GPL-3.0 PlayFair code | LGPL-3.0-or-later |
| Maintenance | Active: v1.74 (June 2026, marked experimental) | The author has no time for regular maintenance | 165 commits; date of last change not confirmed | Active: 0.13.0 on 2026-11-04, before 1.0 |
| Windows | Yes, built with MSYS2 and MinGW-64 | No, Raspberry Pi and desktop Linux | Yes, Windows 10 or later, x64 | Not listed as a platform |
| Features | H.264 mirroring, optional H.265, audio, RTP forwarding | H.264 mirroring, audio | Mirroring, audio, headless JSON Lines adapter | Audio; video marked as work in progress |
| Known limits | Relies on Apple's legacy protocol; no DRM video; `-vrtp` goes silent on a static screen | Old protocol support, no video playback mode | Needs Apple Bonjour and .NET 10; no HLS | No decoder; needs Rust 1.94 |
| Integration effort | Medium | High | Medium | Medium to high |
| Direct dependency | No, because of the GPL | No, because of the GPL | No, because of the GPL code | Only after a license ADR |
| External process | **Yes, recommended for P2** | Possible, no advantage over UxPlay | Yes, second choice | Yes, as a separate helper |
| Reusable parts | Command-line interface, RTP output, protocol knowledge | Protocol knowledge | Adapter design | Packet model, mDNS scope ideas |
| Upstream opportunity | Status and liveness output for `-vrtp` | None | Documented adapter protocol | Windows testing, video metadata |

Other projects:

- [uxplay-windows](https://github.com/leapbtw/uxplay-windows) packages UxPlay for Windows as a ZIP and an MSI. Its installer is not signed. It could simplify P2 setup, but check its license first, because its page does not name one.
- [openairplay2](https://github.com/st3fan/openairplay2) (MIT, 0.5.0) is an audio receiver for Linux. Its documentation does not mention screen mirroring.

### What this means

- **iOS compatibility can break at any time.** UxPlay warns that future iOS releases may drop the legacy protocol. A [report about the iOS 27 beta](https://github.com/FDH2/UxPlay/issues/535) describes mirroring that negotiated but showed no picture. UxPlay's developer later found that iPadOS 27 beta 5 worked, and considered the problem probably fixed. The final iOS 27 release is `[VERIFY_ON_DEVICE]`.
- **No video is sent while the screen is static** ([issue 465](https://github.com/FDH2/UxPlay/issues/465)). This conflicts with the specification. See [ADR-0002](adr/0002-static-screen-liveness.md).
- **The iPhone starts every session.** The PC cannot reconnect on its own.
- **Protected video stays black or unavailable.** This is by design and is not a defect to fix.

## WebDriverAgent

| | Finding |
|---|---|
| Repository | [appium/WebDriverAgent](https://github.com/appium/WebDriverAgent). The current package's download script points to the `appium/appium-ios` repository. |
| License | The package metadata says Apache-2.0, and its license file is Facebook's BSD license. Treat it as both and keep the notices. |
| Maintenance | Active: `appium-webdriveragent` 17.7.1 on 2026-12-24 |
| Windows | Cannot be built there, because it needs Xcode. A signed build can be installed and run from Windows. |
| Features | Tap, drag, W3C actions, typing, orientation, window size, lock state, pasteboard, MJPEG screen stream |
| Direct dependency | Not applicable. It runs on the iPhone. |
| External process | Yes. MirrorBridge would be an HTTP client. |
| Integration effort | Low for the HTTP client, high for deployment |
| Reusable parts | HTTP API and prebuilt release archives, which still need signing |
| Upstream opportunity | Documentation of the Windows workflow |

Appium's [guide for Windows and Linux](https://appium.github.io/appium-xcuitest-driver/latest/guides/non-macos-hosts/) requires a physical device with iOS 18 or later, a RemoteXPC tunnel, and a preinstalled or externally managed WDA. The tunnel library supports Windows through WinTun and needs an administrator shell and Apple's device drivers.

Points that affect the design:

- **Signing.** Appium [recommends a wildcard profile](https://appium.github.io/appium-xcuitest-driver/11.4/getting-started/provisioning-profile/generic-device-config/), which needs a paid developer account. A free account may work with a changed bundle ID.
- **Wi-Fi.** The [tunnel library](https://www.npmjs.com/package/appium-ios-remotexpc) can use devices that are listed over Wi-Fi. Its setup steps describe Finder and Xcode, not Windows. `[VERIFY_ON_DEVICE]`
- **Open port.** In the 17.7.1 source, WDA binds a specific address only when one is configured. Otherwise it listens on every interface, and a search of its routing code found no authentication. Anyone on the network could then control the phone. MirrorBridge must require a restricted binding or a tunnel.
- **Coordinates.** WDA adjusts its window size to the interface orientation. See [ADR-0005](adr/0005-geometry-sources.md).

Tools that can start WDA from Windows:

| Tool | License | Version | Windows | Notes |
|---|---|---|---|---|
| [Appium XCUITest driver](https://github.com/appium/appium-xcuitest-driver) | Apache-2.0 | 13.15.0, 2026-12-26 | Limited support | Recommended for the first experiment, because it is the documented path |
| [go-ios](https://github.com/danielpaulus/go-ios) | MIT | Not confirmed | Yes, with `wintun.dll` | Single tool with `runwda`; candidate for a lighter setup |
| [idevice](https://github.com/jkcoxson/idevice) | MIT | 0.1.68, 2026-09-15 | Not stated | Rust library with XCTest and WDA helpers; breaking changes expected before 0.2 |

## Bluetooth HID

The PC would act as a Bluetooth LE mouse and keyboard. iOS accepts such devices, and pointers work through [AssistiveTouch](https://support.apple.com/en-ug/111775).

Evidence about Windows:

1. The peripheral role is [hardware-dependent](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/bluetooth-dev-faq) and must be queried.
2. Windows [reserves four services](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-server) that applications cannot publish: Device Information, Generic Attribute, Generic Access and Scan Parameters. The HID service is not on that list. This does not prove that publishing it works.
3. The [HID over GATT Profile](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/HOGP_v1.0/out/en/index-en.html) requires a HID device to have the HID, Battery and Device Information services, and the last one must include a PnP ID.

Points 2 and 3 conflict. An application cannot supply the required Device Information Service. The design works only if Windows provides a suitable one or iOS tolerates what is there. The target PC confirmed the block (test B2).

### Projects that report a working Windows peripheral

**Correction:** the first version of this report said that no project does this from Windows. That was wrong. A second search on 2026-12-26 found several. We read their documentation and ran none of them.

| Project | License | What it reports |
|---|---|---|
| [windows-ble-hid](https://github.com/abhishek-raj/windows-ble-hid) | MIT | Pointer and keyboard work on an iPhone with AssistiveTouch. Reconnection of an iPhone is untested. It also [measured](https://github.com/abhishek-raj/windows-ble-hid/blob/main/DEVELOPMENT.md) a Device Information Service that Windows publishes itself. |
| [Windows_iPhone_touch](https://github.com/Heresyouyou/Windows_iPhone_touch) | No license file found | Works once the HID characteristics require encryption. Without it, pairing and subscription succeed but iOS ignores all input. |
| [scrcpy-ios](https://github.com/secuworm2/scrcpy-ios) | GPL-3.0 | Works on iOS 15.6 and 16.7 from Windows 10. iOS 17 and later are untested. |
| [phoneuse-windows](https://github.com/Azulitoquintero/phoneuse-windows) | MIT | Works on one setup: Windows 11 and iOS 26 |
| [win-ios-mirror](https://github.com/lsutorus/win-ios-mirror) | GPL-3.0 | Lists BLE HID control as a feature. Names no tested device. |

These are the authors' own claims, on other PCs and mostly with one iPhone each. They make success more likely and prove nothing about our hardware. The code of the GPL projects, and of the one without a license, must not be copied.

Windows_iPhone_touch and phoneuse-windows also report that iOS accepts an absolute pointer. The specification assumes relative movement only. This stays `UNVERIFIED` and outside E1. If P4A confirms it, the capability model and ADR-0005 need another look.

| Option | License | Assessment |
|---|---|---|
| WinRT `GattServiceProvider` through the `windows` crate | MIT or Apache-2.0 | **Priority 1.** The only option without extra hardware. B1 and B2 passed; decide after B3 to B6. |
| [btleplug](https://github.com/deviceplug/btleplug) | MIT, Apache-2.0, BSD-3-Clause | Not suitable. Its README limits it to the host/central role. |
| [ble-peripheral-rust](https://github.com/rohitsangwan01/ble-peripheral-rust) | MIT | Cross-platform peripheral library. Last release 0.2.0, from 2024. Useful as a reference. It cannot lift limits that Windows sets. |
| [SimpleBLE](https://docs.simpleble.org/simpleble/platform_notes) | BUSL-1.1 | Not suitable. Commercial use needs a paid license, and it uses the same Windows API. |
| External microcontroller, as in [PC-HID-Extend](https://github.com/Cemu0/PC-HID-Extend) | Not stated on its page | The PC sends input to an ESP32, which acts as the Bluetooth mouse and keyboard. This avoids the Windows limits but needs extra hardware. **Priority 3**, only if B3 to B6 fail. No purchase is needed now. |

The specified design uses a relative pointer. iOS applies its own tracking speed, so clicking a spot in the mirrored picture cannot be mapped reliably. The user would steer the iPhone pointer instead.

## Video decoding

| | Finding |
|---|---|
| Media Foundation | Part of Windows. Hardware decoding uses Direct3D 11 and depends on the GPU and driver. |
| H.264 | First target. UxPlay sends it by default. |
| HEVC | The [decoder](https://learn.microsoft.com/en-us/windows/win32/medfound/h-265---hevc-video-decoder) supports Main and Main10 up to 4096 × 2304. Acceleration is guaranteed only up to 1920 × 1088. Above that it depends on the hardware, with software as the fallback. |
| Consequence | If the limit applies to each axis `[ASSUMPTION]`, a portrait frame may be at most 2304 pixels high. The receiver should ask for at most 2160. Test G3 checks this. |
| Integration effort | Medium. It is a direct dependency on a Windows API, isolated in `adapters/decoder-mf`. |
| Software fallback | Media Foundation's software path first. FFmpeg is LGPL or GPL depending on the build, so it needs an ADR. |

H.264 and HEVC are covered by patents. Using the decoders that ship with Windows avoids distributing one. Get legal advice before bundling a codec.

## Rust on Windows

Versions come from crates.io on 2026-12-26.

| Crate | License | Version | Use | Phase |
|---|---|---|---|---|
| [`windows`](https://github.com/microsoft/windows-rs) | MIT or Apache-2.0 | 0.101.0 | WinRT Bluetooth, Media Foundation, Direct3D 11 | P2, P4A |
| `tokio` | MIT | 1.55.0 | Adapter I/O; never in `coord` | P2 |
| `async-trait` | MIT or Apache-2.0 | 0.1.92 | `dyn ControlBackend` | P1 |
| `proptest` | MIT or Apache-2.0 | 1.12.0 | Property tests | P1 |
| `criterion` | Apache-2.0 or MIT | 0.8.2 | Benchmarks | P1 |
| `winit`, `wgpu`, `egui` | MIT and/or Apache-2.0 | 0.31 beta, 31.0.1, 0.38.1 | UI candidates | P5 |
| `slint` | GPL-3.0, royalty-free or commercial | 1.19.1 | UI candidate; the license needs a review | P5 |

The `windows` crate is actively maintained by Microsoft and can be a direct dependency. It changes its API between minor versions, so only the adapters may use it. Zero-copy display of Media Foundation frames is easier with plain Direct3D 11 than through `wgpu`. `[ASSUMPTION]` P2 tests this.

## Licensing

- MirrorBridge's own code is MIT. The crate in this repository has no third-party dependencies.
- GPL code must not be linked into, copied to or bundled with MIT crates without an accepted ADR.
- Running a program that the user installed separately is the lowest-risk arrangement. It still needs a review before a release that depends on it.
- The FairPlay code in all mirroring receivers we examined has an unclear legal status. [RPiPlay](https://github.com/FD-/RPiPlay) says so itself. Rules on circumvention differ by country.
- WDA and Apple tools stay under the user's own Apple agreements. MirrorBridge ships no signing material.

This section is an engineering assessment, not legal advice.

## Recommendation

1. Run the receiver tests on the target PC. The Bluetooth probe is done, and the evidence for G1 is complete.
2. Use UxPlay as an external process for the P2 prototype.
3. Use Appium's documented path for the first WDA experiment, and look at go-ios afterwards.
4. Research control in this order: native BLE HID, then WDA, then an external bridge. Run [experiment E1](experiments/ble-hid-feasibility.md) after P1. All of them stay experimental.
5. Build the core on [contract baseline CB-3](spec-amendments.md#contract-baseline-cb-3). ADR-0001 to ADR-0006 are accepted, and ADR-0007 is evaluated again before P2.

## Limits of this research

- Many web pages were read as stored copies, some of them weeks old. Package versions came directly from the registries.
- We could not confirm release dates for RPiPlay, AirPlayServer and go-ios.
- The security section of the Bluetooth HID profile was not available to us. The qualification checklist requires bonding and an encrypted link.
- "Not found" means that we did not find it, not that it does not exist.
