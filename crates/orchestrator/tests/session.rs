//! The session derivation, the set of closing causes and the public snapshot
//! (ADR-0003, ADR-0006). Virtual time, no device.

mod support;

use mirrorbridge_contracts::{
    ControlState, CoordinateMode, InputGate, SessionLifecycle, SessionState, StreamState,
};
use mirrorbridge_orchestrator::{ClosingCause, ClosingCauses, SessionInputs};
use support::Sim;

const STREAMS: [StreamState; 7] = [
    StreamState::Offline,
    StreamState::Discovering,
    StreamState::Handshaking,
    StreamState::Live,
    StreamState::Stalled,
    StreamState::Recovering,
    StreamState::Failed,
];
const CONTROLS: [ControlState; 8] = [
    ControlState::Disabled,
    ControlState::Offline,
    ControlState::Pairing,
    ControlState::Ready,
    ControlState::Recovering,
    ControlState::Unauthorized,
    ControlState::Unsupported,
    ControlState::Failed,
];

fn set(bits: usize) -> ClosingCauses {
    ClosingCause::ALL
        .into_iter()
        .enumerate()
        .filter(|(index, _)| bits & (1 << index) != 0)
        .map(|(_, cause)| cause)
        .collect()
}

fn all_inputs() -> impl Iterator<Item = SessionInputs> {
    STREAMS.into_iter().flat_map(|stream| {
        CONTROLS.into_iter().flat_map(move |control| {
            (0..256).flat_map(move |bits| {
                (0..4).map(move |flags| SessionInputs {
                    started: flags & 1 != 0,
                    stream,
                    control,
                    causes: set(bits),
                    was_ready: flags & 2 != 0,
                })
            })
        })
    })
}

/// The table of ADR-0006 as data: every row that matches, with its result. It is
/// written in another form than the implementation on purpose.
fn matching_rows(input: SessionInputs) -> Vec<SessionState> {
    use ControlState as C;
    use SessionState as S;
    use StreamState as T;
    let live = input.stream == T::Live;
    [
        (!input.started, S::Disconnected),
        (input.stream == T::Failed, S::Faulted),
        (input.stream == T::Recovering, S::Reconnecting),
        (
            input.stream == T::Offline || input.stream == T::Discovering,
            S::Discovering,
        ),
        (input.stream == T::Handshaking, S::StreamHandshaking),
        (input.stream == T::Stalled, S::Degraded),
        (live && input.control == C::Disabled, S::Active),
        (
            live && input.control == C::Ready && input.causes.is_empty(),
            S::Active,
        ),
        (
            live && input.control == C::Pairing && !input.was_ready,
            S::ControlPairing,
        ),
        (true, S::Degraded),
    ]
    .into_iter()
    .filter_map(|(matches, state)| matches.then_some(state))
    .collect()
}

/// The conditions that the reducer keeps for a started session.
fn is_reachable(input: &SessionInputs) -> bool {
    let has = |cause| input.causes.contains(cause);
    let ready = input.control == ControlState::Ready;
    has(ClosingCause::ControlUnavailable) != ready
        && (input.stream == StreamState::Live || has(ClosingCause::StreamStale))
        && has(ClosingCause::AuthorizationRequired) == (input.control == ControlState::Unauthorized)
        && (!ready || input.was_ready)
        && (input.control != ControlState::Disabled
            || !(has(ClosingCause::ReleasePending)
                || has(ClosingCause::DeviceLocked)
                || has(ClosingCause::ValidationActive)))
}

#[test]
fn rt_06_01_every_input_gives_the_state_of_the_table() {
    let mut inputs = 0;
    for input in all_inputs() {
        inputs += 1;
        let rows = matching_rows(input);
        assert_eq!(input.state(), rows[0], "{input:?}");
        assert_eq!(input.state(), input.state());
    }
    assert_eq!(inputs, 57_344);
    println!("RT-06-01: {inputs} inputs");
}

#[test]
fn rt_06_01_with_the_invariants_active_means_that_no_cause_is_left() {
    let mut reachable = 0;
    for input in all_inputs().filter(|input| input.started && is_reachable(input)) {
        reachable += 1;
        if input.control != ControlState::Disabled {
            assert_eq!(
                input.state() == SessionState::Active,
                input.causes.is_empty(),
                "{input:?}"
            );
        }
        // P1B2-P13-03: what an open gate implies.
        if input.causes.gate(SessionLifecycle::Running) == InputGate::Open {
            assert_eq!(input.control, ControlState::Ready);
            assert_eq!(input.stream, StreamState::Live);
            assert_eq!(input.state(), SessionState::Active);
        }
    }
    println!("RT-06-01: {reachable} inputs satisfy the invariants");
    assert_eq!(reachable, 3_392);
}

