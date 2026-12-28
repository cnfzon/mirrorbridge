# Phase 1B-3, step S4: heartbeat and recovery of the metrics

Status of 2026-12-28: implemented on the branch `feat/control-heartbeat`, authorized by Master Task 007.4. The rules are in [ADR-0016](adr/0016-heartbeat-schedule.md), [ADR-0017](adr/0017-metrics-after-lost-events.md) and [ADR-0018](adr/0018-evidence-of-an-unlock.md). This page says how the code does it, what proves it, and what is open. It replaces the readiness review that stood here.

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
| Never answers, and the user moves the mouse without a pause | 8,500 ms and some milliseconds, because each of the three checks first waits for its patience: 1,000 + 3 × 2,500. The calculation is in [section 5](#5-starvation). |
| Reports `Disconnected` or closes its channel | At once |

## 4. What each outcome means

| Outcome | When | Failures in a row | What follows |
|---|---|---|---|
| Good | The health part is good, from this check, and not older than its start or later than now | 0 | Next check after the interval |
| Failed | `Transient`, `Timeout`, `Cancelled`, `Internal`, an older capability revision, or a report from another time | +1 | The same. The third one ends the connection after one release. |
| Certain bad news | Not connected, not authorized, `TransportLost`, `StaleSession`, `PermissionDenied`, `HardwareUnsupported`, `ProtocolMismatch` | — | Input closes in the same transition, whoever waits for the check |
| Locked | The report or the error `DeviceLocked` | Not changed by an error | Input closes. The connection stays, and the next check asks again. |
| Interrupted | A command, a release or a stop needed the backend | Unchanged | It begins again, with the old due time |
| Replaced | News made its good answer useless | +1 only if it fails | A new check. Its bad news counts. |
| Failed as a proof | Any failure after a connection, lost events or new abilities, except "locked" | — | The connection ends with the first one |
| "Locked" as the error of a proof | | Unchanged | The connection stays, and the next heartbeat has to prove it instead |
| Wrong for a check | `InvalidArgument`, `InvalidSequence`, `StaleGeometry` | +1 | Reported as a defect of the backend |
| New abilities | `CapabilityChanged`, `UnsupportedOperation` | — | Input closes, and a new check follows |
| Metrics missing | An error, `None`, a senseless value or a timeout of the second part | Unchanged | [Section 6](#6-metrics) |

A backend that answers with an old report in every check fails three times, and then the connection ends.

## 5. Starvation

### Why Option B needs one more condition

Option B says that an overdue check holds back "ordinary new commands and movements". Taken literally, it cancels drags:

1. A finger is down, and movements arrive every 8 ms.
2. The patience ends, and a check of 60 ms begins.
3. The movements wait. After 50 ms the first one expires. A gesture that has lost a movement ends as a whole (S2), so the drag is cancelled.

Condition 2 forbids to extend the 50 ms, and condition 3 forbids to cancel the gesture. So **movements of a gesture that is held go on**, and the check waits for its end. Without another rule, two short gestures that overlap would then hold it back for ever (CR-25). So no second gesture begins in that time.

### The bound

`due` moves only when a check ends (`Heartbeat::finished`). From there:

1. Until `due + 1,000 ms` commands may interrupt every check.
2. After that, `check_is_first` refuses to dispatch anything new while nothing is held. What runs already ends within its own limit.
3. Only the end of a key can still interrupt. Each one makes the number of held keys smaller, and none can grow it.
4. A release can interrupt. `begin_cleanup` then sets control to not ready if the check is overdue, so input cannot open and close again before the check. One more release can have begun before.
5. Nothing else goes before a check in the executor. So it runs to its end, at most 1,500 ms.

The table with all parts is in [ADR-0016](adr/0016-heartbeat-schedule.md#how-long-a-check-can-wait). The claim "at most one pause every 2,000 ms" is **not** true for a slow backend: with checks of 1,499 ms, a pause of 1,500 ms comes every 2,500 ms.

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

The metrics call can also say something about the connection or the phone. `TransportLost`, `AuthExpired`, `StaleSession` and `DeviceLocked` count as that, from a check and from a read of the barrier.

## 7. The three contracts

| Contract | State | Tests in `crates/orchestrator/tests/` | What they show |
|---|---|---|---|
| RT-04-01 | PASS | `actor_heartbeat.rs`: `rt_04_01_…` | A gesture of 5 s, after none, one and two failures, with a check that runs when it starts, in a chain, up to its limit, and with a sleep. No check runs next to it, no failure is counted, one check follows. |
| RT-04-26 | PASS | `actor_lost_events.rs`: `rt_04_26_…`, and the backend's part in `crates/control/tests/events.rs` | Idle, during a command and during a check. Input closes, the command ends, one release, one proof. A failed proof ends the connection, failed metrics do not. |
| RT-05-31 | PASS | `actor_metrics.rs`: `rt_05_31_…` | Five kinds of failure in three modes, from a snapshot in use and from a barrier. Equal and different metrics return. |

**P1B2-P08-02 stays `PARTIAL`.** `heartbeat.rs`: `p1b2_p08_02_…` loses a real heartbeat together with a failed release and a disconnect, in all six orders, in one batch and one by one, in three modes. There is exactly one request to connect again, `ReleasePending` stays, and the stream goes on. S5 adds the attempt itself.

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

**When the reviews stop.** Every fix of a P0 or P1 was read again by a context that did not write it. The last two rounds found neither. More rounds were not started. What remains: all four reviewers are the same kind of AI model and can share a blind spot, the third round found a P2 in the fixes of the second one, and CR-32 itself was only tested and not reviewed again.

## 10. Bounds

One turn has at most one deadline more than in S3. It never repeats within a transition, because it moves behind the time of the transition or a check takes its place.

| Kind | S3 | S4 | Why |
|---|---|---|---|
| Events in one batch | 85 | 85 | The health part and the end of a check use the two places for answers that S3 counts |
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

Both columns come from the same program on the same day. A whole check allocates 18 times in its three polls and needs at most 832 bytes at once. The CPU times are in the [performance baseline](performance-baseline.md#the-actor-before-and-after-step-s4).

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

## 12. Open points for the maintainer

| # | Question | As it is | Needed |
|---|---|---|---|
| 1 | Do `PermissionDenied`, `HardwareUnsupported` and `ProtocolMismatch` of the **metrics** call end the connection? D3 lists the kinds and does not say which call. | No, only the metrics are missing (ADR-0017) | With this review |
| 2 | A gesture that the user never ends holds the check back without a limit | It follows from conditions 2 and 3 of D2. Its commands still show a lost link. | Confirm with this review |
| 3 | May a check that new abilities asked for end a reported lock before the unlock is reported? | Yes, as since S3: it is explicit and newer (ADR-0018) | Confirm with this review |
| 4 | KI-27, KI-28 and [KI-29](known-issues.md): what a backend has to say about a lock | Closed in every unclear case | Before P4 |
| 5 | Input stays open during the first two failures. A command into a dead link ends as `Unknown`. | As the specification says | M4 |
| 6 | A real backend must survive that a check is dropped. If that closes its connection, every tap during a check costs a new one. | `[VERIFY_ON_DEVICE]` | P4B |

What S5 needs is in its [design](phase-1b3-s5-design.md).
