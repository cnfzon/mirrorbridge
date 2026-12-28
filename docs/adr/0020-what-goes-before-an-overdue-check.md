# ADR-0020: What goes before an overdue check while a gesture is held

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4.1 (ruling B2, under conditions). [The last section](#exceptions-with-their-counterexamples) lists the exceptions that the ruling asked to justify.
- Date: 2026-12-28
- Amends: [ADR-0016](0016-heartbeat-schedule.md), point 7, and its additional details about held gestures and about `CheckIsDue`
- Classification: Correction of an accepted record

## Original requirement

ADR-0016, point 7: a check that has been due for 1,000 ms goes before new commands, unless a gesture is held. Its last section let a key, a tap or a text go on during a gesture.

## Evidence of the conflict

The exception was as wide as "something is held". So taps, keys, text, scrolls and clipboard commands went before an overdue check for as long as one button was down (CR-34, reproduced for 30 s, 60 s and ten minutes). They have nothing to do with the gesture.

## Decision

While a gesture is held and a check is overdue:

1. The movements of this gesture go on.
2. Its end, a key-up, `CancelGesture`, a release, a disconnect and a stop have priority and are never refused because of the check.
3. Everything else that is new waits for the check or is refused as `CheckIsDue`. It is refused only if it waits in front of the gesture, because the movements behind it live for 50 ms and nobody may extend that.
4. A second gesture never takes over the exception of the first one.
5. The check begins as soon as the gesture ends. A new check ID never resets the waiting time.
6. No gesture is cancelled for a check, and no deadline is extended.
7. An end never goes before an earlier command of the gesture that is held. That would change what the earlier one means.

**The wait has no bound while a gesture is held and moves.** The maintainer accepted this as a limit of the phase with a mock only. No limit for a drag is defined here. [ADR-0022](0022-gesture-that-never-ends.md) has the options.

## Compatibility impact

No interface changes. An unrelated command in front of a movement gets `NotSent(CheckIsDue)` where it was sent before. It is never sent later.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Unrelated commands wait behind the gesture without being refused | They can expire at any time, and their order against the gesture would depend on the backend's speed |
| Unrelated commands wait in front | They block the movements, and the drag is cancelled after 50 ms |

## Required regression tests

`actor_gestures.rs` and property S3.

## Exceptions with their counterexamples

These commands are new effects and still go before the check.

| Command | Needed because |
|---|---|
| Another finger or another button of the **same** gesture | A second finger turns a drag into a pinch. Without its press, the movement and the end of the first finger still happen, and mean something else. |
| A modifier key (usage 0xE0 to 0xE7) while a gesture is held | It decides what the drop does. If Alt is refused and the button goes up, a file is moved instead of copied. Without a gesture, a modifier waits like every other key. |

Both can come as often as the user likes, so they are part of the wait without a bound. To refuse one would leave a gesture on the phone that is not the one of the user.

If the screen is static, every new effect waits for the answer to a probe (ADR-0002, D4), whether a check is overdue or not. The movements of the gesture go past it meanwhile, but never past a press of their own gesture. What was aimed with the pointer and is passed by a movement of it ends as `GestureEnded`, because it would act at another place. **If the user lets go before the answer, the end goes first and the drop happens without the modifier.** An end never waits (ADR-0002 and ADR-0003), so this stays. It is recorded as KI-32.

Whether an unrelated command is refused or waits depends on whether something of the gesture waits behind it at that moment.
