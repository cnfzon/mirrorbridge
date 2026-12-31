# ADR-0013: Recovery confirmed by the user, also in a later session

- Status: Accepted
- Accepted: 2026-12-30, by the maintainer in Master Task 007.6, rulings D1 and D3, as a pair with [ADR-0012](0012-release-ownership.md). The [ruling](#ruling) says what was added.
- Date: 2026-12-26
- Amends: [ADR-0004](0004-control-contract-amendments.md), point 5, path C; [ADR-0012](0012-release-ownership.md), point 4, for the answer of the user
- Amended by: [ADR-0028](0028-no-rebuild-without-isolation.md), which says when path A has given no proof (condition 2)
- Classification: Missing requirement

The maintainer accepted the design with safety constraints on 2026-12-26 and the record on 2026-12-30, with all five [changes to ADR-0004](#changes-to-adr-0004). Step S6 of P1B-3 implements it.

It covers one process. A doubt from an earlier process is [ADR-0008](0008-unknown-operation-persistence.md), which stays proposed.

## Original requirement

After an `Unknown` command, path C lets the user end the doubt: neither A nor B is available, the connection is usable, the longest possible duration of the old command has passed, and the user confirms that nothing on the phone is moving or pressed. The confirmation counts for one doubt, "matched by its control epoch and command sequence. If the connection changes, the user is asked again."

## Evidence of the conflict

- The maintainer ruled that a doubt survives the end of a session (D4). ADR-0004 describes path C only within the connection in which the doubt began.
- In a later session, the phone in view can be another one. Nothing in ADR-0004 asks for it.
- ADR-0004 does not say who knows the "longest possible duration".

## Proposed change

### 1. Conditions for asking

The question is offered only while **all** of these hold:

| # | Condition |
|---|---|
| 1 | A doubt exists |
| 2 | Path A gave no proof, and path B is not possible or did not end the doubt |
| 3 | The control connection is usable: connected, no lock, authorization valid |
| 4 | The longest possible duration of the old command has passed, counted from the moment when its result became unknown |
| 5 | The user confirmed the control target for the current stream epoch and control epoch, so `TargetUnconfirmed` is not set |

**Condition 4 is not decidable today.** The state knows the duration of the command itself. It does not know how long a phone may take to finish it, and no method of `ControlBackend` tells. No shorter time may be assumed. Proposed: a trait method with a default.

```rust
/// Upper limit for the time that an operation can still act on the phone after
/// its result became unknown. `None`: not known.
fn longest_operation(&self, command: &ControlCommand) -> Option<Duration> { None }
```

With `None`, path C is not available, and the user interface says so. A real backend may return a value only with device evidence. `[VERIFY_ON_DEVICE]` in P4A and P4B. The value has to be read when the command is dispatched and kept with the doubt.

### 2. What the user confirms

Two separate statements, both needed:

1. This is the phone on which the command ran.
2. No key, touch or other operation from before is still active on it.

The dialog always offers four actions: confirm the phone, confirm that everything stopped, keep mirroring without input, and end the session.

It never confirms by itself, never has a box that is already ticked, never counts down to a consent, never treats a timeout or a closed dialog as consent, and never infers the phone from an address, a name or a resolution. It shows none of these as a proof.

### 3. What a confirmation is bound to

When the conditions hold, the reducer creates a request with a new, process-wide **request ID**. The answer has to match all of this:

| Bound to | Fields |
|---|---|
| The doubt | Original session, control epoch, command sequence and backend kind |
| The situation now | Session, control epoch and stream epoch |
| The question | Request ID |

The request ends when any of these values changes, when a condition of point 1 fails, or when it was answered. The next question has a new ID. So the ID alone would be enough. The other fields are compared as well and catch a mistake in the adapter.

A confirmation is refused and counted if it is stale, a duplicate, for another command, session or connection, from before a backend switch, too early, or for an older doubt. No flag "the user has confirmed" outlives its request.

### 4. After the confirmation

The confirmation opens nothing. In this order:

1. A new cleanup request on the current connection. `release_all()` succeeds.
2. Capabilities and health are read again.
3. Metrics and orientation are read again, if the coordinate mode needs them.
4. The doubt ends, and control becomes `Ready`.
5. The geometry barrier runs, if a snapshot is needed.
6. All closing causes are evaluated. The gate opens only if none is left.

If a step before 4 fails, or the connection changes, the doubt stays and the confirmation is used up. The user is asked again.

The recorded result of the old command stays `Delivery::Unknown` for good. It is never sent again.

### 5. States

| State | Next |
|---|---|
| Not available, with a reason | Offered, as soon as all conditions hold |
| Offered, with a request ID | Confirmed; or not available, if a condition fails |
| Confirmed: cleanup and validation run | Doubt ended; or not available, if a step fails |

There is one request at a time and no time limit. The session is `Degraded`, the picture continues, and no attempt of the retry budget is used, as ADR-0004 already says.

## Changes to ADR-0004

These need the maintainer's ruling, because they change or extend the accepted text:

| # | ADR-0004 today | Proposed |
|---|---|---|
| 1 | Path C within the original connection | Also in a later session of the same process |
| 2 | The user confirms that nothing moves or is pressed | Also that this is the affected phone |
| 3 | Matched by control epoch and sequence | Also by original session, backend kind, current session, current epochs and request ID |
| 4 | "Longest possible duration", without a source | Declared by the backend. Path C is not available without it. |
| 5 | The target confirmation is a separate matter | It has to exist before the question is asked |

All of them make path C stricter, except number 1.

## Compatibility impact

One trait method with a default, one event, one effect that asks the question, and the reason why path C is not available in the snapshot. `Doubt` gains the declared limit. P1B-2 keeps every doubt, so nothing that works today changes.

Until a real backend declares a limit, its user cannot end a doubt within the process. That is the safe side and a real cost: P4A and P4B have to measure it.

## Alternatives considered

- **Assume the command timeout as the limit** (duration plus 1,500 ms). It says how long we wait, and not how long the phone works.
- **One general switch "I confirm".** It would count for the next doubt as well.
- **Allow path C only in the original connection.** After a lost connection, control would stay closed until the process ends.
- **Let the user reconnect instead of confirming.** A reconnect proves nothing about the phone.

## Required regression tests

Mock backend and virtual time, in P1B-3. Counted apart from the 122 contracts. RT-04-18 to RT-04-21 and P1B2-D4-06 stay as they are.

| ID | Situation | Expected |
|---|---|---|
| UC-01 | Each condition of point 1 missing, one at a time | No question |
| UC-02 | One microsecond before the limit, and at the limit | Refused; offered |
| UC-03 | Backend without a declared limit, for any length of time | Never offered, reason shown |
| UC-04 | Only one of the two statements is confirmed | Nothing changes |
| UC-05 | Confirmation twice | The second one is ignored and counted |
| UC-06 | Confirmation with each bound field wrong, one at a time | Ignored and counted |
| UC-07 | Reconnect, backend switch, new session, stream reconnect, new target confirmation between question and answer | Old answer refused, new question |
| UC-08 | A doubt ends, another begins, the old confirmation arrives | Refused |
| UC-09 | Later session, complete path | Doubt ends, input opens after all other causes |
| UC-10 | Cleanup, health check, capabilities or metrics fail after the confirmation | Doubt stays, confirmation used up |
| UC-11 | Each other closing cause present after a complete path | Gate stays closed |
| UC-12 | No answer for one hour | Doubt stays, no attempt used, stream untouched |
| UC-13 | Property: random events without a complete path | Never open, never `Ready` |
| UC-14 | Record of the old command after a complete path | Still `Unknown`, never dispatched again |
| UC-15 | `OperationEnded` arrives while the question is open | Path A ends the doubt, the question is withdrawn |
| UC-16 | User keeps mirroring, or stops the session | Input closed, doubt stays |
| UC-17 | `Debug` output of request and answer | No device reference or content |

## Ruling

The maintainer decided on 2026-12-30:

1. **`longest_operation` is accepted** with the signature and the default of point 1. It is the only new method of the trait. Every real backend keeps `None` until P4A or P4B has evidence that can be reviewed. The mock may declare a limit.
2. **The value belongs to the command.** It is read when the command is dispatched, counts from the moment when the result became unknown, and is never replaced by the value of another backend. A missing value, one that cannot be represented, an overflow of the time, or a doubt about the origin means: path C is not available. The nominal length of a gesture, the timeout of `execute`, a guess and the largest measured value are no replacement.
3. **A question can have a second part for an obligation**, and can consist of that part alone. Conditions 3 and 5 of point 1 hold for it as well. Conditions 1, 2 and 4 are about a doubt and do not. Its identity is that of ADR-0012, and it is compared like the fields of point 3.
4. **The statements** are "This is the affected phone" and "The earlier operation has stopped, and no key or touch is still held". Each part needs both.
5. **An answer counts only for a question that was shown before.** A question that is created in the same batch as the answer cannot be the one that the user saw.
6. **If a valid `OperationEnded` arrives while the question is open,** the question is withdrawn and path A goes on. There is one cleanup for it and no second one for the question.

### Clarifications of 2026-12-31

From Master Task 007.6.1, after the external review of pull request 14:

7. **Condition 5 is meant word by word,** for a doubt and for an obligation. The user has to confirm the target for the stream epoch **and** the control epoch of the moment when the question appears. After a reconnect of either side, an older confirmation is not enough, also if the gate still accepts it under [ADR-0002](0002-static-screen-liveness.md). The first version of step S6 differed from that and is corrected.
8. **An obligation that the user confirmed ends with the good check that follows the new release,** like a doubt. The answer alone ends nothing, and neither does the release alone. This completes point 3 of the [ruling on ADR-0012](0012-release-ownership.md#ruling).
9. **A valid `OperationEnded` may outlast a release that failed,** but only for the same session, the same control epoch and the same command sequence. It still needs a later release that works and a good check.
10. **The backend is asked for the limit before the last check of the command,** not after it (CR-55). The time that the answer takes counts against the command. "Asked" does not mean that `execute` follows.
