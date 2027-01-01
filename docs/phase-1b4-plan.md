# Phase 1B-4 plan

Status: **plan only.** The maintainer authorized the planning and the check of the entry conditions on 2026-12-31 (Master Task 007.6.2, A6). **The implementation is not authorized, and no code of it exists.** Numbers marked `[ASSUMPTION]` are proposals.

P1B-4 finishes the core: it shows that the rules of several records hold together, and it turns what the core knows into diagnostics without private data. It still uses only the mock and virtual time.

## Readiness

**Not ready.** The code is a sound base, but [four entry conditions](#entry-conditions) are open, and two of them need a ruling.

## Scope

Checked on 2027-01-01 against the [roadmap](roadmap.md#p1-core-contracts-state-machine-and-mock), the [matrix](testing-matrix.md), the [specification](specification.md) (1.3, 4.2 to 4.4, 5.4) and every accepted ADR.

The external list named 11 contracts: RT-04-30, RT-05-13, RT-05-14, RT-X-01 to -07 and RT-X-09. The matrix assigns the same 11 to P1B-4. Three of them need a correction, and the list leaves out a half of the phase:

| | Finding |
|---|---|
| 8 contracts | Can become `PASS`: RT-05-13, -14, RT-X-01, -02, -04, -05, -06, -09 |
| RT-X-03 | Can become `PASS` **after a ruling** on [CR-58](phase-1b3-integration-review.md#cr-58-the-lock-and-the-error-of-the-release). Today its words contradict the table of P-08. |
| RT-X-07 | **Only partly.** It asks for a stop "during validation", and that mode belongs to P4B. |
| RT-04-30 | **Only partly.** P1B-4 adds diagnostics and logs. Each real adapter has to repeat it in P2, P4A and P4B. |
| Not in the list | The crate `diag` with codes, reports and redaction, a deliverable of P1 in the roadmap. The fault injection of specification 5.4, as far as the core can show it. |
| Not in scope | RT-05-19 to -26 and RT-X-08 (validation mode, P4B), SR-13 (P3), everything with a device, a network, a window or a file |

Expected matrix at the end. RT-02-05 stays partly done, because the correction of CR-67 was withdrawn ([ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)):

| | Today | After P1B-4 |
|---|---|---|
| `PASS` | 101 | **110** |
| Partly | 2 (RT-02-05, RT-04-30) | 3 (RT-02-05, RT-04-30, RT-X-07) |
| Not implemented | 19 | 9 (RT-05-19 to -26, RT-X-08) |
| Together | 122 | 122 |

### Faults of the specification

| | Tests of 5.4 |
|---|---|
| Complete in the core | IT-05, IT-07, IT-10, IT-11, IT-12, IT-14, IT-15 |
| The part of the core: what the state does. The cause itself needs P2, P3 or P5. | IT-03, IT-04, IT-06, IT-13, IT-16, IT-17 |
| Not possible here | IT-01, IT-02, IT-08, IT-09: packets, jitter, decoder, audio |

Passing one of them here is a simulated result. P3 to P6 repeat them with real parts.

## Architecture

```mermaid
flowchart LR
    Plan[Fault plan] --> Rig
    subgraph tests only
      Rig[Rig: virtual time, mock, stream model] --> Judge[Judge with its own books]
    end
    Rig --> Actor
    Actor -->|transition| State[reduce]
    Actor -->|records, one way| Port[diagnostics port]
    Port --> Diag[diag: recorder, report]
    Diag --> Out[Report as plain data]
```

- **`diag` is a new crate.** It depends only on `contracts`, as the specification says, and does no I/O. It never reads a clock: every record brings its time.
- **The orchestrator may depend on `diag`** (1.3 allows it). It translates its reports, causes and counters into records of `diag`.
- **One way only.** The port takes a record and returns nothing. So diagnostics cannot decide, delay or start anything. If the recorder is full, it drops the oldest record and counts it.
- **Called after the transition,** never between the last look and `execute` (CR-55, KI-43).
- **No new path in the reducer.** It already returns `Report` and the counters. What is missing is listed [below](#codes).

## Diagnostics

### Codes

The registry is the table of 4.2. The core can speak about these:

| Code | Source in the core | Confidence |
|---|---|---|
| `CTL-001` | `UnknownResult` | Confirmed: the result is unknown |
| `CTL-002` | `ReleaseUnconfirmed` | Suspected: a key may be held |
| `IOS-001` | `DeviceLocked` | Confirmed by the backend |
| `GEO-001` | `GeometryMismatch` | Confirmed |
| `REC-001` | The budget of a side is used up | Confirmed |
| `REC-002` | Counter of stale events | Confirmed |
| `STR-004` | `StreamStale` | Confirmed that evidence is missing. **Not** that Wi-Fi is the reason. |
| `SEC-001` | Only what the backend or the user says. An unconfirmed target alone is no mismatch. | Suspected |

- Delayed geometry, an internal defect, the end of a doubt and a confirmed release have no code (`NONE`). They need a [decision](#decisions-for-the-maintainer).
- The codes `NET`, `BLE`, `WDA`, `STR-001` to `-003`, `STR-005` and `GEO-002` belong to adapters. `diag` defines them, and the core never creates one. A test asserts that.
- The rules of evidence of 4.3 become tests: a timeout never gives a code about a certificate, no sender never gives AP isolation, and a black picture never gives protected content.

### Record and report

The type `Diagnostic` of 4.3 has `evidence: Vec<String>`. **Free text is the easiest way for private data into a report, and it has no bound.** Proposed, with an ADR of its own: a closed enum for evidence, with numbers that have a unit, and at most eight entries.

The report of 4.4 is a struct with one optional field for each line: version, Windows build, GPU, Bluetooth, versions of receiver, decoder and backend, history of states, frame times, reconnects, codes. The core fills the last four. The others stay "unknown" until their adapter exists, and an unknown value is never left out silently.

Nothing is written or sent in P1B-4. The user exports a report in P5.

### Privacy and redaction

| Rule | How it is checked |
|---|---|
| A record has only enums, codes, counters and times. No `String`, no `&str` from outside. | The type itself. A diagnostic code from a backend has to be in the registry, or it becomes `NONE`. |
| No text, key, modifier, coordinate, distance, length or number of characters of a command | Canary texts, keys, coordinates and lengths through every path of the actor: record, report, `Debug`, `Display`, panic text |
| No device reference, name, address, UDID or pairing code. A phone is "phone 1" in a report. | The same, with canary devices |
| No session ID as it is. Sessions are numbered in the report. | Canary |
| Times are relative to the start of the process, no wall clock | Type |
| A list of allowed fields, and a test that fails if a field is added without an entry | As the lists of events in `events.rs` |
| The text of a foreign error is dropped at the adapter (ADR-0004) | RT-04-30, repeated by each adapter |

RT-04-30 stays partly done until the last adapter has repeated it.

## Fault injection

**Plan.** The fixture of 5.4: `schema_version`, `name`, `seed`, `duration_ms`, `stream`, `control`, `faults` and `assertions`. The kinds of faults are a closed enum. An unknown field, kind or version is an error and never ignored. A plan is limited to one hour of virtual time and 10,000 faults `[ASSUMPTION]`.

**Runner.** It uses the existing rig: the real actor, the mock, the stream model and virtual time. No second simulator.

| Source | Faults that exist already | To add |
|---|---|---|
| Mock | Disconnect with and without a report, authorization, lock, geometry, abilities, lost events, late or wrong reports of an end, stale callbacks, each error for each call, late and missing answers | `disconnect()` with an error |
| Stream model | Silence, slow or lost answers, damage, pipeline, close, other sender | A request for a probe that is never sent, a second sender without a close |
| Window and user | Size, DPI, switch, retry, stop, confirmation, lost input | Turn storm with commands |
| Actor | Late polls, sleep between decision and call, full inbox | — |

**Judge.** It keeps its own books from what the mock executed and never asks the product for the expected value. Common rules for every run: nothing twice, nothing with an old epoch, nothing while a cause exists, at most one call with a side effect, one cleanup for each invalidation, no stream restart because of control, the limits of starts, bounded memory, `Disconnected` within 2 s of a stop.

**Combined faults.** Each phase of the session meets each fault, at the first and the last microsecond of the phase and in one batch with its end:

| Phases (13) | Faults (14) |
|---|---|
| Open, command waits for a probe, command runs, release runs, release waits, doubt before and after 2,000 ms, question open, barrier settles, barrier presents, reconnect waits, reconnect runs, stopping | Lock, unlock, turn, size, DPI, close of the stream, silence of the stream, close of control, lost events, failed check, lost authorization, switch, retry, stop |

182 pairs, three modes and three positions are 1,638 runs, each a few seconds of virtual time. A second table with random triples uses 100,000 cases. Situations that cannot be reached are listed with the reason, and a test counts that no others are missing.

## Verification across the records

| Contract | Records | What no test shows today |
|---|---|---|
| RT-05-13 | 0005, 0002 | One table of the 11 events that end a snapshot, each with a waiting, a dispatched and a running command |
| RT-05-14 | 0005, 0003 | 20 turns in 10 s with commands on the way. None with an old geometry reaches the phone, and input opens after each pause. |
| RT-X-01 | 0005, 0004, 0015 | The cause and the new epoch while the command still runs, for a real result and for a dropped one |
| RT-X-02 | 0002, 0004, 0006, 0028 | Both budgets during a doubt, and both orders of the recovery |
| RT-X-03 | 0003, 0024, P-08 | The lock while the release runs, for each kind of error |
| RT-X-04 | 0002, 0005, 0006 | `StreamStale` gone with the barrier still running, and the old acknowledgement after the reconnect |
| RT-X-05 | 0004, 0005, 0012, 0013 | A switch in doubt, and every kind of old answer after it |
| RT-X-06 | 0006, 0004 | The actor as well. The reducer is covered by RT-06-08. |
| RT-X-07 | 0004, 0003, 0006 | The situations together, not only one at a time |
| RT-X-09 | 0002, 0005 | The turn while a command waits for its probe, and then the answer |

Each gets a test with the reducer and one with the actor.

**First look.** In scratch tests with the reducer, the product already does what RT-X-01, -02, -04, -05, -09 and the three parts of -07 say, and so do 14 events for RT-05-13 and 20 turns for RT-05-14. That is a hint for the effort and **no evidence** for a contract. RT-X-03 fails as CR-58 describes.

## Budgets

| What | Budget `[ASSUMPTION]` |
|---|---|
| Recorder | 256 records, 64 changes of the session state, one histogram with fixed classes. Together at most 64 KiB, allocated at the start. |
| Evidence | At most 8 entries for each record |
| The same code again | Counted in the last record if nothing else came between, so a storm fills nothing |
| Work for each transition | No allocation. At most 10 µs in the benchmark of S3, next to 23 to 30 µs for the last look and the call, and never inside that. |
| Report | At most 256 KiB as plain data |
| Tests of P1B-4 | At most 8 minutes more for each test job on Linux, and 10 on Windows |

The last line keeps the margin of the split CI: the slowest run of the tests ever seen took 45 of the 80 minutes, so 55 of 80 would be left as the worst case. If a step needs more, it splits its job instead of raising the limit.

## Isolation of the mock

- Fault plans, runner and judge live in `tests/` and behind `test-fixtures`. None of them is part of a product build.
- `diag` has no feature. It is product code, so its tests use the same types.
- A parser for the JSON of the plans is a development dependency only. Its license is checked first ([licensing](feasibility-report.md#licensing)).
- `check-production-isolation.sh` gets the new names, and `check-dependencies.sh` a rule for `diag`.
- **New check:** no core crate may use `std::time::{Instant, SystemTime}`, `std::fs`, `std::net`, `std::thread` or `std::env`. Outside of unit tests, nothing does today, and no script would notice it.

## Boundary to hardware

| P1B-4 shows | It cannot show |
|---|---|
| The rules hold in every tested order with the mock | That a phone, a receiver or Windows behaves like the mock |
| A turn storm sends no old command | How often an iPhone turns without a picture or without a report (M4, KI-31, KI-33, CR-67), and where a tap lands (W4) |
| The record of a fault is right and private | That an adapter reports the fault at all, and the text of its real errors (RT-04-30) |
| The gap of KI-43 has no code in it | How long Windows stops the thread there. `diag` offers a histogram for P4. |
| A release is requested and reported | That a key on the phone is up (B6, W tests) |

All times of the records stay `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## Known issues

| | Connection with P1B-4 | Proposal |
|---|---|---|
| KI-41 | The runs with lost events also lose reports of an end. The judge has to know the three cases, or each run stops there. | Keep it open. Test today's behavior, and decide before a backend that reports ends. |
| KI-42 | Corrected in Master Task 007.6.3 for a connection that still works. The pairs "release waits" with "unlock" and "doubt" with "failed release" reach it, so the judge has to know the two repetitions of [ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md) and [ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md). | Done. KI-58 and KI-60 stay open and do not block. |
| KI-62 | A turn storm with resizes and reconnects can reach CR-68 if the mock turns without a report | Correct it in 007.6.4, before step 3 |
| KI-43 | None for the contracts. The recorder must not add work to that gap. | Keep it open. Add the histogram. |
| KI-44 | RT-X-02, -04 and -05 need a new confirmation after a reconnect or a switch. With [ADR-0029](adr/0029-confirmation-needs-a-presented-picture.md) it names a picture, so tests written before would change. | Decide before step 3 |
| KI-17, KI-40 | No effect | As planned before |

## Entry conditions

| # | Condition | State |
|---|---|---|
| 1 | P1B-3 is merged and CI is green | Met |
| 2 | Windows CI has room for more tests | Met with the [split](testing.md#structure-of-ci) of pull request 15 |
| 3 | CR-56, CR-57 and CR-67 are fixed in a task of their own | CR-56 and CR-57: done in Master Task 007.6.3, as soon as its pull request is merged. **CR-67: decided, not fixed.** The safe rule of before stays (Master Task 007.6.3.1, [ADR-0035](adr/0035-no-input-from-a-picture-before-the-report.md)). A test of P1B-4 that turns the phone has to send the picture after the report is heard, or to expect closed input. |
| 4 | Ruling on CR-58 | Given: option A with conditions, [ADR-0031](adr/0031-wait-for-the-unlock-with-a-pending-release.md). RT-X-03 can be written. |
| 5 | Ruling on ADR-0029 (KI-44, CR-59) and on KI-42 | KI-42: given and corrected ([ADR-0033](adr/0033-repeat-a-release-after-a-reported-end.md)). **ADR-0029: open**, it stays proposed. |
| 6 | The maintainer authorizes P1B-4 | **Open** |

CR-60, CR-62 and CR-64 to CR-66 do not block the start. CR-60 and CR-68 should be decided before step 3, because its faults reach them. Proposed for [Master Task 007.6.4](phase-1b3-corrections.md#9-proposal-for-master-task-00764).

## Steps

One pull request for each. Steps 1 to 3 change no product code: if a test finds a defect, it is reported and fixed apart.

| Step | Content | Contracts | Size |
|---|---|---|---|
| 1 | Fault plans, runner, judge, the [gaps of the audit](testing-matrix-audit.md#gaps-in-judges-and-properties), the check for `std` | None | Medium |
| 2 | Geometry across the records | RT-05-13, -14, RT-X-01, -04, -09 | Medium |
| 3 | Sessions and recovery, the table of pairs, random triples | RT-X-02, -03, -05, -06, -07 (partly) | Large |
| 4 | Crate `diag`: codes, records, recorder, report, redaction | RT-04-30 (partly) | Medium |
| 5 | Port of the actor, records of the core, the IT plans, an hour of mixed faults, the page of results | None | Medium |

Step 4 touches no file of steps 1 to 3 and can run beside them. Step 2 needs 1, step 3 needs 1 and the rulings, and step 5 needs all.

## Exit criteria

1. The nine contracts are `PASS` with the reducer and with the actor. RT-04-30 and RT-X-07 are partly done, and the missing part is named.
2. Every pair of phase and fault was run, or is listed as impossible with a reason.
3. The IT tests that are complete in the core pass from a plan, and their part is named for the others.
4. Every record of the core has a code or an accepted reason for having none.
5. No canary appears in any record, report or `Debug` text. A new field without an entry does not compile or fails a test.
6. The recorder keeps its limits in an hour of mixed faults, and the product behaves the same with and without it (the same trace).
7. Mutation tests cover `diag`, each new judge and each contract.
8. No real clock and no I/O in the core, checked by a script.
9. All jobs of CI pass within the budget on Linux and Windows.
10. No test, case or seed was removed.

## Decisions for the maintainer

| # | Question | Recommendation |
|---|---|---|
| 1 | The [six entry conditions](#entry-conditions) | One task for the corrections, then this phase |
| 2 | Count RT-X-07 for P4B, and its three other parts here? | Yes. The matrix says so already, as a proposal. |
| 3 | Evidence of a `Diagnostic` as a closed enum and not as text? | Yes, with an ADR, because it changes a type of the specification |
| 4 | New codes for an internal defect and for delayed geometry? | Yes, `INT-001` and `GEO-003`, in the same ADR |
| 5 | May the orchestrator depend on `diag`? | Yes. The specification draws it, and the script has to allow it. |
| 6 | The budgets | As above, measured again in step 5 |
| 7 | A parser for JSON as a development dependency? | Yes, if its license fits. Otherwise the plans are Rust values. |
