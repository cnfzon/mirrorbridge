# Phase 1B-3 plan

The maintainer authorized **step S1** (Master Task 007.1), **step S2** (Master Task 007.2) and **step S3** (Master Task 007.3) on 2026-12-27, as the first three of six pull requests. It authorized **step S4** (Master Task 007.4) on 2026-12-28. It authorized **step S5** (Master Task 007.5) on 2026-12-29. It authorized **step S6** (Master Task 007.6) on 2026-12-30. Status of 2027-01-01: all six steps are merged, and the [integration review](phase-1b3-integration-review.md) has findings that wait for the maintainer. The [accepted ADRs](adr/README.md) stay authoritative. The names of types are proposals.

P1B-3 gives the reducer of P1B-2 its surroundings: something that runs the effects, sends probes and health checks, queues commands and starts reconnects. It still uses the mock and virtual time. It contains no real backend, receiver, window or file.

## Scope

44 of the 122 [regression contracts](testing-matrix.md) belong to P1B-3, counted from the matrix:

| Group | Contracts | Count |
|---|---|---|
| RT-02 | 01 to 04, 06 to 08, 10, 11, 14, 16 to 23 | 18 |
| RT-03 | 04, 05, 09, 10 | 4 |
| RT-04 | 01, 03 to 08, 17 to 23, 26 | 15 |
| RT-05 | 31 | 1 |
| RT-06 | 03, 06, 07, 13 to 15 | 6 |
| **Total** | | **44** |

RT-04-03, -07, -17, -18, -22 and -26 already have their backend's part. RT-04-30, RT-05-13, -14 and RT-X belong to P1B-4.

