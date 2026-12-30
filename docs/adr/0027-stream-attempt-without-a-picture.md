# ADR-0027: A stream attempt that brings no sender or no picture

- Status: Accepted
- Accepted: 2026-12-29, by the maintainer in Master Task 007.5, section B4
- Clarified: 2026-12-30, by the maintainer in Master Task 007.5.2: from when the 5,000 ms of point 2 count ([below](#from-when-the-5000-ms-count))
- Date: 2026-12-29
- Amends: [ADR-0006](0006-session-derivation.md), point 3 of the derivation and the rows "Counted attempt" and "Not counted"
- Classification: Conflict within an accepted record, and a gap (CR-49, question 5 of the [S5 design](../phase-1b3-s5-design.md#11-decided-and-open))

The limit of 5,000 ms is that of the specification, section 1.4. It is `[ASSUMPTION]` `[VERIFY_ON_DEVICE]`.

## Original requirement

- Specification, section 1.4: no first frame within 5,000 ms means that the handshake has failed.
- ADR-0006: a first-frame timeout returns the stream to `Discovering` and uses no attempt, because an AirPlay receiver cannot call the iPhone back. Every automatic start is a counted attempt. After the fifth failure, the stream is `Failed` and the session `Faulted`.

## Evidence of the conflict

Both rules speak about an automatic start whose sender shows nothing. If the timeout costs nothing, a sender that connects and stays black gets starts without an end. If nobody connects at all, no record gives the attempt an end: the stream would stay `Recovering` for ever.

## Decision

1. **The user or the iPhone began.** 5,000 ms after `SenderConnected` without a valid frame, the stream goes back to `Discovering`. Nothing is charged, however often it happens.
2. **An automatic reconnect began.** Its attempt ends 5,000 ms after `StartReceiver` without a sender, or 5,000 ms after `SenderConnected` without a valid frame. It keeps its one charge.
   - After the attempts 1 to 4, the stream goes back to `Discovering`. That starts no further attempt: only a sender goes on, and only the user can bring one.
   - After the fifth, ADR-0006 goes first: `Failed`, session `Faulted`. There is no sixth start.
3. **A fatal error of the receiver** is final, in every case.
4. **Epochs.** If a sender had connected, the receiver begins again with a new stream epoch when the stream goes back to `Discovering`. A frame of the old sender is then stale and can never be the first picture of the next one. If no sender had come, the receiver still waits, so it keeps its epoch and gets no second `StartReceiver`.
5. **That new beginning is no automatic start.** It enters no window, takes no number of the random delays and costs no attempt. It happens at most once for each sender that connects.
6. **A loss goes before the limit.** If the transport ends, evidence is missing for 2,000 ms, or a picture came and stays broken for 2,000 ms (ADR-0002, point 4, rows 1 to 3), and all that before the 5,000 ms are over, it is a failure of the stream with its own reconnect (ADR-0002, ADR-0014). The limit is dropped. That reconnect is an automatic start, also if the user or the iPhone began. If a loss and the limit fall on the same microsecond, the loss goes first.

| Attempt | No sender for 5,000 ms | Sender, no picture for 5,000 ms | Loss before the limit | Fatal |
|---|---|---|---|---|
| Not automatic | Waits without a limit | `Discovering`, no charge, new epoch | Reconnect with the next number | `Failed` |
| Automatic, 1 to 4 | `Discovering`, one charge, same epoch | `Discovering`, one charge, new epoch | One charge, reconnect with the next number | `Failed` |
| Automatic, 5 | `Failed`, one charge | `Failed`, one charge | `Failed`, one charge | `Failed` |

### From when the 5,000 ms count

The maintainer keeps this for step S5:

- **Without a sender,** from the moment at which the reducer decides `StartReceiver`, and not from the call of the application.
- **With a sender,** from `SenderConnected`.
- A failure that comes before the limit keeps its priority (point 6).

If the thread sleeps between the decision and the call, the receiver has less time for its first sender, never more. The rolling window still counts from the call (CR-52), and this does not change that. P5 measures how long that gap really is, together with [KI-37](../known-issues.md). `[VERIFY_ON_DEVICE]`

### When the limit and an event meet

A transition processes every deadline that has passed at its own time, and only then its events. So the limit goes before whatever arrives in the same microsecond or is only heard then:

| In the batch at the limit | Result |
|---|---|
| A valid frame, also one that was made 1 µs before | The attempt is over, and the frame belongs to the old epoch. A frame that is heard at 4,999.999 ms counts. |
| `UserStop` | The attempt is over, and nothing starts, because starts wait for the end of the transition |
| `Fatal` | The attempt is over, and the stream is `Failed`. Nothing starts. |
| A second `SenderConnected` | Stale if the receiver began again, and ignored if the stream is `Failed` |

A second `SenderConnected` before the limit does not move it.

**The price:** an actor that is woken late loses a picture that was made in time. The iPhone has to connect again. The other order would let an old picture end the wait, and the rule for deadlines would have an exception.

## Compatibility impact

ADR-0006 keeps its numbers. The rule "a first-frame timeout uses no attempt" now holds only for a connection that no automatic start began. No frozen interface and no public state changes. The session shows `Discovering`, as ADR-0006 derives it.

After the fifth failure the receiver is not stopped, because the specification gives it no other end than the end of the session. A sender that connects then is ignored.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Never charge a timeout | A sender that stays black gets starts for ever |
| Start the next attempt at once after a timeout | A receiver cannot call the iPhone back, so all five would be used up while nobody is there |
| `Failed` after the first automatic attempt without a sender | The user would have to act in the application too, although starting the mirroring on the iPhone is enough |
| Let a frame at the limit win | See above |

## Required regression tests

All in `retry.rs`, `retry_properties.rs` and `actor_retry.rs`. RT-06-03: ten senders without a picture. Attempts 1 to 5, without a sender and with one that shows nothing. A frame at 4,999,999, 5,000,000 and 5,000,001 µs. A second sender. A late frame of the old epoch. `UserStop` and `Fatal` at the limit. A loss before the limit. No sixth start. Property P1 with a judge that counts the starts and the failures from outside.
