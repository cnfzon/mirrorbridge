# Phase 1B-2 design record

Decisions, implementation policies and the public interface for the orchestrator. The maintainer ruled on them on 2026-12-26, in two rounds. The maintainer authorized the implementation in Master Task 006. It is merged. The [crate README](../crates/orchestrator/README.md) describes it.

The [accepted ADRs](adr/README.md) stay authoritative. This page fills gaps and does not change them. The [readiness assessment](phase-1b2-readiness.md) has the module plan, the order of the work and the entry conditions, and the [test mapping](phase-1b2-test-mapping.md) the additional tests. The mapping also has their results.

## Maintainer decisions

| ID | Decision | Ruling |
|---|---|---|
| D1 | `Orientation` and `Reliability` are added to `contracts`. Readings reach the reducer as events. | Accepted |
| D2 | After a stream reconnect, `TargetUnconfirmed` is set again unless the same device is proven | Accepted |
| D3 | A geometry barrier may complete by presenting the current frame again, for control connections, window resizes and DPI changes | Accepted with safety constraints, scope extended in the second round |
| D4 | The doubt after an `Unknown` command survives the end of a session | Accepted |
| CL | A cleanup result is matched by session, control epoch, cleanup ID and attempt | Accepted |

### D1: orientation

- The `ControlBackend` trait does not change. A backend that reports its orientation needs a later ADR, before P4B.
- An interface orientation is never derived from a `Rotation` value. A rotation without a reading gives `Ambiguous`.

### D2: device continuity

- A new stream epoch carries either a proof of the same device or none. No proof is defined today, so production code cannot create one. Only the mock can.
- An IP address, a device name, a resolution or an identical picture is never a proof.
- Without proof, the picture continues and input stays closed until the target is confirmed for this session, stream epoch and control epoch.
- What counts as a proof belongs to SR-13 in P3. The same question exists for a control reconnect, for example when another phone connects over Bluetooth.

### D3: presenting the current frame again

Some changes do not alter the picture of the phone. The barrier may then complete with the frame that is already there, so a static screen cannot keep input closed. Only the **pixels** of the frame are reused. The snapshot is always new.

| Change | Current frame |
|---|---|
| First control connection of the session | Allowed |
| Control reconnect with the same backend, automatic or by the user | Allowed |
| Window resize | Allowed |
| DPI change, in place or by a move to another monitor | Allowed |
| New `stream_epoch` or `geometry_revision`, other crop or frame size | New frame needed |
| Other orientation or other device metrics | New frame needed |
| Backend switch; W4 record added or ended | New frame needed. Not part of the ruling. |

**Sequence**, for every change in the table:

1. `GeometryPending` is set, `geometry_epoch` increases, and a pending snapshot is discarded. If the gate was open, ADR-0003 creates one cleanup request. An active gesture is cancelled, and later input of that drag is discarded until a new press.
2. The orchestrator waits until 50 ms passed without another change. Each further change starts step 1 again, but creates no second cleanup request.
3. It computes the new layout from the new viewport, the content rectangle in physical pixels and the new DPI. No value of the old snapshot is copied.
4. The UI presents a frame with this layout and acknowledges it. In a mode that needs a transform, the second orientation reading follows.
5. The new snapshot is created and takes effect as soon as **all** conditions below hold at the same time.
6. Only `GeometryPending` is removed. The other closing causes then decide whether the gate opens.

**Conditions**, all required:

| # | Condition |
|---|---|
| 1 | The acknowledgement names the current session, stream epoch, control epoch and geometry epoch. |
| 2 | Its frame is complete, `Valid`, and from the current stream epoch and geometry revision. It is the requested frame or a newer one, because the UI may already show a newer one on a moving picture. |
| 3 | If any change since the last commit needed a new frame, the frame was received after that change. It counts as "after" only if it arrived after the state had heard of the change ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). **A later resize, DPI change or reconnect does not remove this requirement.** |
| 4 | The stream eligibility is `Full`. `Limited` keeps the rule of three new frames (ADR-0002, point 9). |
| 5 | The viewport can hold the picture. A minimized window cannot. |
| 6 | In a mode that needs a transform: metrics from the current control epoch, and two equal orientation readings taken after the change, one before and one after the presentation (ADR-0005, checks 2 and 5). `Unknown` stays `Ambiguous`. |
| 7 | If an earlier snapshot of the session has metrics or an orientation, the new values are equal. Otherwise the phone has changed, and condition 3 applies. |

