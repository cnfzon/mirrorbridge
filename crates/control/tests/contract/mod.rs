//! CT-01 to CT-10 of the specification, for any backend.
//!
//! The suite knows a backend only as `Box<dyn ControlBackend>`. A test of another
//! backend implements [`Harness`] and includes this file with `#[path]`.

use std::future::Future;

use mirrorbridge_contracts::{
    CommandEnvelope, ConnectContext, ControlCommand, ControlError, Delivery, ErrorKind,
    NormalizedPoint,
};
use mirrorbridge_control::ControlBackend;

/// What the suite needs to observe and cause around a backend.
pub trait Harness {
    fn backend(&mut self) -> Box<dyn ControlBackend>;
    fn run<F: Future>(&self, future: F) -> F::Output;
    /// Number of commands whose I/O began.
    fn side_effects(&self) -> u64;
    /// Changes the abilities, so that the backend gets a new revision.
    fn change_capabilities(&self);
    /// Makes sure that the command of this epoch and sequence gets no answer.
    /// Called before `backend`.
    fn lose_answer(&mut self, control_epoch: u64, sequence: u64);
    /// Removes every ability. Called before `backend`.
    fn support_nothing(&mut self);
}

pub const SESSION: u128 = 77;

fn context(control_epoch: u64) -> ConnectContext {
    ConnectContext {
        session_id: SESSION,
        control_epoch,
        device_ref: "synthetic-device".into(),
        timeout_ms: 5_000,
    }
}

fn tap(control_epoch: u64, sequence: u64, capability_revision: u64) -> CommandEnvelope {
    CommandEnvelope {
        session_id: SESSION,
        control_epoch,
        geometry_epoch: 9,
        capability_revision,
        sequence,
        gesture_id: None,
        created_us: 0,
        deadline_us: u64::MAX,
        command: ControlCommand::Tap {
            at: NormalizedPoint { x: 0.5, y: 0.5 },
        },
    }
}

fn not_sent(kind: ErrorKind) -> impl Fn(&ControlError) -> bool {
    move |error| error.kind == kind && error.delivery == Delivery::NotSent
}

pub fn ct_01_capabilities_agree_after_connect<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    let reported = harness.run(backend.connect(context(1))).unwrap();
    assert_eq!(reported, backend.capabilities());
    let again = backend.capabilities();
    assert_eq!(reported, again);
}

pub fn ct_02_execute_without_a_connection_is_rejected<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    let revision = backend.capabilities().capability_revision;
    let error = harness
        .run(backend.execute(tap(1, 1, revision)))
        .unwrap_err();
    assert!(not_sent(ErrorKind::TransportLost)(&error), "{error}");

    harness.run(backend.connect(context(1))).unwrap();
    harness.run(backend.disconnect()).unwrap();
    let error = harness
        .run(backend.execute(tap(1, 1, revision)))
        .unwrap_err();
    assert!(not_sent(ErrorKind::TransportLost)(&error), "{error}");
    assert_eq!(harness.side_effects(), 0);
}

pub fn ct_03_disconnect_can_be_repeated<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    harness.run(backend.disconnect()).unwrap();
    harness.run(backend.connect(context(1))).unwrap();
    for _ in 0..3 {
        harness.run(backend.disconnect()).unwrap();
    }
    harness.run(backend.connect(context(2))).unwrap();
}

pub fn ct_04_release_all_can_be_repeated<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    harness.run(backend.connect(context(1))).unwrap();
    for _ in 0..3 {
        harness.run(backend.release_all()).unwrap();
    }
}

pub fn ct_05_unsupported_commands_cause_no_io<H: Harness>(mut harness: H) {
    harness.support_nothing();
    let mut backend = harness.backend();
    let capabilities = harness.run(backend.connect(context(1))).unwrap();
    let mut sequence = 0;
    for (gesture_id, command) in crate::support::every_command() {
        sequence += 1;
        let envelope = CommandEnvelope {
            gesture_id,
            command,
            ..tap(1, sequence, capabilities.capability_revision)
        };
        let name = envelope.command.name();
        let error = harness.run(backend.execute(envelope)).unwrap_err();
        assert!(
            not_sent(ErrorKind::UnsupportedOperation)(&error),
            "{name}: {error}"
        );
    }
    assert_eq!(harness.side_effects(), 0);
}

pub fn ct_06_a_timeout_after_dispatch_is_unknown<H: Harness>(mut harness: H) {
    harness.lose_answer(1, 1);
    let mut backend = harness.backend();
    let capabilities = harness.run(backend.connect(context(1))).unwrap();
    let error = harness
        .run(backend.execute(tap(1, 1, capabilities.capability_revision)))
        .unwrap_err();
    assert_eq!(
        (error.kind, error.delivery),
        (ErrorKind::Timeout, Delivery::Unknown)
    );
    assert_eq!(harness.side_effects(), 1, "the backend must not try again");
}

pub fn ct_07_an_old_epoch_is_rejected_after_reconnect<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    harness.run(backend.connect(context(1))).unwrap();
    harness.run(backend.disconnect()).unwrap();
    let revision = harness
        .run(backend.connect(context(2)))
        .unwrap()
        .capability_revision;
    let error = harness
        .run(backend.execute(tap(1, 1, revision)))
        .unwrap_err();
    assert!(not_sent(ErrorKind::StaleSession)(&error), "{error}");
    assert_eq!(harness.side_effects(), 0);

    let ack = harness.run(backend.execute(tap(2, 1, revision))).unwrap();
    assert_eq!((ack.control_epoch, ack.sequence), (2, 1));
}

/// The trait gives a backend no way to change the geometry of the core. What
/// remains to test is that it neither interprets nor rejects the epoch, so that
/// a mistake of the orchestrator stays visible.
pub fn ct_08_the_geometry_epoch_is_left_to_the_core<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    let capabilities = harness.run(backend.connect(context(1))).unwrap();
    for (sequence, geometry_epoch) in [(1, 9), (2, 3), (3, u64::MAX)] {
        let envelope = CommandEnvelope {
            geometry_epoch,
            ..tap(1, sequence, capabilities.capability_revision)
        };
        harness.run(backend.execute(envelope)).unwrap();
    }
}

pub fn ct_09_a_health_check_has_no_side_effect<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    harness.run(backend.connect(context(1))).unwrap();
    for _ in 0..3 {
        let health = harness.run(backend.health_check()).unwrap();
        assert!(health.connected && health.authenticated);
    }
    assert_eq!(harness.side_effects(), 0);
}

pub fn ct_10_a_capability_change_invalidates_old_commands<H: Harness>(mut harness: H) {
    let mut backend = harness.backend();
    let old = harness.run(backend.connect(context(1))).unwrap();
    harness.change_capabilities();
    let new = backend.capabilities();
    assert!(new.capability_revision > old.capability_revision);

    let error = harness
        .run(backend.execute(tap(1, 1, old.capability_revision)))
        .unwrap_err();
    assert!(not_sent(ErrorKind::CapabilityChanged)(&error), "{error}");
    assert_eq!(harness.side_effects(), 0);
    harness
        .run(backend.execute(tap(1, 2, new.capability_revision)))
        .unwrap();
}
