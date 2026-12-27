# ADR-0011: What a late probe answer changes

- Status: Accepted, option 1
- Accepted: 2026-12-27, by the maintainer in Master Task 007.1, with the rules under [Decision](#decision)
- Date: 2026-12-26
- Clarifies: [ADR-0002](0002-static-screen-liveness.md), points 2, 3 and 7
- Classification: Ambiguous contract

The sections after "Decision" are the proposal as it was accepted. The code followed option 1 before this record. Option 2 was not chosen.

## Decision

Option 1. These rules are in force:

| Rule | Content |
|---|---|
| Transport liveness | A valid answer to a probe of the current stream epoch is evidence. Its age counts from `sent_us`, never from the time of the answer. It may change the transport state and the reconnect threshold (ADR-0002, points 2 to 4). The time of the evidence never goes back. |
| Reopening | A probe that was sent before the current closure adds no step towards the reopening, does not remove `StreamStale` and does not open the gate. This includes a probe that was sent during an earlier closure. |
| Freshness of a command | A late answer never makes an expired command valid again. "Recent evidence" (ADR-0002, point 6, D4) is judged by `sent_us` of the answered probe, and never derived from the newest transport evidence alone. |
| Old stream epochs | An answer from an older epoch changes neither the evidence nor the count of fast probes. It does not move the reconnect and opens no input. |

Reference case: evidence at 0 ms, probe A sent at 500 ms, input closed at 750 ms, transport `Dead` at 1,000 ms, answer to A at 1,200 ms. Expected: evidence at 500 ms, transport `Slow`, input closed, no step towards the reopening, no freshness for a command, reconnect at 2,500 ms. If there is newer valid evidence, the newest one counts.

## Original requirement

ADR-0002 says about the answer to a probe:

| Point | Text | Consequence for a late answer |
|---|---|---|
| 2 | An answer to a probe of the current epoch is accepted evidence. Its age counts from when the probe was **sent**. | It is old evidence |
| 3 | `Dead` after 1,000 ms without evidence. `Slow` if the newest probe took 250 ms or longer. | The transport can be `Slow` instead of `Dead` |
| 4 | Reconnect 2,000 ms after the newest evidence | The reconnect counts from the sending of that probe |
| 7 | "A late answer to a probe that was sent before the closure, or in an older epoch, changes nothing." | Literally, none of the above |

## Evidence of the conflict

Point 7 defines when `StreamStale` is removed. Read for this point only, the sentence says that a late answer is no step towards the reopening, and all four points agree. Read for the whole record, it contradicts points 2 to 4 and RT-02-11.

Review finding CR-11 raised the question with this case: evidence at 0 ms, probe A sent at 500 ms, input closed at 750 ms, answer at 1,200 ms.

| Value after the answer | Option 1: point 7 only | Option 2: whole record |
|---|---|---|
| Newest evidence | 500 ms | 0 ms |
| Transport at 1,200 ms | `Slow` | `Dead` |
| Reconnect | At 2,500 ms | At 2,000 ms |
| Steps towards the reopening | None | None |
| Input | Closed | Closed |
| Recent evidence for a command (point 6, D4) | No, it is at least 250 ms old | No |

Both options keep input equally safe. They differ in how soon a slow stream is torn down. In a simulation with one probe every 500 ms and a constant latency that begins suddenly:

| Latency | Option 1 | Option 2 |
|---|---|---|
| 300 ms, the case of RT-02-11 | `Slow`, no reconnect, as the contract expects | `Dead` for 300 ms, then `Slow` |
| 1,100 to 1,450 ms | No reconnect | Reconnect after 2,000 ms, although the iPhone answers every probe |
| 1,600 ms | Reconnect after 2,000 ms | The same |

This is virtual time and no evidence about a real network.

## Proposed change

Option 1. Add to ADR-0002, point 7:

> "Changes nothing" refers to the conditions of this point. The answer adds no step towards the reopening and removes no closing cause. As evidence it counts by points 2 to 4, with the time when its probe was sent. An answer from an older epoch is discarded completely.
>
> "The closure" is always the last one. A probe that was sent after an earlier closure and before the last one counts as sent before the closure.

The second paragraph changes no decision. It states what "both sent after the closure" already requires. The code violated it, which was the defect behind CR-11, and is corrected.

## Compatibility impact

None with option 1. With option 2, `probe_answered` discards an answer of 250 ms or more to a probe from before the closure, RT-02-11 has to allow `Dead` at its beginning, and the tests of CR-11 change.

## Alternatives considered

- **Option 2, the literal reading.** One rule fewer to explain, but it contradicts points 2 and 4 and restarts a stream that still answers.
- **Count an answer from its arrival.** Rejected by point 2 already. It would hide up to one round trip.

## Required regression tests

They exist, and pass with option 1. They are counted apart from the 122 contracts.

| Situation | Expected | Test |
|---|---|---|
| Answer after 250 to 1,400 ms, also twice | Input closed. Reconnect 2,000 ms after the sending. | `cr_11_a_late_answer_never_opens_input_and_counts_from_its_sending` |
| Answer after 249.999, 250 and 250.001 ms | Open, closed, closed | `cr_11_the_answer_is_late_from_exactly_250_ms` |
| Answers from before the closure, out of order and repeated | Two later probes are still needed | `cr_11_answers_from_before_the_closure_never_count_for_the_reopening` |
| Probe from an earlier closure, one to three closures later | Two probes after the last closure are needed | `cr_11_a_probe_from_an_earlier_closure_never_opens_a_later_one` |
| Answer after the transport closed, or from an old epoch | Discarded | `cr_11_answers_from_an_old_epoch_or_after_the_end_change_nothing` |
| Constant latency of 300 ms | `Slow` all the time | `a_link_with_a_constant_latency_stays_slow` |
