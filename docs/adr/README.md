# Architecture decision records

| ADR | Title | Status | Needed before |
|---|---|---|---|
| [0001](0001-architecture.md) | Modular Rust core with replaceable adapters | Accepted (frozen in the specification) | — |
| [0002](0002-static-screen-liveness.md) | Separate stream liveness from frame age | **Accepted** 2026-12-26 | P1B, stream transitions |
| [0003](0003-input-gate-and-release.md) | Input gate causes and one release path | **Accepted** 2026-12-26 | P1B |
| [0004](0004-control-contract-amendments.md) | Amendments to the control contract | **Accepted** 2026-12-26 | P1B, control crate |
| [0005](0005-geometry-sources.md) | Geometry sources and relative-only backends | **Accepted** 2026-12-26 | P1B, geometry barrier |
| [0006](0006-session-derivation.md) | One complete session derivation | **Accepted** 2026-12-26 | P1B |
| [0007](0007-receiver-process-boundary.md) | AirPlay receiver as an external process | Proposed. Deferred; evaluated again before P2. | P2 |
| [0008](0008-unknown-operation-persistence.md) | Keep the doubt after an unknown operation across process restarts | Proposed | A real control backend |
| [0009](0009-event-sender-guarantee.md) | What an event sender guarantees | **Accepted** 2026-12-26 | First real backend, E1 or P4 |
| [0010](0010-scroll-position-by-coordinate-mode.md) | Scroll position by coordinate mode | **Accepted** 2026-12-26 | P1B-2 |
| [0011](0011-late-probe-answers.md) | What a late probe answer changes | **Accepted** 2026-12-27, option 1 | P1B-3 |
| [0012](0012-release-ownership.md) | A pending release belongs to the backend that caused it | **Accepted** 2026-12-30, with 0013 | P1B-3, step S6 |
| [0013](0013-user-confirmed-recovery.md) | Recovery confirmed by the user, also in a later session | **Accepted** 2026-12-30, with 0012 | P1B-3, step S6 |
| [0014](0014-first-reconnect-after-a-close.md) | The first reconnect after a reported close | **Accepted** 2026-12-29, option B | P1B-3, step S5 |
| [0015](0015-grace-time-of-unlisted-causes.md) | Grace time of closing causes that ADR-0004 does not list | **Accepted** 2026-12-28 | P1B-3, step S3 |
| [0016](0016-heartbeat-schedule.md) | When the control connection is checked, and who waits for whom | **Accepted** 2026-12-28 | P1B-3, step S4 |
| [0017](0017-metrics-after-lost-events.md) | A failure of the metrics is not a failure of the connection | **Accepted** 2026-12-28 | P1B-3, step S4 |
| [0018](0018-evidence-of-an-unlock.md) | What proves that the phone is unlocked | **Accepted** 2026-12-28 | P1B-3, step S4 |
| [0019](0019-errors-of-the-metrics-call.md) | What an error of the metrics call means | **Accepted** 2026-12-28 | P1B-3, step S4 |
| [0020](0020-what-goes-before-an-overdue-check.md) | What goes before an overdue check while a gesture is held | **Accepted** 2026-12-28 | P1B-3, step S4 |
| [0021](0021-evidence-after-the-limit.md) | What an answer from after the limit of a check proves | **Accepted** 2026-12-28 | P1B-3, step S4 |
| [0022](0022-gesture-that-never-ends.md) | A gesture that the user never ends | Proposed. Option D first. | First test with a device |
| [0023](0023-evidence-heard-late.md) | Good evidence that was made in time and heard much later | Proposed. Option C first. | A real control backend |
| [0024](0024-retries-while-the-phone-is-locked.md) | Reconnects of control while the phone is locked | **Accepted** 2026-12-29 | P1B-3, step S5 |
| [0025](0025-healthy-for-thirty-seconds.md) | What "healthy for 30 seconds" means | **Accepted** 2026-12-29, option D | P1B-3, step S5 |
| [0026](0026-retry-hint-of-a-backend.md) | How long a backend may ask to wait | **Accepted** 2026-12-29, option D | P1B-3, step S5 |
| [0027](0027-stream-attempt-without-a-picture.md) | A stream attempt that brings no sender or no picture | **Accepted** 2026-12-29 | P1B-3, step S5 |
| [0028](0028-no-rebuild-without-isolation.md) | No rebuild after 2,000 ms without isolation | **Accepted** 2026-12-30 | P1B-3, step S6 |
| [0029](0029-confirmation-needs-a-presented-picture.md) | A target confirmation needs a picture of this sender | Proposed. Option C recommended. The maintainer chose the strict direction on 2026-12-31. Supplement of 2027-01-01: a receipt and a source generation. | P1B-4, and at the latest P5 |
| [0030](0030-close-the-old-control-link.md) | An old control link is really closed | **Accepted** 2027-01-01 | Corrections of 007.6.3 |
| [0031](0031-wait-for-the-unlock-with-a-pending-release.md) | A release without an answer waits for the unlock | **Accepted** 2027-01-01 | Corrections of 007.6.3 |
| [0032](0032-the-check-that-completes-path-a.md) | The check that completes path A may fail twice | **Accepted** 2027-01-01 | Corrections of 007.6.3 |
| [0033](0033-repeat-a-release-after-a-reported-end.md) | The original connection repeats a release after a reported end | **Accepted** 2027-01-01 | Corrections of 007.6.3 |
| [0034](0034-evidence-of-a-turn.md) | When a picture shows a turn of the phone | Accepted 2027-01-01 and **superseded** by ADR-0035 on the same day. It never was in `main`. | — |
| [0035](0035-no-input-from-a-picture-before-the-report.md) | A picture from before the report of a turn opens nothing | **Accepted** 2027-01-01 | Corrections of 007.6.3.1 |

[Specification amendments](../spec-amendments.md) lists what each record changes and which contract is in force.

## Process

1. Copy the structure of an existing proposal and take the next number.
2. Include every part that the specification requires: original requirement, evidence of the conflict, proposed change, compatibility impact, alternatives considered, and required regression tests.
3. Open a pull request with status `Proposed`.
4. Only the maintainer changes the status to `Accepted` or `Rejected`. Merging a proposal does not accept it, and neither does conditional acceptance. Only an accepted record overrides the specification.
5. When a status changes, update `docs/spec-amendments.md` in the same pull request.
6. Do not rewrite an accepted record. Add a new one that supersedes it.