#[test]
fn rt_03_01_the_gate_opens_only_after_the_last_cause_in_any_order() {
    // Every set, and every order of removal, by walking the lattice of all sets:
    // from each set, every single removal leads to exactly the smaller set.
    let mut orders = 0_u64;
    for bits in 0..256 {
        let causes = set(bits);
        let gate = causes.gate(SessionLifecycle::Running);
        assert_eq!(gate == InputGate::Open, bits == 0, "{causes:?}");
        for (index, cause) in ClosingCause::ALL.into_iter().enumerate() {
            let mut smaller = causes;
            smaller.remove(cause);
            assert_eq!(smaller, set(bits & !(1 << index)), "only {cause:?} goes");
            let mut larger = causes;
            larger.insert(cause);
            assert_eq!(larger, set(bits | (1 << index)));
            orders += 1;
        }
    }
    assert_eq!(orders, 2_048);
    // One full set in all 40,320 orders.
    let mut permutations = 0;
    permute(&mut ClosingCause::ALL.to_vec(), 0, &mut |order| {
        permutations += 1;
        let mut causes = set(255);
        for (index, cause) in order.iter().enumerate() {
            assert_ne!(causes.gate(SessionLifecycle::Running), InputGate::Open);
            causes.remove(*cause);
            assert_eq!(causes.is_empty(), index == 7);
        }
        assert_eq!(causes.gate(SessionLifecycle::Running), InputGate::Open);
    });
    assert_eq!(permutations, 40_320);
}

fn permute(items: &mut Vec<ClosingCause>, start: usize, visit: &mut impl FnMut(&[ClosingCause])) {
    if start == items.len() {
        return visit(items);
    }
    for index in start..items.len() {
        items.swap(start, index);
        permute(items, start + 1, visit);
        items.swap(start, index);
    }
}

#[test]
fn rt_03_11_the_displayed_gate_follows_the_priority() {
    let shown = |cause| match cause {
        ClosingCause::ReleasePending => InputGate::ReleasePending,
        ClosingCause::DeviceLocked => InputGate::DeviceLocked,
        ClosingCause::AuthorizationRequired => InputGate::AuthorizationRequired,
        ClosingCause::StreamStale => InputGate::StreamStale,
        ClosingCause::GeometryPending => InputGate::GeometryPending,
        ClosingCause::ControlUnavailable
        | ClosingCause::TargetUnconfirmed
        | ClosingCause::ValidationActive => InputGate::Closed,
    };
    let priority = [
        InputGate::ReleasePending,
        InputGate::DeviceLocked,
        InputGate::AuthorizationRequired,
        InputGate::StreamStale,
        InputGate::GeometryPending,
        InputGate::Closed,
    ];
    let rank = |gate| priority.iter().position(|p| *p == gate).expect("listed");
    for a in ClosingCause::ALL {
        for b in ClosingCause::ALL {
            let expected = if rank(shown(a)) <= rank(shown(b)) {
                shown(a)
            } else {
                shown(b)
            };
            for causes in [[a, b], [b, a]] {
                let causes: ClosingCauses = causes.into_iter().collect();
                assert_eq!(causes.gate(SessionLifecycle::Running), expected);
                assert!(!causes.is_empty(), "closed, whatever is shown");
            }
        }
    }
}

#[test]
fn the_gate_needs_a_running_session() {
    for bits in 0..256 {
        for lifecycle in [SessionLifecycle::Stopping, SessionLifecycle::Stopped] {
            assert_eq!(set(bits).gate(lifecycle), InputGate::Closed);
        }
    }
}

#[test]
fn p1b2_p13_01_a_snapshot_prints_no_session_id() {
    let mut sim = Sim::new(CoordinateMode::Relative);
    sim.session = 0x00C0_FFEE_BABE;
    sim.start(Some(support::target()));
    sim.go_live();
    sim.confirm();
    let view = sim.view();
    assert_eq!(view.session_id, sim.session);
    let output = format!("{view:?} {view:#?}").to_lowercase();
    for secret in ["c0ffee", "babe", &sim.session.to_string(), "session_id"] {
        assert!(!output.contains(secret), "{secret} appears in {output}");
    }
    assert!(output.contains(&format!("revision: {}", view.revision)));
}
