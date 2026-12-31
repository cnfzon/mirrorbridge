//! The reducer drives the mock backend through its effects, in virtual time.
//!
//! The rig is a plain loop and not the actor of P1B-3: it performs one effect after
//! the other. The mock is a simulation, so nothing here is evidence about a phone.

mod support;

use mirrorbridge_contracts::{Clock, DeviceMetrics};
use mirrorbridge_contracts::{
    CommandIdentity, ConnectContext, ControlCommand, ControlState, CoordinateMode, Delivery,
    ErrorKind, InputGate, OperationIsolation, RecoveryReason, SessionLifecycle,
};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockBackend, MockHandle, MockScript, Outcome, ScrollKind,
    TraceStep, VirtualClock,
};
use mirrorbridge_control::{BackendEventReceiver, ControlBackend};
use mirrorbridge_orchestrator::{
    ClosingCause, ControlEvent, Effect, Refusal, Report, StateReading, Subsystem,
    TransportEvidence, UiEvent, UserEvent,
};
use support::{
    button, capabilities, connect_failed, dpi, key, motion, scroll, tap, target, Auto, Sim,
    ALL_VERIFIED, CENTER, MS,
};

struct Rig {
    sim: Sim,
    clock: VirtualClock,
    backend: MockBackend,
    phone: MockHandle,
    /// The receiver and the epoch of its connection. A closed channel does not tell
    /// which connection it belonged to, so the owner has to know (P-05).
    events: Option<(u64, BackendEventReceiver)>,
    /// How many effects were performed.
    performed: usize,
}

impl Rig {
    fn new(mode: CoordinateMode, change: impl FnOnce(&mut MockScript)) -> Self {
        let mut script = MockScript {
            capabilities: capabilities(mode),
            ..MockScript::default()
        };
        change(&mut script);
        let clock = VirtualClock::new();
        let (backend, phone) = MockBackend::new(script, &clock);
        let mut sim = Sim::new(mode);
        sim.auto = Auto {
            connect: false,
            release: false,
            read_state: false,
            disconnect: false,
            ..Auto::ALL
        };
        clock.advance_to(sim.now);
        Self {
            sim,
            clock,
            backend,
            phone,
            events: None,
            performed: 0,
        }
    }

    /// A session in which everything works and input is open.
    fn active(mode: CoordinateMode, change: impl FnOnce(&mut MockScript)) -> Self {
        let mut rig = Self::new(mode, change);
        rig.sim.verify(ALL_VERIFIED);
        rig.sim.start(Some(target()));
        rig.sim.go_live();
        rig.settle();
        rig.sim.run(300 * MS);
        rig.settle();
        rig.sim.confirm();
        rig.settle();
        assert_eq!(rig.sim.gate(), InputGate::Open, "{:?}", rig.sim.causes());
        rig
    }

    /// The time of the backend passes in the session too.
    fn catch_up(&mut self) {
        let now_us = self.clock.now_us();
        if now_us > self.sim.now {
            self.sim.wait(now_us - self.sim.now);
        } else {
            self.clock.advance_to(self.sim.now);
        }
    }

    /// Performs all effects and delivers all events, until nothing is left.
    fn settle(&mut self) {
        loop {
            self.catch_up();
            if let Some((control_epoch, events)) = &mut self.events {
                let event = ControlEvent::Observed(Box::new(events.read()));
                self.sim.send_control(*control_epoch, event);
            }
            let Some((_, effect)) = self.sim.log.get(self.performed).copied() else {
                return;
            };
            self.performed += 1;
            self.perform(effect);
        }
    }