Counted apart: P1B2-D3-13, D4-04, D4-06, P08-03 and P08-04, and the rest of [P08-02](#exit-criteria). The tests of ADR-0011 exist and are counted apart too. Those of ADR-0012 and ADR-0013 are added if these records are accepted.

## Architecture

```mermaid
flowchart LR
    UI[Window, user] --> Q[Command queue]
    UI --> A
    R[Receiver] --> A
    Q --> A[Actor]
    A <-->|events, effects| Red[reduce, admit]
    A --> X[Effect executor]
    X --> B[ControlBackend]
    B -->|event channel| A
    T[Clock, one timer] --> A
```

### 1. Actor

- One task owns the state with its queue, the schedulers and the control backend. Nothing else calls the backend, so at most one call with side effects runs (ADR-0004, point 3).
- Each time it wakes up, it takes everything that is ready, applies it in the order of ADR-0004, point 3, and then calls `reduce`. The order in which the operating system wakes it has no effect.
- The future of a running backend call is polled next to the event receiver, the inbox and the timer. It is never only awaited.
- It is a plain `Future` with an injected clock and timer. The crate needs no async runtime, and a test can poll it step by step. The desktop shell chooses the runtime.
- The inbox is bounded. State changes of the window keep the latest value, as the backend's event channel does. `UserStop` has a slot of its own.

### 2. Effect executor

- A match over `Effect`. It runs the effects in the order in which the reducer returns them.
- Every result returns as an event with the identity of its effect. The executor decides nothing.
- `Connect`, `Release`, `ReadState`, `ReadGeometry` and `Disconnect` need the backend and are served one after the other. `DropCommand` drops the future and records `Unknown`, unless the backend proves `NotSent` (KI-14).
- Each call has a time limit: 1,500 ms for a health check, 1,000 ms for a release, 800 ms for a disconnect.

### 3. Heartbeat

- One check every 1,000 ms, with a limit of 1,500 ms. Three failures in a row end the connection.
- It pauses while `execute` runs (ADR-0004, point 1). It never overlaps with another call.
- It refreshes the metrics where the mode needs them (RT-05-31) and reads the orientation of a backend without geometry events.
- The count of failures belongs to the state, so that a replay shows it.

### 4. Probes

- One probe every 500 ms, and one on request for a command (ADR-0002, D4). At most one waits.
- Done in S1, see its [design](phase-1b3-s1-design.md): the reducer decides that a probe is due, through a deadline and the effect `SendProbe`. IDs come from the process-wide counter.
- "Recent" evidence for D4 is an answered probe that was sent less than 250 ms ago, or a fresh frame. It is not the newest evidence of any kind, because that also contains periodic messages.
- The rules for old probes are tested in P1B-2 (CR-11). [ADR-0011](adr/0011-late-probe-answers.md) decides what a late answer changes.

### 5. Command queue

Sections 5, 6 and 9 are done in S2, see its [design](phase-1b3-s2-design.md). It wins where the two differ: the queue belongs to the state and not to the actor.

- 64 entries, in order. The sequence is given after coalescing.
- An `Up`, key-up or `CancelGesture` that does not fit cancels the gesture and requests cleanup (ADR-0003, G3). A full queue first drops moves that can be merged.
- When the gate closes, the queue is emptied, and each entry is recorded as `NotSent`.

### 6. Coalescing

- Absolute moves keep the last position. Relative moves and scrolls in the same direction are added with checked arithmetic. An overflow is split and never cut off.
- Nothing is merged across a down, up, cancel, session, epoch or gesture.
- The dispatch rate is at most 120 Hz and never above `max_event_rate_hz`.

### 7. Retry budget

- As in ADR-0006: five attempts for the stream, two cycles of five with a 30 s cooldown for control, and at most five starts in any 60 s.
- The state holds, for each subsystem, the attempt number, the cycle and the last five start times. That is a fixed size.
- Only `AttemptDue` counts, so a failed cleanup and a repeated failure signal use nothing. The random factor comes from the seed in `Start`.

### 8. Deadlines

- `next_deadline()` stays the only source of time. Heartbeat, probe, retry, grace time and command limits add their times to it.
- The actor has one timer for the minimum of all of them. Nothing has to be cancelled.

### 9. Dispatch policy

- `admit()` stays the last check. Before it come D1 (evaluate again if older than 100 ms) and D4 (recent evidence).
- A command that waits for a probe is a state of the reducer. Its deadline never moves. The commands behind it wait too. Cleanup and `Up` pass it.
- The dispatch is recorded in the state before the first I/O.

### 10. Recovery from `Unknown`

- The grace time is 0 or up to 500 ms by cause (ADR-0004, point 3).
- Path A has the usable connection for itself for 2,000 ms. After that the session is rebuilt, counted once, but only with `Verified`, which only the mock can declare. Without it, the connection stays and path A can still end the doubt ([ADR-0028](adr/0028-no-rebuild-without-isolation.md)).
- P1B-2 has no transition that ends a doubt. P1B-3 adds one place for it, after a release and a check that follow the proof ([record of S6](phase-1b3-s6-design.md)).

### 11. Path C

[ADR-0013](adr/0013-user-confirmed-recovery.md) has the conditions, the identity of a confirmation, the states and the tests. It was accepted on 2026-12-30.

The backend declares the longest possible duration of an operation. Until a real one has measured it ([KI-19](known-issues.md)), path C cannot be offered with it.

### 12. Dependency on KI-18

[ADR-0012](adr/0012-release-ownership.md) uses the confirmation of path C and stores one entry next to the doubt. It was accepted together with ADR-0013, and step S6 built both.

## Steps

One pull request for each step. Each leaves `main` in a safe state.

| Step | Content | Contracts | Count |
|---|---|---|---|
| S1 | Probe scheduler, stream model over time | RT-02-01 to -04, -06, -08, -10, -11, -22, -23 | 10 |
| S2 | Queue, coalescing, dispatch policy | RT-02-07, -14, -16 to -21; RT-03-04, -05 | 10 |
| S3 | Actor, executor, grace time, stop | RT-03-10; RT-04-03, -06, -07, -08, -22, -23 | 7 |
| S4 | Heartbeat | RT-04-01, -26; RT-05-31 | 3 |
| S5 | Retry budget and reconnect | RT-03-09; RT-06-03, -06, -07, -13, -14, -15 | 7 |
| S6 | Recovery from `Unknown`, paths A to C | RT-04-04, -05, -17 to -21 | 7 |
| **Total** | | | **44** |

S1 is merged: 9 contracts `PASS`, and RT-02-02, which stayed `PARTIAL` until S5 started reconnects. S2 is merged: 10 contracts `PASS`. S3 is merged: 6 contracts `PASS`, and RT-04-06, which stayed `PARTIAL` until S6 recovered. It was hardened after an external review (Master Task 007.3.1). The [record of S3](phase-1b3-s3-design.md) wins over [Architecture](#architecture) where the two differ. S4 is merged: 3 contracts `PASS`, see its [record](phase-1b3-s4-design.md). S5 is merged: its 7 contracts and RT-02-02 are `PASS`, see its [record](phase-1b3-s5-design.md) and its [contracts](phase-1b3-s5-contracts.md). S6 is merged: its 7 contracts and RT-04-06 are `PASS`, see its [record](phase-1b3-s6-design.md). Where section 7 above differs from the record, the record wins.

## Exit criteria

The table at the end says where each one stands.

1. All 44 contracts are `PASS`.
2. **P1B2-P08-02 is complete.** Done with [step S5](phase-1b3-s5-contracts.md#p1b2-p08-02). P1B-2 was accepted with `PARTIAL`, because it has no heartbeat. The test has to use a real heartbeat loss, together with a cleanup failure and `Disconnected`, in all six orders, and show:
   - exactly one reconnect task, and no second reconnect
   - one use of the retry budget
   - no repeated command
   - `ReleasePending` stays until a cleanup of the new connection succeeds
   - the stream is not touched
3. P1B2-D3-13, D4-04, D4-06, P08-03 and P08-04 are `PASS`.
4. The property tests of P1B-2 also run with the actor, with 100,000 cases for each property. S3 covers the ones that need no later step, see the [mapping](testing.md#properties-of-p1b-2-with-the-actor).
5. Every queue, loop and time limit has a test of its bound.
6. The mutation tests cover the queue, the schedulers and every path that ends a doubt.
7. Nothing of the actor uses a real clock or an unseeded random value.

| # | State on 2027-01-01 | Evidence |
|---|---|---|
| 1 | Met: 44 of 44 | [Matrix](testing-matrix.md) |
| 2 | Met with S5 | `three_failures.rs`, `actor_three_failures.rs` |
| 3 | Met: 5 of 5 | [Mapping](phase-1b2-test-mapping.md) |
| 4 | Met. The rules about the end of a doubt came with S6. | [Mapping of the properties](testing.md#properties-of-p1b-2-with-the-actor) |
| 5 | Met | [Bounds of S6](phase-1b3-s6-design.md#5-bounds), and those of S2 to S5 |
| 6 | Met. The audit found 11 more surviving changes, and all are caught now. | [Mutation tests](testing.md#mutation-tests-of-the-orchestrator), [audit](testing-matrix-audit.md#changes-that-the-tests-let-through) |
| 7 | Met | `scripts/check-production-isolation.sh`, the replays |

The criteria are met, and the [integration review](phase-1b3-integration-review.md#exit-verdict) still advises to correct or decide five findings (CR-56, CR-57, CR-58, CR-61, CR-67) before P1B-4 builds on this code. That happened in Master Task 007.6.3, see the [corrections](phase-1b3-corrections.md), but not for CR-67: its correction was unsafe and was withdrawn in Master Task 007.6.3.1 ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). Whether P1B-3 is finished is for the maintainer to say.

## Needed from the maintainer

The eight decisions about the heartbeat were made on 2026-12-28 (Master Task 007.4) and are in ADR-0016 to ADR-0018. [ADR-0015](adr/0015-grace-time-of-unlisted-causes.md), [ADR-0014](adr/0014-first-reconnect-after-a-close.md) and [ADR-0024](adr/0024-retries-while-the-phone-is-locked.md) to [ADR-0027](adr/0027-stream-attempt-without-a-picture.md) are accepted. Already ruled on 2026-12-27: KI-14 ([eight rules](spec-amendments.md#ruling-on-ki-14-for-step-s3)), KI-23 (50 ms and D4 stay, measured in M4), and several ready events in one transition (`reduce_batch()`). In Master Task 007.3.1 the maintainer also ruled on the grace time, the limits of the calls, `InputLost` and four deferrals, see the [record of S3](phase-1b3-s3-design.md#1-decisions-of-the-maintainer).

| Decision | Before | Without it |
|---|---|---|
| [Open points of S4](phase-1b3-s4-design.md#12-open-points-for-the-maintainer) | With the review of S4, or before P4 | The safe side of each |
