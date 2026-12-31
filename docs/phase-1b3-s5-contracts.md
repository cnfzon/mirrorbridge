# Phase 1B-3, step S5: its contracts

Implemented under Master Task 007.5 on 2026-12-29, and corrected on 2026-12-30 under Master Task 007.5.1 (CR-52) and Master Task 007.5.2 (CR-54, which belongs to ADR-0024 and to none of the nine contracts). Part of the [design of S5](phase-1b3-s5-design.md). The ADRs define the contracts, and this page says which test shows what.

**Every `PASS` here comes from the reducer, the actor and a mock with virtual time.** None is evidence about a phone, a receiver or a real backend.

## Result

| | PASS | PARTIAL | Not implemented | Total |
|---|---|---|---|---|
| Before S5 | 86 | 5 | 31 | 122 |
| RT-02-02 | +1 | −1 | | |
| RT-03-09, RT-06-03, -06, -07, -13, -14, -15 | +7 | | −7 | |
| After S5 | **94** | **4** | **24** | 122 |

The four that stay `PARTIAL` are RT-04-06 (waits for S6), RT-04-17, RT-04-18 and RT-04-30. P1B2-P08-02 is counted apart from the 122, so its `PASS` does not change these numbers. [S6](phase-1b3-s6-design.md) completed the first three.

How to read the tables:

