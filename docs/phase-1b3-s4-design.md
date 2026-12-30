# Phase 1B-3, step S4: heartbeat and recovery of the metrics

Merged with [pull request 11](https://github.com/cnfzon/mirrorbridge/pull/11) on 2026-12-29. Authorized by Master Task 007.4 and hardened under Master Task 007.4.1. The rules are in [ADR-0016](adr/0016-heartbeat-schedule.md) to [ADR-0018](adr/0018-evidence-of-an-unlock.md), corrected by [ADR-0019](adr/0019-errors-of-the-metrics-call.md) to [ADR-0021](adr/0021-evidence-after-the-limit.md). This page says how the code does it, what proves it, and what is open. It replaces the readiness review that stood here.

S4 checks the control connection while it is in use. Not part of it: connecting again (S5) and every way out of a doubt (S6). S4 only asks for one attempt through `needed_attempt()`.

**All evidence comes from the mock and virtual time.** No iPhone and no real backend was involved. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## 1. Decisions of the maintainer

| # | Ruling | Record |
|---|---|---|
| D1 | 1,000 ms from start to start, 1,500 ms for health and metrics together, no overlap, nothing caught up | ADR-0016 |
| D2 | A check that has waited for 1,000 ms may hold back new commands, under nine conditions | ADR-0016, [section 5](#5-starvation) |
| D3 | Three failures in a row end the connection. Certain bad news counts at once. | ADR-0016 |
| D4 | One failed refresh ends the old metrics for good | ADR-0017 |
| D5 | A failure of the metrics alone never reconnects, also after lost events | ADR-0017 |
| D6 | Nothing ends a lock without evidence that is newer than the lock | ADR-0018 |
| D7 | A successful command never resets the count | ADR-0016 |
| D8 | A newer capability revision means the same as `CapabilitiesChanged` | ADR-0016 |

Rulings of Master Task 007.4.1:

| # | Ruling | Record |
|---|---|---|
| B1 | The kind of an error decides what it means, also from the metrics call. Open point 1 was rejected as it was built. | ADR-0019 |
| B2 | A held gesture may hold a check back, but only its own movements and its end, and only as a limit of the phase with a mock | ADR-0020. Before a device: [ADR-0022](adr/0022-gesture-that-never-ends.md), proposed. |
| B3 | The check that new abilities ask for may end a lock, under the conditions of ADR-0018 | ADR-0018 |
| E | Bad news is never lost, and good news from after the limit lifts nothing | ADR-0021. Open: [ADR-0023](adr/0023-evidence-heard-late.md), proposed. |

## 2. Who does what

| Part | Responsibility |
|---|---|
| `heartbeat` | When the next check is due, since when it waits, and the failures in a row. Two numbers, no clock of its own. |
| `control` | The check that runs: its ID, whether it has to prove something, and what makes its good news useless |
| `reducer` | Asks for a check, and decides what each answer means. The whole decision is in the state, so a replay repeats it. |
| `reducer/dispatch` | Lets an overdue check go first |
| `executor` | One place for the check. It keeps the health part while the metrics are read. |
| `actor` | Calls `health_check` and then, if the mode knows positions, `device_metrics`. Reports the first part at once. |

There is no thread, no task and no timer of its own. The next check is one more time in `next_deadline()`. The frozen `ControlBackend` did not change, and there is no new dependency.

```mermaid
sequenceDiagram
    participant R as Reducer
    participant A as Actor
    participant B as Backend
    R->>A: ReadState (due)
    A->>B: health_check
    B-->>A: report
    A->>R: HealthChecked: a lock, a dead link and a failure of the revision count now
    A->>B: device_metrics (Absolute and Both)
    B-->>A: metrics or error
    A->>R: StateRead: the whole answer. Only this can open input.
```

## 3. Schedule and limits

| What | Value | From | Moves when |
|---|---|---|---|
| Next check due | 1,000 ms, `HEARTBEAT_US` | The start of the last check, but not before its end | A check ends. An interruption, a command and a sleep never move it. |
| Patience over | 1,000 ms, `PATIENCE_US` | The moment when it was due | The same |
| Limit of a check | 1,500 ms | The call of `health_check`, for both parts | It begins again after an interruption |
| Release, disconnect, connect | 1,000, 800, 5,000 ms | Unchanged since S3 | |
| Movement, tap, text, D4 | 50, 200, 1,000, 250 ms | Unchanged | Never extended for a check |

How long a loss can stay unnoticed if the backend reports nothing and fails right after a good check that began at 0:

| Backend | Control is lost at |
|---|---|
| Returns an error at once | 3,000 ms |
| Never answers, and nobody uses input | 5,500 ms |
| Never answers, and the user moves the mouse without a pause and holds nothing | 8,500 ms and some milliseconds, because each of the three checks first waits for its patience: 1,000 + 3 × 2,500. The calculation is in [section 5](#5-starvation). |
| The same, and a gesture is held and moves without a pause | **No bound** (ADR-0020). The command that runs still shows a dead link. |
| Reports `Disconnected` or closes its channel | At once |

The 8,500 ms hold only if nothing is held, the commands themselves are quick, no release and no read of the barrier is in the way, the timers are on time, and the loss begins right after a good check. Each of these adds its part of the [table in ADR-0016](adr/0016-heartbeat-schedule.md#how-long-a-check-can-wait).

## 4. What each outcome means

| Outcome | When | Failures in a row | What follows |
|---|---|---|---|
| Good | The health part is good, and was made between the start of this check and its limit | 0 | Next check after the interval |
| Failed | `Transient`, `Timeout`, `Cancelled`, `Internal`, an older capability revision, or a report from another time, also from after the limit | +1 | The same. The third one ends the connection after one release. |
| Certain bad news | Not connected, not authorized, `TransportLost`, `StaleSession`, `PermissionDenied`, `HardwareUnsupported`, `ProtocolMismatch` | — | Input closes in the same transition, whoever waits for the check |
| Locked | The report or the error `DeviceLocked` | Not changed by an error | Input closes. The connection stays, and the next check asks again. |
| Interrupted | A command, a release or a stop needed the backend | Unchanged | It begins again, with the old due time |
| Replaced | News made its good answer useless | +1 only if it fails | A new check. Its bad news counts. |
| Failed as a proof | Any failure after a connection, lost events or new abilities, except "locked" and `CapabilityChanged` | — | The connection ends with the first one |
| "Locked" as the error of a proof | | Unchanged | The connection stays, and the next heartbeat has to prove it instead |
| Wrong for a check | `InvalidArgument`, `InvalidSequence`, `StaleGeometry` | +1 | Reported as a defect of the backend |
| New abilities | `CapabilityChanged`, `UnsupportedOperation` | — | Input closes, and a new check follows |
| Metrics missing | `UnsupportedOperation`, an error that can pass, `None`, a senseless value, a timeout or an answer after the limit. Every other error counts like one of the health part. | Unchanged | [Section 6](#6-metrics) |

A backend that answers with an old report in every check fails three times, and then the connection ends.

## 5. Starvation

### Why Option B needs one more condition

Option B says that an overdue check holds back "ordinary new commands and movements". Taken literally, it cancels drags:

1. A finger is down, and movements arrive every 8 ms.
2. The patience ends, and a check of 60 ms begins.
3. The movements wait. After 50 ms the first one expires. A gesture that has lost a movement ends as a whole (S2), so the drag is cancelled.

Condition 2 forbids to extend the 50 ms, and condition 3 forbids to cancel the gesture. So **movements of a gesture that is held go on**, and the check waits for its end. Without another rule, two short gestures that overlap would then hold it back for ever (CR-25). So no second gesture begins in that time. **And nothing else that is new goes with the gesture** (CR-34): what waits in front of its movements is refused as `CheckIsDue`, and the rest waits.

### The bound

`due` moves only when a check ends (`Heartbeat::finished`). From there:

1. Until `due + 1,000 ms` commands may interrupt every check.
2. After that, `decide` dispatches nothing new while nothing is held. What runs already ends within its own limit.
3. Only the end of a key can still interrupt. Each one makes the number of held keys smaller, and none can grow it.
4. A release can interrupt. `begin_cleanup` then sets control to not ready if the check is overdue, so input cannot open and close again before the check. One more release can have begun before.
5. Nothing else goes before a check in the executor. So it runs to its end, at most 1,500 ms.

The table with all parts is in [ADR-0016](adr/0016-heartbeat-schedule.md#how-long-a-check-can-wait). 
Four numbers describe the pauses of continuous input, and none of them says anything about another one. `c` is the time of a check. It is longer than the gap between two commands, and nothing is held.

| Number | Value |
|---|---|
| Length of one pause | `c`, at most 1,500 ms |
| Time from one pause to the next, start to start | max(1,000 ms, `c`) + 1,000 ms: 2,000 ms for a quick backend and 2,500 ms for the slowest |
| How often | 0.5 to 0.4 times per second. **A slow backend is asked less often.** |
| Share of the time in which commands wait | `c` divided by that interval: 1% for 20 ms, 9% for 200 ms, 50% for 1,000 ms and 60% for 1,500 ms |

### Measured in virtual time

Ten minutes of movements at 120 Hz without a pause, mode `Relative`. "Longest wait" is from the due time to the start of the check that ends.

| Time of one check | Answered | Interrupted | Longest wait | Longest time between two answers | Movements done |
|---|---|---|---|---|---|
| 2 ms | 600 | 0 | 2.0 ms | 1,002.0 ms | 100.00% |
| 20 ms | 300 | 36,060 | 997.0 ms | 1,997.0 ms | 100.00% |
| 50 ms | 301 | 35,831 | 1,000.0 ms | 2,000.0 ms | 99.98% |
| 200 ms | 301 | 35,819 | 993.7 ms | 1,993.7 ms | 98.75% |
| 500 ms | 301 | 35,819 | 993.7 ms | 1,993.7 ms | 96.66% |
| 1,000 ms | 301 | 35,807 | 993.7 ms | 1,993.7 ms | 92.89% |
| 1,499 ms | 240 | 28,667 | 994.7 ms | 2,493.7 ms | 91.65% |
| 1,500 ms | 240 | 28,667 | 993.7 ms | 2,493.7 ms | 91.65% |

No command had an unknown result, no release was needed, and no connection was lost. A backend that never answers was given up after three timeouts, 2.5 s apart. With 1,000 Hz, at least 98.8% of the movements arrived.

| Gesture without a pause | Longest wait |
|---|---|
| Taps, clicks and keys | 1,009 ms |
| Drags of 1, 3, 10 and 30 s, one after the other | 1.6, 3.6, 10.6 and 30.6 s |
| Ten held keys, let go one by one at the worst moment, checks of 1.4 s | 16.3 s until the answer |

With checks of 1,000 ms or more, taps that arrive during a check expire after 200 ms, and only 40 to 50% of them are done. That is the price of a backend that is this slow. It is never sent later. For drags that follow each other without a pause, this begins at checks of 200 ms: a drag whose start expires during the check is refused as a whole, and that happened to 37 to 62% of the commands. **No drag that had begun was cancelled for a check**, and there was no release and no unknown result.

## 6. Metrics

| | `Relative` | `Absolute` | `Both` |
|---|---|---|---|
| Read by a check | No | Yes | Yes |
| Metrics fail | — | `GeometryPending`, control not ready | One barrier, then open for relative commands |
| A position without metrics | Not supported | Refused | Refused as `StaleGeometry` |
| A scroll with a position | — | Refused | Refused. It never becomes one without. |
| Metrics return, equal or different | — | Barrier, then open | Barrier, then positions work again |
| New picture needed | — | Only if the metrics or the orientation changed | The same |
| Reconnect or failure counted | Never | Never | Never |

The metrics call can also say something about the connection, the phone or the backend. The [table in ADR-0019](adr/0019-errors-of-the-metrics-call.md#decision) has every kind, for a check and for a read of the barrier.

## 7. The three contracts

| Contract | State | Tests in `crates/orchestrator/tests/` | What they show |
|---|---|---|---|
| RT-04-01 | PASS | `actor_heartbeat.rs`: `rt_04_01_…` | A gesture of 5 s, after none, one and two failures, with a check that runs when it starts, in a chain, up to its limit, and with a sleep. No check runs next to it, no failure is counted, one check follows. |
| RT-04-26 | PASS | `actor_lost_events.rs`: `rt_04_26_…`, and the backend's part in `crates/control/tests/events.rs` | Idle, during a command and during a check. Input closes, the command ends, one release, one proof. A failed proof ends the connection, failed metrics do not. |
| RT-05-31 | PASS | `actor_metrics.rs`: `rt_05_31_…` | Five kinds of failure in three modes, from a snapshot in use and from a barrier. Equal and different metrics return. |

**P1B2-P08-02 stays `PARTIAL` in this step.** [S5 completes it](phase-1b3-s5-design.md#7-three-failures-at-once). `heartbeat.rs`: `p1b2_p08_02_…` loses a real heartbeat together with a failed release and a disconnect, in all six orders, in one batch and one by one, in three modes. There is exactly one request to connect again, `ReleasePending` stays, and the stream goes on. S5 adds the attempt itself.

| Level of P1B2-P08-02 | What exists |
|---|---|
| Six orders as events of the reducer, in one batch and one by one, three modes | PASS. The loss comes from the real count of failures, and the events are injected. |
| Six orders through the actor and the mock | **None.** The nearest test is `the_third_failure_and_a_disconnect_at_once_need_one_attempt` in `actor_heartbeat.rs`. |
| Orders that the actor cannot produce | A release that has failed ends the connection at once, so the third failure of a heartbeat can hardly follow it on the same connection. By reading the code, not shown by a test. The reducer handles these orders all the same, because it must not rely on the actor. |
| One start of a new connection and its budget | Missing, S5 |

## 8. CR-18: does a failure of the metrics hide other bad news?

Yes. Step S3 reported both parts as one result, and it dropped every error of the barrier's read. This is a defect of S3, reproduced with its own code (`c28b475`). It can only be seen with a backend that lies in wait like the mock, because no real one exists.

| # | Case | In S3 | Now |
|---|---|---|---|
| 1, 2 | "Locked" or "not authorized" in the health part, then the metrics fail | Lost, the connection ended with the wrong reason | Counts before the metrics are read |
| 3 | The same, and a command interrupts the metrics | Not reachable before S4 | Counts already |
| 4, 5 | The metrics hang, or the check times out | Lost | Counts already. The timeout is one of the metrics only. |
| 6 | "Not connected", then the metrics fail | Lost | Counts already |
| 7 | An unlock arrives during the check | Covered by tests of S3 | Its time decides |
| 8, 10 | The barrier's read says "locked" or "link lost" | **Dropped. Input opened up to 600 ms later, or a known lock was forgotten.** | Counts, also if a newer barrier replaced the read |
| 9 | The barrier's read says something about the metrics only | Harmless | Unchanged |
| 11 | An answer of an old connection | Covered | Unchanged |
| 12 | A good old answer against a newer closing cause | Reachable with heartbeats | Never opens anything |

`actor_health.rs` has the cases. The runs before and after the fix are in the pull request.

## 9. What the reviews found

Independent AI contexts read the code and tried to break it. **This is no human review.** Every confirmed defect had a failing test before its fix.

| Finding | Severity | Before | Now |
|---|---|---|---|
| CR-19 | P1 | A backend that always reported an old revision never reached three failures | Each one counts |
| CR-20 | P1 | Metrics that are gone were ignored if the revision was old | They end the snapshot |
| CR-21 | P1 | A newer revision closed input only after the metrics had answered | At once |
| CR-22 | P1 | A final error of a check that was replaced was dropped | Counts |
| CR-23 | P1 | Repeated unlocks replaced the check again and again and hid a backend that hangs | They replace nothing, and failures of replaced checks count |
| CR-24 | **P0** | "Locked" from a read of the barrier that was replaced was dropped, and a tap went out | Counts |
| CR-25 | P2 | Short gestures that overlap held every check back | `CheckIsDue` |
| CR-26 | P2 | No test for a release that interrupts again and again | Test |
| CR-27 | P2 | An end that was reported again and again repeated the release without end. A defect of S3. | One repetition |
| F7 | P2 | A lock that only the metrics call of a proof had seen ended the connection | The connection stays |

**Second round**, on the fixes: no P0 and no P1. Its findings:

| Finding | Severity | Before | Now |
|---|---|---|---|
| CR-28 | P2 | CR-25 again, if a finger and a button have the same gesture ID | Compared by kind |
| CR-29 | P2 | Repeated unlocks could still hold back a check that has to prove something | They do not |
| CR-30 | P2 | A backend without events that refused a release because of a lock waited for a report for ever. Older than S4. | It asks for a new connection |
| CR-31 | P3 | A useless first run of a check spoiled its second run after a change of the mode | Only the last run counts |
| Bound of ADR-0016 | P2 | The text left out what an interruption costs | Corrected |
| Judge of the property tests | — | Two rules were wrong: a check from before a sleep counted as a proof, and a repeated unlock as news | Corrected. The product code was right. |

**Third round**, on the records, the contracts and the last change: no P0 and no P1.

| Finding | Severity | Before | Now |
|---|---|---|---|
| CR-32 | P2 | A proof that ended with the error "locked" was used up, so the next failure counted as the first of three | The next heartbeat has to prove it |
| Text of ADR-0018 | P2 | It left out that a check for new abilities can end a lock, as since S3 | Corrected, and [open point 3](#12-open-points-for-the-maintainer) |
| Text of ADR-0016 | P2 | Four additions were not marked as additions | Marked |
| S5 design | P2 | "Healthy for 30 s" did not consider that a good connection can leave `Ready` for a moment | Question 7 there |
| Three tests of the contracts | P3 | No chain of gestures, a release that was allowed and not required, no refused position while the metrics hang | Added |

**Reviews of Master Task 007.4.1.** The maintainer asked for CR-33 to CR-36. Seven more rounds by AI contexts that did not write the code followed, four on the first fixes and three on the fixes of those. **This is no human review.** Everything below was reproduced before it was fixed.

| Finding | Kind | Severity | Before | Now |
|---|---|---|---|---|
| CR-33 | Confirmed defect | P1 | `HardwareUnsupported`, `ProtocolMismatch`, `PermissionDenied` and `CapabilityChanged` of the metrics meant "no metrics", and relative commands went on | ADR-0019 |
| CR-34 | Confirmed defect | P1 | Every new command went before an overdue check while anything was held | ADR-0020 |
| CR-35 | Confirmed defect | P1 | A good report that was made after the limit cleared the failures and could open input | ADR-0021 |
| CR-36 | Performance risk, integration risk | — | A check begins again in every gap between commands | Unchanged, [section 13](#13-what-interrupted-checks-cost-a-backend), KI-30 |
| CR-37 | Confirmed defect | P2 | The barrier went on reading the phone although only the user could go on | No read |
| CR-38 | Confirmed defect | P2 | A pointer movement could pass a scroll or a press that was aimed before it | What was aimed ends |
| CR-39 | Confirmed defect of the first fix | P1 | The end of a key in front of another press of the gesture was refused, and the key stayed pressed until a release | An end is never refused |
| CR-40 | Confirmed defect of a fix | P1 | One late answer of the metrics kept input closed on a static screen | Compared and remembered like others |
| CR-41 | Confirmed defect, older for keys and text | P2 | Whatever waited for a probe in front of a drag cancelled it | Movements pass it |
| CR-42 | Confirmed defect, older for reads in time | P1 | A turn between the two reads of a barrier was not noticed if the first one had no metrics. Input, and in one variant a position, opened on the old picture. | Compared with what was known before |
| CR-43 | Confirmed defect, older | P2 | Two answers of one barrier that contradict each other passed if a turn had been reported before | A turn |
| CR-32 again | — | — | It had only been tested | Read by another context: right, also in 6,000 random cases |
| E-3, F3 | Accepted limitation | P2 | Older than this task | KI-32, KI-31 |

The last round found no P0 and no P1. It compared 47,450 combinations of turns, reports, pictures and reads with the version before. After the fix of its findings, no combination opens input on an old picture that did not before, and 318 no longer do.

**When the reviews stopped for Master Task 007.4.** Every fix of a P0 or P1 was read again by a context that did not write it. The last two rounds found neither. More rounds were not started. What remains: all four reviewers are the same kind of AI model and can share a blind spot, the third round found a P2 in the fixes of the second one, and CR-32 itself was only tested and not reviewed again.

## 10. Bounds

One turn has at most one deadline more than in S3. It never repeats within a transition, because it moves behind the time of the transition or a check takes its place.

| Kind | S3 | S4 | Why |
|---|---|---|---|
| Events in one batch | 85 | 85 | The health part and the end of a check use the two places for answers that S3 counts. Since [CR-52](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52) it is 86. |
| Effects in one batch, by the rules | 37 | 37 | |
| `ReadState` in one batch | 4 | 4, and the search finds 4 | One when it is due, one for each of the two answers, one for the snapshot of the channel |
| Effects in one batch, found by the search | 13 | 10 to 13 | |
| Checks at a time | 1 | 1 | One place in the executor |

| | S3 | S4 |
|---|---|---|
| `State` | 2,048 bytes | 2,080 |
| Future of the actor with the ports of the benchmark | 6,016 bytes | 6,048 |
| `Event`, `Effect` | 112 bytes each | 128 and 112 |
| Everything at once: running text, full queue, full inbox, full batch | 312,992 bytes above an idle actor | 314,080 |
| Turns and calls in one poll | 8 and 16 | 8 and 16 |

The hardening of Master Task 007.4.1 added 48 bytes to `State` (2,128) and 96 to the future of the actor (6,144). It changed no other bound. Both columns come from the same program on the same day. A whole check allocates 18 times in its three polls and needs at most 832 bytes at once. The CPU times are in the [performance baseline](performance-baseline.md#the-actor-before-and-after-step-s4).

## 11. Tests that had to change

No test was removed or ignored, no number of cases and no minimum went down.

| Test | Before | Now | Reason |
|---|---|---|---|
| `actor_errors.rs`: `ki_25_…` | The failure of the metrics ends the connection | The connection stays | KI-25 was the defect. The same sequence is used. |
| `geometry.rs`: `ki_26_…` | Input at a position stays closed | The barrier starts again | KI-26 was the defect. The same sequence is used. |
| `actor_errors.rs`: `cr_16_every_kind_…` | No check follows an error | The periodic one may follow | D1 |
| `actor_errors.rs`: `cr_16_a_lock_without_events_…` | Only `RetryControl` ends the lock | The next heartbeat that says "unlocked" does | D6 |
| `stream.rs`, `stream_model.rs`: rt_02_01, rt_02_08 and one more | No effect at all on a quiet screen | No effect of the stream | A heartbeat is an effect of control |
| `events.rs`: `rt_04_24_…` | The next check is the one after the event | Counts heartbeats apart | D1 |
| `actor_timing.rs`: the closing, the idle hour | No call in an idle hour | One check each second and nothing else | D1 |
| `actor_review.rs`, `actor_lateness.rs`, `probes.rs`, `fix_review.rs` (2) | Fixed times without a check | The same assertions, at a moment without a heartbeat or with its time added | D1 |
| `hardening_properties.rs`: H2 | Weight 6 for errors | Weight 7 | Heartbeats use some of the time. **The minimum did not change.** |
| `scenarios.rs`, `actor_properties.rs`, `queue_properties.rs` | Old hashes | New hashes | New fields and new effects |

Changed again under Master Task 007.4.1. All 971 tests are still there, and 60 are new.

| Test | Before | Now | Reason |
|---|---|---|---|
| `actor_properties.rs`: `an_hour_of_faults_…` | `0xF295_AEBA_301E_CE55` | `0x6770_37A4_128C_4680` | ADR-0019 to ADR-0021 change what is sent |
| `queue_properties.rs`: `an_hour_replays_…` | `0x7C08_C8F1_041D_61E4` | `0x5DF7_633F_181B_7A35` | Movements pass what waits for a probe |
| `scenarios.rs`: `a_recorded_trace_…` | `0xA9CB_0AEE_868F_4B8C` | `0x711F_ACC9_E7EC_2281` | One new field in the state. The text of the trace is the same without it. |
| `support/pulse.rs`, the judge of the heartbeat properties | A report from this check is good | Only if it was made within the limit. One from after it that knows newer abilities asks for a proof. | ADR-0021 |
| `mock_backend.rs`, `support/mod.rs` | A reading without the new fields | The new fields, "not late" | Interface of the reducer |

## 12. Open points for the maintainer

| # | Question | As it is | Needed |
|---|---|---|---|
| 1 | Final errors of the metrics call | Ruled: B1, ADR-0019 | Done |
| 2 | A gesture that the user never ends | Ruled for the phase with a mock: B2, ADR-0020. For a device: [ADR-0022](adr/0022-gesture-that-never-ends.md), proposed. | Before the first test with a device |
| 3 | A check for new abilities may end a lock | Ruled: B3, ADR-0018 | Done |
| 4 | KI-27, KI-28 and [KI-29](known-issues.md): what a backend has to say about a lock | Within one session, closed in every unclear case. **A new session starts open if the backend can neither tell nor report a lock** (KI-28). | Before P4 |
| 5 | Input stays open during the first two failures. A command into a dead link ends as `Unknown`. | As the specification says | M4 |
| 6 | What an interrupted check leaves behind in a real backend (KI-30) | Unchanged | Measure in M4, E1 and P4, decide before the device phase |
| 7 | Good evidence that is heard minutes later | [ADR-0023](adr/0023-evidence-heard-late.md), proposed | Before a real backend |
| 8 | A drop without its modifier on a static screen (KI-32) | The end goes first | Before a backend with a mouse |

What S5 needs is in its [design](phase-1b3-s5-design.md).

## 13. What interrupted checks cost a backend

CR-36. Analysis only: nothing in the product changed. Virtual time and the mock, 432 workloads of 60 s each: 60 to 1,000 Hz, checks of 2 to 1,499 ms, three modes, continuous and intermittent input, with and without a held gesture. **It says nothing about a real backend.**

**As it is (A).** If a check is shorter than the gap between two commands, there is one per second. If it is longer, and input does not stop, it begins again in every gap from when it is due until its patience ends: 3,600 calls in 60 s at 120 Hz, up to 120 of them in one second. That is one new check for each command at most, and never two at a time. More than 120 Hz changes nothing, because the queue sends no faster. During a drag that moves without end there are 7,083 calls in 60 s, and none ends. The metrics are asked only after the health part has answered.

| Strategy | Calls in 432 workloads | Checks that ended | Price |
|---|---|---|---|
| A. In every gap, as it is | 1,097,657 | 14,192 | Many calls that are dropped |
| B5. Only after 5 ms without a command | 783,663 | 12,797 | Hardly better |
| B20, B50. After 20 or 50 ms | 17,838 and 17,829 | 12,533 | A held gesture that moves never gets a check, also from a quick backend: none ended in 108 of 108 workloads (A: 93) |
| C. Only when it is overdue, during a gesture once per second | 25,375 | 12,402 | Fewer checks for a user who pauses, and later ones |

The time until a loss is found is the same in all of them: 5.5 s without input, 8.3 to 8.5 s with it. The longest time without an answer is about 4.0 s, if nothing is held.

**What dropping can do to a backend.** The mock was changed for this in three ways:

| The dropped work | A and B5 | B20, B50 and C |
|---|---|---|
| Goes on, one after the other | **A healthy phone is given up after 8.3 to 8.5 s** if a check needs 100 ms and input is continuous or has short pauses | Not given up |
| Costs 30 ms to start again | No loss, up to 3,600 starts in 60 s | One per second |
| Breaks the connection | Lost after 1 s | C after 2 s, B20 only with pauses |

**Conclusion.** The behavior follows ADR-0016 and is bounded in the application. Whether it harms anything depends on facts about a backend that nobody has measured. So it stays, and KI-30 says what to measure: the time of a check, whether it can really be cancelled, and what is left of one that was dropped. If work goes on after a drop, C is the better choice, and it needs an ADR.
