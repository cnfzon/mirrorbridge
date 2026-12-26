# ADR-0006: One complete session derivation

- Status: Accepted
- Accepted: 2026-12-26, by the maintainer, with the coverage and retry rules below
- Date: 2026-12-26
- Resolves: SR-02, SR-03, SR-04, SR-15
- Classification: Software defect in the contract

## Original requirement

The session state is derived from the stream and control state machines (frozen, 3.1). Section 3.2 gives a derivation table and a priority order. Section 3.4 gives transitions T01 to T23.

## Evidence of the conflict

- **Deadlock.** The stream fails while control is `Ready`. T12 and T13 lead to `StreamHandshaking`. T04 leads to `ControlPairing`, where T06 waits for `ControlReady`. Control never left `Ready`, so the event never comes. The session stays in pairing until the timeout and then becomes `Degraded`.
- **Two sources of truth.** T14 and T15 set `Degraded` from any connected state, while 3.2 ranks `Reconnecting` higher.
- **Missing cases.** The 5 s first-frame timeout has no transition. Neither does stream loss in `ControlPairing`. The table in 3.2 has no row for `Live` with a locked device, `Live` with control `Pairing`, or `Stalled` with control not ready.
- **Exhaustion.** Section 3.6 starts a cooldown after the fifth failure. T18 ends automatic recovery.

## Decision

1. Events change only the stream state, the control state and the closing causes. The session state is always computed. The transition table then describes expected results instead of assignments.
2. The derivation is a total function. The first matching row wins:

| Order | Condition | Session |
|---|---|---|
| 1 | Session not started or stopped | `Disconnected` |
| 2 | Stream `Failed` | `Faulted` |
| 3 | Stream `Recovering` | `Reconnecting` |
| 4 | Stream `Offline` or `Discovering` | `Discovering` |
| 5 | Stream `Handshaking` | `StreamHandshaking` |
| 6 | Stream `Stalled` | `Degraded` |
| 7 | Stream `Live`, control `Disabled`, which means mirror-only by choice | `Active` |
| 8 | Stream `Live`, control `Ready`, no closing cause | `Active` |
| 9 | Stream `Live`, control `Pairing` for the first time in this session | `ControlPairing` |
| 10 | Anything else | `Degraded` |

3. A first-frame timeout ends the handshake and returns the stream to `Discovering`. An AirPlay receiver cannot call the iPhone back, so waiting for the user uses no retry.
4. The fifth stream failure leads to `Faulted`, and only the user can retry. The fifth control failure starts the 30 s cooldown, followed by one last cycle of attempts within the rolling limit. After that, control is `Failed` until the user retries.

The inputs are the stream state, the control state, the set of closing causes (ADR-0003), and two flags of the session: whether it was started, and whether control has been `Ready` before. Nothing else may store or assign a `SessionState`.

### Retry rules

All numbers are `[ASSUMPTION]`, as in the specification. Times come from the injected clock.

| | Stream | Control |
|---|---|---|
| Counted attempt | Each automatic start of a reconnect | Each automatic start of a reconnect |
| Not counted | Waiting for the iPhone in `Discovering`; a retry by the user | A retry by the user |
| Budget | 5 attempts | Two cycles of 5 attempts |
| Base delay before attempts 1 to 5 | 500, 1,000, 2,000, 4,000, 8,000 ms, each times a seeded factor from 0.8 to 1.2 | The same, starting again at 500 ms in the second cycle |
| Rolling window | At most 5 starts in any 60 s | At most 5 starts in any 60 s |
| After the fifth failure | `Failed`, session `Faulted`. No cooldown. | Cooldown of 30 s in `Recovering`, then the second cycle |
| After the second cycle | — | `Failed`. The picture stays, the session is `Degraded`. |
| Ends the exhausted state | The user retries (T19). This creates a new session. | The user retries. This creates a new control epoch. |
| Never retried | A fatal receiver error | `AuthExpired`, `HardwareUnsupported` |

- **Rolling window.** Before each start, the scheduler counts the starts in the last 60 s. If there are five, it waits until the oldest one is 60 s old. The cooldown and the window must both be satisfied; the later time wins. The second cycle is subject to the window too.
- **Reset.** After 30 s without interruption in `Live` or `Ready`, the attempt number and the cycle go back to the start. The window is not cleared; its entries only expire. A connection that lasts 29 s resets nothing.
- **Retry by the user.** It starts at once with a fresh budget and an empty window, because it is not automatic. It is refused while another attempt of the same subsystem runs.
- **One task.** Each subsystem has at most one reconnect task. A new failure while one is scheduled does not create another.
- **Separate budgets.** Stream failures use no control attempts, and the reverse.
- **Authorization.** `AuthExpired` and `HardwareUnsupported` cancel a scheduled control attempt. They do not change the stream.

