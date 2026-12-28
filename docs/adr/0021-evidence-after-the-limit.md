# ADR-0021: What an answer from after the limit of a check proves

- Status: Accepted
- Accepted: 2026-12-28, by the maintainer in Master Task 007.4.1, section E: credible bad news is never lost, and good news that was made after the limit never lifts a restriction. [The last section](#details-that-the-ruling-did-not-name) lists the application to each answer.
- Date: 2026-12-28
- Clarifies: [ADR-0004](0004-control-contract-amendments.md), point 3 (a completed call counts before its timeout), and [ADR-0016](0016-heartbeat-schedule.md), points 2 and 4
- Classification: Gap in accepted records

## Original requirement

ADR-0004, point 3: if a call has finished, its result counts, also if its limit has passed when the actor looks. ADR-0016: health and metrics have 1,500 ms together.

## Evidence of the conflict

A backend goes on while nobody polls the actor, for example because the process sleeps. Minimal case: a check begins at 0, the report is made at 1,510 ms, and the actor wakes at 1,550 ms. The report counted as good. It reset two failures and could open input, although it was made after the limit (CR-35, reproduced). With a timer that is on time, the same check would have failed at 1,500 ms.

## Decision

1. The rule of ADR-0004 stays for every command. Its result is the truth about what happened, however late it is heard.
2. A health report is good only if `began <= observed_us <= began + 1,500 ms`, and not later than now. A report that was **made** in time and **heard** late is good.
3. A report from after the limit is a failed check: one more failure, or the end of a connection that had to prove something.
4. Bad news counts at any time: a lock, a dead link, a lost authorization, an error of its own kind, newer abilities.
5. Metrics carry no time. If they are heard after the common limit, nobody knows when they were read. They count as missing. If they show a change that neither a report nor the picture has shown yet, input stays closed until a new picture.

| Answer | Made in time, heard late | Made after the limit |
|---|---|---|
| Good health report | Good | Failed check |
| Locked, not connected, not authorized | Counts | Counts |
| Error of the health part | Counts by its kind | Counts by its kind |
| Newer capability revision | Adopted by the check | Input closes, the next check adopts it |
| Metrics that agree | Cannot be known: missing | Missing |
| Metrics that differ | Cannot be known: a change | A change |
| Command | Its result | Its result |

## Compatibility impact

No frozen interface changes. An adapter must fill `observed_us` with the time at which it saw the phone, by the clock of the application (KI-27). An adapter that uses the time of the request would hide a late answer.

## Alternatives considered

| Alternative | Why not |
|---|---|
| A completed answer always counts, as for a command | A report from ten minutes later would clear two failures of now |
| The actor drops everything after the limit | A lock that was found late would be lost |
| Compare the time at which the answer is heard | An answer from in time would fail after every sleep of the process, see [ADR-0023](0023-evidence-heard-late.md) |

## Required regression tests

`actor_deadline.rs`: at the limit and 1 µs, 10 ms, 100 ms and 1,000 ms after it, an old and a future report, zero to two failures before, three modes, all bad news, late metrics of a check and of the barrier, equal and different. Property S2.

## Details that the ruling did not name

| Detail | Reason |
|---|---|
| A late value of the metrics is remembered for the next comparison | Otherwise the same value would ask for a new picture again and again, and a static screen sends none |
| Two answers of one barrier are compared with each other, also if one is late. What the first one could not tell is compared with what was known before the barrier. | Otherwise a turn between the two reads would become the known state, and input would open on the picture from before it |
| An orientation that only comes with the second answer is no turn of its own if the metrics of the first one already fit the picture | It is the same turn. A static screen would stay closed. |
| While a barrier runs, late metrics of a check are only missing | The barrier reads the phone itself, twice |
| Late news of newer abilities replace a check that is half done, and that check does not count as a failure | It happens once for each revision, because the next check knows it |
| `connect` and `release_all` stay under ADR-0004 | A connection proves nothing before its first check. A release that has finished did let go of everything, however late it is heard. |
