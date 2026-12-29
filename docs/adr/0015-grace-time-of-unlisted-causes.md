# ADR-0015: Grace time of causes that ADR-0004 does not list

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4, after the correction of "Compatibility impact" below
- Date: 2026-12-27
- Amends: [ADR-0004](0004-control-contract-amendments.md), the table in point 3 and one row of point 7
- Resolves: open point 1 of the [S3 record](../phase-1b3-s3-design.md#17-open-points-for-the-maintainer)
- Classification: Gap in an accepted record

The maintainer ruled about the values on 2026-12-27 (Master Task 007.3.1, part F) and asked for a proposal if the ruling changes what an accepted record says. The code of step S3 followed the ruling before this record was accepted. It does not change a value that ADR-0004 has.

## Original requirement

ADR-0004, point 3, gives a running command a grace time that depends on the cause: 0 ms for `UserStop`, disconnected, authorization lost, device locked and the command timeout, and at most 500 ms for a capability change, a geometry change and an unsafe stream.

ADR-0004, point 7, about a sequence gap: "The gate closes, and health, capabilities and metrics are read again, after the running command if there is one."

## Evidence of the conflict

Five more things close input, and the table names none of them: lost input, lost events of the backend, another control target, a phone that is not proven to be the same one, and a counter of identities at its end. Step S3 first gave all of them 500 ms.

That is the wrong side for the ones that can hide something worse. Before the change, the tests showed for each of them:

| Situation | Before | Consequence |
|---|---|---|
| The end of a drag is lost while a command hangs | The release waits 500 ms | The button stays pressed for half a second longer, and nobody else can let go of it |
| Events of the backend are lost | 500 ms | One of them may have been a lock or a disconnect, which leave 0 ms |
| The user selects another target | 500 ms | A command for the old target goes on although the user has left it |
| A new sender without a proof | 500 ms | A command may go on at a phone that is not the one in the picture |
| A counter ends | 500 ms | Control has failed for good, and the command goes on |

## Decision

Point 3 gets three more rows. Its rules stay: every cause closes the gate at once, all causes that are present count, the shortest time applies, a later cause never extends the time, and a completion in the same turn comes first.

| Cause | Grace time for the running command `[ASSUMPTION]` |
|---|---|
| Another control target. The identity of the phone is not proven any more. A counter of identities has ended. Control has failed or needs the user. | 0 ms |
| Input is lost while something **can be pressed**. Events of the backend are lost and **nobody can say which**. | 0 ms |
| Input is lost while nothing can be pressed. An event was read late, but none is missing. | Until the command ends, at most 500 ms |

A cause that no row names gets 0 ms, until a record puts it into the other row.

**What can be pressed** is decided when the command is dispatched: a key, a button or a finger is down, or the command itself presses, lets go or draws a gesture. Nothing else starts while it runs, so the answer cannot change.

**Lost input** means the event that the inbox sends when it cannot keep an end, a cancellation, a modifier or a movement (ADR-0003, G3). An end that is lost **in the queue of the reducer** while its press is down follows the same rule, for the same reason. That includes an end that goes because the movement before it expired, in either order. If the queue is emptied because input closed for another reason, the end goes with it, and the time of that other reason counts.

**Lost events** are those that the snapshot of the receiver counts as lost. An event that was overwritten in its slot is not lost: point 7 already treats it as if the worst of its group had happened.

**0 ms** means that the actor stops to wait. It cancels nothing on the phone. Without a proof of the backend the result is `Unknown`, and the release still runs.

**Point 7** now reads: "... are read again, after the running command has ended or was given up." The order in RT-04-26 stays: first the command, then the release, then the read.

### What the maintainer accepted

1. The three rows, and the rule for causes that no row names.
2. The sentence in point 7. A sequence gap now ends the running command at once if something is missing, and before it waited up to 500 ms.
3. The consequence below: more commands end as `Unknown`.
4. A drag whose end is lost in the queue of the reducer while something may be pressed leaves 0 ms. The deadline of a movement stays 50 ms. Nothing sends the gesture again or builds a new one.

## Compatibility impact

No frozen interface changes, and `Event::InputLost` keeps its shape. More commands end as `Unknown`, and an `Unknown` command puts control in doubt (ADR-0004, point 5).

**Before step S6, nothing in the process ends a doubt.** The three paths of ADR-0004 are not implemented yet. A new session, another backend, a reconnect and a successful cleanup do not end it either, and input stays closed. If the process ends, the doubt is lost because it exists only in memory. That is the gap [KI-17](../known-issues.md) and no recovery. For the five situations the ruling prefers all this over a command that nobody controls.

**A slow drag pays for it.** If the last movement of a drag expires after 50 ms in the queue, its end goes too. The running command then gets 0 ms. Without a proof of its delivery it ends as `Unknown`, and input stays closed as described above. Test M4 has to measure how often a drag expires, how often it is cancelled, how often it ends as `Unknown`, and whether a short press happens by accident. The ruling names the lost end of a drag, so this is what it asks for. If test M4 shows that real users meet it, an end that the state itself discards could keep the 500 ms. That would be a decision of the maintainer.

How often the rest happens is not known. Lost events and an overflow of the inbox should be rare. `[VERIFY_ON_DEVICE]` in P4.

## Alternatives considered

| | Alternative | For | Against |
|---|---|---|---|
| A | 500 ms for all of them | Fewer unknown results | Refused by the maintainer: missing information must not lead to the more generous rule |
| B | 0 ms for all of them | One rule | A lost movement during a tap would leave every such tap in doubt, without any benefit |
| C | A reason inside `Event::InputLost` | The inbox knows what it lost | The inbox does not know what is pressed on the phone. A lost key-up whose press never left the queue is harmless. It would be a second source next to the state. |
| D | A flag "critical" on the event | Small | The same as C, and the sender would decide about safety |
| **E** | **The state decides from what can be pressed (chosen)** | No new type. It cannot be more generous than the truth, because everything that presses is counted at its dispatch. | A lost movement during a drag counts as urgent too |

## Required regression tests

Counted apart from the 122 contracts. All of them run in virtual time.

| ID | Situation | Expected | Test |
|---|---|---|---|
| A15-01 | Each cause of the first two rows, alone | Given up at the same time, once | `grace_causes.rs`: `a_cause_that_can_hide_something_worse_leaves_no_time` |
| A15-02 | Each cause of the third row, and those of ADR-0004 | 500 ms and no more | `a_harmless_cause_leaves_500_ms_and_no_more`, `rt_04_07_…` |
| A15-03 | Every pair of a harmless and a severe cause | The severe one ends it at its own time. More harmless ones extend nothing. | `a_new_cause_shortens_the_time_and_never_extends_it` |
| A15-04 | The command finished in the same turn | Its real result | `a_command_that_finished_keeps_its_result` |
| A15-05 | Lost input with 16 combinations of what is pressed and what runs | 0 ms if something can be pressed, otherwise 500 ms; one release | `lost_input_is_urgent_if_something_can_be_pressed` |
| A15-06 | A counter ends | Control is `Failed` and the command is given up in the same transition | `a_counter_that_ends_leaves_no_time` |
| A15-07 | Through the actor | `Unknown`, one release at once, a new read only after it, nothing is sent again | `no_time_means_unknown_and_a_release` |
| A15-08 | The limits of the command, the queue, the release and the stop | Not changed by a grace time | `the_grace_time_is_not_the_other_limits` |
| A15-09 | Random sequences, judged without code of the reducer | Every command ends within the time of its causes | `actor_properties.rs`: P6, `queue_properties.rs` |
