# Experiment E1: BLE HID feasibility prototype

- Status: Design only. Nothing here has been built or run.
- Date: 2026-12-26
- Roadmap: [E1](../roadmap.md#e1-ble-hid-feasibility-prototype), after P1 and before P4A
- Hardware tests: B3 to B6 in the [validation plan](../hardware-validation.md#b-bluetooth-hid)

## Question

Can an ordinary Windows application on the target PC act as a Bluetooth LE mouse and keyboard that the target iPhone accepts, without extra hardware?

The answer decides whether P4A is worth building. The prototype is not the P4A backend, and its code is not meant to become one.

## Scope

| In scope | Out of scope |
|---|---|
| 1. HID service construction | `ControlBackend` implementation, scheduler, reconnect policy |
| 2. HID report map validation | Desktop UI, mirroring, capture of the user's real mouse or keyboard |
| 3. BLE advertising | Tapping a chosen point in the picture, pointer calibration, absolute pointer |
| 4. iPhone discovery and pairing | Consumer keys, multi-touch, non-English text |
| 5. Input report subscription | Latency tuning |
| 6. Basic pointer movement, click, drag and wheel | Several hosts at once |
| 7. Basic keyboard input | Publishing the Device Information Service, or working around its block |
| 8. Button release and recovery after a disconnection | Buying hardware |

Click, drag and wheel are included because B5 requires them.

## What we know before the start

| Statement | Basis | Status |
|---|---|---|
| The target PC's adapter supports the peripheral role | B1, [evidence](../compatibility.md#evidence-record-2026-12-26) | PASS |
| Windows creates a service with the HID UUID on the target PC | B2, same record | PASS. Creation only: no characteristics, no advertising, no iPhone. |
| An application cannot publish the Device Information Service | B2 and [Microsoft's documentation](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-server) | Known platform limit |
| Windows publishes a Device Information Service of its own | [Reported by windows-ble-hid](https://github.com/abhishek-raj/windows-ble-hid/blob/main/DEVELOPMENT.md) on other PCs | UNVERIFIED here |
| iPhones accept HID input from a Windows PC | Reported by [several projects](../feasibility-report.md#projects-that-report-a-working-windows-peripheral) on other PCs | UNVERIFIED here |
| iOS ignores reports, without any error, unless the HID characteristics require encryption | [Reported by Windows_iPhone_touch](https://github.com/Heresyouyou/Windows_iPhone_touch) | UNVERIFIED here |

Reports from other projects guide the design. They never count as a result for our hardware.

## Design

One command-line program for Windows. It runs one stage at a time, prints what it observes, and stops at the first failed stage. S6 to S8 are the exception: they all run once S5 has passed, because partial results matter there. The branch is `exp/ble-hid`, as section 5.8 of the specification suggests.

The program lives in `experiments/ble-hid-probe`, outside the core workspace and with its own lock file. The core crates must not gain a Windows dependency from it. No core crate may depend on it.

### GATT layout

| Service | Characteristic | Properties | Protection | Notes |
|---|---|---|---|---|
| HID `0x1812` | HID Information `0x2A4A` | Read | Encrypted | Version, country code, flags |
| | Report Map `0x2A4B` | Read | Encrypted | See below |
| | HID Control Point `0x2A4C` | Write without response | Encrypted | Suspend and exit suspend |
| | Protocol Mode `0x2A4E` | Read, write without response | Plain | Report mode only. Holds no input data. One project reports that encryption here stalls pairing. |
| | Report `0x2A4D`, keyboard input | Read, notify | Encrypted | Report Reference `0x2908`: ID 1, input |
| | Report `0x2A4D`, keyboard LEDs | Read, write, write without response | Encrypted | Report Reference: ID 1, output |
| | Report `0x2A4D`, mouse input | Read, notify | Encrypted | Report Reference: ID 2, input |
| Battery `0x180F` | Battery Level `0x2A19` | Read, notify | Plain | Fixed value |

Windows creates the subscription descriptor (`0x2902`) itself. The application must create the Report Reference descriptors. Microsoft does not document whether `0x2908` is allowed, so stage S1 checks it. `[VERIFY_ON_DEVICE]`

"Encrypted" means `GattProtectionLevel.EncryptionRequired`. The prototype offers no option to turn it off.

### Report map

| Report | Payload | Contents |
|---|---|---|
| ID 1, keyboard input | 8 bytes | Modifier bits, one reserved byte, six key usages |
| ID 1, LED output | 1 byte | Five LED bits, three padding bits |
| ID 2, mouse input | 4 bytes | Three buttons and padding, relative X, relative Y, wheel. Each axis is −127 to 127. |

Over GATT, the report ID is in the Report Reference descriptor and not in the notified value. Movement beyond ±127 is split into several reports. It is never clipped.

We write the map ourselves from the USB HID specification. We do not copy one from another project.

### Advertising

`GattServiceProvider` advertises the HID service as connectable and discoverable. Windows then adds the service UUID and the PC's Bluetooth name. The API has [no setting for the appearance value](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.genericattributeprofile.gattserviceprovideradvertisingparameters), so the iPhone may show the PC as a computer. Whether the Battery Service must also advertise is `[ASSUMPTION]` no; S3 checks it.

The PC's Bluetooth name is visible to everyone nearby during the test.

### One change at a time

If the baseline fails at S4, S5, S6 or S7, try these variants in order. Record each as a separate run.

| Variant | Change | Reason |
|---|---|---|
| V0 | Baseline as above | — |
| V1 | Pair from AssistiveTouch → Devices → Bluetooth Devices instead of Settings → Bluetooth | Projects disagree on which path works |
| V2 | Mouse and keyboard in two HID services | [scrcpy-ios](https://github.com/secuworm2/scrcpy-ios) reports that some iOS versions mishandle a combined device |
| V3 | Mouse only, then keyboard only | Separates a report map problem from a pairing problem |

## Prerequisites

| Item | Who |
|---|---|
| P1 is complete. This is a priority decision and not a technical need: the prototype uses no P1 code. | Project |
| B1 and B2 passed on the same PC and driver | Done, 2026-12-26 |
| An iPhone, with its model and iOS version recorded | Maintainer |
| AssistiveTouch turned on, and its tracking speed noted | Maintainer |
| USB cable unplugged, because one project reports that it interferes | Maintainer |
| Pairing accepted by hand on both devices | Maintainer. No script may do or bypass this. |

If the driver, Windows build or adapter changes, repeat B1 and B2 first.

## Dependencies

| Dependency | Version | License | Use |
|---|---|---|---|
| Rust toolchain | As pinned in `rust-toolchain.toml` | — | Build |
| [`windows`](https://crates.io/crates/windows) | 0.101.0 | MIT or Apache-2.0 | WinRT Bluetooth |

Features of `windows`: `Devices_Bluetooth`, `Devices_Bluetooth_GenericAttributeProfile`, `Devices_Radios`, `Foundation`, `Foundation_Collections`, `Storage_Streams`. All exist in 0.101.0. The crate's minimum Rust version is 1.85.

- `[ASSUMPTION]` No async runtime is needed, because a console program can block on WinRT operations.
- Microsoft documents a `bluetooth` capability in the package manifest. The probe script created services without a package, so creation works unpackaged on this PC. Unpackaged advertising is still to be checked in S3.
- The report map check is a small parser in the test code. No HID crate is needed.
- Projects under the GPL, or without a license file, may be read for facts only. Copy no code, report map or table from them.

Check the versions again when the work starts.

## Stages

Stages run in order. "Purpose" refers to the numbered scope above. Every time limit is an `[ASSUMPTION]`.

| Stage | Purpose | Action | Pass | Evidence to record |
|---|---|---|---|---|
| S0 | — | Check adapter, radio, peripheral role and the Windows policy that can forbid advertising | Same as B1, and no policy forbids advertising | Probe fields |
| S1 | 1 | Create both services with every characteristic and descriptor, without advertising | Every WinRT call returns `Success`. Reading back the local service shows every item, including three Report References. | Result code of each call |
| S2 | 2 | Parse the report map in a unit test, on any machine | Collections balance. Each report's size equals its encoder's output. IDs match the Report References. | Test output |
| S3 | 3 | Start advertising | Status reaches `Started` within 10 s and stays for 60 s. `Aborted` before `Started` is not yet a failure, because one project reports it as normal. | Status changes with times |
| S4 | 4 | Look for the PC on the iPhone and pair | The iPhone lists the PC and pairing completes within 60 s. This is B3. | What each device shows; which list and entry was used |
| S5 | 5 | Watch the subscriptions | Both input reports have exactly one subscriber within 30 s, and the link is encrypted. This is B4. | Time and count for each report; whether the report map was read `[ASSUMPTION]` if Windows exposes it |
| S6 | 6 | Send fixed patterns: a square, one click, one drag, wheel up and down | The user sees each effect, in the right direction, in 5 of 5 repetitions | Per action: worked, wrong or nothing |
| S7 | 7 | Type a fixed test string with letters, digits and Shift into an empty note | The note matches exactly in 5 of 5 repetitions | Match or first difference |
| S8 | 8 | Run the release and disconnection cases below | Every case passes 3 of 3 times. This is B6. | Per case: state before, after and on reconnection |

S6 and S7 together are B5. A successful `NotifyValueAsync` call means only that Windows queued the report. Only what the iPhone shows counts as evidence for S6 to S8.

### Release and disconnection cases

A key that is held in a note repeats on screen, which makes a stuck key visible. For a stuck button, the user checks whether an item is still being dragged.

| Case | Action while a key or button is held | Pass |
|---|---|---|
| R1 | Normal release | The effect stops within 1 s |
| R2 | The program stops normally | It sends an all-released report first. The effect stops within 1 s. |
| R3 | The program is killed | The effect stops when the link or service ends, within 10 s |
| R4 | Bluetooth is turned off on the PC, then on | The effect stops within 10 s. Nothing is pressed after reconnection. |
| R5 | Bluetooth is turned off on the iPhone, then on | Same as R4 |

After every reconnection the first report for each ID is all-released. Reports from before the disconnection are never sent again.

Also record whether the iPhone reconnects by itself, by hand, or only after pairing again. Any of these passes, as long as nothing stays pressed. The answer shapes P4A.

## Failure rules

An **attempt** is clean when the pairing was removed on both devices and Bluetooth was turned off and on. Each variant gets at most three clean attempts per stage. There is no automatic retry loop.

| Failed stage | Code | Meaning | Next step |
|---|---|---|---|
| S0 | `BLE-001` | Adapter, driver or policy problem | `BLOCKED`. Fix the setup; do not judge BLE HID. |
| S1 | `BLE-002` | Windows rejects a required characteristic or descriptor | NO-GO, with the exact call and error |
| S2 | — | Our defect | Fix it. Never go to a device with a failing map. |
| S3 | `BLE-002` | Windows does not advertise the service | Try once as a packaged app, then NO-GO |
| S4 | `BLE-003` | The iPhone does not list the PC or refuses to pair | V1 to V3, then NO-GO |
| S5 | `BLE-003` | Paired but not subscribed. Pairing alone is not success. | V1 to V3, then NO-GO |
| S6, S7 | `BLE-003` | Subscribed but no effect | Check encryption and AssistiveTouch, then V1 to V3 |
| S8 | — | Input can stay pressed | Blocks the backend, whatever else works |

A stage that was not reached stays `UNVERIFIED`. A stage that could not run because of the setup is `BLOCKED`. Neither is `FAIL`.

The `DisabledByPolicy` result for the Device Information Service is not a failure of this experiment. If S4 or S5 fails, that service is one possible cause, but the failure alone does not prove it.

## Decision

| Outcome | Condition | Consequence |
|---|---|---|
| **GO** | S1 to S8 pass | Plan P4A for this device combination |
| **LIMITED** | S1 to S5 and S8 pass, and some but not all abilities in S6 and S7 work | P4A covers only the abilities that worked |
| **NO-GO** | A failure above ends in NO-GO, S8 fails, or no ability in S6 and S7 works | Stop native BLE HID on this combination. Continue with WDA (priority 2). An ADR may then propose the external bridge (priority 3). |

A result holds only for the recorded PC, driver, iPhone and iOS version. A NO-GO does not stop mirror-only work or any other phase. Buying hardware needs the maintainer's approval in every case.

## Safety and privacy

- The program sends only fixed test patterns. It never reads the real mouse or keyboard.
- It sends nothing until the user confirms at the console that the iPhone shows an empty note or the home screen.
- It stops if a report has more than one subscriber, because the input would reach a second device.
- Every hold has a limit of 5 s. Every exit path that can still run sends an all-released report.
- Logs contain times, status codes and counts. They contain no Bluetooth address, device name or key content.
- Screenshots stay on the maintainer's devices. Only written observations go into the repository.

## Result record

Copy this into [compatibility.md](../compatibility.md) after a run.

| Field | Value |
|---|---|
| Evidence source | |
| Verification date | |
| Verification method | Commit, variant, number of attempts |
| Windows build, adapter type and driver | |
| iPhone model, iOS version, tracking speed | |
| S0 to S8 | One status each |
| B3 to B6 | One status each |
| Decision | GO, LIMITED or NO-GO |
| Remaining unknowns | |

## Start conditions

The implementation starts only when P1 is complete and the maintainer approves it. This document does not grant that approval.
