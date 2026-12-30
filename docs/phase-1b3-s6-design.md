# Phase 1B-3, step S6: recovery from an unknown command, and who owes a release

Master Task 007.6, authorized by the maintainer on 2026-12-30. This page starts as the plan and becomes the record of the step. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`, and nothing here is evidence about a device.

## 1. What the maintainer decided

| Ruling | Content | Recorded in |
|---|---|---|
| D1 | ADR-0012 and ADR-0013 are accepted as a pair. What is owed and what is in doubt are two things, each with its own identity, conditions and end. | [ADR-0012](adr/0012-release-ownership.md#ruling), [ADR-0013](adr/0013-user-confirmed-recovery.md#ruling) |
| D2 | Without isolation, the 2,000 ms of ADR-0004 end no usable connection | [ADR-0028](adr/0028-no-rebuild-without-isolation.md) |
| D3 | `longest_operation` on the trait, `None` by default. Read at dispatch, never replaced. | ADR-0013 |
| D4 | The rebuild of path B is an automatic start of S5: one place in the window, one settlement. No second mechanism. | [Section 4](#4-the-three-paths) |
| D5 | What is owed closes input for another phone too. The origin is the selection, or the same backend with the same identified device. | ADR-0012 |

Still proposed: ADR-0008. A process that ends forgets the doubt and the debt ([KI-17](known-issues.md)).

## 2. Words

| Word | Meaning | Ends |
|---|---|---|
| Record | What the caller was told about the command: `Delivery::Unknown` | Never. No path changes it. |
| Doubt | Nobody knows whether that operation still acts on a phone. At most one in the process. | Path A, B or C |
| Obligation | This process pressed something, and nobody has shown that it was released. At most one in the process. | A release by its origin, or the user and a later release |
| Request | The current connection has to clean up. ID and attempt, as in ADR-0003. | Success of its newest attempt, or the end of the connection |
| Origin | Backend kind, identified device or none, and the number of the selection | — |
| Question | What the user is asked. One at a time, with an ID that is unique in the process. | Answer, or any change of what it is bound to |

**Why one obligation is enough.** Only an open gate creates one, and an open gate has none. A new control epoch creates only a request, because it has pressed nothing.

## 3. Contract mapping

| Contract | Path | Reducer | Actor and mock | Judge or property |
|---|---|---|---|---|
| RT-04-04 | Input during a doubt | Planned | Planned | Planned |
| RT-04-05 | Things that prove nothing | Planned | Planned | Planned |
| RT-04-06 | Order, now with "recover" | Exists for the first part | Planned | Planned |
| RT-04-17 | A | Planned | Planned | Planned |
| RT-04-18 | B, and the wait of ADR-0028 | Planned | Planned | Planned |
| RT-04-19 | C, failures | Planned | Planned | Planned |
| RT-04-20 | C, one hour | Planned | Planned | Planned |
| RT-04-21 | Switch in doubt | Planned | Planned | Planned |
| RO-01 to RO-12 | ADR-0012 | Planned | Planned | Planned |
| UC-01 to UC-17 | ADR-0013 | Planned | Planned | Planned |
| A28-01 to A28-08 | ADR-0028 | Planned | Planned | Planned |
| P1B2-D4-04, D4-06, P08-04 | A later session, a failed first release | Planned | Planned | — |

RT-04-30 is not part of this step and stays `PARTIAL`.

## 4. The three paths

**A.** `OperationEnded` with the session, control epoch and sequence of the doubt. Then a release that begins after it, then a check that begins after that release. If a release of the same request already ran, another attempt with the same ID follows, also if the first one succeeded (KI-38).

**B.** Only if the backend of the doubt had declared `Verified` when the command was dispatched, and the connection of now has the same origin and declares it too. On the original connection, the rebuild starts 2,000 ms after the result became unknown, through the scheduler of S5.

**C.** The question of ADR-0013. The doubt part needs the declared limit, the obligation part does not. Each part has two statements.

None of them opens the gate. They end their own item, and the gate opens when no cause is left.
