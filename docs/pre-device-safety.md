# Safety work before a device or a real backend

**Designs and test plans only. Nothing here is implemented or authorized.** Written on 2026-12-29 for Master Task 007.4.2. It follows the directions of the maintainer for ADR-0023, KI-30, KI-32 and KI-33. The [accepted ADRs](adr/README.md) stay in force until a new one replaces them. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, and every result is `UNVERIFIED`.

| # | Subject | Needed before | Next record |
|---|---|---|---|
| 1 | Suspend and resume | A real backend | ADR-0023, option C |
| 2 | Safe cancellation of a gesture (KI-32) | A backend with a mouse | A new ADR |
| 3 | Turns that nobody reports (KI-33) | Real input at a position | A new ADR |
| 4 | What a backend does with a dropped call (KI-30) | A real backend, and S5 with it | [Measurements](hardware-validation.md#control-backend-measurements-ki-30) |

## 1. Suspend and resume (ADR-0023)

**Problem.** The computer sleeps, or nobody polls the actor for a long time. A good report from before the gap is read after it. By ADR-0021 it counts, because it was made within its limit.

**Rule to evaluate (option C).** The actor notices that it was woken **much later than it asked for**, for example by more than 1,500 ms, and puts one event "gap" into the turn. The time between two turns is no sign: the actor sleeps for minutes if nothing is due, and a `connect` may take 5 s. `Turn::late_us` has this lateness today for the deadlines of the state, and not for the limits of the calls. If no timer was set, only a notice of the operating system can tell.

**Its place in the turn** is directly behind the ends of finished commands. In front of them, it would close input first and treat a command that has finished as one that still runs. The review of 2026-12-29 saw that as an `InternalDefect` in an experiment.

| What the event does | What it never does |
|---|---|
| Good reports from before it open nothing, end no lock and do not reset the failure count | Drop the real result of a finished command. That result keeps the rule of ADR-0004. |
| Input stays closed, or closes, until a check **asked for after the gap** succeeds | Ignore a lock, a lost link or a lost authorization. Bad news from before the gap counts. |
| One check becomes due at once | Send an `Unknown` command again, or end its doubt |
| Waiting commands past their deadline end as `NotSent`, as today | Remove `ReleasePending` |
| A held gesture is released, as with every closed input | Shorten a command that still runs. Closing input gives it 500 ms today (ADR-0004), so a swipe of 5 s would become `Unknown`. **The ADR has to give this cause a grace time of its own,** at most the time that the command has left. |
| | Count as a failure of the backend. Otherwise three pauses would end a healthy connection, which is the price of option B. |

**Open: does the clock see the sleep?** The behavior of the monotonic clock of Windows during sleep, hibernation and modern standby is `UNVERIFIED` for this application. If the clock stands still, a comparison of times finds no gap, and the adapter needs a notice from the operating system. Such a notice belongs to the Windows adapter, and the core only gets the event. So the event must be possible from both sources, and twice for the same gap.

**With S5.** A gap makes many times pass at once. There is still one start for each side at most, and the [healthy span](phase-1b3-s5-design.md#5-healthy-for-30-s) does not count a gap.

**Tests.** A gap of 1 s, just below, at and just above the limit, 10 s and 10 minutes. In each of: idle, during `execute`, during a release, during a check, during a barrier, while locked, in doubt, during a wait for a retry. Three modes, zero to two failures before, with and without events. Orders: the finished command, the lock and the gap in one turn. Two notices for one gap. A command that finished during the gap, and one that still runs after it. An idle wait of 30 s and a `connect` of 5 s without a sleep: no gap. Property: with a judge that knows only the times of the calls, input never opens on a report from before the last gap. On Windows: M4-15 of the [plan](hardware-validation.md#m4-input-measurements), and 20 cycles of sleep for each kind.

## 2. Safe cancellation of a gesture (KI-32)

**Problem.** The user drags a file, presses `Ctrl` and lets go. On a static screen `Ctrl` still waits for the answer to a probe. The end of the drag passes it, because an end never waits. The phone sees a drop without `Ctrl`: a move and not a copy. The rules for both are accepted, and together they do something that the user did not ask for.

**Principle accepted by the maintainer:** if a modifier has not been delivered and the user ends the drag, an ordinary drop must not be assumed.

**Why it is likely.** The modifier waits because the phone does not answer, and the same silence closes the gate about 750 ms after the last answer. In an experiment of the review with the mock, `Ctrl` ended as `GateClosed`, and `release_all` let go of the button 10 to 200 ms after the key. So the rule must cover the cleanup too, and not only the end that the user sends.

**Condition.** All four are true: a press or drag is held on the phone; a modifier was pressed or released after its beginning; that change is waiting, was refused, or its delivery is `Unknown`; and the end arrives, or a cleanup begins.

| Situation | Proposed |
|---|---|
| The modifier still waits, its deadline has not passed | Both wait, in order, up to the deadline of the modifier. If the answer arrives, both are sent as meant. **The button is held longer than 200 ms:** the key has to be sent within its 200 ms, and may then run for up to 1,500 ms. The deadline of the end has to begin after it, or the end expires meanwhile and causes the same cleanup. |
| The modifier has expired or was refused | **Cancel.** `CancelGesture` instead of the end |
| The delivery of the modifier is `Unknown` | Nothing is sent after it, also no `CancelGesture` (ADR-0004, KI-14). The gate is closed, and only `release_all` runs, as today. The report says that a drop may have happened. |
| The backend has no `cancel_gesture` | `release_all`, and the report says that a drop may have happened |
| The gate closes meanwhile | If nothing is `Unknown`: one cleanup, as today, but `CancelGesture` goes before `release_all` if the backend has it. ADR-0003 allows that within one request. Without it, the report says that a drop may have happened. |

The first row changes "an end never waits" (ADR-0002, D4) and what goes before an overdue check (ADR-0020, points 2 and 7). The last row uses ADR-0003. The new ADR has to decide all three. Without it, every such drag is cancelled, which is safe and annoying.

**What a cancel means for each backend.** `CancelGesture` is supported or not, and no capability says what the phone does with it.

| Backend | What it can do | Consequence |
|---|---|---|
| Touch, direct | A cancelled touch may drop nothing `[VERIFY_ON_DEVICE]`, W tests | Real cancel, if verified |
| Mouse, BLE HID | A HID mouse can only release the button, and **that is the drop**. Moving back to the start first, or sending `Escape`, may help in some applications. | **There may be no safe cancel.** Then the backend must not claim `cancel_gesture`. |
| WDA, whole gestures | The gesture is one request. Nothing can be taken back after it was sent. | The modifier has to be part of the request, or the request is not sent |

**If a drag that was sent cannot be taken back,** the application must not act as if it could. Proposed order: do not offer a drag with modifiers on such a backend; else hold the button until the modifier has arrived or expired; else release, and tell the user that the result is unknown.

**Report.** The delivery of the parts stays as it is: press `Accepted`, modifier `NotSent`. The end gets `NotSent` with a refusal of its own, for example `GestureCancelled`, because `GestureEnded` does not say that the user's end was replaced. The caller learns whether the cancel was confirmed, and whether a drop may have happened.

**Tests.** The modifier waits, expires 1 µs before and after the end, is refused, unknown, released during the drag, pressed twice, lost in the inbox. Two modifiers, one delivered. Both directions: pressed during, and held before and released during the drag. The answer to the probe before, with and after the end. With and without `cancel_gesture`, and a cancel that fails or hangs. Lock, `UserStop`, lost link and a new layout at each point. Property: if the cancel succeeds, the mock never sees an ordinary release of the button when a modifier of the same gesture did not arrive. In every other case it is reported. Measurements M4-10 and M4-11, and the same for each backend with a mouse.

## 3. Turns that nobody reports (KI-33)

**Problem.** The barrier reads the geometry twice and waits for a picture. If the phone turned before the first read, both reads agree with each other. If the picture already turned once in the same direction, its size and time prove nothing about a second turn. A position can then be wrong by 180 degrees.

**What each source can prove** (ADR-0005):

| Source | A quarter turn | A half turn | Two quarter turns the same way |
|---|---|---|---|
| Size of the picture | Yes, once a new picture arrives | **No** | **No**, the size is the same as before |
| Metrics of the backend: size and scale | Yes | **No** | **No** |
| Orientation of the backend, tested in W4 | Yes, when it is read | Yes, when it is read | Yes, when it is read |
| `GeometryChanged` | Yes, if it arrives | Yes, if it arrives | Yes, if it arrives |

So between two reads only the event helps, and nobody promises that it arrives. Equal metrics never prove an equal direction. More reads with the same answer do not help either: if nothing had read the first direction, they all agree with the wrong one, for as long as no picture comes ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)).

An event that arrived is not always **heard**. While the user leaves a link, it is since [CR-70](phase-1b3-corrections.md#cr-70-a-report-of-the-link-that-the-user-leaves). During a `connect()` that does not succeed, it is still lost ([KI-65](known-issues.md)).

**Situations to test,** each with a tap at a corner, in the middle and at 25% and 75%, in the three modes:

| # | Situation | What must hold |
|---|---|---|
| 1 | First turn without a report, picture arrives | Closed until the new picture and the new orientation agree |
| 2 | Second turn the same way, no report, static screen | No position is sent with the old direction |
| 3 | 180 degrees, no report | The same |
| 4 | Static screen, the turn changes no pixel that is sent | The same. Closed is right, and it may last (KI-31). |
| 5 | The new picture is late: 100 ms, 1 s, 10 s | Closed until it is there. Its time counts, not its arrival. |
| 6 | `GeometryChanged` was sent and lost | The lost event itself asks for a barrier |
| 7 | `GeometryChanged` was never sent | As 2 |
| 8 | Same metrics, other direction | Never accepted as "unchanged" |
| 9 | Turn between the last read and `execute`, and during `execute` | **Cannot be excluded by any read.** The remaining risk has to be measured and stated. |
| 10 | Turn back within one interval of the checks | No wrong position, or stated as remaining risk |
| 11 | Turn with a report while a link closes, or while `connect()` runs and then fails | No position is sent with the picture from before it. The second part fails today (KI-65). |

**Condition for real input at a position.** All of these: the backend reads the orientation, W4 passed for this orientation, the backend reports `GeometryChanged`, and a test shows how late the report is, and KI-65 is fixed. The time between a turn and its report is the time in which a position can be wrong.

**Without that proof:**

| Mode | What is offered |
|---|---|
| `Absolute` | **No unrestricted input.** Either closed, or only commands without a position (keys, text). To be decided: single taps, each with a read of the orientation directly before it. That makes the risk smaller and does not remove it. |
| `Both` | Relative input. Positions as `Absolute`. |
| `RelativeOnly` | Works. A wrong direction turns the movement, and the user sees the pointer. A held drag is cancelled at a turn that is noticed. |

The user is told why positions are not available. A guess never opens them.
