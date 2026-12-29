//! KI-36: the report of an unlock is lost with other events, while control waits for it.
//!
//! Lost events are no proof of an unlock (ADR-0018). But nobody may wait for ever for something
//! that perhaps happened already, so the wait ends and a new connection finds out (ADR-0024).

#[path = "support/rig.rs"]
mod rig;
mod support;

use mirrorbridge_contracts::{
    ControlState, CoordinateMode, ErrorKind, RecoveryReason, StreamState,
};
use mirrorbridge_control::mock::{Fault, Outcome};
use mirrorbridge_orchestrator::{ClosingCause, Subsystem, UiEvent};
use rig::{Mark, Method, Rig};
use support::{button, dpi, reconnects, MS};

const S: u64 = 1_000 * MS;
const MODES: [CoordinateMode; 3] = [
    CoordinateMode::Relative,
    CoordinateMode::Absolute,
    CoordinateMode::Both,
];

/// The phone refused a release, because it was locked. The backend reports events, so control
/// waits for the unlock.
fn waiting(mode: CoordinateMode) -> Rig {
    let mut rig = Rig::active(mode, |script| {
        script.cleanups = [Outcome::Succeed, Outcome::Fail(ErrorKind::DeviceLocked)].into();
    });
    rig.begin(Some(7), button(true));
    rig.run(20 * MS);
    rig.ui(UiEvent::DpiChanged(dpi(144)));
    rig.run(100 * MS);
    assert_eq!(recovery(&rig), Some(RecoveryReason::WaitingForUnlock));
    assert!(!has_asked(&rig));
    rig.clear();
    rig
}

fn recovery(rig: &Rig) -> Option<RecoveryReason> {
    let view = rig.state().snapshot().expect("a session");
    assert_eq!(view.control.state, ControlState::Recovering);
    view.control.recovery
}

fn has_asked(rig: &Rig) -> bool {
    reconnects(&rig.state(), Subsystem::Control)
}

/// Nothing opened input, and nothing was forgotten.
fn is_safe(rig: &Rig) {
    let view = rig.state().snapshot().expect("a session");
    assert!(!rig.is_open());
    assert_eq!(view.presentation.stream, StreamState::Live, "untouched");
    assert!(rig.has(ClosingCause::ReleasePending), "nobody released");
    assert!(rig.has(ClosingCause::DeviceLocked), "nobody saw an unlock");
    assert_eq!(rig.executions(), 0, "no command is sent again");
    assert_eq!(rig.state().automatic_starts(Subsystem::Stream), 0);
}

#[test]
fn ki_36_lost_events_end_the_wait_for_an_unlock() {
    for mode in MODES {
        let mut rig = waiting(mode);
        rig.fault(Fault::EventsLost(1));
        rig.settle();
        assert!(
            has_asked(&rig),
            "{mode:?}: a new connection has to find out"
        );
        assert_ne!(recovery(&rig), Some(RecoveryReason::WaitingForUnlock));
        is_safe(&rig);
        rig.check();
        rig.check_replay();
    }
}

/// The reproduction of the review: ten minutes, no check and no attempt.
#[test]
fn ki_36_the_wait_does_not_last_for_ever() {
    let mut rig = waiting(CoordinateMode::Both);
    rig.fault(Fault::EventsLost(1));
    rig.run(600 * S);
    let starts = rig.state().automatic_starts(Subsystem::Control);
    assert!(has_asked(&rig) || starts > 0, "nothing would ever happen");
}

/// The events are lost while the release still runs that is then refused. Nobody waits yet, but
/// the unlock can be among them all the same.
#[test]
fn ki_36_events_lost_during_the_refused_release() {
    for lost_after in [0, 1, 500, 999, 1_000, 1_001, 100 * MS] {
        let mut rig = Rig::active(CoordinateMode::Relative, |script| {
            script.cleanups = [Outcome::Succeed, Outcome::Fail(ErrorKind::DeviceLocked)].into();
        });
        rig.begin(Some(7), button(true));
        rig.run(20 * MS);
        rig.clear();
        rig.ui(UiEvent::DpiChanged(dpi(144)));
        rig.settle();
        let called = rig.times(|m| m == Method::Release, Mark::Called)[0];
        rig.run_until(called + lost_after);
        rig.fault(Fault::EventsLost(1));
        rig.run(20 * MS);
        is_safe(&rig);
        rig.run(600 * S);
        let refused = rig.times(|m| m == Method::Release, Mark::Returned)[0];
        let connects = rig.times(|m| m == Method::Connect, Mark::Called);
        assert_eq!(
            connects,
            [refused + 30 * S],
            "lost {lost_after} us after the call"
        );
        assert!(!rig.has(ClosingCause::ReleasePending), "the next one works");
        rig.check();
        rig.check_replay();
    }
}

/// The other direction: while no event is lost, the report can still come, however long it takes.
#[test]
fn ki_36_without_a_loss_control_still_waits() {
    let mut rig = waiting(CoordinateMode::Both);
    rig.run(600 * S);
    assert!(!has_asked(&rig));
    assert_eq!(recovery(&rig), Some(RecoveryReason::WaitingForUnlock));
    is_safe(&rig);
}
