# ADR-0030: An old control link is really closed

- Status: Accepted
- Accepted: 2027-01-01, under the maintainer's authorization in Master Task 007.6.3, ruling B2
- Date: 2027-01-01
- Clarifies: [ADR-0004](0004-control-contract-amendments.md), points 2 and 3
- Classification: Underspecified. Finding CR-61.

## Original requirement

ADR-0004 says that a closed event channel without a `Disconnected` event "is treated as `Disconnected`", and that `disconnect()` "is safe to repeat". The rule of the executor is that a link is closed before the next one is opened.

## Evidence of the conflict

Two situations left a link open, and both were reproduced with the actor and the mock:

1. **The channel closes, and the link does not.** The state took "treated as `Disconnected`" as "the link is gone". It never asked the backend to close it. The key stayed down on the phone, and every later `connect` failed with "close the old connection first".
2. **`disconnect()` returns an error.** The state counted the link as closed. The actor kept the backend object, which still held the link. Ten attempts failed, and control ended in `Failed`. Only a `disconnect()` that hung led to a new object.

## Decision

1. An explicit `Disconnected` event means that the link is gone. It is not closed again.
2. A channel that closes without that event ends the **connection** in the same way: no command, no check, one request to connect again, the release stays owed. The **link** may still live. It is closed once, on the way that every failed connection takes: one `Disconnect`, with its limit of 800 ms, before the next `Connect`.
3. `disconnect()` that returns an error, or nothing within its limit, makes the backend **object** useless. The actor drops it as soon as the call is gone. The next connection gets a new object.
4. Neither an error, nor a dropped object, nor a new object proves that the phone released anything. `ReleasePending` and `Unknown` stay until the evidence of [ADR-0012](0012-release-ownership.md) and [ADR-0013](0013-user-confirmed-recovery.md) exists. A release on another target proves nothing.

Nothing else changes: the closing belongs to the reconnect that was due anyway, so it starts no attempt and costs no place in the window. The time limit of `UserStop` counts for it, and the stream does not know of it.

## What it changes in existing tests

| Test | Before | Now |
|---|---|---|
| P1B2-P08-02, in `cleanup.rs` and `heartbeat.rs` | The third signal was a channel that closed without an event, and the test expected no `Disconnect` after it | Both kinds of an end, each in all six orders. With the event, the old expectation is unchanged. Without it, exactly one `Disconnect`. One request to connect again in both. |
| `an_hour_of_faults_replays_to_the_same_trace` | `0x7074F1BFD83DEFB1` | `0x6BBF9C290910D47C`. In each process that differs, the first new line is a `Disconnect` after a channel that closed silently. The release that waits for the unlock ([ADR-0031](0031-wait-for-the-unlock-with-a-pending-release.md)) changed it once more, to `0x518D3CC6315B73EA`. |

## Compatibility impact

`ControlBackend::disconnect` has the same signature. Its contract now says what an error means, and that dropping the object must end everything that it does by itself. The mock fulfils this. A real backend has to show it in P4 `[VERIFY_ON_DEVICE]`.

## Alternatives considered

- **Call `disconnect()` after every end, reported or not.** Harmless for the mock, but it adds up to 800 ms to each ordinary reconnect, and ADR-0004 already says that `Disconnected` is final.
- **Repeat a `disconnect()` that failed.** It needs a limit of its own, and the object stays in an unknown condition.
- **Drop the object without `disconnect()` after a silent end.** The backend loses the chance to close the link in order, and to release on the way.

## Required regression tests

In `old_link.rs`, with the actor, and with new backend objects for the same mock phone where the key went down:

| Situation | Expected |
|---|---|
| Explicit `Disconnected`, alone or together with the closed channel | No `Disconnect` |
| The channel closes silently, or the link dies silently | One `Disconnect`, then one `Connect` on the same object |
| `disconnect()` returns an error, for each kind of error | One call, the object is never used again, the next one connects |
| `disconnect()` hangs | The same, after 800 ms |
| The object is dropped and the phone still holds the key | `ReleasePending` until a release on that phone |
| Several signals of one end, in every order | One reconnect, one charge |
| `UserStop` before, together with and during the closing | The session ends within its limit |
| A command in doubt | `Unknown` outlives the link |
| The phone is locked | The wait for the unlock ends with its channel |