    fn perform(&mut self, effect: Effect) {
        match effect {
            Effect::Connect {
                session_id,
                control_epoch,
                ..
            } => {
                let context = ConnectContext {
                    session_id,
                    control_epoch,
                    device_ref: "synthetic-device".into(),
                    timeout_ms: 5_000,
                };
                let result = self.clock.block_on(self.backend.connect(context));
                let events = self.backend.take_events();
                self.events = events.map(|events| (control_epoch, events));
                self.catch_up();
                let event = match result {
                    Ok(capabilities) => ControlEvent::Connected {
                        capabilities: Box::new(capabilities),
                        reports_events: self.events.is_some(),
                        called_us: 0,
                        isolation: self.backend.operation_isolation(),
                    },
                    Err(error) => connect_failed(&error),
                };
                self.sim.send_control(control_epoch, event);
            }
            Effect::Release {
                control_epoch,
                cleanup_id,
                attempt,
                ..
            } => {
                let result = self.clock.block_on(self.backend.release_all());
                self.catch_up();
                let result = result.map_err(|error| error.kind);
                self.sim
                    .finish_cleanup(control_epoch, cleanup_id, attempt, result);
            }
            Effect::ReadState {
                control_epoch,
                request_id,
                ..
            } => {
                let began_us = self.clock.now_us();
                let result = self.read_state().map(Box::new);
                self.catch_up();
                let event = ControlEvent::StateRead {
                    request_id,
                    began_us,
                    result: result.map_err(Into::into),
                };
                self.sim.send_control(control_epoch, event);
            }
            Effect::Disconnect { control_epoch, .. } => {
                let _ = self.clock.block_on(self.backend.disconnect());
                self.events = None;
                self.catch_up();
                self.sim
                    .send_control(control_epoch, ControlEvent::Disconnected);
            }
            Effect::Dispatch(identity) => {
                let mut sent = self.sim.sent.iter().map(|(_, envelope)| envelope);
                let envelope = sent.find(|e| e.identity() == identity).cloned();
                let envelope = envelope.expect("the command of the effect");
                let longest = self.backend.longest_operation(&envelope.command);
                let result = self.clock.block_on(self.backend.execute(envelope));
                let (delivery, error) = match result {
                    Ok(answer) => (answer.delivery, None),
                    Err(error) => (error.delivery, Some(error.kind)),
                };
                let sequence = identity.sequence;
                let event = ControlEvent::CommandFinished {
                    sequence,
                    delivery,
                    error: error.map(Into::into),
                    longest_us: longest.map(|it| u64::try_from(it.as_micros()).expect("short")),
                };
                self.catch_up();
                self.sim.send_control(identity.control_epoch, event);
            }
            _ => {}
        }
    }

    fn read_state(&mut self) -> Result<StateReading, ErrorKind> {
        let health = self.clock.block_on(self.backend.health_check());
        let metrics = self.clock.block_on(self.backend.device_metrics());
        Ok(StateReading {
            health: health.map_err(|error| error.kind)?,
            capabilities: self.backend.capabilities(),
            metrics: metrics.map_err(|error| error.kind)?,
            are_metrics_late: false,
            orientations: [None, None],
        })
    }

    /// Admits a command and sends it. Returns how far it got.
    fn send(
        &mut self,
        gesture_id: Option<u64>,
        command: ControlCommand,
    ) -> Result<Delivery, Refusal> {
        self.sim.wait(1);
        self.clock.advance_to(self.sim.now);
        let envelope = self.sim.envelope(gesture_id, command);
        self.sim.admit(&envelope)?;
        let sequence = self.sim.dispatch(gesture_id, envelope.command.clone());
        // `dispatch` creates the same command a microsecond later.
        self.clock.advance_to(self.sim.now);
        let envelope = mirrorbridge_contracts::CommandEnvelope {
            created_us: self.sim.now,
            ..envelope
        };
        let result = self.clock.block_on(self.backend.execute(envelope));
        let delivery = match result {
            Ok(answer) => answer.delivery,
            Err(error) => error.delivery,
        };
        self.catch_up();
        self.sim.finish(sequence, delivery);
        self.settle();
        Ok(delivery)
    }

    fn steps(&self) -> Vec<TraceStep> {
        self.phone.trace().iter().map(|entry| entry.step).collect()
    }

    fn count(&self, step: TraceStep) -> usize {
        self.steps().iter().filter(|s| **s == step).count()
    }
}

