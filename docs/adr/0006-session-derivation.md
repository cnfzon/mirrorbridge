# ADR-0006: One complete session derivation

- Status: Proposed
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

## Proposed change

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
| 7 | Stream `Live`, control `Disabled` by choice | `Active` |
| 8 | Stream `Live`, control `Ready`, no closing cause | `Active` |
| 9 | Stream `Live`, control `Pairing` for the first time in this session | `ControlPairing` |
| 10 | Anything else | `Degraded` |

3. A first-frame timeout ends the handshake and returns the stream to `Discovering`. An AirPlay receiver cannot call the iPhone back, so waiting for the user uses no retry.
4. The fifth stream failure leads to `Faulted`, and only the user can retry. The fifth control failure starts the 30 s cooldown, followed by one last cycle of attempts within the rolling limit. After that, control is `Failed` until the user retries.

## Compatibility impact

The enums do not change. The results of T01 to T23 stay the same, except for the deadlock in T04, and for T14 and T15 while the stream is reconnecting.

## Alternatives considered

- **Send `ControlReady` again after each stream recovery.** Fixes the deadlock only, and conflicts with UT-S10.
- **Add single transitions for each missing case.** Leaves two sources of truth.

## Required regression tests

- Every combination of stream state, control state and closing causes yields exactly one session state (exhaustive test).
- Stream loss and recovery with control `Ready` throughout ends in `Active` without a second control connection.
- `AuthExpired` during `Reconnecting` stays `Reconnecting`, and becomes `Degraded` once the stream is live.
- The first-frame timeout and stream loss during pairing each have a test.
- The retry limits hold under IT-10.