### Required coverage

| # | Situation | Result | Tests |
|---|---|---|---|
| 1 | Stream recovers, control stayed healthy | `Reconnecting` → `StreamHandshaking` → `Active`. Control is not reconnected. | RT-06-02 |
| 2 | First-frame timeout | Stream returns to `Discovering`. No attempt is used. | RT-06-03 |
| 3 | Control is lost while the stream reconnects | Stays `Reconnecting`. Control recovers in the background. `Degraded` if the stream is back first. | RT-06-04 |
| 4 | Stream is lost while control is pairing | `Reconnecting`. Pairing may finish, but input stays closed. | RT-06-05 |
| 5 | Several closing causes at once | `Degraded` until the last one is gone | RT-06-01, RT-03-01 |
| 6 | Stream retries exhausted | `Faulted` | RT-06-06 |
| 7 | Control retries exhausted | `Degraded`, the picture stays | RT-06-07 |
| 8 | Mirror-only | `Active` with input closed. Control events do not matter. | RT-06-08 |
| 9 | `UserStop` from every reachable state | `Disconnected` within 2 s. All scheduled attempts are cancelled. | RT-06-09 |
| 10 | Callback from an old session or epoch | Discarded, no state change | RT-06-10 |
| 11 | Explicit authorization failure | Control `Unauthorized`, no retry. The session follows the table: `Degraded` when live, `Reconnecting` while the stream reconnects. | RT-06-11 |
| 12 | Recovery without a second `ControlReady` | Row 8 applies as soon as the stream is live. A duplicate `ControlReady` for the same epoch changes nothing. | RT-06-02, RT-06-12 |

### Dependence on open records

This record uses the terms `Live` and `Stalled`, and the set of closing causes. It does not define when a stream is stalled (ADR-0002) or when geometry is valid (ADR-0005). Until those are accepted, the specification's rules decide: a frame older than 250 ms means `Stalled`, and missing metrics keep `GeometryPending` set.

## Compatibility impact

The enums do not change. The results of T01 to T23 stay the same, except for the deadlock in T04, and for T14 and T15 while the stream is reconnecting.

## Alternatives considered

- **Send `ControlReady` again after each stream recovery.** Fixes the deadlock only, and conflicts with UT-S10.
- **Add single transitions for each missing case.** Leaves two sources of truth.

## Required regression tests

| ID | Situation | Expected |
|---|---|---|
| RT-06-01 | Every combination of stream state, control state, closing causes and both flags | Exactly one session state, equal to the table (exhaustive) |
| RT-06-02 | Stream loss and recovery with control `Ready` throughout | `Active`, no second control connection, no second `ControlReady` |
| RT-06-03 | No first frame for 5 s, ten times in a row | `Discovering` each time, stream budget unchanged |
| RT-06-04 | Control lost while the stream reconnects; either one recovers first | Never `Active` before both are healthy |
| RT-06-05 | Stream lost during the first pairing; pairing then succeeds | Input stays closed until the stream is live |
| RT-06-06 | Five stream failures | `Faulted` after the fifth, no sixth start |
| RT-06-07 | Ten control failures | Cooldown after five, `Failed` after ten, stream untouched |
| RT-06-08 | Mirror-only with every control event injected | `Active`, no control effect |
| RT-06-09 | `UserStop` from every state that random event sequences reach (property test) | `Disconnected`, no later effect |
| RT-06-10 | Every callback type with an old session or epoch | State and effects unchanged |
| RT-06-11 | `AuthExpired` in each connected state, with an attempt scheduled | Attempt cancelled, state as in the table |
| RT-06-12 | `ControlReady` twice in one epoch | The second has no effect (UT-S10) |
| RT-06-13 | Failure every 100 ms for 10 minutes (IT-10) | At most 5 automatic starts in every 60 s window, for each subsystem |
| RT-06-14 | Healthy for 29,999 ms and for 30,000 ms, then a failure | Attempt number continues; starts again at 1 |
| RT-06-15 | The same seed twice | Identical delays and transitions |
