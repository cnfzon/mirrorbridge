//! Regression tests for CR-12, CR-13 and CR-14 of the external review of P1B-3 S2.
//! `docs/phase-1b3-s2-design.md` lists the findings and what the old code did.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, CommandEnvelope, Contact, ControlCommand, CoordinateMode, ErrorKind,
    InputGate, Phase, RelativeMotion, SessionLifecycle, StreamState,
};
use mirrorbridge_control::backend_events;
use mirrorbridge_orchestrator::{
    next_deadline, reduce, CommandOutcome, CommandResult, ControlEvent, Effect, Event,
    EvidenceSupport, InputIdentity, PartState, PipelineHealth, PipelineReport, Refusal, State,
    StreamEvent, Subsystem, Transition, UiEvent, UserEvent, MAX_QUEUED, MAX_QUEUED_BYTES,
    PROBE_INTERVAL_US, STREAM_RECONNECT_US, TAP_TTL_US,
};
use support::{
    button, dpi, tap, target, variable_data, Sim, ALL_VERIFIED, BOTH, CENTER, E1_ON_REQUEST, E2,
    MS, SESSION,
};

const NEXT_SESSION: u128 = 0xB0B;
const MIB: usize = 1 << 20;
const STALE: CommandOutcome = CommandOutcome::NotSent(Refusal::Rejected(ErrorKind::StaleSession));

fn open_sim(mode: CoordinateMode) -> Sim {
    let mut sim = Sim::new(mode);
    open(&mut sim);
    sim
}

fn open(sim: &mut Sim) {
    sim.verify(ALL_VERIFIED);
    sim.start(Some(target()));
    sim.go_live();
    sim.confirm();
    sim.wait(1);
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.clear();
}

// --- CR-12: the identity of a result ---------------------------------------------------

/// Sent for the first time, or again, with its original numbers.
fn command(sim: &Sim, input_id: u64, envelope: &CommandEnvelope) -> Event {
    Event::Command {
        stream_epoch: sim.stream_epoch(),
        input_id,
        envelope: Box::new(envelope.clone()),
    }
}

fn new_tap(sim: &Sim) -> CommandEnvelope {
    CommandEnvelope {
        sequence: 0,
        ..sim.envelope(None, tap())
    }
}

/// The results of one event.
fn results(sim: &mut Sim, event: Event) -> Vec<CommandResult> {
    sim.step(event);
    sim.state.results().to_vec()
}

const fn input(session_id: u128, input_id: u64) -> InputIdentity {
    InputIdentity {
        session_id,
        input_id,
    }
}

/// Session A sent command 1 and ended. Returns the command.
fn ended_after_a_tap() -> (Sim, CommandEnvelope) {
    let mut sim = open_sim(CoordinateMode::Both);
    let old = new_tap(&sim);
    let first = command(&sim, 1, &old);
    let first = results(&mut sim, first);
    assert!(matches!(first[0].outcome, CommandOutcome::Dispatched(_)));
    assert_eq!(first[0].input, input(SESSION, 1));
    sim.answer_command();
    sim.user(UserEvent::Stop);
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    sim.input_id = 0;
    sim.clear();
    (sim, old)
}

/// A new session in which command 1 runs and command 2 waits.
fn next_session(sim: &mut Sim) {
    sim.session = NEXT_SESSION;
    open(sim);
    sim.input_id = 0;
    assert_eq!(sim.submit(None, ControlCommand::ClipboardRead), 1);
    assert_eq!(sim.submit(None, tap()), 2);
    assert!(sim.was_dispatched(1));
    assert_eq!(sim.outcome(2), None);
}

#[test]
fn cr12_01_a_repeated_command_of_the_session_has_one_result() {
    let mut sim = open_sim(CoordinateMode::Both);
    let first = new_tap(&sim);
    let event = command(&sim, 1, &first);
    assert_eq!(results(&mut sim, event.clone()).len(), 1);
    for _ in 0..3 {
        assert_eq!(results(&mut sim, event.clone()), []);
    }
    assert_eq!(sim.sent.len(), 1);
}

#[test]
fn cr12_02_the_same_number_in_two_sessions_is_two_commands() {
    let (mut sim, _) = ended_after_a_tap();
    next_session(&mut sim);
    let own: Vec<InputIdentity> = sim.results.iter().map(|(_, r)| r.input).collect();
    assert_eq!(own, [input(NEXT_SESSION, 1)]);
    assert_ne!(own[0], input(SESSION, 1));
}

