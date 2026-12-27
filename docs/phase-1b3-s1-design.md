# Phase 1B-3, step S1: probes and stream deadlines

Design record of the first step of [P1B-3](phase-1b3-plan.md), authorized on 2026-12-27. It implements [ADR-0002](adr/0002-static-screen-liveness.md) and [ADR-0011](adr/0011-late-probe-answers.md) in the reducer and changes neither. All results come from virtual time and a model. All times are `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

It was merged with [pull request 8](https://github.com/cnfzon/mirrorbridge/pull/8).

Not part of S1: the command queue, the check of recent evidence at dispatch, an actor or executor, the heartbeat, the delays and budgets of reconnects, and every way out of a doubt.

## States of a probe

| State | From | To | What it proves |
|---|---|---|---|
| Due | The iPhone connected, or 500 ms after the last sending | Requested, by `SendProbe` | Nothing |
| Requested | `SendProbe` was returned | Sent, by `ProbeSent` with the real time | Nothing. After 250 ms without a report, the transport is `Slow`. |
| Sent | `ProbeSent` | Answered, slow or forgotten | Nothing |
| Slow | 250 ms after the sending, without an answer | Answered or forgotten | The transport is `Slow` |
| Timed out | 1,000 ms after the sending | Answered or forgotten | Its answer cannot end `Dead` by itself |
| Answered | The first `ProbeAnswered` | Forgotten when a newer one is answered | Evidence with the age of the **sending** |
| Forgotten | A newer probe was answered, four newer ones were sent, a new epoch, or the session ended | — | An answer changes nothing |

- **Next cycle.** The next request comes 500 ms after the last sending, answered or not. While a request is open, there is no other one.
- **One waits.** ADR-0002, point 6 allows one outstanding probe. That is a probe a command could still wait for: requested, or sent less than 250 ms ago. A slow one is history. So a slow network does not stop the schedule, and no ADR has to change.
- **Four are remembered.** Two sendings are at least 500 ms apart, so a forgotten probe is at least 2,000 ms old. Its answer could not even prevent the reconnect.
- **IDs** come from a counter of the process and never come back.

Constant round trips, from an open input, tested in `probes.rs`:

| Round trip | Transport afterwards | Reconnect |
|---|---|---|
| Below 250 ms | `Alive` | No |
| 300 ms | `Slow` | No |
| 500 and 800 ms | `Slow`, and `Dead` while the newest evidence is 1,000 ms old or more | No |
| 1,200 and 1,450 ms | `Dead`. Answers still move the reconnect. | No |
| 1,600 ms, or none | `Dead` | 2,000 ms after the sending of the last answered probe |

## Times

Each limit applies at exactly its value. A sum that does not fit into the clock never extends a validity.

| Limit | Counts from | Effect |
|---|---|---|
| 250 ms | Sending of a probe, or a request that nobody carried out | `Slow`, input closes |
| 250 ms | Arrival of a frame | Not fresh any more |
| 250 ms | An incomplete, undecoded or unpresented frame began to wait | Pipeline `Impaired`, input closes |
| 250 ms | The pipeline became healthy | One condition of the reopening |
| 500 ms | Sending of the last probe | Next request |
| 1,000 ms | Newest evidence | `Dead` |
| 2,000 ms | Newest evidence | A reconnect is needed |
| 2,000 ms | The picture broke, or the last rebuild | Next recovery, see below |
| 30 s | The picture is good again | A part may be rebuilt again (the stable time of ADR-0006) |

The time of a request and the time of a sending are different fields. `ProbeSent`, `PeriodicMessage`, `Frame` and `PipelineReport` carry the time of what happened, because an event that is processed late must not make evidence younger. A time in the future is refused. The actor of S3 therefore reads its events first and the clock after them.

## Receivers

| Receiver | Schedule | Evidence |
|---|---|---|
| E1, takes requests | The reducer requests every probe | Answers, frames |
| E1 on its own schedule | No request. The receiver reports its probes. | Answers, frames |
| E2 only | None | Messages, frames. Never recent evidence for a command. |
| E1 and E2 | As E1 | The newest of all. Input opens again by E1 only. |
| Neither | None | Fresh frames only (`Limited`) |

## Isolation of epochs and closures

- An event of another stream epoch changes only the counter `stale`. A probe ID of an old epoch is unknown in a new one.
- When input closes, every probe that is on its way loses its value for the reopening, also if it was sent after an earlier closure.
- A sending that is reported late counts by its real time.
- Two fast answers must follow each other. A slow or lost probe between them starts the count again. A periodic message counts only if it arrived later than the last one.

## Recovery of the picture

ADR-0002, row 3: after 2,000 ms, rebuild the part that failed, otherwise the stream.

| Fault | First | If that does not help within 2,000 ms, or fails again within 30 s |
|---|---|---|
| Decoder failed or does not keep up | `RebuildDecoder` | Stream |
| Renderer failed or does not show a frame | `RebuildRenderer` | Stream |
| Missing or incomplete frame, unknown | Stream | — |

The last column is an addition. The ADR does not say what follows a rebuild that does not help. Without it, input would stay closed for ever, or a part would be rebuilt without limit. **The maintainer accepted it on 2026-12-27** (KI-20), with these rules:

1. A fault of the decoder or the renderer that can be identified leads to a rebuild of that part first.
2. The rebuild is requested after the existing 2,000 ms.
3. If it does not help, the next step after another 2,000 ms is a new stream.
4. A part may be rebuilt again only after a good picture for 30 s.
5. No part is rebuilt without limit.
6. A healthy control backend is never reconnected because of this.
7. A successful rebuild does not open the gate. The normal conditions of the reopening apply.
8. All times stay `[ASSUMPTION]`.

Starts of the stream have a budget (ADR-0006). A reconnect that is needed only for the picture is cancelled if the picture recovers first. While the transport is `Dead`, only row 1 applies.

## Reconnect threshold and backoff

ADR-0002 starts a reconnect 2,000 ms after the newest evidence. ADR-0006 waits 400 to 600 ms before attempt 1. RT-02-02 expects the start at 2,000 ms. Added together, they would give up to 2,600 ms.

| Moment | Where | Time after the newest evidence |
|---|---|---|
| Failure found | `StreamReconnect::failed_us` | 1,000 ms (`Dead`) |
| Reconnect requested, and allowed to start | `StreamReconnect::requested_us` | 2,000 ms |
| Delay of attempt 1 is over | S5 | `failed_us` + 400 to 600 ms = 1,400 to 1,600 ms |
| Started | S5, with `AttemptDue` | The later of the two: 2,000 ms |

S1 records both times and starts nothing. The two rules fit together if the delay counts from the failure, and that is the reading that keeps RT-02-02 as it is. **The maintainer accepted option A on 2026-12-27** (KI-21). S5 implements:

`earliest_start_us = max(requested_us, failed_us + backoff_us)`

The waiting times are never added together. The cooldown, the rolling window and the budgets of ADR-0006 stay, and an attempt uses the budget only when it really starts. RT-02-02 stays `PARTIAL` until S5.

| Option | Start | RT-02-02 | Follow-up |
|---|---|---|---|
| **A. The delay counts from `failed_us` (accepted)** | 2,000 ms | Unchanged | None |
| B. The delay counts from the request | 2,400 to 2,600 ms | Must be relaxed by an ADR | Longer outage |
| C. No delay before attempt 1 | 2,000 ms | Unchanged | An ADR changes the table of ADR-0006 |

With option A, later attempts (1,000 to 8,000 ms) also count from the failure of the attempt before. If the transport reports its end, `failed_us` and `requested_us` are equal, so the formula waits 400 to 600 ms. ADR-0002, row 1 says "at once if the transport closed". The two records contradict each other here. This is open, [KI-22](known-issues.md), and has to be decided before S5.

## Stream model for tests

`tests/support/stream_model.rs` has a clock of its own, a network, an iPhone, a decoder, a renderer and an event loop that can be late. It can lose, delay, repeat and reorder answers, stop each part, cut the connection and connect again. It records apart when a frame arrived, was decoded and was shown, and when a probe was requested, sent and answered. It is a test file, so no product build can contain it.

## Limits

- **RT-02-02 is `PARTIAL`.** The start of the reconnect in the test comes from a stand-in for S5.
- **A late event loop.** The limit of 850 ms holds for ideal timers. A loop that wakes up only every 100 ms is late twice, for the request and for the check, and needs up to 950 ms. S3 needs timers with an error below 50 ms.
- **A loop that stands still** for more than 250 ms closes input. After about 1,500 to 2,000 ms it also asks for a reconnect, although answers wait in the inbox: deadlines come before events.
- **A stopped encoder** looks like a static screen (RT-02-23, KI-11). Only test M4 on a device can show whether this happens.
- **The first picture** has no time limit until S5 (RT-06-03).
- **Recent evidence** for a command can be asked with `State::has_recent_evidence`. `admit()` does not use it. The queue of [S2](phase-1b3-s2-design.md) does.
