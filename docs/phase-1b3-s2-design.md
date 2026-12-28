# Phase 1B-3, step S2: command queue, coalescing and dispatch policy

Design record of the second step of [P1B-3](phase-1b3-plan.md), authorized on 2026-12-27 (Master Task 007.2). It implements the specification, sections 3.7 and 3.8, [ADR-0002](adr/0002-static-screen-liveness.md) point 6 (D1 to D5), [ADR-0003](adr/0003-input-gate-and-release.md), [ADR-0004](adr/0004-control-contract-amendments.md) and [ADR-0010](adr/0010-scroll-position-by-coordinate-mode.md) in the reducer, and changes none of them. All results come from virtual time, a scripted backend and the mock. All times and limits are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

Not part of S2: an actor, an executor, a timer, the heartbeat, the delays and budgets of reconnects, and every way out of a doubt.

## 1. Queue architecture

The queue belongs to the state of the session. It is not a task or a thread. `reduce` is the only code that changes it, so one state, one event and one time always give the same queue, results and effects.

| Part | Owner | Contents |
|---|---|---|
| `queue.rs` | Orchestrator | Entries in order, the wait for a probe, marks of lost movements and modifiers, and rules that need only a command or the queue |
| `coalesce.rs` | Orchestrator | Whether two commands mean the same as one |
| `pace.rs` | Orchestrator | The next slot of the dispatch rate |
| `reducer/dispatch.rs` | Orchestrator | Submission, the consequences of a lost command, the decision, the dispatch |
| `CommandValidator` | `control` | What is pressed after the commands that were sent. Used here, not repeated. |

`control` does not know the orchestrator. The mock contains no rule of the queue, so it cannot hide a mistake of the queue.

The public interface of the step:

| Item | Purpose | Rules | On failure |
|---|---|---|---|
| `Event::Command { stream_epoch, input_id, envelope }` | The window submits a command | `input_id` starts at 1 and increases within a session. The sequence in the envelope is 0. | A result with the reason. A repeated number is only counted as `ignored`, and a command of a session that is not known only as `stale`. |
| `State::results()` | What this transition decided about submitted commands | One result for each command in its whole life: `Dispatched`, `MergedInto` or `NotSent`. It names the command by session and `input_id` (`InputIdentity`). At most 65. | — |
| `Effect::Dispatch(identity)`, `State::outgoing()` | The order to start the I/O, and the command for it | At most one in a transition. The state has recorded the dispatch already. | The executor reports a `Delivery` |
| `State::queued()` | The waiting commands, for a diagnosis | Read only | — |
| `State::awaits_evidence_until()` | The limit of the wait for a probe | Read only | — |
| `Refusal` | Six new reasons: `QueueFull`, `Evicted`, `TooLarge`, `TooManyKeys`, `GestureEnded`, `NoRecentEvidence` | Each proves that nothing was handed to the backend | — |
| `State::without_merging()` | Turns coalescing off, to compare the results | Only with `test-fixtures` | Does not compile in a product |
| `merge_relative` | Adds two movements | Exact | `None`, if the sum does not fit |
| In `control`: `CommandValidator::check_gestures`, `is_active`, `is_finger_down` | Ask the existing books of the validator what is pressed | Read only | — |

No frozen contract changes. `ControlEvent::CommandDispatched` of P1B-2 now exists only for tests. No product code can record a dispatch that the queue did not decide.

## 2. Command lifecycle

```mermaid
stateDiagram-v2
    [*] --> Refused: old number, closed gate, unsupported, no place
    [*] --> Waiting: submitted
    [*] --> Merged: a neighbor means the same
    Waiting --> Merged: a newer position replaces it
    Waiting --> WaitsForProbe: first in the queue, evidence too old
    WaitsForProbe --> Waiting: evidence arrived
    Waiting --> Refused: deadline, closed gate, evicted, lost gesture
    WaitsForProbe --> Refused: deadline or 250 ms, closed gate
    Waiting --> Running: Dispatch
    WaitsForProbe --> Running: Dispatch
    Running --> [*]: NotSent, Submitted, BackendAcknowledged
    Running --> Doubt: Unknown
```