/// The old code said "not sent" about a command that was sent, once for each repetition.
#[test]
fn cr12_03_a_finished_command_of_an_ended_session_gets_no_second_result() {
    let (mut sim, old) = ended_after_a_tap();
    let event = command(&sim, 1, &old);
    let before = sim.state.clone();
    for times in 1..=3 {
        assert_eq!(results(&mut sim, event.clone()), []);
        assert!(sim.state.same_core(&before));
        assert_eq!(sim.state.counters().stale, before.counters().stale + times);
    }
}

#[test]
fn cr12_04_a_late_command_without_a_session_gets_one_result() {
    let (mut sim, old) = ended_after_a_tap();
    let event = command(&sim, 2, &old);
    let now = sim.state.now_us();
    let late = results(&mut sim, event.clone());
    assert_eq!(
        late,
        [CommandResult {
            input: input(SESSION, 2),
            outcome: STALE
        }]
    );
    assert_eq!(results(&mut sim, event), []);
    assert_eq!(sim.state.now_us(), now);

    // No session ever existed, so nothing is known about the command.
    let none = reduce(&State::new(), command(&sim, 1, &old), 5).next;
    assert_eq!((none.results().len(), none.counters().stale), (0, 1));
}

/// Command 2 waits in the new session while command 2 of the old one arrives.
#[test]
fn cr12_05_a_late_command_does_not_touch_a_waiting_one() {
    let (mut sim, old) = ended_after_a_tap();
    next_session(&mut sim);
    let late = command(&sim, 2, &old);
    let late = results(&mut sim, late);
    assert_eq!(late.len(), 1);
    assert_eq!((late[0].input, late[0].outcome), (input(SESSION, 2), STALE));
    assert_eq!(sim.queue_len(), 1);
    assert_eq!(sim.outcome(2), None, "its own command has no result yet");
    sim.answer_command();
    sim.wait(10 * MS);
    assert!(sim.was_dispatched(2));
    assert_eq!(sim.sent.len(), 2);
    assert_eq!(sim.sent[1].1.session_id, NEXT_SESSION);
}

#[test]
fn cr12_06_a_late_command_does_not_touch_a_sent_one() {
    let (mut sim, old) = ended_after_a_tap();
    next_session(&mut sim);
    let before = sim.state.clone();
    let event = command(&sim, 1, &old);
    assert_eq!(results(&mut sim, event), [], "it was sent in session A");
    assert!(sim.state.same_core(&before));
    assert!(sim.was_dispatched(1));
}

#[test]
fn cr12_07_a_command_after_the_gate_closed_gets_its_result_once() {
    let mut sim = open_sim(CoordinateMode::Both);
    let late = new_tap(&sim);
    sim.auto.present = false;
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    assert!(!sim.is_open());
    let event = command(&sim, 1, &late);
    let refused = results(&mut sim, event.clone());
    assert_eq!(refused[0].input, input(SESSION, 1));
    let closed = CommandOutcome::NotSent(Refusal::GateClosed(InputGate::GeometryPending));
    assert_eq!(refused[0].outcome, closed);
    assert_eq!(results(&mut sim, event), []);
}

/// Three moments: while the session stops, in the transition in which it ends, and after.
#[test]
fn cr12_08_a_command_after_a_stop_gets_its_result_once() {
    let mut sim = open_sim(CoordinateMode::Both);
    let late = new_tap(&sim);
    sim.auto = support::Auto::NONE;
    sim.user(UserEvent::Stop);
    let event = command(&sim, 1, &late);
    let refused = results(&mut sim, event.clone());
    let stopping = CommandOutcome::NotSent(Refusal::GateClosed(InputGate::Closed));
    assert_eq!(refused[0].outcome, stopping);
    assert_eq!(results(&mut sim, event), []);

    sim.now += 10_000 * MS; // The deadline of the stop ends the session first.
    let event = command(&sim, 2, &late);
    let refused = results(&mut sim, event.clone());
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    assert_eq!(refused.len(), 1);
    assert_eq!(
        (refused[0].input, refused[0].outcome),
        (input(SESSION, 2), STALE)
    );
    assert_eq!(results(&mut sim, event), []);

    let event = command(&sim, 1, &late);
    assert_eq!(
        results(&mut sim, event),
        [],
        "it has its result from before"
    );
}

