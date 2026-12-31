# Hardware validation plan

Tests for the maintainer's Windows 11 PC and iPhone. Every test is `[VERIFY_ON_DEVICE]`. Results from CI or a cloud machine never count here. The current status of each test is in [compatibility.md](compatibility.md#evidence-record-2026-12-26).

Record results in [compatibility.md](compatibility.md). Leave out UDIDs, serial numbers, Bluetooth addresses, account names and screen contents.

## Quick start

These two steps need no iPhone and change nothing on the PC. Run them from the repository folder.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\probe-windows.ps1 -ProbeGatt
dxdiag /t dxdiag.txt
```

The first prints a JSON summary without the computer name, user name or Bluetooth address. The second writes a report that does contain personal details. Git ignores it. Do not share or commit it.

## What you must approve yourself

| Action | Where | Needed for |
|---|---|---|
| Allow the receiver through the firewall, private networks only | Windows | M tests |
| Install a third-party receiver | Windows | M tests |
| Start screen mirroring, enter a code if asked | iPhone Control Center | M tests |
| Pair the PC as a Bluetooth device, turn on AssistiveTouch | iPhone Settings | B3 to B6 |
| Trust the computer, turn on Developer Mode | iPhone | W tests |
| Sign WDA with your Apple account | Mac with Xcode | W tests |
| Open an administrator shell for the tunnel | Windows | W tests |

No script may perform or bypass these steps.

## B: Bluetooth HID

| ID | Test | Pass | If it fails |
|---|---|---|---|
| B1 | `bluetooth` in the probe output | Adapter present, radio on, `peripheralRoleSupported` is `true` | `BLE-001`. Hardware or driver limit. Try another adapter; do not retry. |
| B2 | `gattCreate` in the probe output | `control` and `humanInterface` are both `Success` | If `control` works and `humanInterface` does not, Windows blocks HID: `BLE-002`. If `control` fails too, the result says nothing about HID. |
| B3 | Prototype: publish the HID service with a report map and advertise it | The iPhone lists the PC and completes pairing | Record the Windows error and what the iPhone shows |
| B4 | After B3, check the subscription to input reports | The iPhone subscribes | `BLE-003`. Pairing alone is not success. |
| B5 | Send pointer and key reports with AssistiveTouch on | Pointer, click, drag, scroll and basic keys work | Record which ones work |
| B6 | Disconnect while a button is held | Nothing stays pressed after reconnecting | Blocks the backend |

`deviceInformation` is expected to fail with `DisabledByPolicy`, because Windows reserves that service.

B3 to B6 need the prototype from [experiment E1](experiments/ble-hid-feasibility.md), which breaks them into stages.

## G: GPU and decoding

| ID | Test | Pass | If it fails |
|---|---|---|---|
| G1 | Read the GPU and driver in the probe output, and the "DXVA2 Modes" entries in `dxdiag.txt` | H.264 and HEVC decoder modes are listed | Plan for software decoding |
| G2 | P2 probe: decode H.264 and HEVC test clips at 996 × 2160 through Media Foundation and Direct3D 11 | Hardware decoder in use, P95 below 16.7 ms | `STR-001`. Use the software decoder. |
| G3 | The same with 1170 × 2532 | Recorded, whatever the result | Expected to exceed the documented HEVC height limit |
| G4 | Software decoding of the same clips | Keeps up with 60 fps | `STR-002`. Lower the requested size. |

The `hevc` field in the probe output only shows whether a Store package is installed. It does not prove that decoding works. Neither does G1, which only shows that the driver offers the modes.

## M: iPhone mirroring

Use UxPlay, installed separately. Put the PC and iPhone on the same private Wi-Fi network, with VPNs off.

| ID | Test | Pass | If it fails |
|---|---|---|---|
| M1 | Look for the receiver in Screen Mirroring | The iPhone lists it | Check the firewall, network isolation and network adapters |
| M2 | Mirror for 30 minutes | Picture and sound, no crash | Record the iOS and receiver versions. Try UxPlay's `-h265` option. |
| M3 | Turn the phone 20 times, in both landscape directions | The picture is upright; record the frame size each time | Needed for ADR-0005 |
| M4 | Leave a static screen for 60 s with `-vrtp`, then change it. Repeat with Wi-Fi off. | Record when packets stop and start, and how soon the receiver notices the lost connection | Decides whether this receiver can support control under ADR-0002 |
| M5 | Interrupt Wi-Fi for 5 s and for 60 s | Record whether the session returns or must be started again | Confirms the recovery rules |
| M6 | Play protected content | No crash, no repeated reconnects | A black picture is expected |

### M4 input measurements

A plan for KI-23 and the time limits of ADR-0002. Every result is `UNVERIFIED`. The [simulation](phase-1b3-s2-design.md#simulated-round-trips-ki-23) shows where to look and is no result of M4.

Record for each run: the backend and receiver with their versions, the Wi-Fi band and channel, the distance to the access point, and whether other devices were busy. Use at least 1,000 probes and 100 gestures for each row.

| ID | Measurement | Method `[ASSUMPTION]` | Report |
|---|---|---|---|
| M4-1 | Probe round trip | From the sending to the answer, on a static screen, for 10 minutes | P50, P95, P99, maximum |
| M4-2 | Latency of a tap on a static screen | From the click to the dispatch, clicks at random times | P50, P95, P99, and the share that waited for a probe |
| M4-3 | Drags that begin on a static screen | A slider or an icon, 100 drags for each mouse rate (125 Hz and 1,000 Hz) | Share that arrived completely |
| M4-4 | Expired movements | Results `NotSent` with `Timeout`, divided by all movements | Share, with and without a waiting press |
| M4-5 | Cancelled drags | Drags that ended with a cleanup, and what the phone showed: nothing, a tap or a partial drag | Share, and the visible effect |
| M4-6 | Network jitter | The difference between neighboring round trips of M4-1 | P50, P95, P99 |
| M4-7 | Lost packets | Probes without an answer within 1,000 ms. Repeat with 1%, 2% and 5% added loss. | Share, and how often input closed |
| M4-8 | Differences between backends | M4-2 to M4-5 for each backend that exists (BLE HID, WDA) and each coordinate mode | One table for each backend |

| M4-9 | Unintended taps | Of the presses that were sent and then cancelled, how many the phone treated as a tap. Use a page of buttons that count. | Share of all drags, for each app |
| M4-10 | Side effects of a partial gesture | Cut a drag after the press, after the first movement and in the middle: a list, a slider, an icon on the home screen | What stays changed on the phone |
| M4-11 | Down, then cancel | End a press with `CancelGesture` and with `release_all`, 50 times each | Whether the phone sees a tap, a long press or nothing, and the difference between the two |
| M4-12 | Start of a drag on interface elements | Press a button, a link and a text field, and cancel within 50, 100 and 200 ms | Share that was activated |
| M4-13 | First gesture on a static screen | No change for 60 s, then one tap or drag | Share that arrived, and the latency |
| M4-14 | Differences between receivers | M4-1, M4-7 and M4-13 for each receiver | One table for each receiver |
| M4-15 | Lateness of the timer on Windows | `Turn::late_us` of the actor, idle, under full CPU load, and on battery, 10 minutes each | P50, P95, P99, maximum, and the share above 50 ms |

**The simulation is no rate of wrong taps.** At a simulated round trip of 49 ms, 26 of 50 drags were pressed and then cancelled. It says how often the situation occurs in the model, and nothing about what an iPhone does with it.

**M4-15 decides about 850 ms.** The [time budget](phase-1b3-s3-design.md#14-time-budget) holds up to a lateness of 50 ms.

**What the numbers decide.** If the P95 of M4-1 is below 40 ms, KI-23 is rare and nothing has to change. If it is higher, the maintainer decides about an ADR with the data of M4-3 to M4-5. No limit changes before that.

### Control backend measurements (KI-30)

For E1, P4A and P4B, with each real backend. In the mock phase nothing changes (strategy A). Strategy C of the [analysis](phase-1b3-s4-design.md#13-what-interrupted-checks-cost-a-backend) stays the candidate if the numbers are bad. Every result is `UNVERIFIED`.

| ID | Measurement | Method `[ASSUMPTION]` | Report |
|---|---|---|---|
| C-1 | Duration of `health_check` | 1,000 checks, idle and during input | P50, P95, P99, maximum |
| C-2 | What a dropped future does | Drop a check after 1, 5, 20 and 100 ms | Whether the request is sent, stopped, or goes on |
| C-3 | Lifetime of the work on the other side | From the drop until the phone or server is done | P50, P95, P99, maximum |
| C-4 | Requests that pile up | Continuous input for 10 minutes | Largest number of open requests, and whether it grows |
| C-5 | False disconnects | Healthy phone, continuous input, 1 hour | Connections given up. **Expected: 0** |
| C-6 | Checks that end | The same | Share of the due ones, longest time without an answer |
| C-7 | Command latency beside checks | With and without a heartbeat | Difference at P50, P95, P99 |
| C-8 | Gestures that are cancelled | 100 drags each of 1, 5 and 30 s | Share, and the cause |
| C-9 | Budget used up by a healthy phone | C-5 with S5 | Automatic starts, and whether control became `Failed`. **Expected: 0** |

**A backend that goes on with dropped work does not meet the requirements for real control** until that is solved.

### Reconnect measurements (S5)

Every time and every number of the [schedule](phase-1b3-s5-design.md) is `[ASSUMPTION]`. The mock shows that the rules hold, and not that they fit a phone. Needs P2 for the stream, and E1, P4A or P4B for control. Every result is `UNVERIFIED`.

| ID | Measurement | Method `[ASSUMPTION]` | Report, and what it decides |
|---|---|---|---|
| R-1 | Return of the stream | Leave the Wi-Fi for 1, 3, 10 and 60 s, 20 times each | Whether the iPhone connects again by itself, and after how long. Decides 5,000 ms and the five attempts (ADR-0006, ADR-0027). |
| R-2 | First picture | From `SenderConnected`, 100 connections, static and moving screen | P50, P95, P99, maximum. The limit is 5,000 ms. |
| R-3 | Duration of `connect` | Each backend, 100 times, after a loss and after a stop | P50, P95, P99, maximum. The limit is 5,000 ms. |
| R-4 | Locked phone | Lock for 1, 5 and 30 minutes, with each backend | What `connect`, a release and a check answer, whether an unlock is reported, when, and with which time (ADR-0018, ADR-0024) |
| R-5 | Battery and prompts | A locked phone for 5 minutes with the pace of 30 s | Whether the phone wakes up, asks the user something or refuses for longer |
| R-6 | Hints | Whatever a real server sends with an error | Whether `retry_after_ms` occurs and how large it is (ADR-0026) |
| R-7 | Pressed keys and buttons | Break the link while something is held, then reconnect | Whether the first release of the new connection reaches it (RT-03-09, B6) |
| R-8 | Sleep of the computer | 1 minute, 10 minutes, 8 hours | One start for each side at most, and what the first evidence looks like (ADR-0023, [KI-37](known-issues.md)) |
| R-9 | A busy application | Block the thread of the actor for 1, 2 and 5 s | Whether a healthy stream is given up ([KI-37](known-issues.md)) |

### Recovery measurements (S6)

The [recovery](phase-1b3-s6-design.md) asks a backend for three things that only a phone can show: the report of an end, isolation after a reconnect, and the longest time that an operation still acts. **Until then, every backend keeps the careful defaults:** no report of an end, `NotGuaranteed`, and no limit. With them, a lost command closes input until the process ends. The mock shows that the rules hold, and not that any phone behaves like that. Needs E1, P4A or P4B. Every result is `UNVERIFIED`.

Use a screen where a late touch does no harm, such as an empty note or a drawing. Never use real text. A film stays on your own computer, and only the numbers go into the record.

| ID | Measurement | Method `[ASSUMPTION]` | Report, and what it decides |
|---|---|---|---|
| U-1 | How long an operation still acts | For each kind of command: break the link at a random moment, then film the phone. 200 times, near and far, with a busy phone. | The longest time after the result became unknown. **The longest measured time is no limit** ([ADR-0013](adr/0013-user-confirmed-recovery.md)): it needs a reason in the protocol or the system as well. Decides whether `longest_operation` may ever return a value (KI-19). |
| U-2 | Reports of an end | Let commands time out while the link stays | Whether the backend reports the end, for which command, how late, twice, or before the result ([KI-41](known-issues.md)) |
| U-3 | Truth of a report | U-2, filmed | Whether the phone acts after a report. One case is enough to forbid it. |
| U-4 | Isolation | Break the link during a long swipe and connect again within 1 s | Whether the old operation goes on or arrives later. One case means `NotGuaranteed`. |
| U-5 | A release on a new connection | Hold a key or a button, break the link, connect again, release | Whether it reaches what the old connection pressed (RT-03-09, R-7) |
| U-6 | Two backends | Press with one, switch to the other, release there | Whether anything stays pressed. The rule of [ADR-0012](adr/0012-release-ownership.md) assumes that it does. |
| U-7 | Two phones | The doubt begins on A, then B is the target | Input stays closed for B until the user has answered, and the question names what happened |
| U-8 | A release after the end | Break the link during a swipe, let the phone finish, then release | Whether a contact or a key is still down after the first release (KI-38) |
| U-9 | The question itself | Five people who did not build the program | Whether they look at the phone before they confirm. Needs the dialog of P5. |

## W: WebDriverAgent

Prerequisites: iOS 18 or later, Apple's device drivers, Node.js for Appium, and a signed WDA build. The probe reports the Apple service under `appleSupport`. The build needs a Mac with Xcode, your own or a hosted one.

| ID | Test | Pass | If it fails |
|---|---|---|---|
| W1 | Build and sign WDA, then install it from Windows | The app installs and its profile is trusted | Record the account type and error |
| W2 | Start WDA over USB and request `/status` | It answers | Check Developer Mode, the tunnel and the developer disk image |
| W3 | Remove the cable and keep control over Wi-Fi for 30 minutes | Commands still work | WDA would need a cable. This breaks the wireless goal. |
| W4 | In the [validation mode](adr/0005-geometry-sources.md#6-validation-mode), tap nine grid points in portrait and both landscape directions. Upside-down portrait only if the device shows it. | Each tap lands within `[ASSUMPTION]` 5 points. Recorded for each orientation separately. | Absolute input stays closed in every orientation that did not pass |
| W5 | Run W4 while mirroring with sound | Picture and sound continue | Record what is interrupted |
| W6 | From another device on the network, request WDA's `/status` | No answer | Security blocker. Restrict the address that WDA binds. |
| W7 | Lock the phone during a drag | The lock is reported and input stops | Blocks the backend |

## Device compatibility matrix

Fill in one row for each combination.

| Date | Windows build | GPU and driver | Bluetooth adapter and driver | iPhone and iOS | Receiver or WDA version | Tests passed | Tests failed |
|---|---|---|---|---|---|---|---|
| 2026-12-26 | 26300.10251 | RTX 4060 Laptop, 32.0.15.9200; Intel UHD, 32.0.101.6790 | Not recorded | None | None | B1, B2, G1 | None |

## Order

1. B1, B2 and G1, with only the PC. Done on 2026-12-26.
2. M1 to M6, with the iPhone.
3. W1 to W7, once a signed WDA build exists.
4. B3 to B6 in experiment E1, after P1.
5. G2 to G4 in P2, together with the [GPU benchmark plan](testing.md#gpu-benchmark-plan-for-p2).
