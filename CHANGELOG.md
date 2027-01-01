# Changelog

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The project will use [Semantic Versioning](https://semver.org) from its first release.

## [Unreleased]

### Added

- Engineering specification `WIN-IOS-MIRROR-SPEC-001`, with a review and ADR proposals.
- Feasibility report, roadmap and hardware validation plan.
- Rust workspace with the `mirrorbridge-contracts` crate.
- Continuous integration on Linux and Windows.
- `mirrorbridge-control` crate: control backend trait, bounded backend events, command validation, and a deterministic mock backend for tests.
- Shared control types in `mirrorbridge-contracts`. Points and movements in `contracts` and `coord` no longer show their values in `Debug`.
- Read-only Windows capability probe script.
- Specification amendments with the contract baseline and a status for every review finding.
- First hardware results from a Windows PC, and the design of the BLE HID feasibility experiment.
- Accepted ADR-0002 to ADR-0006, and contract baseline CB-3.
- Plan for GPU decoding and rendering benchmarks.
- `mirrorbridge-coord` crate: coordinate mapping between the window and the iPhone screen.
- Dependency rule check for the core crates in CI.
- `EventSnapshot::proves_end_of`, which tells whether a snapshot newly proves the end of one command.
- Design record for phase P1B-2, and proposed ADR-0008 about an unknown operation after a restart.
- ADR-0009, accepted: an event sender never waits for capacity or for the reader, but may wait for a mutex.
- ADR-0010, accepted: the position of a scroll depends on the coordinate mode of the backend.
- `mirrorbridge-orchestrator` crate: a deterministic reducer for session state, input gate, cleanup, geometry barrier and command admission. It has no executor and no connection to a device.
- Session state enums, `SessionSnapshot`, `Orientation` and `Reliability` in `mirrorbridge-contracts`.
- The mock backend records how a command moved the pointer and scrolled.
- CI check that a product build contains neither the mock nor a way to create test evidence.
- Plan for phase P1B-3, and proposed ADR-0011 to ADR-0013 about late probe answers, the origin of a pending release, and recovery confirmed by the user.
- ADR-0011, accepted: the evidence of a late probe answer has the age of the sending.
- Orchestrator: schedule of liveness probes, limits of the video pipeline by facts and their times, requests to rebuild the decoder, the renderer or the stream, and a deterministic stream model for tests.
- Orchestrator: a bounded command queue with merging, deadlines, a rate limit, the dispatch policy of ADR-0002, and probes on demand. Every submitted command gets one result.
- Orchestrator: the actor and the executor (step S3). One owner of the state and the backend, `reduce_batch()`, a bounded inbox, a grace time for each closing cause, and a last check directly before `execute`.
- Orchestrator: the heartbeat (step S4). One check each second, three failures end the connection, and a check that has waited for 1,000 ms goes before new commands. Metrics that are only missing limit input and never end the connection. An error that says more than that counts by its kind, whichever call finds it. Only the held gesture and what ends something go before an overdue check. Good news from after the limit of a check proves nothing.
- Orchestrator: `ControlEvent::HealthChecked`, `Refusal::CheckIsDue`, and `ReadRefusal` for what a read of the geometry says about the connection.
- Control: `CommandValidator::continues_gesture`.
- ADR-0015 to ADR-0018, accepted: the grace time of each closing cause, the schedule of the heartbeat, metrics after lost events, and what proves that the phone is unlocked.
- Orchestrator: automatic reconnects (step S5). The stream and control each have a budget of five attempts, delays with a random part that follows from a seed, and at most five automatic starts in 60 s. Control has a second cycle after a pause of 30 s. 30 s of proven health fill the budget again. A phone that refuses because it is locked is asked every 30 s and costs no attempt, for at most 5 minutes. `retry_after_ms` of a backend is never cut short. A reconnect sends no command again and ends no doubt.
- Orchestrator: `Event::Start` has a `retry_seed`, `State::retry_status` shows the schedule of one side, and `Failure` carries the kind of an error with its hint.
- Orchestrator: `ControlEvent::Connected` and `ConnectFailed` say when the backend was called. The new `Event::ReceiverStarted` says the same for a receiver that started late. The limits of the reconnects count from these calls. `ConnectWithheld` says that an automatic attempt came too late for its call, because the 5 minutes of a locked phone were over, so nobody made it. After a connect timeout, the state closes the link itself, and a session ends only after `disconnect()` has returned or run out of time.
- ADR-0014, accepted: the first automatic attempt of the stream has no delay after a reported close.
- ADR-0024 to ADR-0027, accepted: a locked phone, "healthy for 30 s", the retry hint of a backend, and a stream attempt without a sender or a picture.
- Designs for suspend and resume, a safe cancellation of a gesture, and turns that nobody reports. Not implemented.
- The isolation check now runs a whole connection with a backend outside the workspace and without the test feature. No test had run the product configuration before. It also checks every package of the workspace, refuses code that exists only without the feature, and checks the forbidden lines in the release profile.
- Orchestrator: the ways out of an unknown result (step S6). A reported end, a verified rebuild or the answer of the user can end a doubt, each only together with a release and a good check. A release that nobody confirmed stays recorded for the backend that owes it, also after a switch to another one.
- Control: `ControlBackend::longest_operation`, with the default `None`. The user can answer for a command only if its backend declared this limit.
- ADR-0012, ADR-0013 and ADR-0028, accepted: who owes a release, recovery confirmed by the user, and no rebuild without isolation.
- Integration review of phase P1B-3 with 12 findings that are not fixed yet, an audit of all 122 regression contracts, and the plan of phase P1B-4.
- Proposed ADR-0029: the target can be confirmed only after a picture of it was presented.
- ADR-0030 to ADR-0033 and ADR-0035, accepted: an old control link is really closed, a release waits for the unlock, the check that completes path A may fail twice, a release is repeated at most twice after a reported end, and a picture from before the report of a turn opens nothing. ADR-0034 was superseded before it was released.

### Changed

- Orchestrator: every event that reports a failed call has a `Failure` in the place of an `ErrorKind`. `Event::AttemptDue` exists only for tests.
- Orchestrator: a link that failed is closed at once and not with the next connection, and so is one that works when only the user can go on (KI-34).
- Orchestrator: a receiver whose sender shows no picture for 5,000 ms begins again.
- CI runs the three test configurations on Linux in jobs of their own. No command, test or case was removed. Windows does the same now, and the check `Windows` is a summary of its jobs.
- Orchestrator: a result names its command by session and number (`InputIdentity`). A command of a session that nobody knows gets no result.
- Orchestrator: `ProbeSent` and `PeriodicMessage` carry the time at which it happened. A time in the future is refused.
- Orchestrator: only the queue can record a dispatch. `ControlEvent::CommandDispatched` exists only for tests.

### Fixed

- Orchestrator: whoever pressed something stays responsible for its release when its `Up` was refused (CR-57).
- Orchestrator: an old link is closed also after its channel ended silently (CR-61). It closes before the next connection gets its number, so that a turn or a lock that it still reports is heard (CR-70).
- Orchestrator: a release without an answer on a locked phone no longer uses up the reconnects (CR-58), one lost answer no longer ends the connection that completes path A (CR-56), and a release that failed after a reported end is repeated after new evidence (KI-42, CR-63).
- Orchestrator: an unlock that is lost with other events, during or after a refused release, no longer leaves control waiting for ever (KI-36).
- Orchestrator: `retry_after_ms` of a failed call reaches the state (CR-44).
- Orchestrator: a failure of the metrics no longer hides a lock, a lost link or a lost authorization that the same check has seen, and the read of the geometry no longer drops them (CR-18).
- Orchestrator: a failed read of the metrics no longer ends the connection (KI-25), and metrics that return are used again (KI-26).
- Orchestrator: an end that is reported again and again no longer repeats the release (CR-27).
- Orchestrator: a backend without events that refuses a release because of a lock no longer waits for a report that cannot come (CR-30).
- Orchestrator: a waiting command no longer keeps the spare capacity of its text or contacts (CR-13).
- Orchestrator: no request for a probe or a rebuild remains for a stream that ended in the same transition (CR-14).
- Orchestrator: a picture with an older geometry than the confirmed one now closes input until the current picture is back.
- Orchestrator: a probe that was sent after an earlier closure of the input no longer counts for the reopening after a later one.
- Orchestrator: a periodic message that is reported twice counts once for the reopening.
- Orchestrator: a probe that is due together with a stop of the receiver is no longer requested.