`Relative` uses neither orientation nor metrics (ADR-0005, point 8), so conditions 6 and 7 do not apply to it.

**What it never does.** The acknowledgement is its own event and not a received frame. It changes neither the receive time and age of the frame, nor the heartbeat, the liveness timeout or any evidence. `StreamStale` and the dispatch checks of ADR-0002 are unaffected. It does not confirm the target device.

**When it does not complete.**

- The eligibility is lost before the acknowledgement: nothing is committed. Once it is `Full` again, the barrier starts again with a new epoch.
- No acknowledgement after 500 ms: a diagnostic, and `GeometryPending` stays. A matching acknowledgement that arrives later still counts, if all conditions hold then. The orchestrator does not repeat the request by itself.

**Known limits.** A turn from one landscape direction to the other changes no frame size, and its reading can arrive up to 1,000 ms late. If the new picture arrived earlier and then stands still, input stays closed until the screen changes again. This is the safe side.

Before the first control connection nothing reports the orientation. If the phone was turned from one landscape direction to the other before that, without a new frame, only the two fresh readings can show it. They decide the transform, so taps are mapped correctly, but the visible picture can be older than the turn. `[VERIFY_ON_DEVICE]`

### D4: doubt across sessions

- The process holds one doubt outside the session state: origin session, control epoch, sequence, backend kind, time, longest duration of the command, and the affected device.
- The affected device is an opaque in-process reference or "not identified". It is redacted in debug output and never logged.
- While a doubt exists, control stays closed for **every** device, because no device identity is reliable today. This also limits the record to one entry. Mirroring is not affected.
- Stop, restart, reconnect, a new backend, a new control epoch and the passing of time never remove it.

| Path of ADR-0004 | In the original connection | In a later session |
|---|---|---|
| A. Confirmed end | Possible | Not possible. Events of the old connection are discarded. |
| B. Isolated new session | Needs `Verified` and the same backend | The same. No real backend is `Verified` today. |
| C. Confirmed by the user | Possible | Possible after the target was confirmed again. How the user states that this is the affected phone is open until P1B-3. |

After an exit, a crash or a reboot, the doubt is lost, and a second instance of the application does not know it. The current contract cannot close this gap. [ADR-0008](adr/0008-unknown-operation-persistence.md) proposes a solution. It is not accepted, and nothing of it may be implemented.

### CL: cleanup identity

`cleanup_id` identifies the invalidation and `attempt` one call of `release_all()` within it. ADR-0004 allows two calls for one request. With the ID alone, a late success of the first call could hide a button that the old command pressed afterwards. Only a success of the newest attempt removes `ReleasePending`. A late failure of an older attempt has no effect either.

## Implementation policies