#[test]
fn cr12_09_a_merge_names_the_command_of_the_same_session() {
    let (mut sim, _) = ended_after_a_tap();
    next_session(&mut sim);
    let by = |dx_counts| ControlCommand::MoveRelative {
        motion: RelativeMotion {
            dx_counts,
            dy_counts: 0,
        },
    };
    let older = sim.submit(None, by(1));
    let newer = sim.submit(None, by(2));
    let into = CommandOutcome::MergedInto(input(NEXT_SESSION, older));
    assert_eq!(sim.outcome(newer), Some(into));

    // The newest position of a finger takes over the work of the older one.
    let touch = |phase| ControlCommand::Touch {
        gesture_id: 9,
        contact: contact(phase, 0),
    };
    sim.submit(Some(9), touch(Phase::Down));
    let older = sim.submit(Some(9), touch(Phase::Move));
    let newer = sim.submit(Some(9), touch(Phase::Move));
    let into = CommandOutcome::MergedInto(input(NEXT_SESSION, newer));
    assert_eq!(sim.outcome(older), Some(into));
}

#[test]
fn cr12_10_the_highest_numbers_work_once() {
    let mut sim = open_sim(CoordinateMode::Both);
    let late = new_tap(&sim);
    for id in [u64::MAX - 1, u64::MAX] {
        let event = command(&sim, id, &late);
        let first = results(&mut sim, event.clone());
        assert_eq!(first.len() + sim.queue_len(), 1);
        assert_eq!(results(&mut sim, event), []);
        sim.answer_command();
        sim.wait(10 * MS);
        assert_eq!(sim.queue_len(), 0);
        sim.answer_command();
        assert!(sim.was_dispatched(id));
    }
    sim.user(UserEvent::Stop);
    // Nothing is higher than the maximum, so nothing of this session is new any more.
    for id in [1, u64::MAX - 1, u64::MAX] {
        let event = command(&sim, id, &late);
        assert_eq!(results(&mut sim, event), []);
    }

    let (mut sim, old) = ended_after_a_tap();
    let event = command(&sim, u64::MAX, &old);
    assert_eq!(results(&mut sim, event.clone()).len(), 1);
    assert_eq!(results(&mut sim, event), []);
}

/// Only the last session is remembered. A command of an older one gets no result, so it
/// can never get a second one.
#[test]
fn cr12_11_an_older_session_gets_no_results() {
    let (mut sim, old) = ended_after_a_tap();
    next_session(&mut sim);
    sim.user(UserEvent::Stop);
    sim.answer_command(); // The actor always reports how the running one ended.
    assert_eq!(sim.view().lifecycle, SessionLifecycle::Stopped);
    for id in [1, 2, 3] {
        let event = command(&sim, id, &old);
        assert_eq!(results(&mut sim, event), []);
    }
}

// --- CR-13: the memory of the queue ----------------------------------------------------

const fn contact(phase: Phase, offset_ms: u32) -> Contact {
    Contact {
        id: 0,
        point: CENTER,
        phase,
        offset_ms,
    }
}

/// The same contents in a much larger allocation.
fn roomy(text: &str) -> String {
    let mut large = String::with_capacity(MIB);
    large.push_str(text);
    large
}

fn roomy_contacts() -> Vec<Contact> {
    let mut large = Vec::with_capacity(MIB / size_of::<Contact>());
    large.extend([contact(Phase::Down, 0), contact(Phase::Up, 50)]);
    large
}

/// Commands with little in a lot of memory. `clone()` would lose the capacity.
fn hostile(kind: usize) -> ControlCommand {
    match kind {
        0 => ControlCommand::Text { text: roomy("x") },
        1 => ControlCommand::Text {
            text: roomy("0123456789abcdef"),
        },
        2 => ControlCommand::ClipboardWrite { text: roomy("x") },
        3 => ControlCommand::ClipboardWrite {
            text: roomy("0123456789abcdef"),
        },
        4 => ControlCommand::MultiTouch {
            contacts: roomy_contacts(),
        },
        5 => {
            // A long text that was shortened keeps its memory.
            let mut text = "ä€🙂".repeat(MIB / 9);
            text.truncate(9);
            ControlCommand::Text { text }
        }
        _ => ControlCommand::Text { text: roomy("") },
    }
}