#[test]
fn p1b2_p14_01_a_scroll_with_a_position_scrolls_as_its_mode_says() {
    let pointer = |rig: &Rig| -> Vec<TraceStep> {
        let steps = rig.steps().into_iter();
        steps
            .filter(|s| matches!(s, TraceStep::PointerMoved | TraceStep::Scrolled(_)))
            .collect()
    };
    let relative = TraceStep::Scrolled(ScrollKind::Relative);
    let at_position = TraceStep::Scrolled(ScrollKind::AtPosition);

    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    for at in [None, Some(CENTER)] {
        assert_eq!(
            rig.send(None, scroll(at)),
            Ok(Delivery::BackendAcknowledged)
        );
    }
    assert_eq!(pointer(&rig), [relative, relative], "no pointer movement");

    for mode in [CoordinateMode::Both, CoordinateMode::Absolute] {
        let mut rig = Rig::active(mode, |_| {});
        assert!(rig.send(None, scroll(Some(CENTER))).is_ok());
        assert_eq!(pointer(&rig), [TraceStep::PointerMoved, at_position]);
        let without = rig.send(None, scroll(None));
        if mode == CoordinateMode::Both {
            assert!(without.is_ok());
            assert_eq!(pointer(&rig)[2..], [relative]);
        } else {
            let rejected = Err(Refusal::Rejected(ErrorKind::InvalidArgument));
            assert_eq!(without, rejected);
        }
    }

    // Without a valid transform, nothing scrolls instead.
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.sim
        .send(mirrorbridge_orchestrator::Event::RecordsChanged(None));
    rig.sim.wait(MS);
    rig.sim.frame();
    rig.sim.run(300 * MS);
    rig.settle();
    assert!(rig.sim.is_open(), "{:?}", rig.sim.causes());
    let received = rig.phone.received().len();
    assert_eq!(
        rig.send(None, scroll(Some(CENTER))),
        Err(Refusal::Rejected(ErrorKind::StaleGeometry))
    );
    assert_eq!(rig.phone.received().len(), received, "nothing was sent");
    assert!(rig.send(None, scroll(None)).is_ok());
    assert_eq!(pointer(&rig), [relative]);
}

#[test]
fn rt_03_06_a_second_release_changes_nothing_on_the_phone() {
    for press in [true, false] {
        let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
        if press {
            assert!(rig.send(Some(1), button(true)).is_ok());
            assert_eq!(rig.phone.pressed(), 1);
        }
        let releases = rig.phone.counters().releases;
        for (value, count) in [(144, 1), (96, 2)] {
            rig.sim.ui(UiEvent::DpiChanged(dpi(value)));
            rig.settle();
            assert_eq!(rig.phone.counters().releases, releases + count);
            assert_eq!(rig.phone.pressed(), 0);
            assert!(!rig.sim.has(ClosingCause::ReleasePending));
            rig.sim.run(300 * MS);
            rig.settle();
            assert!(rig.sim.is_open());
        }
        assert_eq!(rig.count(TraceStep::CleanupStarted) as u64, releases + 2);
    }
}

#[test]
fn a_lost_connection_during_a_press_is_cleaned_up_by_the_next_one() {
    for silent in [false, true] {
        let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
        assert!(rig.send(Some(1), button(true)).is_ok());
        rig.phone.inject(if silent {
            Fault::SilentDisconnect
        } else {
            Fault::Disconnect
        });
        rig.settle();
        assert_eq!(rig.sim.gate(), InputGate::ReleasePending);
        assert_eq!(rig.phone.pressed(), 1, "nothing can reach the phone");
        rig.sim.attempt(Subsystem::Control);
        rig.settle();
        assert_eq!(rig.phone.pressed(), 0);
        rig.sim.run(300 * MS);
        rig.settle();
        assert!(rig.sim.is_open(), "{:?}", rig.sim.causes());
        assert!(rig.send(None, motion()).is_ok());
        assert_eq!(rig.phone.counters().duplicate_dispatches, 0);
        assert_eq!(rig.phone.counters().expired_dispatches, 0);
    }
}