- `Refused` is `NotSent` with its reason. It is final. A command never waits again, and nothing is ever sent twice.
- A command whose I/O may have begun is never `NotSent` because of this step. Only the backend can prove that (KI-14 stays conservative). `Unknown` stays `Unknown` and closes input.
- When the gate closes for any reason, every waiting command becomes `NotSent(GateClosed)` in the same transition. That covers `UserStop`, a new session, a new stream, control or geometry epoch, a new capability revision, another backend, another target, a lock, a lost authorization and an unknown command. Nothing waits while the gate is closed, so nothing can survive.

## 3. Dispatch decision table

The decision runs at most once in a transition, after the event, and only while the gate is open. The first row that fits wins.

| # | Situation | Decision |
|---|---|---|
| 1 | The queue is empty, a command is running, or the next slot has not begun | `Idle` |
| 2 | The first command fails `admit`: identity, gate, deadline, created before the opening, geometry, abilities, gesture (ADR-0002, D1, D2, D3, D5) | `Reject`, then decide again |
| 3 | It starts no new effect: a movement, an end or a cancellation | `Dispatch` |
| 4 | The receiver takes no requests for probes | `Dispatch`. D3 has checked all evidence that such a receiver can give. |
| 5 | Its wait for a probe is over without an answer in time | `Reject` with `NoRecentEvidence` |
| 6 | The newest evidence is less than 250 ms old (D4) | `Dispatch` |
| 7 | Something that is pressed on the phone has its end in the queue | `Dispatch` that end, or first the movements of its gesture |
| 8 | Otherwise | `Wait` for a probe |