fn submission(sim: &Sim, command: ControlCommand) -> Event {
    let gesture = matches!(command, ControlCommand::MultiTouch { .. }).then_some(1);
    let mut envelope = sim.envelope(gesture, ControlCommand::ClipboardRead);
    envelope.sequence = 0;
    envelope.deadline_us = u64::MAX;
    envelope.command = command;
    Event::Command {
        stream_epoch: sim.stream_epoch(),
        input_id: sim.input_id + 1,
        envelope: Box::new(envelope),
    }
}

/// Size and memory of the variable data of everything that the state owns.
fn owned(state: &State) -> (usize, usize) {
    let queued = state.queued().map(|waiting| &waiting.envelope);
    let all = queued.chain(state.outgoing());
    all.map(|envelope| variable_data(&envelope.command))
        .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
}

#[test]
fn cr13_01_a_waiting_command_owns_only_its_contents() {
    for kind in 0..=6 {
        let mut sim = open_sim(CoordinateMode::Both);
        sim.submit(None, ControlCommand::ClipboardRead);
        let expected = hostile(kind);
        assert!(variable_data(&expected).1 >= MIB / 2, "{kind} is hostile");
        let next = reduce(&sim.state, submission(&sim, hostile(kind)), sim.now).next;
        assert_eq!(next.queued().count(), 1, "{kind}: {:?}", next.results());
        let (size, memory) = owned(&next);
        assert_eq!(memory, size, "{kind}");
        let waiting = next.queued().next().expect("one waits");
        assert_eq!(waiting.envelope.command, expected, "the contents stay");
    }
}

#[test]
fn cr13_02_an_outgoing_command_owns_only_its_contents() {
    for kind in 0..=6 {
        let sim = open_sim(CoordinateMode::Both);
        let next = reduce(&sim.state, submission(&sim, hostile(kind)), sim.now).next;
        let outgoing = next.outgoing().expect("it goes straight out");
        assert_eq!(outgoing.command, hostile(kind));
        let (size, memory) = owned(&next);
        assert_eq!(memory, size, "{kind}");
    }
}

/// Unicode at the border of the limit is neither cut nor changed.
#[test]
fn cr13_03_the_limit_counts_bytes_and_cuts_nothing() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, ControlCommand::ClipboardRead);
    let mut text = roomy(&"🙂".repeat(MAX_QUEUED_BYTES / 4));
    assert_eq!(text.len(), MAX_QUEUED_BYTES);
    let full = ControlCommand::Text { text: text.clone() };
    let next = reduce(&sim.state, submission(&sim, full.clone()), sim.now).next;
    assert_eq!(owned(&next), (MAX_QUEUED_BYTES, MAX_QUEUED_BYTES));
    let waiting = next.queued().next().expect("it fits exactly");
    assert_eq!(waiting.envelope.command, full);

    text.push('x');
    let too_large = ControlCommand::ClipboardWrite { text };
    let next = reduce(&sim.state, submission(&sim, too_large), sim.now).next;
    let refused = CommandOutcome::NotSent(Refusal::TooLarge);
    assert_eq!(next.results()[0].outcome, refused);
    assert_eq!(owned(&next), (0, 0));
}

/// 64 commands of 1 MiB each hold 64 bytes. Nothing is left after the queue is empty.
#[test]
fn cr13_04_a_full_queue_owns_only_its_contents() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, ControlCommand::ClipboardRead);
    for _ in 0..MAX_QUEUED {
        let event = submission(&sim, hostile(0));
        sim.input_id += 1;
        sim.send(event); // Checks the memory after every transition too.
    }
    assert_eq!(sim.queue_len(), MAX_QUEUED);
    assert_eq!(owned(&sim.state), (MAX_QUEUED, MAX_QUEUED));
    // Refused, cancelled, stopped: nothing stays behind.
    let refused = reduce(&sim.state, submission(&sim, hostile(4)), sim.now).next;
    assert_eq!(refused.results().len(), 1);
    assert_eq!(owned(&refused), (MAX_QUEUED, MAX_QUEUED));
    sim.user(UserEvent::Stop);
    assert_eq!(owned(&sim.state), (0, 0));
}