#[test]
fn a_lost_answer_is_a_doubt_and_the_command_is_never_sent_again() {
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.isolation = OperationIsolation::NotGuaranteed;
        script.commands.insert(
            CommandIdentity {
                session_id: support::SESSION,
                control_epoch: 1,
                sequence: 1,
            },
            CommandScript {
                answer: Answer::Lost,
                ..CommandScript::default()
            },
        );
    });
    assert_eq!(rig.send(None, key(true)), Ok(Delivery::Unknown));
    assert!(rig.sim.state.doubt().is_some());
    assert_eq!(rig.sim.reports(Report::UnknownResult), 1);
    assert_eq!(
        rig.sim.view().control.recovery,
        Some(RecoveryReason::UnknownOperation)
    );
    // Reconnects do not help, because the mock cannot prove its isolation.
    for _ in 0..3 {
        rig.sim.user(UserEvent::RetryControl);
        rig.settle();
        rig.sim.run(5_000 * MS);
        rig.settle();
        assert!(!rig.sim.is_open());
        assert!(rig.sim.state.doubt().is_some());
    }
    assert_eq!(rig.phone.received().len(), 1);
    assert_eq!(rig.phone.counters().dispatched, 1);
}

#[test]
fn a_failed_release_keeps_input_closed_until_a_new_connection_released() {
    let mut rig = Rig::active(CoordinateMode::Relative, |script| {
        script.cleanups = [Outcome::Succeed, Outcome::Hang].into();
    });
    assert!(rig.send(Some(1), button(true)).is_ok());
    rig.sim.ui(UiEvent::DpiChanged(dpi(144)));
    rig.settle();
    assert_eq!(rig.sim.gate(), InputGate::ReleasePending);
    assert_eq!(rig.sim.view().control.state, ControlState::Recovering);
    assert_eq!(rig.phone.pressed(), 1);
    assert_eq!(rig.sim.state.automatic_starts(Subsystem::Control), 0);
    rig.sim.attempt(Subsystem::Control);
    rig.settle();
    assert_eq!(rig.phone.pressed(), 0);
    assert_eq!(rig.sim.state.automatic_starts(Subsystem::Control), 1);
    assert!(!rig.sim.has(ClosingCause::ReleasePending));
}

#[test]
fn a_lock_a_turn_and_a_change_of_abilities_reach_the_session() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.phone.inject(Fault::DeviceLocked);
    rig.settle();
    assert!(rig.sim.has(ClosingCause::DeviceLocked));
    rig.phone.inject(Fault::DeviceUnlocked);
    rig.settle();
    assert!(!rig.sim.has(ClosingCause::DeviceLocked));

    let turned: DeviceMetrics = support::landscape();
    rig.phone.inject(Fault::GeometryChanged(Some(turned)));
    rig.settle();
    assert!(rig.sim.has(ClosingCause::GeometryPending));

    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let fewer = capabilities(CoordinateMode::Relative);
    rig.phone
        .inject(Fault::CapabilitiesChanged(Box::new(fewer)));
    rig.settle();
    assert_eq!(rig.sim.state.capability_revision(), Some(2));
    rig.sim.wait(MS);
    rig.sim.run(300 * MS);
    rig.settle();
    assert!(rig.sim.is_open(), "{:?}", rig.sim.causes());
    assert_eq!(
        rig.send(None, tap()),
        Err(Refusal::Rejected(ErrorKind::UnsupportedOperation))
    );
}

