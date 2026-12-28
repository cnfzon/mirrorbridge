# Phase 1B-3, step S4: readiness of the heartbeat

**Design only. Step S4 is not authorized, and nothing on this page is implemented.** The maintainer asked for this review in Master Task 007.3.1. It checks the plan of the heartbeat against ADR-0002, -0003, -0004, -0005, -0006, -0009, -0010 and -0011 and against the actor of [step S3](phase-1b3-s3-design.md). Names of types are proposals. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`. Sums of times are calculated and not measured.

**Result.** The actor can carry a heartbeat without a change of its structure and without a change of the frozen `ControlBackend` trait. S4 should not start before the [eight decisions](#6-decisions-needed) are made. Three of them come from accepted records that contradict each other or leave a gap.

## 1. What exists today

| Part | State after S3 | Missing for S4 |
|---|---|---|
| `Effect::ReadState` | Requested after a connection, a change of the capabilities, lost events, an unlock, and some [errors of a command](phase-1b3-s3-design.md#errors-of-a-command) | A schedule |
| `Purpose::ReadState` | `health_check()` and `device_metrics()` in one call, 1,500 ms together | Two results instead of one ([M1, M2](#5-metrics-that-fail)) |
| Order of the calls | A read makes room for a release, a disconnect, a connection and a command, and begins again afterwards | A limit for how often that may happen ([section 4](#4-starvation)) |
| Failure of a read | One failure ends the connection | Three in a row for a periodic check. One stays enough for a check that proves something. |
| `next_deadline()` | One timer for everything | One more time |
| `HealthReport::observed_us` | Nobody looks at it | The proof that the answer is new |

## 2. The topics

### 2.1 State and schedule

| # | Topic | Proposal | Source |
|---|---|---|---|
| 1 | Ownership of the state | In `Control`, next to `Validation`: when the next check is due, the number of failures in a row (0 to 3), and since when a check waits. Fixed size. The reducer decides, and the actor only performs `ReadState`. So a replay shows every failure. The state ends with its connection. | ADR-0006, "One task"; S3, section 2 |
| 2 | Schedule | One deadline in `next_deadline()`. A check is requested if its time has come and no command runs, no cleanup is pending and no other read of the state runs. A read that S3 already makes counts as a check and moves the schedule. | Plan, section 8 |
| 3 | Interval of 1,000 ms | From the start of one check to the start of the next, but never before the previous one has ended. **Nothing is caught up:** after a pause of ten minutes, one check is due and not 600. | Specification 3.6 |
| 4 | Limit of 1,500 ms | For the whole read, health and metrics together (ruling G1). The limit is longer than the interval, so rule 3 decides about overlaps. The limit starts again when the read starts again. | Specification 3.6; ruling G1 |
| 5 | Three failures in a row | Only [failed and timed out](#4-starvation) checks count. The third one ends the connection in the same transition. A successful one sets the count to 0. | Specification 3.6 |
| 6 | Pause while `execute` runs | No request while a command runs. The count stays: a pause is no failure and no success. A check that became due in the meantime is requested in the turn that hears the end of the command. | ADR-0004, point 1; RT-04-01 |

**How long a loss can stay unnoticed**, if the backend reports nothing and the link fails directly after a good check that began at 0:

| Backend | Checks | Control is lost at |
|---|---|---|
| Returns an error at once | 1,000, 2,000, 3,000 ms | 3,000 ms |
| Never answers | 1,000 to 2,500, to 4,000, to 5,500 ms | 5,500 ms |
| Reports `Disconnected` or closes its channel | — | At once, as today |

Every timer that is late adds its lateness. Input stays open during the first two failures, because control is still `Ready`. That is what the specification says, and [decision 3](#6-decisions-needed) asks for a confirmation.

### 2.2 Interruptions

| # | Topic | Proposal | Source |
|---|---|---|---|
| 7 | Interrupted by the user | The command ends the read, starts at once, and the read begins again afterwards. It counts neither as a failure nor as a success. The path exists since S3 and could not be reached. | S3, section 10 |
| 8 | Interrupted by a cleanup | The same. `release_all` never waits for a check. If the cleanup fails, the connection ends and the check with it. **Exception:** while a command is in doubt, the connection stays (ADR-0004, point 5), and `ReleasePending` stays with it. Checks have to go on then, although today none is requested while a release is missing. No new check is requested while a call of `release_all` waits or runs. | ADR-0003; ADR-0004, point 4 |
| 9 | Fresh results | An answer counts only if its request ID is the current one, its connection is the current one, and `observed_us` lies between the start of the request and now. A lock, an unlock, lost events or a change of the capabilities make a running check void, and a new one replaces it. One thing of a void check still counts since S3: that the phone is locked. If an unlock was seen since the check began, a new check follows. | ADR-0005, check 2; S3, I-1 |
| 19 | `UserStop` during a check | The read is dropped in the same turn. Dropping needs no time, so the budget of 1,000 + 800 ms within 2,000 ms does not change. No check is requested during a stop. | ADR-0004, point 4 |

A real backend has to survive a dropped check. If dropping a request closes its connection, every tap during a check costs a new one. `[VERIFY_ON_DEVICE]` in P4B.

### 2.3 What a check brings

| # | Topic | Proposal | Source |
|---|---|---|---|
| 10 | Refresh of the metrics | Every check reads them in the modes `Absolute` and `Both`. In the mode `Relative` they have no effect, and a failure is ignored. | ADR-0005, points 7 and 8 |
| 11 | Revision of the capabilities | A newer revision counts like the event `CapabilitiesChanged`: input closes, cleanup, a check that proves the new state. An older one than the known one makes the check a failed one. Today it ends the connection. | ADR-0004, point 3 |
| 12 | Orientation and rotation | A backend without `GeometryChanged` shows a turn only here. `StateReading` has no orientation yet, and S4 adds it in the same way as `GeometryReading` has it. **A turn from one landscape direction to the other can stay unnoticed for 1,000 ms and one read.** ADR-0005 accepts this as `[ASSUMPTION]`. | ADR-0005, point 4; RT-05-05, RT-05-27 |
| 13 | Modes | `Relative`: health only. `Absolute`: without metrics not `Ready`, and `GeometryPending` stays. `Both`: relative commands need no metrics. | ADR-0005, point 8 |
| 14 | `GeometryPending` | Checks go on while it is set, because only they can bring the metrics back. A barrier and a check use the same backend one after another. A slow check can delay a barrier by up to 1,500 ms. | ADR-0005, point 7 |

### 2.4 Other parts

| # | Topic | Proposal | Source |
|---|---|---|---|
| 15 | Lost events of the backend | Not a heartbeat. Input closes, the command ends, one release, and then **one** check that has to succeed. A periodic check that runs is void. | ADR-0004, point 7; RT-04-26 |
| 16 | Errors of a command (KI-24) | They have their own rules since S3 and never count as failed checks. `TransportLost` ends the connection after one release, up to 1,000 ms later. No check is requested in that time. `Timeout` and `Transient` of a command say nothing about the link. What S4 adds: a backend without events that reported `DeviceLocked` is asked again, until it says "unlocked" in a check that began after the lock. | [S3](phase-1b3-s3-design.md#errors-of-a-command) |
| 17 | Starvation | [Section 4](#4-starvation) | |
| 18 | Bounds | One more deadline, which moves behind the time of the transition and so cannot repeat within it. At most one check is requested or running. The answer uses the place that S3 counts already, so a batch still has at most 85 events. The bound of `ReadState` in a batch (4) and the sum of 37 effects have to be derived again. | [S3, section 15](phase-1b3-s3-design.md#15-resource-bounds) |
| 21 | A lost link that only the check has noticed | Specification 3.5, case A, asks for a release before the connection is rebuilt. S3 does that for an error of a command. A failed check should do the same: one release with its limit, then the end. | [S3](phase-1b3-s3-design.md#errors-of-a-command) |
| 22 | `RetryControl` | Asks for one check at once if the phone is locked, as in S3. In `Ready` without a lock it is refused, also with `GeometryPending`, because the schedule already asks. | S3 |
| 20 | Boundary to S5 | The third failure puts control into `Recovering` and asks for **one** attempt through `needed_attempt()`. S4 never connects, waits or counts attempts. After the loss there are no checks until the next `Connected`. **For S5:** a release that says "locked" on a dead link, or after a fresh unlock, asks for an attempt at once and not for an unlock. If every connection ends that way, only the budget of S5 stops the attempts. | ADR-0006 |

**In doubt.** Checks go on. ADR-0004, point 5, says that a healthy heartbeat never ends a doubt, and RT-04-05 tests it in S6. Three failures end the connection and keep the doubt.

## 3. The three contracts

### RT-04-01: a gesture of 5 s with heartbeats every second

| | |
|---|---|
| **Source** | ADR-0004, point 1, and the table of regression tests: "Control is not lost" |
| **Initial state** | Mock with events, mode `Both`, control `Ready`, input open, no failure counted, last check at 0 |
| **Sequence of the clock** | 200 ms: a long press of 5,000 ms is dispatched, limit 6,500 ms. 1,000, 2,000, 3,000, 4,000, 5,000 ms: a check would be due. 5,200 ms: the gesture ends. |
| **Backend** | `execute` returns `BackendAcknowledged` at 5,200 ms. `health_check` would fail while it runs. |
| **Expected effects** | One `Dispatch`. No `ReadState` before 5,200 ms. Exactly one in the turn that hears the end. |
| **Expected state** | `Ready` and open the whole time, no failure counted, no attempt needed |
| **Delivery** | `BackendAcknowledged` stays. If the command reaches its limit, it is `Unknown`, the release follows, and the doubt stays whatever later checks say. |
| **Cleanup** | None in the good case. A lock during the gesture ends it at once, and a check that is due waits for the release. |
| **Tests** | The case above. The same with one and with two failures before the gesture. A gesture that starts while a check runs. A chain of gestures without a gap. A gesture that reaches its limit. A sleep of the process during the gesture. |
| **Open** | Does an acknowledged command reset the failures? See [decision 7](#6-decisions-needed). |

### RT-04-26: a gap in the sequence, while idle and while busy

| | |
|---|---|
| **Source** | ADR-0004, point 7, and the table: "Gate closes, state is read again, after `execute` if busy" |
| **Initial state** | As above. Idle: no command runs, a periodic check may run. Busy: a gesture of 5 s runs. |
| **Sequence of the clock** | The gap is seen at T. Busy: the command is given up at T, because nobody knows what is missing (ruling F). Then the release, then the check, each when the call before has ended. |
| **Backend** | The snapshot counts one lost event. The next check answers after 20 ms. |
| **Expected effects** | Busy: `DropCommand`, `Release`, `ReadState`, `ReadGeometry`, in this order and never two calls at once. Idle: the same without the first one. |
| **Expected state** | Input is closed from T until the release, the check and the barrier have ended. One success is enough. One failure of the health check ends the connection, without counting to three. |
| **Delivery** | The command is `Unknown` unless it has ended by T. It is never sent again. |
| **Cleanup** | One request. A periodic check that ran is void, and its answer is ignored. |
| **Tests** | Idle, busy, and with a check that runs. The answer of the void check arrives in the same batch as the gap. The check fails, times out, says "locked". A second gap during the check. |
| **Open** | The record says that control is lost if the reading fails. Does that include the metrics? See M4 and [decision 5](#6-decisions-needed). |

### RT-05-31: the refresh of the metrics fails

| | |
|---|---|
| **Source** | ADR-0005, point 7: "`GeometryPending` stays; relative commands only. Old metrics unused, no reconnect." |
| **Initial state** | Two cases: a barrier waits for metrics, and a valid snapshot is in use. Modes `Absolute` and `Both`. |
| **Sequence of the clock** | The check at 1,000 ms has a good health part, and its metrics fail. The same at 2,000 and at 3,000 ms. At 4,000 ms the metrics are back. |
| **Backend** | `health_check` succeeds. `device_metrics` returns an error, never answers, or returns `None`. |
| **Expected effects** | No `Connect` and no `Disconnect`. One `ReadState` for each interval. A valid snapshot ends, with at most one cleanup. |
| **Expected state** | `Absolute`: `GeometryPending`, closed. `Both`: closed during the barrier, then open for relative commands, and `StaleGeometry` for a position. No failure of the heartbeat is counted. No attempt is needed. |
| **Delivery** | A command with a position is refused before any I/O. A running one keeps its real result, within the grace time of a geometry change. |
| **Cleanup** | One when a valid snapshot ends while input is open. None for a further failure. |
| **Tests** | Each kind of failure, both modes, both cases. The health check fails too. The metrics hang until the limit. The metrics come back, equal and different. They fail every second time for a minute. |
| **Open** | M1 to M5 below |

## 4. Starvation

Not every check that brings no answer is a failure:

| Outcome | When | Count of failures | What follows |
|---|---|---|---|
| Successful | Health and authorization are good, and the answer is fresh | Set to 0 | Next one after the interval |
| Failed | The backend returned an error that says nothing certain: `Transient`, `Timeout`, `Cancelled`, `Internal`, or a revision that is too old | +1 | Next one after the interval |
| Timed out | 1,500 ms without an answer | +1 | Next one at once, because the interval is over |
| Preempted | A command, a release, a disconnect or a connection needed the backend | Unchanged | It begins again after that call |
| Cancelled | The connection, the target or the session ended | Ends with the connection | None |
| Stale | The answer belongs to an old request or connection, or was observed before the request | Unchanged, counted as `REC-002` | The current request goes on |
| Missed | It was due while a command or a cleanup ran, or while the process slept | Unchanged, for diagnostics only | One check, as soon as possible |

Some answers are certain and wait for no third time: `connected = false`, `TransportLost`, `AuthExpired`, `PermissionDenied` and an unsupported device end the use of the connection at once. "Locked" is a good check with bad news.

**Who can keep a check from ending?**

| Source | Bounded today? | Why |
|---|---|---|
| Release | Yes | 1,000 ms for each call, and a failure ends the connection |
| Barrier of the geometry | Yes | A check comes before a reading of the geometry, and neither interrupts the other |
| One long command | Yes | Its limit |
| **Commands one after another** | **No** | At 120 Hz a command comes every 8.3 ms. A check that needs longer than the gap between two commands is interrupted every time. A user who moves the mouse can hold it back as long as they want. |

Without a check, a lock, a turn or new capabilities of a backend without events stay unseen, and the count never reaches three. The commands themselves show a lost link, but nothing else.

| Option | Longest wait for a check | Cost for the user |
|---|---|---|
| A. Commands always win, as the executor does today | Unlimited | None |
| **B. A check that has waited for 1,000 ms may finish (recommended)** | 1,000 ms, plus the rest of the running command, plus what is needed to let go of what is pressed | At most one pause every 2,000 ms, as long as one check: some milliseconds with a fast backend, 1,500 ms with one that hangs |
| C. An acknowledged command counts as a check | Unlimited for locks, metrics and capabilities | None |

Rules of option B:

- The reducer does not dispatch new effects and movements while such a check runs. That is a state of the reducer, as the wait for a probe is one (D4).
- **No deadline is extended.** A tap that waits longer than its time is `NotSent`.
- `Up`, key-up, `CancelGesture`, a release, a disconnect and a stop never wait. They may still interrupt the check. That is bounded, because nothing new can be pressed in the meantime.
- The pause stays below the limits of ADR-0002, because it only delays commands and never opens anything.

No accepted record decides this, so it needs [decision 2](#6-decisions-needed).

## 5. Metrics that fail

The gate and the policy of the geometry **can** express RT-05-31 without a new closing cause. A barrier without metrics completes with the validity `Ambiguous`. `Absolute` then stays `GeometryPending`, and `Both` opens for relative commands and refuses a position with `StaleGeometry` (RT-05-12, tested in the reducer). These points do not fit yet:

| # | Conflict | Evidence | Proposal |
|---|---|---|---|
| M1 | The executor reports the health check and the metrics as one result. **A failure of the metrics alone ends the connection.** ADR-0005 forbids a reconnect for that reason, and wants relative commands to go on. | KI-25, `actor_errors.rs`: `ki_25_…` | `StateReading` gets a result of its own for the metrics. The trait does not change. |
| M2 | Both parts share 1,500 ms (ruling G1). If the metrics hang, the whole read is over, and nobody knows that the health part was good. | `actor_lateness.rs`: `a_state_read_has_1500_ms_…` | The executor keeps the finished first part. At the limit it reports "health good, metrics timed out". |
| M3 | If the same metrics come back, nothing starts the barrier again. Input at a position stays closed until another change. | KI-26, `geometry.rs`: `ki_26_…` | A check with metrics starts the barrier if the snapshot in use has none |
| M4 | After lost events, ADR-0004, point 7, says: health, capabilities **and metrics** are read again, and "if that fails, control is lost". ADR-0005, points 7 and 8, says the opposite about metrics. | The two texts | ADR-0005 decides about the metrics, because it is the special rule. The health part keeps the strict rule. |
| M5 | "`GeometryPending` stays" describes a barrier that waits. If a refresh fails while a **valid** snapshot is in use, "the old metrics are never used again" ends it. On `Both` that also closes relative commands for the length of a barrier. A backend whose metrics fail now and then would close input again and again. | ADR-0005, points 7 and 8 | The strict reading: one failure ends the snapshot. The barrier starts again only after a good check, so at most once each interval. |

M1 and M3 fail on the safe side: input stays closed. They are recorded as KI-25 and KI-26 and were not changed in S3, because the two records disagree and S4 owns the contract.

## 6. Decisions needed

| # | Question | Recommendation | Without it |
|---|---|---|---|
| 1 | Is the interval counted from start to start, without overlap and without catching up? | Yes | A loss is found up to 2,000 ms later |
| 2 | May a check that has waited for 1,000 ms hold back new commands until it ends? | Option B | A user who moves the mouse switches the heartbeat off |
| 3 | Does input stay open during the first and second failure? | Yes, as the specification says. A command that is sent into a dead link ends as `Unknown`. Closing at the first failure is safer and needs an ADR, because it changes when control stops to be `Ready`. | S4 follows the specification |
| 4 | Does one failed refresh end a valid snapshot (M5)? | Yes, the strict reading | RT-05-31 cannot be tested for a snapshot in use |
| 5 | After lost events, does a failure of the metrics alone end control (M4)? | No, ADR-0005 decides | The two records contradict each other |
| 6 | A backend without events reported a lock through a command, and its health check cannot tell whether the phone is locked. What ends the lock? | Nothing in this session, as today. The next session starts with a new connection. Such a backend should not be offered for control: ADR-0003 needs one of the two ways to see an unlock. | Input stays closed, as today |
| 7 | Does an acknowledged command reset the failures? | No. It proves the link and nothing about the lock, the capabilities or the metrics. | — |
| 8 | Does a new revision that a check finds count like the event? | Yes | A gesture could go on with abilities that have changed |

Decisions 2, 5 and 6 need a wording in an ADR. The others can be recorded in the design of S4.

## 7. Tests that S4 has to have

- The three contracts with every test of [section 3](#3-the-three-contracts), and the part of P1B2-P08-02 that needs a real loss of the heartbeat, in all six orders.
- **`a_check_that_a_command_interrupted_begins_again`, required.** In S3, the mutant "A read that was interrupted for a command is forgotten" could not be told apart from the original, because no read runs while input is open. In S4 it can. The test has to kill this mutant: a check runs, a tap interrupts it, the tap ends, and the check is called again within the same schedule. Until then, the mutant counts as neither killed nor passed.
- Every row of the table of outcomes, and every pair of a due check with each other event of the actor in one batch.
- A property with 100,000 cases: at most one check at a time, never next to another call, no request during a command, a stop or a cleanup, and the count of failures follows from the journal alone.
- Continuous movements at 120 Hz for ten minutes, with checks of 1, 20, 200 and 1,499 ms and one that hangs: the wait is within the bound of option B.
- Lateness of 1 to 100 ms, and a sleep of ten minutes: one check, no loss of control.
- The bounds of [topic 18](#24-other-parts), derived again and searched again.
- All tests of S1 to S3 without a change of their assertions.

## 8. Order of the work, after the decisions

1. Separate results of the two parts of a read (M1, M2).
2. The state and the schedule in the reducer, tested without the actor.
3. RT-04-01 and the pause, then the interruptions with the actor.
4. RT-05-31 with M3 and M5.
5. RT-04-26 with a check that runs.
6. Option B, with the property about the longest wait.
7. Bounds, mutation tests and an independent review.