- Tests without a file name are in `retry.rs`. "Actor" names tests in `actor_retry.rs`, which run the real actor and executor with the mock.
- P1 to P20 are the properties of `retry_properties.rs`, with at least 100,000 random cases each. A judge that knows only inputs and effects calculates every start again.
- L01 to L40 are the mutants of the [mutation tests](testing.md#mutation-tests-of-step-s5). Each one that is named here was found by a test.
- Delays are written with the factor 1.0. The tests calculate the exact value from the seed.

## RT-02-02

No evidence for 2,000 ms: closed at once, `Dead` at 1,000 ms, reconnect at 2,000 ms. **`PASS`, before S5 `PARTIAL`.**

| | |
|---|---|
| Tests | `rt_02_02_a_cut_connection_closes_in_time_and_needs_one_reconnect` and `rt_02_02_the_first_delay_does_not_move_the_start` in `stream_model.rs` |
| Actor | `rt_02_02_a_silent_phone_is_connected_again_without_any_event` |
| Decisions | KI-21, option A |
| Initial state | Stream `Live`, control `Ready`, input open, budget unused |
| Sequence | None. The phone stops answering, at any time between two probes. |
| Virtual time | Closed at 850 ms at the latest with probes, at 1,100 ms with messages. `Dead` at 1,000 ms. Start at 2,000 ms after the newest evidence. |
| Effects and state | One `StartReceiver` with a new epoch, `Recovering`, one automatic start. Nobody answers it, so the stream waits in `Discovering` 5,000 ms later (ADR-0027). |
| Invariant | Control stays `Ready` with its connection. Input is closed from the first slow evidence on. |
| Boundary | 1,999.999 and 2,000 ms. 50 seeds: the first delay of 400 to 600 ms never moves the start. |
| Negative | No start before 2,000 ms, and no second one in the hour after it. An actor that wakes 1 µs, 1 ms or 10 minutes late starts once. |
| Properties | P1, P3, P7, P8 |
| Mutants | L15b, L26b, L39b, L40 |
| Hardware | The times, M4: `UNVERIFIED` |

## RT-03-09

Cleanup fails and control reconnects. **`PASS`.**

| | |
|---|---|
| Tests | `rt_03_09_a_release_that_fails_after_999_ms` in `retry_second_review.rs` |
| Actor | `rt_03_09_a_failed_release_is_made_up_for_by_the_next_connection`, `rt_03_09_a_stop_at_the_start` |
| Initial state | Input open, a button held, control `Ready` |
| Sequence | The scaling of the window changes, so a release is needed. It fails, once to four times in a row. Then a connection works. |
| Virtual time | Start 500 ms after the failure of the release, then 1,000, 2,000 and 4,000 ms after each further one |
| Effects and state | `Disconnect` of the old epoch, `Connect`, `Release` of the new epoch **before** its first check, then `Ready` |
| Invariant | `ReleasePending` from the beginning of the release until one of a new connection works. The button stays pressed on the mock until then, because a connection is no release. |
| Boundary | The release fails after 999 ms. `UserStop` 1 µs before the start, in its microsecond and after it. |
| Negative | No command is sent again. The stream gets no new receiver. No start after a stop. |
| Properties | P11, P15, P16, P17 |
| Mutants | L22, L23, L23b, L24, L24b, L25 |
| Hardware | Whether a phone lets go of a button by itself, B6 and W tests: `UNVERIFIED` |

## RT-06-03

No first frame for 5,000 ms, ten times in a row. **`PASS`.**

| | |
|---|---|
| Tests | `rt_06_03_ten_senders_without_a_picture_cost_nothing`, `rt_06_03_a_picture_just_before_the_limit_counts`, and for automatic attempts the seven tests `a27_…` |
| Actor | The limit wakes the actor without an event: second part of `rt_02_02_a_silent_phone_is_connected_again_without_any_event` |
| Decisions | [ADR-0027](adr/0027-stream-attempt-without-a-picture.md) |
| Initial state | Session started, stream `Discovering`, nothing shown yet |
| Sequence | Ten times: `SenderConnected`, evidence, no picture |
| Virtual time | Back in `Discovering` 5,000 ms after each `SenderConnected` |
| Effects and state | Ten `StartReceiver`, each with a new epoch. No `Connect`. No charge, no automatic start, empty window. |
| Invariant | A picture of an older sender never counts for a new one |
| Boundary | A picture at 4,999.999, 5,000 and 5,000.001 ms. A second sender before the limit. |
| Negative | After an automatic start the charge stays, no further start follows, and the fifth one ends in `Failed`. A loss before the limit is a loss. |
| Properties | P1, P9, P19 |
| Mutants | L38, L39c, G02 |
| Hardware | The time, M1, M2, M4: `UNVERIFIED` |

## RT-06-06

Five failures of the stream. **`PASS`.**

| | |
|---|---|
| Tests | `rt_06_06_five_failures_end_the_stream_and_not_control`, `rt_06_06_a_fatal_error_ends_the_row_early`, `rt_06_06_a_second_close_after_the_last_one_changes_nothing` |
| Actor | `rt_06_06_the_stream_gives_up_and_control_goes_on` |
| Initial state | Stream `Live`, budget unused, control `Ready` |
| Sequence | A close is reported, and after each start a sender connects and the transport ends again |
| Virtual time | Attempts that fail at once start at 0, 1,000, 3,000, 7,000 and 15,000 ms (ADR-0014) |
| Effects and state | Five `StartReceiver`. Stream `Failed`, control `Ready` with the same connection. |
| Invariant | A failed stream never ends control. Input is closed. |
| Boundary | The fifth failure. The last close reported again, alone and twice, for the last and for an older epoch. |
| Negative | No sixth start in the following hour, during which the heartbeat of control goes on. `Fatal` as the third failure ends the row at once. |
| Properties | P1, P3, P8, P10 |
| Mutants | L01, L02, L15b, L16 |
| Hardware | The times, M5: `UNVERIFIED` |

## RT-06-07

Ten failures of control. **`PASS`.**

| | |
|---|---|
| Tests | `rt_06_07_ten_failures_end_control_and_not_the_stream`, `rt_06_07_the_user_or_a_final_error_ends_the_schedule` |
| Actor | `rt_06_07_control_tries_two_cycles_and_the_stream_stays` |
| Initial state | Stream `Live`, control `Ready`, budget unused |
| Sequence | The link breaks, and every attempt fails: at once, after 1 ms, or after 5,000 ms |
| Virtual time | Failing at once: 500, 1,500, 3,500, 7,500, 15,500; then 60,500, 61,500, 63,500, 67,500, 75,500 ms |
| Effects and state | Ten `Connect`, each with a new epoch. `Recovering` during the cooldown, then `Failed`. Stream `Live` with no automatic start. |
| Invariant | The picture goes on, and the gate stays closed |
| Boundary | Each start is absent 1 µs before its time and present at it. Attempt 6 waits for the later one of cooldown and window. |
| Negative | No eleventh start in the following hour. `RetryControl` in the cooldown starts at once with a fresh budget. Four kinds of final errors end the row at the third failure. |
| Properties | P2, P3, P4, P8, P10 |
| Mutants | L01, L03, L03b, L04, L05, L14, L14b, L14c, L16 |
| Hardware | How long a real `connect` takes, B and W tests: `UNVERIFIED` |

## RT-06-13

A failure every 100 ms for 10 minutes. **`PASS`.**

| | |
|---|---|
| Tests | `rt_06_13_never_more_than_five_starts_in_60_s`, `rt_06_13_a_new_session_for_a_stream_that_gave_up`, `rt_06_13_a_start_that_is_60_s_old_does_not_count`, and `cr_52_the_window_counts_from_the_reported_call` in `retry_calls.rs` |
| Actor | `rt_06_13_no_window_of_60_s_has_a_sixth_start`. **From the calls that the backend recorded:** `cr_52a_six_calls_span_60_s_however_long_the_old_link_closes` and `cr_52_the_users_attempt_hangs` in `actor_starts.rs`, and both properties in `actor_start_properties.rs` |
| What counts | For control, the call of `connect()`. For the stream, the call of the application that starts the receiver. If the thread slept before one of them, the actor says when it was. |
| Initial state | Both sides healthy |
| Sequence | Whatever connects fails 100 ms later: control alone, the stream alone, both together. Each with and without a user who retries whenever control has given up, or who starts a new session for the stream. |
| Virtual time | 600 s. The test looks at every window of 60 s that ends with an automatic start. |
| Effects and state | At most five automatic starts in each window. The side that does not fail keeps its state. |
| Invariant | No storm of connections |
| Boundary | A start that is 59,999.999 ms old counts, and one that is 60,000 ms old does not. A `disconnect()` that needs 1 ms, the first delay and 1 µs less or more, 750 ms, 800 ms and 1 µs less or more, an hour, or for ever. |
| Negative | No sixth start in any window |
| Properties | P3, P19 |
| Mutants | L06, L07, L07b, L07c, L08 |
| Hardware | None. The rule needs no device. |

**This contract was `PASS` too early.** On `7eb4061` six calls of `connect()` were possible within 59.7655 s (CR-52A). The tests of that time always closed a link at once, and the random ones counted effects and not calls. It is `PASS` again since the tests from the calls pass, and since the control with a fast `disconnect()` still starts at exactly 60 s. [The whole story](phase-1b3-s5-design.md#the-call-and-not-the-decision-cr-52)

**What this contract does not promise.** ADR-0006 empties the window when the user retries. So 60 s that contain an action of the user can hold more than five starts. The bound is five for each action.

## RT-06-14

Healthy for 29,999 ms and for 30,000 ms, then a failure. **`PASS`.**

| | |
|---|---|
| Tests | `rt_06_14_control_is_healthy_after_30_s_between_two_proofs`, `a14_02_rt_06_14_the_stream_is_healthy_after_30_s_of_evidence`, `rt_06_14_the_stream_is_healthy_whatever_the_evidence_is`, and for the truth table of ADR-0025 the six tests `a25_…` |
| Actor | `rt_06_14_a_healthy_hour_renews_the_budget` |
| Decisions | [ADR-0025](adr/0025-healthy-for-thirty-seconds.md) |
| Initial state | Two attempts are charged, and the third connection has its first proof |
| Sequence | Good proofs, then a loss |
| Virtual time | The last proof 29,999.999 or 30,000 ms after the first one |
| Effects and state | The next start has the delay of attempt 3, or of attempt 1. The number of automatic starts and the window go on. |
| Invariant | A reset clears no doubt, no release that is owed and no lock, and opens nothing |
| Boundary | The two times. A gap of 5,000 and of 5,000.001 ms between two proofs. For the stream: probes, messages and frames alone. |
| Negative | Time without a proof gives nothing. A report that is heard ten minutes later fills the budget for the past, and proves nothing about the present (CR-51). |
| Properties | P13, P14 |
| Mutants | L08, L09, L10, L10b, L10c, L11, L11b, L37b, G04 |
| Hardware | How late checks are on Windows, M4: `UNVERIFIED` |

## RT-06-15

The same seed twice. **`PASS`.**

| | |
|---|---|
| Tests | `rt_06_15_the_same_seed_gives_the_same_run`, and the vectors in the unit tests of `src/retry.rs` |
| Actor | `rt_06_15_the_same_story_twice` |
| Initial state | Two states with the same seed, and one with another |
| Sequence | The same faults for both sides |
| Virtual time | Ten minutes |
| Effects and state | The same seed gives equal hashes of the whole run, equal starts and equal last states. Another seed gives other ones. |
| Invariant | The reducer has no source of randomness but the seed |
| Boundary | The factors 800 and 1,200, for each base. The seeds 0 and `u64::MAX`. |
| Negative | The two sides do not share their factors. A second look, report or hint draws no new delay. |
| Properties | P5, P6, P20 |
| Mutants | L35, L35b, L36 |
| Hardware | None |

What the actor wrote down, replayed through `reduce_batch()`, gives the same state. Every actor test ends with that check.

## P1B2-P08-02

Cleanup failure, heartbeat loss and `Disconnected` together. **`PASS`, before S5 `PARTIAL`.** Counted apart from the 122.

| | |
|---|---|
| Level 1, reducer | `p1b2_p08_02_every_order_leads_to_one_connection`, `p1b2_p08_02_a_signal_just_before_the_start` in `three_failures.rs` |
| Level 2, actor | `p1b2_p08_02_the_heartbeat_and_then_the_release`, `p1b2_p08_02_every_order_of_an_actor` in `actor_three_failures.rs` |
| Level 3, random | `p1b2_p08_02_random_stories_and_the_orders_that_occur` in the same file, 100,000 stories, of which 23,474 have all three signals ([every order](phase-1b3-s5-design.md#7-three-failures-at-once)) |
| Decisions | CR-50: [path A and path B](phase-1b3-s5-design.md#7-three-failures-at-once) |
| Initial state | Input open, a button held, two checks have failed. In path B, a command from before has an unknown result. |
| Sequence | Level 1: all six orders, in one batch or one by one, each signal once or twice. Levels 2 and 3: the orders that an actor can produce, from a real loss of the heartbeat. |
| Virtual time | One start 500 ms after the link was given up |
| Effects and state | One `Connect`, then one `Release` before the first check. One automatic start, one charge. Path A ends in `Ready` with open input. Path B ends in `Recovering` with `UnknownOperation` and closed input. |
| Invariant | `ReleasePending` until the new epoch has released. The doubt is the same as before. The stream has the same state, epoch and budget. |
| Boundary | A second signal 1 µs before the start and in its microsecond. Signals of the old epoch after it. |
| Negative | No second start, no move of the start, no command again |
| Properties | P7, P8, P15 to P17, P19 |
| Mutants | L15, L16, L22, L23, L24, L25, L28, L29, L32 |
| Hardware | Whether a real backend reports all three, P4A and P4B: `UNVERIFIED` |