/// The queue and the outgoing command share the limit.
#[test]
fn cr13_05_a_dispatch_does_not_double_the_limit() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.submit(None, ControlCommand::ClipboardRead);
    for _ in 0..2 {
        let text = "x".repeat(MAX_QUEUED_BYTES / 2);
        sim.submit(None, ControlCommand::Text { text });
    }
    assert_eq!(owned(&sim.state).1, MAX_QUEUED_BYTES);
    sim.answer_command();
    sim.wait(10 * MS);
    assert_eq!(sim.queue_len(), 1);
    assert_eq!(sim.sent.len(), 2);
}

// --- CR-14: requests that nobody needs any more ----------------------------------------

/// A receiver that takes requests, with a probe that was answered at `sim.now`. The next
/// one is due 500 ms later, and the reconnect 2,000 ms later.
fn after_an_answer(support: EvidenceSupport) -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = support;
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    serve(&mut sim);
    sim.wait(300 * MS);
    let requested = sim.state.evidence_view().expect("connected");
    assert_eq!(requested.requested_probe, None);
    sim
}

fn serve(sim: &mut Sim) {
    let view = sim.state.evidence_view().expect("connected");
    let probe_id = view.requested_probe.expect("due");
    let sent_us = sim.now;
    sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
}

fn stream(sim: &Sim, event: StreamEvent) -> Event {
    Event::Stream {
        session_id: sim.session,
        stream_epoch: sim.stream_epoch(),
        event,
    }
}

fn stop(sim: &Sim) -> Event {
    Event::User {
        session_id: sim.session,
        event: UserEvent::Stop,
    }
}

const fn is_probe(effect: &Effect) -> bool {
    matches!(effect, Effect::SendProbe { .. })
}

/// One transition, with the general check of every effect.
fn step(sim: &Sim, event: Event, at_us: u64) -> Transition<State, Effect> {
    let result = reduce(&sim.state, event, at_us);
    support::assert_transition(&sim.state, &result.next, &result.effects);
    result
}

fn stream_state(state: &State) -> StreamState {
    state.snapshot().expect("a session").presentation.stream
}

/// Scenarios 1, 2, 5, 9 to 12: a periodic probe becomes due, and then something ends the
/// stream, at the same moment or after a stall of the loop.
#[test]
fn cr14_01_a_periodic_probe_does_not_outlive_its_stream() {
    for support in [E1_ON_REQUEST, BOTH] {
        let sim = after_an_answer(support);
        let answered = sim.now - 300 * MS;
        let due = answered + PROBE_INTERVAL_US;
        assert!(step(&sim, Event::Tick, due).effects.iter().any(is_probe));
        for late in [0, 1, 100, 1_500, 2_000, 5_000] {
            let at_us = due + late * MS;
            for (event, state) in [
                (StreamEvent::TransportClosed, StreamState::Recovering),
                (StreamEvent::Fatal, StreamState::Failed),
            ] {
                let result = step(&sim, stream(&sim, event), at_us);
                assert!(!result.effects.iter().any(is_probe), "{state:?} +{late}");
                assert_eq!(stream_state(&result.next), state);
                // The first reconnect after a reported close starts at once (ADR-0014).
                let starts = u64::from(state == StreamState::Recovering);
                let epoch = sim.state.stream_epoch().map(|epoch| epoch + starts);
                assert_eq!(result.next.stream_epoch(), epoch);
            }
            let result = step(&sim, stop(&sim), at_us);
            assert!(!result.effects.iter().any(is_probe));
            let stops = |e: &Effect| matches!(e, Effect::StopReceiver { .. });
            assert_eq!(result.effects.iter().filter(|e| stops(e)).count(), 1);
        }
    }
}

/// Scenarios 8, 11 and 13: the loop stands still over the reconnect threshold. Before
/// it, the probe is still needed, although input is closed: its answer can reopen it.
#[test]
fn cr14_02_a_stall_keeps_a_probe_only_before_the_reconnect() {
    let sim = after_an_answer(E1_ON_REQUEST);
    let answered = sim.now - 300 * MS;
    for (after, state, kept) in [
        (PROBE_INTERVAL_US, StreamState::Live, true),
        (1_500 * MS, StreamState::Stalled, true),
        (STREAM_RECONNECT_US - 1, StreamState::Stalled, true),
        (STREAM_RECONNECT_US, StreamState::Recovering, false),
        (5_000 * MS, StreamState::Recovering, false),
    ] {
        let result = step(&sim, Event::Tick, answered + after);
        assert_eq!(stream_state(&result.next), state, "{after}");
        let probes = result.effects.iter().filter(|e| is_probe(e)).count();
        assert_eq!(probes, usize::from(kept), "{after}");
        assert_eq!(support::reconnects(&result.next, Subsystem::Stream), !kept);
    }
}

