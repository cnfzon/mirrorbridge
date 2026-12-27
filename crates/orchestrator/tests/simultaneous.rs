//! Deadlines and events of the same moment. An effect that the event has made
//! pointless must not reach the executor.

mod support;

use mirrorbridge_contracts::CoordinateMode;
use mirrorbridge_orchestrator::{
    reduce, Effect, Event, PipelineHealth, StreamEvent, UserEvent, PROBE_INTERVAL_US,
};
use support::{Sim, BOTH, MS};

/// A receiver that takes requests, with a probe that was answered at `sim.now`.
fn after_an_answer() -> Sim {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.support = BOTH;
    sim.start(Some(support::target()));
    sim.connect_sender(None);
    sim.pipeline(PipelineHealth::Healthy);
    sim.frame();
    let view = sim.state.evidence_view().expect("connected");
    let probe_id = view.requested_probe.expect("the first one is due at once");
    let sent_us = sim.now;
    sim.stream(StreamEvent::ProbeSent { probe_id, sent_us });
    sim.stream(StreamEvent::ProbeAnswered { probe_id });
    sim
}

/// The receiver is about to stop, so no probe may be sent through it.
#[test]
fn a_periodic_probe_that_is_due_with_a_stop_is_not_requested() {
    let sim = after_an_answer();
    let stop = Event::User {
        session_id: sim.session,
        event: UserEvent::Stop,
    };
    let due = sim.now + PROBE_INTERVAL_US;
    for at_us in [due, due + 1, due + 200 * MS] {
        let effects = reduce(&sim.state, stop.clone(), at_us).effects;
        let probe = |e: &Effect| matches!(e, Effect::SendProbe { .. });
        assert!(!effects.iter().any(probe), "{effects:?}");
        let stops = |e: &Effect| matches!(e, Effect::StopReceiver { .. });
        assert!(effects.iter().any(stops), "{effects:?}");
    }
}
