# Phase 1B-2 readiness assessment

The plan of Phase 1B-2: what to build, in which order, and what had to be decided before. Status of 2026-12-26. The [design record](phase-1b2-design.md) holds the maintainer's decisions and the policies, and the [test mapping](phase-1b2-test-mapping.md) the additional tests.

**Result: all [entry conditions](#entry-conditions) are met, and the maintainer authorized the start on 2026-12-26 (Master Task 006).** The implementation is on the branch `feat/orchestrator-core` and waits for review. This page stays the plan. The [crate README](../crates/orchestrator/README.md) describes the result, and the [test matrix](testing-matrix.md) the state of the tests.

## The 51 contracts

The [test matrix](testing-matrix.md) assigns 51 of the 122 regression contracts to P1B-2, as expected:

| Group | Contracts | Partly implemented in P1B-1 | Device check W4 |
|---|---|---|---|
| RT-02 | 5 | 0 | 0 |
| RT-03 | 7 | 1 | 0 |
| RT-04 | 7 | 7 | 0 |
| RT-05 | 23 | 0 | 10 |
| RT-06 | 9 | 0 | 0 |
| **Total** | **51** | **8** | **10** |

Some of them name parts that the matrix places in P1B-3. They stay in P1B-2, which needs a smallest version of these parts:

| Contracts | Part of P1B-3 | Smallest version in P1B-2 |
|---|---|---|
| RT-03-03, RT-05-05, -11, -12, -27, -29, -33 | Dispatch policy | A pure function `admit()`: gate, frozen dispatch guard, coordinate mode. No queue, coalescing or probe. |
| RT-04-14 | Queue entry | The type with a redacted `Debug` |
| RT-06-09, -11 | Retry policy | One scheduled attempt for each subsystem, and its cancellation. No delays. |
| RT-02-05, RT-06-02, -04, -05 | Stream events, probe | The complete reopening conditions of ADR-0002, point 7, as a pure function. No probe schedule. |
| RT-05-09, -29 | Timing | `next_deadline()`, driven by the test |

A simplified rule for removing `StreamStale` would make the gate more open than the contract allows, so it is not an option.

## Module boundary

One new crate, `mirrorbridge-orchestrator`. The [design record](phase-1b2-design.md#p-13-public-types) has its dependencies and public types.

| Module | Responsibility | Must not |
|---|---|---|
| `state` | Core state, counters | Offer writable fields |
| `event` | All inputs of the reducer, with their identity | Carry secrets without redaction |
| `effect` | All outputs, with a request ID | Do I/O |
| `reducer` | Check the identity, dispatch, combine the results | Write closing causes itself |
| `session` | Derivation of ADR-0006, lifecycle | Store a `SessionState` |
| `liveness` | Transport rules, eligibility table and reopening of ADR-0002 | Read a clock |
| `gate` | Set of closing causes, displayed value | Offer "open" or "clear all" |
| `cleanup` | Requests and attempts | Call a backend |
| `geometry` | Epoch, barrier, validity, snapshot | Derive an orientation from an aspect ratio |
| `admission` | `admit()` and the frozen guard | Queue or merge commands |
| `control` | Connection of the control side, news in an `EventSnapshot` | Call a backend |
| `evidence` | Target confirmation, device proof, W4 records | Offer a constructor in a product build |
| Test support | Virtual time, scripted receiver, event generator, trace | Be part of a product build |

Scheduler, coalescing, heartbeat, recovery and the actor belong to P1B-3. No empty modules are created for them. `liveness` can move to `stream` in P2.

## Reducer

```rust
fn reduce(state: &State, event: Event, now_us: u64) -> Transition<State, Effect>;
fn next_deadline(state: &State) -> Option<u64>;
```

Each call works in this order:

1. Compare the identity. An event of another session, epoch or request is counted and discarded.
2. Never let the time go back. Process deadlines that have passed.
3. Update the part of the state that the event belongs to. Within one `EventSnapshot`, the priority of ADR-0004, point 3 applies.
4. Each owner updates its own closing causes.
5. If the gate closed, or a gesture ended early while it was open, create one cleanup request.
6. Emit the effects in a fixed order. Their number is bounded.

Rules:

- **No timer effects.** The executor sleeps until `next_deadline()` and sends a tick. Nothing has to be cancelled, and a replay needs only events and times.
- **Identifiers are never reused** within the process. A new session does not reset epochs, cleanup IDs or request IDs. A counter at its maximum closes input and never wraps.
- **Session ID and seed come with `Start`.** The reducer creates no random values.
- **Evidence of an ended operation** comes from `EventSnapshot::proves_end_of`. It does not look at `lost_events` or `closed`, so the reducer has to.
- **`TargetConfirmed` and W4 records** can only be created with the feature `test-fixtures` until P3 and P4B.

## Session

The table of ADR-0006 gives exactly one result for all 57,344 inputs, which a throwaway script enumerated. This checks the text of the record and is no `PASS` for RT-06-01.

An empty set of causes alone does not mean `Active`. The reducer has to keep these conditions:

| Condition | Reason |
|---|---|
| `ControlUnavailable` is set exactly when control is not `Ready` | Also before the session starts, so the gate is closed then |
| `StreamStale` is set whenever the stream is not `Live` | `Live` is necessary to remove it |
| `AuthorizationRequired` is set exactly when control is `Unauthorized` | Both end in the same step |
| `Ready` sets the flag "was ready" | Input of row 9 |
| A doubt excludes `Ready` | ADR-0004, point 5 |
| `Disabled` excludes `ReleasePending`, `DeviceLocked`, `AuthorizationRequired` and `ValidationActive` | Mirror-only has no control |

With them, 3,392 inputs remain. In all of them, a session with control is `Active` exactly when the set of causes is empty. While the lifecycle is `Stopping`, the gate is closed in any case.

## Gate and cleanup

Each cause has one owner, and only the owner removes it: `cleanup` owns `ReleasePending`, `liveness` owns `StreamStale`, `geometry` owns `GeometryPending`, and the control part owns the rest. `ValidationActive` belongs to P4B, and no event of P1B-2 adds it.

| Cleanup state | Event | Next | Effect |
|---|---|---|---|
| Clean | Invalidation, connection usable | Pending, attempt 1 | Release |
| Clean | Invalidation is a disconnect | Waits for the next epoch | None |
| Pending | Another cause is added | Same | None |
| Pending | The old operation ended, and the release began before that | Pending, attempt + 1 | Release again, after the first call returned |
| Pending | The newest attempt succeeds | Clean | None |
| Pending | The newest attempt fails | Waits for the next epoch | See [P-08](phase-1b2-design.md#p-08-failed-cleanup) |
| Pending or waiting | A new control epoch is connected | Pending, new ID, attempt 1 | Release, before `Ready` |
| Any | Wrong session, epoch, ID or attempt | Same | None, counted |
| Pending | `UserStop` | Same | No second cleanup. See [P-10](phase-1b2-design.md#p-10-stopping). |

A small state model showed that the cleanup ID alone is not enough, and found no such case with the attempt number. It covered one old operation and at most two calls.

## Geometry

The barrier follows [D3](phase-1b2-design.md#d3-presenting-the-current-frame-again) for all changes, with or without a new frame. The checks of ADR-0005, point 3 give the validity:

| Check | Failed | Missing or not decidable |
|---|---|---|
| 1. W4 record for this orientation and these versions | — | `Ambiguous` |
| 2. Known interface orientation, read after the change | — | `Ambiguous` |
| 3. Same class | `Invalid`, `GEO-001` | Square: `Ambiguous` |
| 4. Same shape, at most 2% `[ASSUMPTION]` | `Invalid` | — |
| 5. Two equal readings | Read again | Barrier waits |

One failed check gives `Invalid`, otherwise one open check gives `Ambiguous`. Time never improves the validity. The transform is created only when the result is `Valid`.

`admit()` with an open gate:

| Command | `Relative` | `Absolute` | `Both` |
|---|---|---|---|
| With a position, except `Scroll` | `UnsupportedOperation` | Needs `Valid`, otherwise `StaleGeometry` | As `Absolute` |
| `Scroll` without a position ([ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md)) | Allowed | `InvalidArgument` | Allowed |
| `Scroll` with a position ([ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md)) | Allowed, position ignored | Needs `Valid`, otherwise `StaleGeometry` | As `Absolute`. Never turned into a relative scroll. |
| Relative movement | Allowed | `UnsupportedOperation` | Allowed |
| Button, key, text | Allowed | Allowed | Allowed |
| Any, with an old epoch | Refused | Refused | Refused |

## Risks

| Risk | Answer | Tests |
|---|---|---|
| State explosion | Parts are stored separately. Session and gate are always computed. | All 57,344 inputs; conditions checked after random events |
| Invalid transition | Each part lists the events that it accepts | T01 to T23 of this phase, accepted and refused |
| Lost event | Missing evidence closes input | RT-04-10, -11, -24, -27, and `lost_events` above 0 |
| Stale completion | Every result has an identity | RT-03-07, RT-04-12, RT-05-34, RT-06-10 |
| Duplicate dispatch | No path sends again. The sequence is recorded before use. | Property: an identity is accepted at most once, and never after `Unknown` |
| Gate opens wrongly | No setter, one owner for each cause, lifecycle check | RT-03-01, -02, -11, P1B2-P10-03 |
| Cleanup race | ID and attempt, one request at a time | RT-03-06 to -08, P1B2-CL-02, -03 |
| Unknown command | P1B-2 can enter a doubt and never leave it | P1B2-D4-01. The recovery is RT-04-17 to -21, P1B-3. |
| Geometry mismatch | One writer, immutable snapshot, epoch in the acknowledgement | RT-05-16, -27, -32, -34, P1B2-D3-08, -20 |
| Replay differs | Time, seed and identifiers come from events | The same events twice, and one recorded trace on Linux and Windows |
| Mock evidence taken for device evidence | Only `test-fixtures` can create it | Compile check without the feature |

## Order of the work

One pull request with six steps. A step is finished when its contracts and the entries of the test mapping that belong to it pass.

| Step | Contents | Contracts | Number |
|---|---|---|---|
| S1 | Crate, public types, causes, derivation | RT-03-01, -11, RT-06-01 | 3 |
| S2 | Transport rules, eligibility | RT-02-09, -12, -13, -15 | 4 |
| S3 | Reducer, identity, `EventSnapshot`, mirror-only | RT-04-09, -10, -12, -24, -27, RT-06-08, -10, -12 | 8 |
| S4 | Cleanup | RT-03-02, -06, -07, RT-04-11 | 4 |
| S5 | Geometry, barrier, `admit()` | RT-02-05, RT-03-03, -08, RT-05-01 to -12, -15 to -18, -27 to -30, -32 to -34 | 26 |
| S6 | Whole sessions, stop, authorization, redaction | RT-04-14, RT-06-02, -04, -05, -09, -11 | 6 |

Additional entries of the test mapping: P13-01 in S1, CL and P08 in S4, D1, D3 and P14 in S5, and D2, D4, P10, P13-02 and P13-03 in S6. Entries for P1B-3 wait for that phase.

Five further properties were planned, at least 100,000 cases each with a fixed seed, counted apart from the 122 contracts:

1. No sequence of events breaks a condition of the section "Session".
2. While the lifecycle is `Running`, a session with control is `Active` exactly when the gate is open.
3. An event with a wrong identity changes neither the core state nor the effects.
4. The same input gives the same trace.
5. The size of the state and the number of effects are bounded.

## Entry conditions

| # | Condition | State |
|---|---|---|
| 1 | The maintainer merged [pull request 5](https://github.com/cnfzon/mirrorbridge/pull/5) with the fixes for CR-05 to CR-09 | Met on 2026-12-26, merge commit `34263c2` |
| 2 | CI passes on the resulting `main`, on Linux and Windows | Met. [Run 51993358484](https://github.com/cnfzon/mirrorbridge/actions/runs/51993358484) at `34263c2`. |
| 3 | The maintainer decided [ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md) | Met. Accepted on 2026-12-26. |
| 4 | The maintainer approved the start of P1B-2 | Met on 2026-12-26, in Master Task 006 |
| 5 | D1 to D4, the cleanup identity, P-08, P-10 and P-13 are decided | Met on 2026-12-26 |
| 6 | P1A is merged, and ADR-0002 to ADR-0006 are accepted | Met |

ADR-0008 and the other open questions of the design record do not block P1B-2.

## Exit criteria

All of them are met on the branch, and the maintainer's review is open. [testing.md](testing.md#mutation-tests-of-the-orchestrator) has the mutation tests.

- All 51 contracts pass completely. A partly tested contract does not count.
- The orchestrator builds and passes on Linux and Windows. It uses no `sleep` and no system clock, and the dependency check has its rule.
- Without `test-fixtures`, neither `TargetConfirmed` nor a W4 record can be created.
- Mutation tests cover at least: a missing identity check, an ignored attempt, a cause that clears the whole set, a gate without the lifecycle, `Ambiguous` treated as `Valid`, a lost requirement for a new frame, and a doubt that ends by itself.
- Retry, probe, grace time and the recovery from a doubt are recorded as not implemented.

## Evidence

- The enumerations and models were throwaway scripts. They checked the text of the records and this design. They are not in the repository and test no implementation. The tests of the crate do.
- Hardware evidence is unchanged: B1, B2 and G1 are `PASS`. B3 to B6, G2 to G4, M1 to M6 and W1 to W7 are `UNVERIFIED`. G1 shows only that the driver lists decoder modes.
- All times and the tolerance of 2% are `[ASSUMPTION]`.
