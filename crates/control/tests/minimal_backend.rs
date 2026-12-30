//! A backend that implements only the required methods. It shows that the trait
//! works as `Box<dyn ControlBackend>` outside this crate, and that the defaults
//! promise nothing.

mod support;

use async_trait::async_trait;
use mirrorbridge_contracts::{
    BackendKind, Capabilities, CommandAck, CommandEnvelope, ConnectContext, ControlError,
    DeviceMetrics, ErrorKind, HealthReport, OperationIsolation,
};
use mirrorbridge_control::ControlBackend;

struct Minimal;

const REFUSED: ControlError = ControlError::not_sent(ErrorKind::HardwareUnsupported);

#[async_trait]
impl ControlBackend for Minimal {
    fn kind(&self) -> BackendKind {
        BackendKind::BleHid
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::none(1)
    }

    async fn connect(&mut self, _: ConnectContext) -> Result<Capabilities, ControlError> {
        Err(REFUSED)
    }

    async fn health_check(&mut self) -> Result<HealthReport, ControlError> {
        Err(REFUSED)
    }

    async fn device_metrics(&mut self) -> Result<Option<DeviceMetrics>, ControlError> {
        Ok(None)
    }

    async fn execute(&mut self, _: CommandEnvelope) -> Result<CommandAck, ControlError> {
        Err(REFUSED)
    }

    async fn release_all(&mut self) -> Result<(), ControlError> {
        Ok(())
    }

    async fn disconnect(&mut self) -> Result<(), ControlError> {
        Ok(())
    }
}

#[test]
fn the_defaults_report_no_events_and_no_isolation() {
    let mut backend: Box<dyn ControlBackend> = Box::new(Minimal);
    assert!(backend.take_events().is_none());
    assert_eq!(
        backend.operation_isolation(),
        OperationIsolation::NotGuaranteed
    );
}

/// UC-03: a backend that says nothing about the end of an operation has no limit. So nobody can
/// confirm that it has stopped (ADR-0013).
#[test]
fn a_backend_that_declares_no_limit_has_none() {
    let backend: Box<dyn ControlBackend> = Box::new(Minimal);
    for (_, command) in support::every_command() {
        assert_eq!(backend.longest_operation(&command), None);
    }
}

/// An actor can move the backend, its futures and its receiver between threads.
#[test]
fn everything_an_actor_holds_can_move_between_threads() {
    fn is_send<T: Send>(_: &T) {}
    fn is_sync<T: Sync>(_: &T) {}
    let mut backend: Box<dyn ControlBackend> = Box::new(Minimal);
    is_sync(&backend);
    is_send(&backend);
    is_send(&backend.release_all());
    is_send(&mirrorbridge_control::backend_events(1, 1));
}
