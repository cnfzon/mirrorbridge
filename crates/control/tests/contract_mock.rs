//! The backend contract tests CT-01 to CT-10, run with the mock. They are no
//! evidence for a real backend.

mod contract;
mod support;

use std::future::Future;

use contract::Harness;
use mirrorbridge_contracts::{Capabilities, CommandIdentity};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockBackend, MockHandle, MockScript, VirtualClock,
};
use mirrorbridge_control::ControlBackend;

#[derive(Default)]
struct MockHarness {
    clock: VirtualClock,
    script: MockScript,
    handle: Option<MockHandle>,
}

impl Harness for MockHarness {
    fn backend(&mut self) -> Box<dyn ControlBackend> {
        let (backend, handle) = MockBackend::new(self.script.clone(), &self.clock);
        self.handle = Some(handle);
        Box::new(backend)
    }

    fn run<F: Future>(&self, future: F) -> F::Output {
        self.clock.block_on(future)
    }

    fn side_effects(&self) -> u64 {
        self.handle.as_ref().unwrap().counters().dispatched
    }

    fn change_capabilities(&self) {
        let changed = Box::new(MockScript::full_capabilities());
        self.handle
            .as_ref()
            .unwrap()
            .inject(Fault::CapabilitiesChanged(changed));
    }

    fn lose_answer(&mut self, control_epoch: u64, sequence: u64) {
        let id = CommandIdentity {
            session_id: contract::SESSION,
            control_epoch,
            sequence,
        };
        let script = CommandScript {
            answer: Answer::Lost,
            ..CommandScript::default()
        };
        self.script.commands.insert(id, script);
    }

    fn support_nothing(&mut self) {
        self.script.capabilities = Capabilities::none(1);
    }
}

macro_rules! contract_tests {
    ($($name:ident),+ $(,)?) => {$(
        #[test]
        fn $name() {
            contract::$name(MockHarness::default());
        }
    )+};
}

contract_tests!(
    ct_01_capabilities_agree_after_connect,
    ct_02_execute_without_a_connection_is_rejected,
    ct_03_disconnect_can_be_repeated,
    ct_04_release_all_can_be_repeated,
    ct_05_unsupported_commands_cause_no_io,
    ct_06_a_timeout_after_dispatch_is_unknown,
    ct_07_an_old_epoch_is_rejected_after_reconnect,
    ct_08_the_geometry_epoch_is_left_to_the_core,
    ct_09_a_health_check_has_no_side_effect,
    ct_10_a_capability_change_invalidates_old_commands,
);
