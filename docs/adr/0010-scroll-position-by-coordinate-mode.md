# ADR-0010: Scroll position by coordinate mode

- Status: Accepted
- Accepted: 2026-12-26 by the maintainer, in Master Task 006, with the scope of rule 2 stated explicitly
- Date: 2026-12-26
- Clarifies: [ADR-0004](0004-control-contract-amendments.md) point 9 and [ADR-0005](0005-geometry-sources.md) point 8
- Classification: Software defect in the contract

On 2026-12-26 the maintainer approved the interpretation below in principle, asked for this record, and accepted it later that day. It is in force as an amendment of [baseline CB-3](../spec-amendments.md#contract-baseline-cb-3). The text of both earlier records stays as it is.

## Original requirement

`Scroll` has an optional position `at`, because WDA maps scrolling to a gesture at a place, and a HID wheel has no place. A backend declares one coordinate mode: `Relative`, `Absolute`, `Both` or `None`.

## Evidence of the conflict

| Clause | Text | A `Scroll` with a position on a `Relative` backend |
|---|---|---|
| ADR-0004, point 9 | "A relative backend ignores it. An absolute backend rejects `None` with `InvalidArgument` before any I/O." | Accepted, position ignored |
| ADR-0005, point 8, row "Command with a `NormalizedPoint`" | `Relative`: "Rejected with `UnsupportedOperation`" | Rejected |

Both records are accepted, and neither mentions the other clause. ADR-0004 also does not say what `Both` does.

## Decision

The rule of ADR-0004 is more specific, so it is an **explicit exception** to the row in ADR-0005. The exception covers only `Scroll`. Every other command with a `NormalizedPoint` stays rejected on a `Relative` backend.

| Mode | `at` is `None` | `at` is a valid point |
|---|---|---|
| `Relative` | Relative scroll | Position ignored, relative scroll |
| `Absolute` | `InvalidArgument` before any I/O | Scroll at the position. Needs a `Valid` snapshot. |
| `Both` | Relative scroll | Scroll at the position. Needs a `Valid` snapshot. |
| `None` | `UnsupportedOperation` | `UnsupportedOperation` |

1. A `Relative` backend that ignores the position does not move the pointer, does not imitate absolute positioning, and does not declare absolute coordinates.
2. This rule covers only a `Scroll` that needs absolute positioning: one with a position on an `Absolute` or `Both` backend. If the transform is not `Valid`, it is rejected with `StaleGeometry` before any I/O. On a `Both` backend it is **never** turned into a relative scroll. The caller has to send a new command without a position. The rule does not apply to a `Relative` backend, which ignores the position and needs no `Valid` transform.
3. A position outside the valid range is rejected with `InvalidArgument` in every mode, also where it would be ignored.
4. All other checks apply in every mode: envelope, capability, input gate, session, all epochs, deadline, and recent evidence (ADR-0002, D4). The frozen dispatch guard compares the geometry epoch for relative commands too. A `Relative` backend needs the current epoch, but no `Valid` transform.
5. `scroll` is one capability for both kinds. A `Both` backend may declare it only if relative and absolute scrolling each have their own evidence, as ADR-0005 requires for the mode.

**`Both` agrees with the existing contract.** ADR-0005 already requires a `Valid` snapshot for a command with a position and allows relative commands without one. While the barrier runs, `GeometryPending` rejects both kinds.

## Comparison with the code at the time of the proposal

Compared with `feat/control-contracts` at `c8dc95e`. All 12 combinations of mode and position (none, valid, out of range) were sent through the mock. `CommandEnvelope::validate` and `BackendPolicy::check` decide them.

| Case | Code today | Agrees |
|---|---|---|
| `Relative`, with and without a position | Accepted | Yes. The mock does not record how it scrolled, so no test shows yet that the position is ignored. |
| `Absolute`, without a position | `InvalidArgument` | Yes |
| `Both`, without a position | Accepted | Yes |
| `Absolute` and `Both`, with a position | Accepted by the backend | Yes. The snapshot is checked by the orchestrator, which does not exist yet. |
| `None` | `UnsupportedOperation` | Yes |
| Position outside the range | `InvalidArgument` in every mode | Yes |

No change of `contracts` or `control` is needed.

## Compatibility impact

None for existing code, types and tests. The orchestrator must not reject a `Scroll` only because it has a position and the mode is `Relative`.

A backend that supports only one kind of scrolling in `Both` mode could not express that. It would need a second capability field, which changes a public type. No such backend exists, so this record does not propose it.

## Safety impact

An ignored position cannot hit a wrong place. On a `Relative` backend the scroll acts where the pointer is, and the user sees the pointer. The dangerous case is the reverse one: a scroll that was meant for one place and lands somewhere else. Rule 2 prevents it.

## Alternatives considered

- **Reject the position on `Relative`, as in ADR-0005.** Consistent, but every caller would need to know the mode before it creates a command, and WDA and BLE would need different input code.
- **Fall back to relative scrolling on `Both` when the transform is not valid.** Convenient, but the scroll could land in another part of the screen without notice.
- **Two commands, one for each kind.** Clear, but changes the frozen command list.

## Required regression tests

| Case | Test | State |
|---|---|---|
| `Absolute` without a position | RT-04-15 | `PASS` with the mock |
| `None` rejects pointer commands | `the_coordinate_mode_decides_about_pointer_commands` | `PASS` with the mock |
| `Relative`: `Tap` rejected, `Scroll` with a position accepted | RT-05-11, with `Scroll` added | `PASS`, simulated |
| `Both` with an `Ambiguous` or `Invalid` transform: position rejected with `StaleGeometry` and not turned into a relative scroll; without a position allowed | RT-05-12, with `Scroll` added | `PASS`, simulated |
| `Both` during and after the barrier | RT-05-33, with `Scroll` added | `PASS`, simulated |
| `Relative` with a position: one relative scroll, no pointer movement | P1B2-P14-01. The mock records how it scrolled. | `PASS` with the mock |

Relative scrolling on a real iPhone needs test B5, and scrolling at a position needs the W tests. `[VERIFY_ON_DEVICE]`