/// Scenarios 3, 4 and 5 with a tap that needs a probe. A dispatch is decided only after
/// the event, so this case was never wrong.
#[test]
fn cr14_03_a_probe_for_a_command_is_requested_only_after_the_event() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.user(UserEvent::Stop);
    sim.session += 1;
    sim.support = E1_ON_REQUEST;
    sim.start(Some(target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    serve(&mut sim);
    sim.wait(PROBE_INTERVAL_US);
    serve(&mut sim);
    sim.confirm();
    sim.wait(260 * MS); // The evidence is too old for a tap.
    assert!(sim.is_open(), "{:?}", sim.causes());
    let motion = support::motion();
    sim.submit(None, motion);
    sim.answer_command();
    let tap = sim.submit(None, tap());
    let slot = next_deadline(&sim.state).expect("the next slot");
    assert!(step(&sim, Event::Tick, slot).effects.iter().any(is_probe));
    for event in [
        stream(&sim, StreamEvent::TransportClosed),
        stream(&sim, StreamEvent::Fatal),
        stop(&sim),
    ] {
        for at_us in [slot, slot + 1, slot + 10 * MS] {
            let result = step(&sim, event.clone(), at_us);
            assert!(!result.effects.iter().any(is_probe), "{event:?}");
            assert_eq!(result.next.results()[0].input, sim.input(tap));
        }
    }
}

/// Scenarios 6, 7, 14, 15 and 16: replacements, repetitions and late reports.
#[test]
fn cr14_04_nothing_comes_back_from_a_probe_that_was_not_sent() {
    let mut sim = after_an_answer(BOTH);
    let due = next_deadline(&sim.state).expect("the next probe");
    let asked = step(&sim, Event::Tick, due).effects;
    let probe_id = asked.iter().find_map(|effect| match effect {
        Effect::SendProbe { probe_id, .. } => Some(*probe_id),
        _ => None,
    });
    let probe_id = probe_id.expect("a request");
    sim.now = due;
    let closed = stream(&sim, StreamEvent::TransportClosed);
    let effects = sim.step(closed.clone());
    assert!(!effects.iter().any(is_probe));
    let sent_us = sim.now;
    let late = stream(&sim, StreamEvent::ProbeSent { probe_id, sent_us });
    for event in [closed, late.clone()] {
        let before = sim.state.clone();
        assert_eq!(sim.step(event), []);
        assert!(sim.state.same_core(&before));
    }
    // A new stream, and later a new session.
    let effects = sim.attempt(Subsystem::Stream);
    assert!(!effects.iter().any(is_probe));
    let before = sim.state.clone();
    assert_eq!(sim.step(late.clone()), []);
    assert!(sim.state.same_core(&before));
    sim.connect_sender(None);
    let view = sim.state.evidence_view().expect("connected");
    assert!(view.requested_probe.expect("due at once") > probe_id);
    sim.user(UserEvent::Stop);
    sim.session += 1;
    sim.start(Some(target()));
    let before = sim.state.clone();
    assert_eq!(sim.step(late), []);
    assert!(sim.state.same_core(&before));
}

/// Several deadlines in one transition ask for one probe at most, and the report of a
/// probe that was requested in the same transition leaves none to send.
#[test]
fn cr14_05_a_reported_probe_is_not_sent_again() {
    let sim = after_an_answer(E1_ON_REQUEST);
    let due = next_deadline(&sim.state).expect("the next probe");
    let requested = step(&sim, Event::Tick, due).next;
    let view = requested.evidence_view().expect("connected");
    let probe_id = view.requested_probe.expect("requested");
    let report = StreamEvent::ProbeSent {
        probe_id,
        sent_us: due,
    };
    let result = step(&sim, stream(&sim, report), due);
    assert!(!result.effects.iter().any(is_probe));
}

/// The decoder has been broken for 2,000 ms, and at the same moment the stream ends.
#[test]
fn cr14_06_nothing_is_rebuilt_for_a_stream_that_ended() {
    let broken = |decoder, renderer| PipelineReport {
        decoder,
        renderer,
        queue_over_limit: false,
        partial_since_us: None,
        undecoded_since_us: None,
        unpresented_since_us: None,
    };
    for report in [
        broken(PartState::Failed, PartState::Working),
        broken(PartState::Working, PartState::Failed),
    ] {
        let mut sim = Sim::new(CoordinateMode::Both);
        sim.support = E2;
        open(&mut sim);
        let start = sim.now;
        sim.stream(StreamEvent::PipelineReported(report));
        for _ in 0..3 {
            sim.now += 500 * MS;
            let received_us = sim.now;
            sim.stream(StreamEvent::PeriodicMessage { received_us });
        }
        let due = start + STREAM_RECONNECT_US;
        let rebuilds = |effects: &[Effect]| {
            let rebuild = |e: &&Effect| {
                matches!(
                    e,
                    Effect::RebuildDecoder { .. } | Effect::RebuildRenderer { .. }
                )
            };
            effects.iter().filter(rebuild).count()
        };
        assert_eq!(rebuilds(&step(&sim, Event::Tick, due).effects), 1);
        for event in [
            stream(&sim, StreamEvent::Fatal),
            stream(&sim, StreamEvent::TransportClosed),
            stop(&sim),
        ] {
            assert_eq!(rebuilds(&step(&sim, event, due).effects), 0);
        }
    }
}

/// No defect: a request of the geometry can outlive its barrier. It changes nothing, and
/// its answer is stale. An executor of S3 must not let it delay a release.
#[test]
fn cr14_07_an_old_request_of_the_geometry_has_no_effect() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.ui(UiEvent::DpiChanged(dpi(144)));
    let due = next_deadline(&sim.state).expect("the picture has settled");
    let resized = Event::Ui {
        session_id: sim.session,
        event: UiEvent::DpiChanged(dpi(120)),
    };
    let result = step(&sim, resized, due);
    let read = result.effects.iter().find_map(|e| match e {
        Effect::ReadGeometry { request_id, .. } => Some(*request_id),
        _ => None,
    });
    let answer = Event::Control {
        session_id: sim.session,
        control_epoch: sim.control_epoch(),
        event: ControlEvent::GeometryRead {
            request_id: read.expect("requested before the change"),
            reading: sim.geometry_reading(),
        },
    };
    let after = reduce(&result.next, answer, due);
    assert!(after.effects.is_empty() && after.next.same_core(&result.next));
    assert_eq!(
        after.next.counters().stale,
        result.next.counters().stale + 1
    );
}

