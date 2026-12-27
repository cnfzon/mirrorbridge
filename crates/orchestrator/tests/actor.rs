//! The actor with the mock backend, one behavior at a time. Virtual time only.

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{CoordinateMode, Delivery};
use rig::Rig;
use support::{tap, MS};

#[test]
fn a_tap_reaches_the_phone_and_ends() {
    let mut rig = Rig::active(CoordinateMode::Both, |_| {});
    let id = rig.give(None, tap());
    rig.run(100 * MS);
    assert_eq!(rig.delivery(id), Some(Delivery::BackendAcknowledged));
    assert_eq!(rig.executions(), 1);
    rig.run(5_000 * MS);
    assert!(rig.is_open());
    rig.check();
    rig.check_replay();
}
