# ADR-0032: The check that completes path A may fail twice

- Status: Accepted
- Accepted: 2027-01-01, under the maintainer's authorization in Master Task 007.6.3, ruling B4
- Date: 2027-01-01
- Amends: [ADR-0016](0016-heartbeat-schedule.md), point 4, its last two sentences
- Classification: Conflict between two accepted records. Finding CR-56.

## Original requirement

ADR-0016, point 4: a check that has to **prove** something fails with its first failure. [ADR-0028](0028-no-rebuild-without-isolation.md): nothing but a real loss ends the original connection while an operation is in doubt, because only that connection can prove the end.

## Evidence of the conflict

The backend reported `OperationEnded` on the original connection, and the release after it worked. Only a good check was missing. One `Transient` answer ended the connection. The new connection proved nothing, so the doubt stayed for as long as the session ran, although nothing was wrong any more. A heartbeat at the same moment could have lost two answers.

## Decision

A check that has to prove something may fail like a heartbeat, **only** if all of this holds:

1. The connection is the original one: the same session and control epoch as the operation in doubt.
2. It reported a valid `OperationEnded` for this operation.
3. A release that began after the report has succeeded.
4. The failure is `Transient`, `Timeout` or `Cancelled`, or the report of the check is not usable: it is not from the time of this check, or its abilities are older than the known ones. Such a report has counted as a failed check since ADR-0016.

Then the failure counts for the three in a row of the heartbeat, together with failures from before the report. The next check is due at its normal time and still has to prove the same. **Any good health report starts the count again.** With the third failure the connection ends as after a lost heartbeat, and path A with it.

Everything else stays:

- The result of the command in doubt is history. No failure and no success changes it, and nothing is sent again.
- Any other error ends the proof at once, as before.
- **What the user said is used up by the first check that fails**, also if the same check was about path A. The exception keeps only what the backend has proved.
- A new connection that should prove the isolation (path B), an answer of the user (path C), a connection that has just opened, and the time before the release has worked have no exception.

If another origin also owes a release and the user has confirmed that one (ADR-0013), a failed check uses up that answer and keeps path A. The two cannot meet today, because input stays closed while something is owed, so no new command can come into doubt.

`Cancelled` has no mark that says whether another try makes sense. The contracts only have `retry_after_ms`. So every `Cancelled` of a health check counts here. A heartbeat treats it in the same way.

## Compatibility impact

None for the interfaces. A doubt whose end was reported can need up to three checks, so some seconds longer. Input stays closed for that time.

## Alternatives considered

- **Every proof may fail twice.** Simple, but after a connection has opened or events were lost, the state would rely on something unproven for longer. The maintainer limited the exception on purpose.
- **Ask again at once.** A backend that always fails would be called without a pause.

## Required regression tests

`path_a_checks.rs`: one, two and three failures in a row for each of the three kinds and the three modes; a good report in between; failures from before the report; every other error; a report from another time; no release yet; paths B and C; a report after the answer of the user; a replaced check and its late answer; a lost link in the same turn; a lock in between; lost authorization, another target, a retry and a stop; the same with the actor, also with checks that hang. `cr_56_one_lost_answer_does_not_give_up_path_a` runs with all tests now.