/// What releases or stops something survives every event of the same transition, also for
/// a connection that is already gone.
#[test]
fn cr14_08_a_cleanup_is_never_filtered() {
    let mut sim = open_sim(CoordinateMode::Both);
    sim.auto.release = false;
    sim.submit(Some(7), button(true));
    sim.answer_command();
    sim.wait(10 * MS);
    sim.submit(None, ControlCommand::ClipboardRead);
    assert_eq!(sim.sent.len(), 2, "it runs");
    sim.submit(Some(7), button(false)); // Its loss needs a cleanup.
    let lost = sim.now + TAP_TTL_US;
    let release = |e: &Effect| matches!(e, Effect::Release { .. });
    let (sender, mut receiver) = backend_events(sim.session, sim.control_epoch());
    sender.send(BackendEventKind::Disconnected, sim.now);
    for event in [
        Event::Tick,
        stream(&sim, StreamEvent::Fatal),
        stream(&sim, StreamEvent::TransportClosed),
        stop(&sim),
        Event::Control {
            session_id: sim.session,
            control_epoch: sim.control_epoch(),
            event: ControlEvent::Observed(Box::new(receiver.read())),
        },
    ] {
        let effects = step(&sim, event.clone(), lost).effects;
        assert_eq!(
            effects.iter().filter(|e| release(e)).count(),
            1,
            "{event:?}"
        );
    }
    let effects = step(&sim, stop(&sim), lost).effects;
    assert!(effects.iter().any(|e| matches!(e, Effect::DropCommand(_))));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::StopReceiver { .. })));
    // The last deadline of the stop closes the connection, although nobody waits.
    sim.auto = support::Auto::NONE;
    sim.user(UserEvent::Stop);
    let effects = step(&sim, Event::Tick, sim.now + 10_000 * MS).effects;
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::Disconnect { .. })));
}