- D1, a new evaluation of the stream, runs in every transition and not only after 100 ms. This is stricter than the ADR.
- `CleanupRequired` is the consequence of a lost command and not a choice of the table, see [section 9](#9-cleanup-interaction).
- The frozen guard is unchanged and runs in row 2. The checks at submission are earlier copies of it and never replace it.

## 4. Coalescing rules

| Commands | Result | Which number goes on |
|---|---|---|
| Two `MoveRelative` | Checked sum | The older one |
| Two `Scroll`, no axis turns around, same position (ADR-0010: a relative backend ignores the position) | Checked sum | The older one |
| Two `Touch` movements of the same finger | The newer position | The newer one |
| Everything else | Two entries | — |

- Only neighbors are merged. Movements of other fingers of the same gesture may stand between two positions, because fingers move at the same time.
- Both commands need the same session, stream epoch, control epoch, geometry epoch, capability revision and gesture. The first five are always equal within the queue, because a change empties it.
- A sum that does not fit into 32 bits is not merged. The queue then has two entries whose sum is exact. Nothing is saturated or cut off.
- Merging happens before a sequence is given, so a sequence never disappears.
- The range of one HID report is smaller than 32 bits. Splitting a command into reports belongs to the backend (P4A).

## 5. Rate limiting algorithm

The rate is `min(120, max_event_rate_hz)`. A rate of 0 refuses every command with `UnsupportedOperation`.

A slot lasts 1,000,000 / rate microseconds, which is no whole number for 120 Hz. `Pace` keeps the start of the next slot as whole microseconds and a remainder in units of 1/rate, so no error adds up. A command starts at the first whole microsecond of its slot. One dispatch records `max(now, slot) + 1/rate`:

- Under a constant load, 120 commands take exactly one second, for ever.
- After a pause, the next slot counts from the dispatch and not from the old slot. There is no burst to catch up. In every window, n intervals last at least n / rate.
- If the rate changes, the next slot counts from the last dispatch with the new rate, rounded up.
- A sum beyond `u64::MAX` gives no slot, and nothing is sent.
- A cleanup needs no slot. A new connection starts with a free one.

## 6. Deadline ownership

The core owns the deadline: `min(deadline of the caller, created + time to live)`. A caller can only make it shorter. A command that was created in the future is refused.

| Command | Time to live |
|---|---|
| Movement | 50 ms (specification) |
| Tap (specification), and every other command | 200 ms |
| Text, clipboard | 1,000 ms. They refer to no position on the picture. |

- A command is over at exactly its deadline. This is a deadline of the reducer, so it does not depend on the moment at which somebody looks.
- A sum has the earliest deadline of its parts. It may lose a part early, but never sends an expired distance. A newer position has its own deadline and its own displacement.
- Nothing moves a deadline: not merging, splitting, waiting for a probe, for the rate, for the backend or behind another command.

## 7. Probe waiting state machine

| State of the wait | Event | Next |
|---|---|---|
| None | The first command needs evidence | Waiting until `min(deadline, now + 250 ms)`. If no probe is on its way, `SendProbe` once. |
| Waiting | `ProbeAnswered` or a fresh frame, less than 250 ms old by the time of its **sending** or arrival | Satisfied. All checks run again, then the command goes out in its slot. |
| Waiting | The limit | `NotSent`. A later answer finds nothing. |
| Waiting | The gate closes | `NotSent` |
| Satisfied | The evidence becomes too old before a slot or the backend is free | A new probe, but never a longer limit |

- The wait belongs to the queue and not to a command, so there is one. Ten taps use one probe. They wait in order, and each keeps its own deadline.
- A probe is on its way if it is requested, or was sent less than 250 ms ago. A periodic one is shared. The request sets the periodic schedule back, so both never ask twice.
- `ProbeSent` proves nothing. Only an answer counts, with the age of its sending. Only a report of the real sending starts that age.
- E2 alone, or no evidence at all: no wait is possible. D3 decides, as the ADR says for receivers that cannot be asked. A periodic message never counts as a fresh answer.

**At most four unanswered probes.** S1 proved the bound for the periodic schedule. With requests on demand it still holds:

1. A request on demand needs an open gate and no probe on its way. So it comes at least 250 ms after the last sending, and that probe was answered, or the transport is `Slow`.
2. `Slow` closes the gate in the same transition, before the queue decides. So the last probe was answered.
3. Therefore every unanswered probe except the newest one was followed by a periodic one, at least 500 ms later. An on-demand probe adds nothing to the number of unanswered ones. It takes the place of the next periodic one.
4. Four unanswered ones cover at least 1,500 ms between the first and the fourth, and a fifth comes after at least 2,000 ms. At that age an answer is of no use, so the oldest one can be forgotten.

`probes.rs` and `probe_properties.rs` test the bound, and every property of this step runs with requests on demand, late answers and lost answers.

## 8. Overflow policy

| What counts | Limit |
|---|---|
| Waiting commands, including those that wait for a probe and both parts of a sum that does not fit | 64 |
| Text, clipboard contents and contacts of all of them | 64 KiB, for the contents and for the memory that the queue owns for them |
| Pressed keys, on the phone and waiting | 32 |
| The running command | 1, not part of the 64 |

A command can arrive with a large buffer around a small text. The queue counts the contents, so it also gives up the spare memory when it takes the command (CR-13). Nothing of the contents changes. A command without variable data costs nothing.

A merged command has no entry of its own. When the queue is full:

1. Merge, if the rules allow it. This needs no place.
2. If only the number is in the way, drop one movement that nobody needs: a free relative movement that no waiting or new command was aimed with, or the position of a finger that a later one replaces. It gets `NotSent(Evicted)`. A distance within a drag is never dropped.
3. Otherwise the new command gets `NotSent(QueueFull)`, and [section 9](#9-cleanup-interaction) decides what follows from its loss.

`ReleaseAll` and a cleanup never need a place.

## 9. Cleanup interaction

A command that is never sent has consequences for later ones. `Step::lose` is the only place that decides about them.

| Lost | On the phone | Consequence |
|---|---|---|
| Press or key-down | Nothing | The rest of the gesture or key is not sent. No cleanup. |
| End (`Up`, key-up, cancellation) | Its start waits | The start is not sent either. No cleanup. |
| End | Held | One cleanup by ADR-0003, and input closes |
| Position of a finger | Held | A later position replaces it. Without one before the `Up`, one cleanup. |
| Distance of a drag | Held | It can never end normally. At its `Up`, one cleanup. |
| Distance of a drag | Its press waits | Nothing of the drag is sent |
| Free or drag distance | — | A press or scroll that waits behind it was aimed with it, and is not sent |
| Press of a modifier | Not held | Nothing new starts until the user releases the modifier or presses it again. The letter of a lost `Ctrl` must not arrive alone. |
| Release of a modifier | — | Commands that were meant with it do not run after it |
| Backend proves `NotSent` for a press or an end | Unknown to the state | One cleanup, because the books are wrong |

- `CancelGesture` goes to the front, and the waiting rest of its gesture is dropped.
- An end passes a command that waits for a probe, and takes the movements of its gesture along. It never passes its own press. It still needs the running command to end and a slot of at most 1/rate.
- A cleanup needs neither a place, a slot nor evidence. Several reasons in one transition give one request.
- An `Up` from before a closure cannot reach a new session. It was created before the opening, or has old numbers.

## 10. Identity and sequence rules

1. The envelope arrives with sequence 0. Another value is refused.
2. After merging and after every check, the command gets `last_sequence + 1`.
3. The state records identity, gesture, keys, slot and the running command.
4. Only then `Effect::Dispatch` is returned. An executor cannot start I/O that the state does not know.
5. `last_sequence` starts at 0 for each control epoch, so the first command has 1.
6. At `u64::MAX`, input closes for the life of the process. A number never comes back.

A repeated `input_id` changes nothing and has no second result. Its first result, if it is already there, stays true.

**Every result names its session** (CR-12), because each session counts its inputs from 1. Four identities exist, and none stands for another one:

| Identity | Fields | Names |
|---|---|---|
| Input (`InputIdentity`) | Session, `input_id` | What the window submitted. In every result, also in `MergedInto`. |
| Dispatch (`CommandIdentity`) | Session, epochs, sequence, gesture | One I/O operation |
| Delivery | Session, control epoch, sequence | The answer to that operation |
| Cleanup | Session, control epoch, `cleanup_id`, attempt | One call of `release_all()` |

| A late command | Result |
|---|---|
| Of the running session, new number | As decided |
| Of the running session, repeated number | None, `ignored` |
| Of the last session, new number | `NotSent(StaleSession)`, once |
| Of the last session, repeated number | None, `stale`. It could have been sent, so "not sent" could be wrong. |
| Of an older or unknown session | None, `stale` |

For the last row the core could only guess. The window knows the rule instead: **if a session ended and a command of it has no result, it was never sent.** The memory for this is one number, the last `input_id` of the last session, and no list.

## 11. Resource bound proof

| Bound | Why |
|---|---|
| ≤ 64 entries, ≤ 64 KiB | `push` is called only after `has_room`, or after a removal of the same finger's position with the same size |
| ≤ 65 results in a transition | Each of the ≤ 64 entries gets one result when it leaves, and the event submits at most one command |
| ≤ 1 dispatch in a transition | `dispatch` returns after `send`, and runs only in the last step of a transition |
| ≤ 1 request for a probe in a transition | A second one needs that no probe is requested |
| ≤ 16 effects in a transition | Entries become results and not effects. A full queue adds nothing to the effects of a closure. The effects of S2 are the one dispatch, which excludes a release and a stop. |
| The decision ends | Every round except the last one removes an entry, so at most 65 rounds |
| Marks of lost movements | Only for gestures that are open. The validator allows one pointer and one touch gesture, and `max_contacts` fingers. |
| Memory of the variable data | `push` gives up spare capacity. `outgoing()` takes the same buffer. The bound is for what the state owns, see the [memory table](performance-baseline.md#memory). The event itself belongs to its sender, and is freed before `reduce` returns. |
| No history | Results and the outgoing command are replaced by the next transition |

`MAX_EFFECTS` stays 16. A release build does not cut anything off and does not count, so Debug and Release do the same. The property tests check the number after every transition.

The worst case of a full queue is in the [performance baseline](performance-baseline.md#memory).

A transition can have several deadlines at once. Processing them costs time that grows with the square of the number of waiting commands, and that number is at most 64. The measured worst case is there too.

## 12. S3 integration contract

What the actor and the executor of S3 must do. Step S3 does it, see its [record](phase-1b3-s3-design.md).

| Requirement | Reason |
|---|---|
| Take the command from `State::outgoing()` in the same turn as `Effect::Dispatch`, and hand it over at most once | The next transition replaces it |
| Return `CommandFinished` with the same sequence for every dispatch | Only one command runs. Without a result, everything waits, also a release (KI-19). |
| Report `NotSent` only with a proof. A dropped future is `Unknown`. | KI-14 |
| Report `ProbeSent` after the real sending, with its time | An earlier time would make old evidence look new |
| Read all events first and the clock after them | An event with a time in the future is refused |
| Wake up at `next_deadline()`, with an error below 50 ms in total: timer resolution, scheduler, events in the queue, and the running transition | A loop that looks only every 100 ms closes input after up to 950 ms instead of 850 ms, found in S1. The rate limit loses throughput with every late wake-up. |
| Perform the effects in order. An effect of an old epoch is performed only if it releases or stops something. | The transition already removes requests to a stream that is gone, see the [matrix](#effect-validity-matrix). A `ReadGeometry` or `PresentGeometry` of an old request can remain. It must not delay a `Release`. |
| Never call `reduce` once for each of several events that are ready together | A command could be dispatched between them, see the [S3 design](phase-1b3-s3-design.md#6-simultaneous-ready-events) |
| Limit the bytes in the inbox, before a command becomes an event | The core cannot refuse memory that already exists (CR-13) |
| Read every result, and tell the window about `NotSent` | The window has to show that a tap was not sent |
| The window sends a key-down again only if the user presses again | The core forgets a lost modifier when the gate closes |

Whether 850 ms are possible on Windows is `UNVERIFIED` `[VERIFY_ON_DEVICE]`.

**Same moment.** A deadline comes before an event with the same time, but a dispatch comes only after the event. `UserStop`, a closure, a geometry change or a disconnect at the moment of a dispatch therefore wins. A command whose deadline equals the time of an answer is over. S1 had one defect here: a probe that became due together with `UserStop` left a `SendProbe` for a stopping receiver. It is fixed. The tests cover the combinations of the task in `simultaneous.rs`, `dispatch.rs` and `probes.rs`. This is no proof for every possible pair, and the random tests do not aim at equal times.

## 13. Known limitations

- **Slow answers on a quiet screen (KI-23).** A movement lives for 50 ms. If a press waits for a probe for about as long, the drag fails, see the [simulation](#simulated-round-trips-ki-23). The maintainer decided on 2026-12-27 to keep the 50 ms and D4, and to measure in M4.
- **A click after a lost movement is not sent.** This is the careful choice. Sending it would hit another place.
- **Only what waits is protected.** A press that is submitted after the loss of a movement is sent. The window knew the result by then.
- **A gesture is one thing.** If the end of one finger is lost, the whole gesture is released, although another finger could go on.
- **A running command that never ends** blocks everything, including the release (KI-19).
- **A modifier that is still held when the gate closes** is not pressed again by the core.
- **Continuous touch.** KI-15 is open. The rules for fingers exist and are tested, but no backend may use them before the maintainer decides.
- **D4 for a receiver with a schedule of its own** cannot wait, because nobody can be asked. Unit tests cover it, the random tests do not.
- **A full state is not the whole memory.** The bound does not cover the event that the caller built.
- Nothing here was tested with an iPhone, a receiver, a window or a real clock.

## 14. Test traceability

| Contract | Test | Result |
|---|---|---|
| RT-02-07, -14, -16, -17, -18, -19, -20, -21, RT-03-04, -05 | `dispatch.rs`, `rt_…` with the same number | PASS, simulated |
| P1B2-D3-13 | `dispatch.rs`: `p1b2_d3_13_…` | PASS, simulated |
| 64 commands and a closure at once | `dispatch.rs`: `a_full_queue_empties_in_one_transition` | PASS, simulated |
| Simultaneous events | `dispatch.rs`: `an_event_that_forbids_…`, `a_stop_comes_before_…`, `a_deadline_comes_before_…`, `several_reasons_…`; `simultaneous.rs`; `probes.rs`: `several_deadlines_…` | PASS, simulated |
| Boundaries | `queue.rs`, 41 test functions | PASS, simulated |
| Review findings | `queue_review.rs`, 27 test functions | PASS, simulated |
| External review, CR-12 to CR-14 | `external_review.rs`, 24 test functions | PASS, simulated |
| P13 to P15 | `review_properties.rs` | PASS, simulated |
| KI-23 | `simulated_round_trips.rs`, 2 test functions | A simulation, no evidence for M4 |
| P1 to P12, long sequences, replay, fast mouse | `queue_properties.rs` | PASS, simulated |

The [test matrix](testing-matrix.md#contracts-of-p1b-3-step-s2) lists the contracts, and [testing.md](testing.md#tests-of-p1b-3-step-s2) the numbers.

### Generator and judge

Each case has a random receiver (E1 on request, E1 and E2, E2, none), coordinate mode and rate, and 1 to 16 steps. A step is a command of any kind, a burst of up to 79, a whole drag or touch gesture, a chord, time, a new round trip, a new speed of the backend, a delivery, a fault or a recovery. 1 of about 10 commands has a mistake: an old or future creation, a short deadline, a wrong epoch, or a repeated number.

The judge keeps its own books about the user and the phone. It uses only the events and the results, and checks every rule after every transition, whatever the property is about:

| Property | Judged from |
|---|---|
| P1 at most 64 commands and 64 KiB | Commands without a result |
| P2 nothing expired is sent | Its own table of times |
| P3 nothing from before a closure | A count of closures at submission |
| P4 only equal neighbors are merged | Both commands and everything between them |
| P5 no distance is lost | Sum of the sources, all distances of a drag, and no press behind a lost one |
| P6 the last position comes before the `Up` | Movements since the press |
| P7 scrolls keep sum, direction and position | Sources |
| P8 one result for each command, one command at a time | Open commands, running command |
| P9 a wait moves no deadline | Deadline in the sent command |
| P10 nothing stays pressed, and no cleanup without a reason | Pressed parts, the modifiers under the user's fingers, deliveries |
| P11 the rate holds in every window | Times of the last 125 dispatches |
| P12 the same events give the same trace, also for a loop that looks more often | Three runs |

Each property counts how often its own subject occurred, and fails if that is too rare. `proptest` makes a failing case as small as possible. To run it again:

```sh
cargo test -p mirrorbridge-orchestrator --test queue_properties -- --nocapture
QUEUE_SEED=1 QUEUE_CASES=1000 cargo test -p mirrorbridge-orchestrator --test queue_properties
```

### Defects found and fixed in this step

Two AI contexts that had not written the code reviewed it, read only, in the rounds A to F. **This is an AI review and no human review.** It found no P0. The judge became stricter because of it, and found five more.

| ID | Severity | Defect | Found by |
|---|---|---|---|
| S1 | P2 | `SendProbe` in the transition of a stop | Test of simultaneous events |
| — | P1 | A finger that went up and down again hid the lost position | Long random run |
| CR2-01 | P1 | `Debug` showed the size of the waiting text and the modifiers | Review |
| CR2-02 | P1 | An end passed its own waiting press and cancelled a healthy gesture | Review |
| CR2-03 | P1 | A click was sent although the movement that aimed it had expired | Review |
| CR2-04 | P1 | A drag that had lost distance ended normally at another place | Review |
| CR2-05 | P1 | Marks of lost movements could grow without limit | Review |
| CR2-06 | P2 | A mark survived its gesture | Review |
| CR2-07 | P2 | A letter was sent without its lost modifier | Review |
| CR2-08 | P2 | Overtaking divided a gesture of two fingers | Review |
| CR2-09 | P2 | A repeated number got a second, contradicting result | Review |
| CR2-10, -11 | P3 | The limit of effects and the first `input_id` were not documented | Review |
| CR2-12 | P1 | A click was sent behind a drag that was lost as a whole | Judge |
| CR2-13 | P1 | A movement made place for the scroll that it had aimed | Judge |
| CR2-14 | P3 | A lost key-up caused a cleanup although an earlier key-up was waiting | Judge |
| CR2-15 | P1 | A waiting `Up` removed the mark of a lost distance | Judge |
| CR2-16 | P3 | A mark survived the lost press of its finger, so the next press of that finger caused a cleanup without need | Judge, with another seed |

Each has a test that failed before its fix: `queue_review.rs` with the same number, `dispatch.rs` for the finger, and `simultaneous.rs` for S1. For CR2-12 to -16, the failing case came from the random tests.

## 15. External review of 2026-12-27

Master Task 007.2.1 named three candidates. Each was first reproduced with the unmodified code at `db5ff5b`. All three are real. The fixes change no accepted record and no frozen interface.

| ID | Verdict | Severity | Before | After |
|---|---|---|---|---|
| CR-12 | Confirmed defect, for results only. The queue of a new session was never damaged. | P2 | A command of an ended session that arrived again got `NotSent(StaleSession)` each time, although it had been sent. The result had only an `input_id`, so it looked like command 1 of the new session. | Every result names its session. One result for each command, also across sessions. |
| CR-13 | Confirmed defect | P2 | The limit counted the length, and the new state kept the capacity. One byte in a buffer of 1 MiB kept 1,049,216 bytes in the queue. | 641 bytes. Contents, order and limits are the same. |
| CR-14 | Confirmed for periodic probes. Not reproducible for probes on request, because they are requested only in the last moment. | P2 | A probe that was due together with `TransportClosed`, `Fatal` or a pause of 2,000 ms stayed in the effects | Removed at the end of the transition |
| — | Confirmed defect, same cause as CR-14, found while tracing it | P2 | `RebuildDecoder` and `RebuildRenderer` stayed too, also together with `UserStop` | Removed in the same way |
| — | Integration risk, no change | — | An old `ReadGeometry` or `PresentGeometry` can stay after several deadlines. Both change nothing, and their answers are stale. | A rule for S3 in [section 12](#12-s3-integration-contract) |
| — | Integration risk, no change | — | One call of `reduce` for each ready event can dispatch between them | Analyzed in the [S3 design](phase-1b3-s3-design.md#6-simultaneous-ready-events) |

Two older tests had recorded defects and now expect the opposite: `queue.rs`, `a_foreign_command_changes_nothing`, for a session that nobody knows (CR-12), and `probes.rs`, `a_long_jump_requests_one_probe`, for a pause over 2,000 ms (CR-14). The judge of the random tests changed for the first of them, and with it the hash of the long replay. A comparison of all its transitions is in [testing.md](testing.md#tests-of-the-external-review). All other changes to existing tests follow the new type of the result.

### Effect validity matrix

Whether an effect may leave a transition, by the state **at its end**. "Stopped" means that `UserStop` was processed and the session still runs down. After the end of a session nothing is created.

| Effect | Input closed, stream connected | Stream `Recovering` | Stream `Failed` | Stopped | How it is ensured |
|---|---|---|---|---|---|
| `Dispatch` | No | No | No | No | Only the last moment, only with an open gate |
| `SendProbe` | **Yes.** Its answer can reopen input. | No | No | No | Filter: phase, epoch and probe ID |
| `RebuildDecoder`, `RebuildRenderer` | Yes | No | No | No | Filter: phase and epoch |
| `StartReceiver` | — | Yes, new epoch | No | No | Only from `Start` or a reconnect that is due, both in the last moment |
| `StopReceiver` | — | — | — | **Always** | Never filtered |
| `DropCommand` | Yes | Yes | Yes | **Always** | Never filtered |
| `Release` | **Always** | **Always** | **Always** | **Always** | Never filtered, also if the connection is gone. The executor sees that. |
| `Disconnect` | Yes | Yes | Yes | **Always** | Never filtered |
| `Connect`, `ReadState` | Yes | Yes | Yes | No | Only in the last moment. Control does not depend on the stream. |
| `ReadGeometry`, `PresentGeometry` | Yes | Can remain | Can remain | Can remain | Harmless: read only, the answer is stale |
| `Report` | Yes | Yes | Yes | Yes | It says what happened |

There is no general filter for old effects on purpose. Whatever releases, stops or closes has to survive, whatever else happened. Property P15 asks the reducer itself about each request that is left: a report for it has to count.

### Memory

Measured with a counting allocator outside the repository, heap of the new state in bytes:

| Case | Before | After |
|---|---|---|
| 1 byte in 1 MiB waits | 1,049,216 | 641 |
| 1 byte in 1 MiB goes straight out | 1,049,600 | 1,089 |
| 64 KiB in 1 MiB waits | 1,049,216 | 66,176 |
| 2 contacts in a list for 32,768 wait | 787,072 | 688 |
| 63 commands wait, the 64th has 1 MiB of capacity | 1,134,008 | 85,696 |

A later copy of the state had already lost the spare capacity, because `String::clone` allocates only the length. The standard library does not promise that, and the first state still kept it until the next event.

`into_boxed_str` and `into_boxed_slice` ask the allocator for the exact size. The allocator may round it up, which this code cannot see.

### Simulated round trips (KI-23)

**Virtual time, a constant round trip and no lost packet. This is no result of M4 and says nothing about a real phone.** 50 presses are spread evenly over the time between two probes. A drag takes 240 ms. The backend needs up to 1 ms for each command.

| Round trip | Taps sent | Of these without a wait | P95 of the others | Drags complete, 1,000 Hz | Drags cancelled on the phone, 1,000 Hz | Complete, 125 Hz | Cancelled, 125 Hz |
|---|---|---|---|---|---|---|---|
| 10 ms | 50 of 50 | 24 | 11 ms | 50 | 0 | 50 | 0 |
| 20 ms | 50 | 23 | 21 ms | 50 | 0 | 50 | 0 |
| 30 ms | 50 | 22 | 31 ms | 50 | 0 | 50 | 0 |
| 40 ms | 50 | 21 | 41 ms | 50 | 0 | 50 | 0 |
| 49 ms | 50 | 20 | 50 ms | 24 | 26 | 25 | 25 |
| 50 ms | 50 | 20 | 51 ms | 24 | 1 | 24 | 26 |
| 51 ms | 50 | 19 | 52 ms | 24 | 0 | 24 | 26 |
| 60 ms | 50 | 19 | 61 ms | 23 | 1 | 23 | 1 |
| 80 ms | 50 | 17 | 81 ms | 21 | 1 | 21 | 1 |
| 100 ms | 50 | 15 | 101 ms | 19 | 1 | 19 | 1 |
| 150 ms | 50 | 10 | 151 ms | 14 | 1 | 14 | 1 |
| 200 ms | 24 | 5 | 190 ms | 9 | 1 | 9 | 1 |
| 250 ms | 0, input is closed (`Slow`) | — | — | 0 | 0 | 0 | 0 |

The drags that are neither complete nor cancelled were not sent at all. For a press that has to wait for a whole round trip, three zones follow from the rules, and `ki_23_simulated_thresholds` checks each millisecond from 30 to 70:

| Zone | Condition | 1,000 Hz | 125 Hz |
|---|---|---|---|
| Complete | round trip + 1 ms + one slot of 8.3 ms < first movement + 50 ms | up to 41 ms | up to 48 ms |
| Press sent, then cancelled | round trip + 1 ms < first movement + 50 ms | 42 to 49 ms | 49 to 56 ms |
| Nothing sent | otherwise | from 50 ms | from 57 ms |

The middle zone was not known before. The older text said that the whole drag is not sent. There the press reaches the phone, the first movement expires while it waits for its slot, and a cleanup releases the button. The phone may see that as a short tap where the drag began. This follows ADR-0003 and CR2-04, and no wrong position is sent. A tap fails from about 199 ms, its own time to live.