| ID | Contract | Interpretation | Rationale | Safety impact | Compatibility impact | Tests | State |
|---|---|---|---|---|---|---|---|
| P-01 | ADR-0004 point 3, ADR-0003 closing causes | A command timeout and a capability change close input through `ControlUnavailable` | The set has no members of their own for them | Closes input | None | RT-03-05, RT-04-06 | Recorded |
| P-02 | ADR-0004 point 5, spec 3.1 | During a doubt or a new validation, control is `Recovering` with a separate reason. Only an automatic reconnect counts as an attempt. | There is no state of its own | Closes input | Enum unchanged | RT-04-05, RT-04-20 | Recorded |
| P-03 | ADR-0006 table, row 9 | "First time" means that control was never `Ready` in this session. Automatic retries stay `Recovering`. | ADR-0006 names this flag as the input | None. Affects the display only. | None | RT-06-01, T07 | Recorded |
| P-04 | RT-06-10, RT-04-12 | Counters are kept apart from the core state. "State unchanged" refers to the core state. | One test wants no change, the other a count | None | Internal | RT-04-12, RT-06-10 | Recorded |
| P-05 | ADR-0004 point 6, spec 1.1 rule 6 | Every result that the actor passes on carries session, epoch and request ID | A closed snapshot without events has no identity | Rejects old results | Internal. No field of `EventSnapshot` changes. | RT-04-12, RT-06-10 | Recorded |
| P-06 | ADR-0004 point 7 | A slot counts as news only if `new_events > 0`. `Disconnected` is final and always counts. | `latest` is returned by every read | Prevents reuse of an old `OperationEnded` | None | RT-04-10, -11, -27 | Recorded |
| P-07 | ADR-0004 point 7, sequence gap | P1B-2 closes input and asks for a new reading. P1B-3 adds the order relative to a running command. | The field exists before RT-04-26 is due | Closes input | None | RT-04-26 (P1B-3) | Recorded |
| P-08 | ADR-0003 logical cleanup, RT-X-03 | A failed cleanup makes control leave `Ready`. The kind of the error decides whether a reconnect may follow. [Details](#p-08-failed-cleanup) | The ADR needs a next epoch but does not say who starts it | `ReleasePending` stays, input stays closed | The failure uses no attempt. Only a started reconnect does. | RT-03-09, RT-X-03, P1B2-P08 | Accepted with constraints |
| P-09 | ADR-0002 point 3 | A stream epoch starts when the sender connects | Otherwise waiting for the iPhone would count as `Dead` after 1 s | None. No input is possible before a frame. | None | RT-02-02, RT-06-03 | Recorded |
| P-10 | Spec T20, ADR-0006 coverage 9 | After `UserStop` the state becomes `Disconnected` when the teardown ends, at the latest after 2 s. [Details](#p-10-stopping) | Two sessions must not use one backend | Input closes at once | No new `SessionState`. The snapshot shows `Stopping` in a field of its own. | RT-03-10, RT-06-09, P1B2-P10 | Accepted with constraints |
| P-11 | ADR-0005 check 4 | The difference of the aspect ratios is relative to the control window. Exactly 2% passes. | The base is not defined | None. A match is never sufficient. | None | RT-05-08 | Recorded |
| P-12 | RT-05-07, ADR-0005 point 3 | The test uses a square window. `Invalid` ranks above `Ambiguous`. | With a phone-shaped window, check 4 fails first | None. Both close absolute input. | None | RT-05-07 | Recorded |
| P-13 | Spec 1.3, SR-10 | State enums and `SessionSnapshot` go to `contracts`. All logic stays in the orchestrator. [Details](#p-13-public-types) | The user interface may depend only on `contracts` | None | Adds public types | Dependency check, P1B2-P13 | Accepted with boundaries |
| P-14 | ADR-0004 point 9, ADR-0005 point 8 | A relative backend ignores the position of a `Scroll`. `Absolute` and `Both` need a `Valid` snapshot for a `Scroll` with a position. | One record says ignore, the other says reject | The position is not used, so it cannot hit a wrong place | None in code | RT-04-15, RT-05-12, P1B2-P14 | **In force** since 2026-12-26, with [ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md) |

### P-08: failed cleanup

`ReleasePending` stays in every row until a matching cleanup of the **newest** control epoch succeeds. The stream is never touched, and no command is sent again.

**What the error decides** (from spec 2.5 and RT-X-03):

| Error of `release_all()` | Control state | Reconnect |
|---|---|---|
| `Timeout`, `Transient`, `TransportLost`, `Cancelled`, `Internal` | `Recovering` | Needed. Exception since 2027-01-01: if the phone is locked for certain and the connection will report the unlock, `Timeout`, `Transient` and `Cancelled` wait for it on the same connection ([ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md)). |
| Kinds that `release_all()` cannot cause, such as `InvalidArgument` | `Recovering`, reported as an internal defect | Needed |
| `DeviceLocked` | `Recovering`, reason "waiting for unlock" | Needed after the unlock. Waiting uses no attempt. |
| `AuthExpired` | `Unauthorized` | None. The user authorizes again. |
| `PermissionDenied` | `Failed` | None. The user corrects it and retries. |
| `HardwareUnsupported`, `ProtocolMismatch`, `UnsupportedOperation` | `Unsupported` | None |

**State transitions.** `n` is the number of automatic starts since the last reset.

| # | Situation | Event | Next control state | `ReleasePending` | `n` | Phase |
|---|---|---|---|---|---|---|
| 1 | `Ready`, gate open | Invalidation | `Ready` | Added | Same | P1B-2 |
| 2 | Cleanup pending | Success of the newest attempt | `Ready` | Removed | Same | P1B-2 |
| 3 | Cleanup pending | Failure, reconnect allowed | `Recovering`, one reconnect needed | Stays | **Same** | P1B-2 |
| 3a | Cleanup pending, the phone is locked for certain | `Timeout`, `Transient` or `Cancelled` | `Recovering`, waits for the unlock on the same connection. After it: the same request, its next attempt, then a check. At most two repetitions for each connection. | Stays | Same | P1B-3, ADR-0031 |
| 4 | Cleanup pending | Failure, reconnect not allowed | As in the table above | Stays | Same | P1B-2 |
| 5 | Reconnect needed | Another failure signal of the same connection | No change, still one reconnect | Stays | Same | P1B-2 |
| 6 | Reconnect needed | Delay, window and cooldown have passed | `Recovering`, new control epoch | Stays | **+1** | P1B-3 |
| 7 | New epoch connected | Its own cleanup succeeds, then the health check passes | `Ready` | Removed | Same | P1B-2 |
| 8 | New epoch connected | Its own cleanup fails | As row 3 or 4 | Stays | Same | P1B-2 |
| 9 | Fifth start failed | — | `Recovering`, 30 s cooldown, second cycle | Stays | Next cycle | P1B-3 |
| 10 | Tenth start failed | — | `Failed` until the user retries | Stays | — | P1B-3 |
| 11 | Any | Result of an older session, epoch, ID or attempt | No change, counted as `REC-002` | Stays | Same | P1B-2 |
| 12 | In doubt | The first cleanup fails | Unchanged. ADR-0004 decides when the connection is rebuilt, and that start counts once. | Stays | Same | P1B-3 |
| 12a | In doubt, and the end was reported on this connection | The release after the report fails with `Timeout`, `Transient`, `Cancelled` or `DeviceLocked` | Unchanged. After a new good check or a reported unlock: the same request, its next attempt, then a check. At most two repetitions for each connection, together with row 3a. | Stays | Same | P1B-3, ADR-0033 |

P1B-2 only records that one reconnect is needed. The scheduler of P1B-3 starts it, and the start is the only place that increases `n`. Without the scheduler, control simply stays closed.

**No endless loop.** If the cleanup keeps failing, or control is never `Ready` for 30 s, recovery ends in `Failed` after ten starts. If control was `Ready` for 30 s before each failure, ADR-0006 resets the count. The recoveries are then limited in rate, to five starts in 60 s, but not in number. Each of them follows a confirmed cleanup and 30 s of normal work. We keep the rule of ADR-0006.

### P-10: stopping

The lifecycle is separate from the `SessionState` of ADR-0006 and gets no value there:

| Lifecycle | `SessionState` | Entered by | Accepts |
|---|---|---|---|
| `Stopped` | Always `Disconnected` | Program start, end of the teardown | `Start` |
| `Running` | Rows 2 to 10 of ADR-0006 | `Start` | Everything |
| `Stopping` | Still rows 2 to 10 | First `UserStop` | Results of the teardown. `Start` is refused. |

This fits ADR-0006: its flag "session was started" is true for `Running` and `Stopping`, the derivation does not change, and nothing assigns a `SessionState`. During `Stopping` the derived value can be `Active` or `Discovering`, so a user interface shows the lifecycle first.

**The gate needs the lifecycle.** The gate is open only if the set of closing causes is empty **and** the lifecycle is `Running`. With the set alone, a stream that recovers during the teardown could open the gate again. This only adds a restriction to ADR-0003. The displayed value is `Closed`.

| Time after the first `UserStop` | Step |
|---|---|
| 0 ms | Lifecycle `Stopping`, gate closed. Waiting commands are recorded as `NotSent`. Scheduled reconnects of stream and control are removed, with their timers. A running command is dropped and recorded as ADR-0004 requires. |
| Until 1,000 ms | `release_all()`, if one is needed or already runs |
| Then up to 800 ms | `disconnect()`. The stream is stopped in parallel. |
| As soon as all of this ended | `Stopped`, `Disconnected` |
| 2,000 ms | `Stopped`, `Disconnected`, even if something never answered |

- The deadline is computed once, from the injected clock. Another `UserStop` has no effect and does not move it.
- `CTL-002` is reported exactly when `ReleasePending` is still set at the end. A mirror-only session has no cleanup and never reports it.
- An `Unknown` command stays in doubt after the stop (D4).
- Results that arrive later carry the old session and are discarded. A backend object that did not answer is never used again.
- P1B-2 implements the lifecycle, the deadline and the effects. P1B-3 implements the actor that drops calls and applies their limits.

### P-13: public types

Smallest set for P1B-2. The first four enums are copied from spec 3.1 without a change.

```rust
pub enum SessionState { /* 8 values */ }
pub enum StreamState { /* 7 values */ }
pub enum ControlState { /* 8 values */ }
pub enum InputGate { /* 7 values */ }

pub enum StreamEligibility { Full, Limited, Closed }              // ADR-0002
pub enum DisplayAvailability { Showing, ShowingOld, NotShowing }  // ADR-0002
pub enum Orientation { Portrait, PortraitUpsideDown, LandscapeLeft, LandscapeRight, Unknown }
pub enum Reliability { Verified, Reported, Inferred, None }       // both ADR-0005

pub enum SessionLifecycle { Stopped, Running, Stopping }
pub enum RecoveryReason { Reconnecting, WaitingForUnlock, UnknownOperation }

/// What a session looked like at one moment.
pub struct SessionSnapshot {
    pub session_id: u128,
    /// Increases with every visible change of this session.
    pub revision: u64,
    pub lifecycle: SessionLifecycle,
    /// Summary for the user. Permits nothing.
    pub state: SessionState,
    pub presentation: PresentationStatus,
    pub control: ControlStatus,
}

pub struct PresentationStatus {
    pub stream: StreamState,
    pub display: DisplayAvailability,
}

pub struct ControlStatus {
    pub state: ControlState,
    pub recovery: Option<RecoveryReason>,
    pub gate: InputGate,
    pub stream_eligibility: StreamEligibility,
    /// The transform is `Valid`, so commands with a position are possible.
    pub absolute_input: bool,
}
```

- **Read-only.** The orchestrator hands out copies. No event of the reducer takes a snapshot, so changing a copy changes nothing else.
- **No permission.** An open gate in a snapshot is information. Every command is checked again at dispatch.
- **Redaction.** The types hold no device reference, address, position, text or key. `Debug` leaves out `session_id`, as `CommandEnvelope` does.
- **`recovery`** is needed because the displayed gate shows only the first cause. A locked phone with a failed cleanup would otherwise only show `ReleasePending`.
- **Not public now:** the set of closing causes, epochs, retry counters, the doubt, `GeometrySnapshot`, effects, and the request and acknowledgement of the barrier. The renderer in P2 may need the last two in `contracts`.

| Crate | Holds |
|---|---|
| `contracts` | The types above, checks of single values, redacted `Debug` |
| `orchestrator` | Reducer, session derivation, gate policy, cleanup, recovery, geometry, effects |
| Neither of them | Backend implementations, Windows APIs, an async runtime, user interface, real side effects |

```mermaid
flowchart BT
    coord --> contracts
    control --> contracts
    stream["stream (P2)"] --> contracts
    diag["diag (P1B-4)"] --> contracts
    ui["ui (P5)"] --> contracts
    orchestrator --> contracts
    orchestrator --> coord
    orchestrator --> control
    orchestrator -.-> stream
    orchestrator -.-> diag
    adapters["adapters (P2, P4)"] --> control
    adapters --> stream
    adapters --> diag
    app["desktop bootstrap (P5)"] --> ui
    app --> orchestrator
    app --> adapters
```

Rule in `scripts/check-dependencies.sh`: `mirrorbridge-orchestrator: mirrorbridge-contracts mirrorbridge-control mirrorbridge-coord`. The list of forbidden platform and runtime crates applies to it as well.

## Open questions for the maintainer

| Question | Recommendation | Until decided | Needed before |
|---|---|---|---|
| May the cleanup of a **new** backend remove a `ReleasePending` that the old backend left? ADR-0003 allows it today, but the new backend cannot release a button that the old one still holds. Test B6 covers only one backend. | No. [ADR-0012](adr/0012-release-ownership.md), accepted on 2026-12-30 | Until step S6 of P1B-3, ADR-0003 applied. Only the mock can switch backends. | A second real backend |
| How does the user state in path C, in a later session, that this is the affected phone? | [ADR-0013](adr/0013-user-confirmed-recovery.md), accepted on 2026-12-30 | Until step S6 of P1B-3, no doubt ended in a later session | P1B-3 |
| What does a late answer to a probe change besides the reopening? ADR-0002, points 2 and 7 differ if point 7 is read literally. | Points 2 to 4 apply. [ADR-0011](adr/0011-late-probe-answers.md) was accepted with this answer on 2026-12-27. | As recommended | P1B-3 |
| Accept [ADR-0008](adr/0008-unknown-operation-persistence.md) about the doubt after a restart? | Decide after its open points are tested | The gap after a restart or crash remains | A real backend is used |

## Details found during the implementation

They fill gaps, always on the closed side, and change no accepted record.

| Case | Behavior |
|---|---|
| Health check without a statement about the lock | Ends a lock only after an unlock was reported |
| Capabilities in a reading are older than the ones already seen | Counts as a transient failure of the reading |
| Backend with a transform whose first reading has no metrics | Not `Ready`. P1B-3 reads again. |
| A command replaced another one that still runs | The running one is dropped and becomes a doubt. The admission normally prevents this. |
| `CancelGesture` while the gate is closed | Refused like every other command. The release already ends all gestures. |
| Same target selected again | No effect |
| Frame with a receive time in the future | No evidence |
| Frame with a newer ID and an older geometry revision, after the snapshot was committed | Evidence for the transport. Ends the snapshot and starts the barrier (CR-10). |
| Probe from an earlier closure of the input | Counts as sent before the current closure (CR-11) |

## KI-18: who owns a pending release

**Decided and fixed.** ADR-0012 was accepted on 2026-12-30, and [step S6 of P1B-3](phase-1b3-s6-design.md) implements it. The test has a new name and the opposite expectation: `ro_01_the_new_backend_does_not_end_what_the_old_one_owes`. The text below is the analysis of P1B-2.

**Scenario.** Backend A holds a button. The user switches to backend B. The release of A times out, so `ReleasePending` stays. B connects, its own `release_all()` succeeds, and `ReleasePending` ends, because ADR-0003 asks only for a success in the newest control epoch. Input can open, although A never confirmed that its button is up. The test `ki_18_the_new_backend_ends_the_request_of_the_old_one` in `crates/orchestrator/tests/cleanup.rs` reproduces it. It documents the behavior and does not approve it.

**What the state knows.** It records which target and control epoch a pending release belongs to (`State::release_owner`). The rule of ADR-0003 does not look at it, so it is only information today.

| Option | Safety | Cost |
|---|---|---|
| 1. Keep ADR-0003 | A button of A can stay pressed. With BLE HID the phone may end it when the link drops (B6, `UNVERIFIED`), with WDA nothing is known. | None |
| 2. One debt for each backend kind. A success ends only the debt of the backend that caused it. | Closes the gap. Input of B stays closed until A connects again and releases. | A small fixed list, one entry for each kind. Needs a way back if A never returns. |
| 3. As 2, and the user can confirm that nothing is pressed, as in path C of ADR-0004 | As 2, with a way out | A question in the user interface |
| 4. Forbid a switch while a release is pending | Closes the gap, but a broken backend blocks the change to a working one | Small |

**Proposal.** The maintainer approved the direction of option 3 on 2026-12-26. [ADR-0012](adr/0012-release-ownership.md) develops it. It binds the release to the exact target instead of the backend kind, and needs only one entry. It was accepted on 2026-12-30.