#[test]
fn a_stop_releases_disconnects_and_ends_in_time() {
    for hangs in [false, true] {
        let mut rig = Rig::active(CoordinateMode::Relative, |script| {
            if hangs {
                script.cleanups = [Outcome::Succeed, Outcome::Hang].into();
                script.disconnects = [Outcome::Hang].into();
            }
        });
        assert!(rig.send(Some(1), button(true)).is_ok());
        let stopped_at = rig.sim.now;
        rig.sim.user(UserEvent::Stop);
        rig.settle();
        assert_eq!(rig.sim.view().lifecycle, SessionLifecycle::Stopped);
        assert!(rig.sim.now - stopped_at <= 2_000 * MS);
        assert_eq!(rig.phone.pressed(), usize::from(hangs));
        assert_eq!(
            rig.sim.reports(Report::ReleaseUnconfirmed),
            usize::from(hangs)
        );
    }
}

/// RT-02-22, the part after the reducer: the connection was dead, input opens with the
/// second answer, and a new tap reaches the phone once. The mock stands for the backend,
/// and this test for the actor of a later step. The model of the stream has the
/// first part in `stream_model.rs`.
#[test]
fn rt_02_22_a_new_tap_after_the_recovery_reaches_the_phone_once() {
    let mut rig = Rig::active(CoordinateMode::Absolute, |_| {});
    let taps = rig.count(TraceStep::RemoteExecuted);
    rig.sim.wait(1_000 * MS);
    rig.settle();
    assert!(!rig.sim.is_open());
    let transport = rig.sim.state.stream_conditions().map(|c| c.transport);
    assert_eq!(transport, Some(TransportEvidence::Dead));
    assert!(rig.send(None, tap()).is_err(), "dead");
    rig.sim.probe(20 * MS);
    rig.settle();
    assert!(rig.send(None, tap()).is_err(), "one answer");
    rig.sim.probe(20 * MS);
    rig.settle();
    assert_eq!(rig.count(TraceStep::RemoteExecuted), taps);
    assert!(rig.sim.state.has_recent_evidence(rig.sim.now));
    assert_eq!(rig.send(None, tap()), Ok(Delivery::BackendAcknowledged));
    assert_eq!(rig.count(TraceStep::RemoteExecuted), taps + 1);
    rig.sim.run(1_000 * MS);
    rig.settle();
    assert_eq!(rig.count(TraceStep::RemoteExecuted), taps + 1, "once");
}

/// Commands go through the queue to the backend. The mock compares each one with its own
/// rules, so a wrong order would come back as an error.
#[test]
fn a_drag_through_the_queue_leaves_nothing_pressed() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.sim.wait(1);
    rig.sim.clear();
    rig.performed = 0;
    let before = rig.count(TraceStep::RemoteExecuted);
    rig.sim.submit(Some(1), button(true));
    for _ in 0..200 {
        rig.sim.submit(Some(1), motion());
        rig.sim.wait(MS);
        rig.settle();
    }
    rig.sim.submit(Some(1), button(false));
    for _ in 0..5 {
        rig.sim.wait(9 * MS);
        rig.settle();
    }
    assert_eq!(rig.phone.pressed(), 0);
    assert!(rig.sim.is_open());
    assert_eq!(rig.sim.releases(), 0);
    let sent = rig.sim.sent.len();
    assert_eq!(rig.count(TraceStep::RemoteExecuted) - before, sent);
    let total: i32 = rig
        .sim
        .sent
        .iter()
        .filter_map(|(_, envelope)| match envelope.command {
            ControlCommand::MoveRelative { motion } => Some(motion.dx_counts),
            _ => None,
        })
        .sum();
    assert_eq!(total, 3 * 200, "no movement is lost");
}

/// RT-03-04 with a phone: the queue is full, so the up does not fit.
#[test]
fn rt_03_04_nothing_stays_pressed_on_the_phone() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    rig.sim.wait(1);
    rig.sim.submit(Some(1), button(true));
    rig.settle();
    assert_eq!(rig.phone.pressed(), 1);
    for _ in 0..mirrorbridge_orchestrator::MAX_QUEUED {
        rig.sim.submit(None, tap());
    }
    let releases = rig.sim.releases();
    rig.sim.submit(Some(1), button(false));
    rig.settle();
    assert_eq!(rig.sim.releases(), releases + 1);
    assert_eq!(rig.phone.pressed(), 0);
}
