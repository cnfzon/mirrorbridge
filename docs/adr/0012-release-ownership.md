# ADR-0012: A pending release belongs to the backend that caused it

- Status: Accepted
- Accepted: 2026-12-30, by the maintainer in Master Task 007.6, rulings D1 and D5, as a pair with [ADR-0013](0013-user-confirmed-recovery.md). The [ruling](#ruling) answers both open points.
- Date: 2026-12-26
- Amends: [ADR-0003](0003-input-gate-and-release.md), "Logical cleanup" and G2; [ADR-0013](0013-user-confirmed-recovery.md), point 1, for an obligation without a doubt
- Classification: Software defect in the contract

Implemented by step S6 of P1B-3. Before it, ADR-0003 was in force without this record.

## Original requirement

ADR-0003 keeps `ReleasePending` until a matching cleanup succeeded. If a cleanup fails or its control epoch ends, "the next control epoch makes its own request", and its success removes the cause.

## Evidence of the conflict

Known issue KI-18, reproduced by the test `ki_18_the_new_backend_ends_the_request_of_the_old_one`:

1. Backend A holds a button. The user switches to backend B.
2. The release of A times out. `ReleasePending` stays.
3. B connects. Its own `release_all()` succeeds, and `ReleasePending` ends.
4. Input opens, although nothing shows that A released its button.

A Bluetooth keyboard cannot release a finger that WebDriverAgent holds down. The rule of ADR-0003 is right for a new connection of the same backend, and wrong for another one.

The same gap exists across two sessions of one process. The pending release is part of the session and is forgotten when it ends.

## Proposed change

### 1. Two separate questions

| | Meaning | Ends with |
|---|---|---|
| **Request** | The current connection has to clean up. As in ADR-0003, with ID and attempt. | Success of its newest attempt |
| **Obligation** | Something that this process pressed may still be pressed | Proof from its origin, or the user |

`ReleasePending` is set while either of them exists. An invalidation of an open gate creates both. A new control epoch creates only a request, because it has pressed nothing yet.

### 2. Origin

An obligation records where it comes from:

| Field | Purpose |
|---|---|
| Backend kind | Which mechanism holds the button |
| Device reference, or "not identified" | Which phone. Opaque, redacted, never logged. |
| Selection number | Which choice of a control target. From a process-wide counter, never reused. |
| Control epoch | For the diagnostics only |

The success of a connection ends an obligation only if the connection has the **same origin**: the same selection number, or the same backend kind with the same identified device. The backend kind alone is never enough. Two unidentified devices are never the same one.

### 3. One entry is enough

A new obligation needs an open gate, and an open gate means that no obligation exists. So there is never more than one, for any number of switches. No list is needed.

```rust
struct Obligation {
    backend: BackendKind,
    device: Option<DeviceHandle>,
    selection: u64,
    control_epoch: u64,
}
// Next to the doubt, outside the session: obligation: Option<Obligation>
```

### 4. What ends an obligation

| Way | Condition |
|---|---|
| Release by the origin | `release_all()` succeeds on a connection with the same origin |
| Confirmation by the user | The user confirms that nothing is pressed on the affected phone. The rules of path C apply ([ADR-0013](0013-user-confirmed-recovery.md)): bound to this obligation and this connection, used once, never chosen in advance. A new cleanup of the current connection has to succeed after it. |

Nothing else ends it: no time, reconnect, switch, health check, stop or new session.

### 5. Cases

| Case | Result |
|---|---|
| Same backend and target, new control epoch | Its success ends the obligation, as today |
| Another backend, same phone | Stays |
| Same backend kind, another or an unidentified phone | Stays |
| Switch while the release is running | The release gets its time limit first, as today. Success ends the obligation. Otherwise it stays. |
| Switch while a command is `Unknown` | Obligation and doubt both stay. Each has its own condition. One dialog may ask both questions. |
| Old backend cannot be reached any more | Only the user can end it. Mirroring continues. |
| A to B to C, or back to A | One entry, still from A. A connection to A can end it. |
| `UserStop` | Unchanged: the session ends in 2 s and reports `CTL-002`. The obligation stays for the next session of the process. |
| Restart of the process | Lost, like the doubt. Belongs to [ADR-0008](0008-unknown-operation-persistence.md), whose marker state `InDoubt` would have to cover it. |

## Compatibility impact

- The public types stay the same. `State::release_owner` changes from information to part of the rule.
- G2 becomes stricter. G5, G6 and G7 stay: one invalidation still causes one request.
- After a switch with an unconfirmed release, input stays closed where it opens today. The test `ki_18_…` has to expect the opposite.
- A session with one backend behaves as before.
- Needs the confirmation dialog of path C. Without it, an unreachable backend would close input until the process ends.

## Alternatives considered

- **Keep ADR-0003.** A button can stay pressed while input opens.
- **One debt for each backend kind.** Simple, but wrong for two phones with the same backend, and it needs a list.
- **Forbid a switch while a release is pending.** A broken backend would then block the change to a working one.
- **Treat the end of the old link as a release.** Plausible for BLE HID, but test B6 is `UNVERIFIED`, and nothing is known for WDA. A backend could later prove it with device evidence.

## Required regression tests

Counted apart from the 122 contracts.

| ID | Situation | Expected |
|---|---|---|
| RO-01 | The scenario of KI-18 | `ReleasePending` stays after the success of B |
| RO-02 | As RO-01, then back to A, whose release succeeds | Ends |
| RO-03 | Same backend, new epoch | Ends with its success |
| RO-04 | Same backend kind with another device, and with no identified device | Stays |
| RO-05 | A, B, C and A again, with failures on the way; random switches as a property | At most one entry. Only its origin or the user ends it. |
| RO-06 | Switch while the release runs: success, failure, timeout | Ends; stays; stays |
| RO-07 | Switch while in doubt; the doubt and the obligation end in both orders | Input opens only after both |
| RO-08 | Old backend unreachable, user confirms | Ends only after the confirmation and a later cleanup |
| RO-09 | Confirmation for another obligation, another connection, or used twice | Ignored |
| RO-10 | `UserStop` with an obligation, new session with another backend | Stays |
| RO-11 | New control epoch whose first cleanup fails, then a switch | No obligation, because nothing was pressed. The new connection cleans up for itself. |
| RO-12 | `Debug` output of the obligation | No device reference |

## Ruling

The maintainer decided on 2026-12-30:

1. **An obligation closes input for another phone, too.** The same as for a doubt, because no device identity is reliable (KI-07). A choice of another target without a proof of the device is another origin.
2. **One dialog may ask for the doubt and the obligation together, with separate answers.** Each part shows which operation or release it is about, and each needs both statements of ADR-0013 for itself. There is no common state "everything is released". If the origins differ or cannot be matched, one answer never ends both.
3. **An obligation can be ended without a doubt.** It needs a usable connection, a confirmed target, the user's answer to a question that was already shown, and a cleanup that began after the answer. Nobody invents an `Unknown` for it. **Clarified on 2026-12-31:** it ends with the good check after that cleanup, see [ADR-0013, point 8](0013-user-confirmed-recovery.md#clarifications-of-2026-12-31).
4. **It holds inside one process**, also over a stop, a new session, another choice and the way back to the origin. The end of the process is [KI-17](../known-issues.md) and [ADR-0008](0008-unknown-operation-persistence.md), which stays proposed.
