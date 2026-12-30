//! RT-04-22, for the reducer: everything that is ready at the same moment gives the same
//! result, whatever the order in which it was found. `actor_simultaneous.rs` shows the
//! same through the actor.
//!
//! The expected results come from the tables of ADR-0003 and ADR-0004, written down here
//! as facts about a set. Nothing is computed with the code under test.

mod support;

use mirrorbridge_contracts::{
    BackendEventKind, ControlCommand, CoordinateMode, Delivery, ErrorKind, SessionLifecycle,
    SessionState,
};
use mirrorbridge_control::{backend_events, EventSnapshot};
use mirrorbridge_orchestrator::{
    next_deadline, reduce, reduce_batch, ClosingCause, CommandOutcome, ControlEvent, Effect, Event,
    Refusal, State, StreamEvent, Transition, UiEvent, UserEvent, MAX_BATCH_EFFECTS,
};
use support::{button, dpi, key, tap, Sim, ERROR_KINDS, MS};

const DRAG: Option<u64> = Some(7);

/// One thing that can be ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ready {
    Completion,
    Timeout,
    Lock,
    Disconnect,
    UserStop,
    Geometry,
    AuthorizationLost,
    Capabilities,
    StreamUnsafe,
}

use Ready::{
    AuthorizationLost, Capabilities, Completion, Disconnect, Geometry, Lock, StreamUnsafe, Timeout,
    UserStop,
};

const CONTRACT: [Ready; 6] = [Completion, Timeout, Lock, Disconnect, UserStop, Geometry];
const ALL: [Ready; 9] = [
    Completion,
    Timeout,
    Lock,
    Disconnect,
    UserStop,
    Geometry,
    AuthorizationLost,
    Capabilities,
    StreamUnsafe,
];

/// A button went down with the running command, and a key waits behind it.
struct Scene {
    sim: Sim,
    /// The number of the key.
    waiting: u64,
    sequence: u64,
    /// What the backend says about the running command.
    delivery: Delivery,
    error: Option<ErrorKind>,
}

/// `timeout` is the only element that is no event: it means a later time.
fn scene(timeout: bool) -> Scene {
    scene_with(DRAG, button(true), timeout)
}

fn scene_with(gesture_id: Option<u64>, command: ControlCommand, timeout: bool) -> Scene {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.wait(1);
    let running = sim.submit(gesture_id, command);
    assert!(sim.was_dispatched(running));
    let sequence = sim.sequence;
    // The limit of a press is 1,500 ms (ADR-0004, point 1).
    let limit = if timeout { 1_500 * MS } else { 700 * MS };
    let target = sim.now + limit;
    while sim.now + 200 * MS < target {
        sim.run(200 * MS);
    }
    sim.run(target - 1 - sim.now);
    let waiting = sim.submit(None, key(true));
    assert_eq!((sim.outcome(waiting), sim.queue_len()), (None, 1));
    assert!(sim.is_open(), "{:?}", sim.causes());
    sim.now = target;
    sim.clear();
    Scene {
        sim,
        waiting,
        sequence,
        delivery: Delivery::BackendAcknowledged,
        error: None,
    }
}

impl Scene {
    /// The events of an order of arrival. Everything of the backend comes through its one
    /// channel, so one read of it contains all of that, in the order of arrival.
    fn events(&self, order: &[Ready]) -> Vec<Event> {
        let (session_id, control_epoch) = (self.sim.session, self.sim.control_epoch());
        let control = |event| Event::Control {
            session_id,
            control_epoch,
            event,
        };
        let mut read = Some(self.read(order));
        let mut observed = || {
            let snapshot = read.take()?;
            Some(control(ControlEvent::Observed(Box::new(snapshot))))
        };
        let event = |ready: &Ready| match ready {
            Completion => Some(control(ControlEvent::CommandFinished {
                sequence: self.sequence,
                delivery: self.delivery,
                error: self.error.map(Into::into),
                longest_us: None,
            })),
            Timeout => Some(Event::Tick),
            UserStop => Some(Event::User {
                session_id,
                event: UserEvent::Stop,
            }),
            Geometry => Some(Event::Ui {
                session_id,
                event: UiEvent::DpiChanged(dpi(144)),
            }),
            StreamUnsafe => Some(Event::Stream {
                session_id,
                stream_epoch: self.sim.stream_epoch(),
                event: StreamEvent::TransportClosed,
            }),
            Lock | Disconnect | AuthorizationLost | Capabilities => observed(),
        };
        order.iter().filter_map(event).collect()
    }

    fn read(&self, order: &[Ready]) -> EventSnapshot {
        let (sender, mut receiver) = backend_events(self.sim.session, self.sim.control_epoch());
        for ready in order {
            let kind = match ready {
                Lock => BackendEventKind::DeviceLocked,
                Disconnect => BackendEventKind::Disconnected,
                AuthorizationLost => BackendEventKind::AuthorizationLost,
                Capabilities => BackendEventKind::CapabilitiesChanged {
                    capability_revision: self.sim.capabilities.capability_revision + 1,
                },
                _ => continue,
            };
            sender.send(kind, self.sim.now);
        }
        receiver.read()
    }

    fn play(&self, order: &[Ready]) -> Transition<State, Effect> {
        reduce_batch(&self.sim.state, self.events(order), self.sim.now)
    }

    /// Checks one set against ADR-0003 and ADR-0004.
    #[allow(clippy::too_many_lines)] // One paragraph for each fact.
    fn judge(&self, set: &[Ready], result: &Transition<State, Effect>) {
        let has = |ready| set.contains(&ready);
        let any = |list: &[Ready]| list.iter().any(|ready| set.contains(ready));
        let (state, effects) = (&result.next, &result.effects);
        let count = |find: fn(&Effect) -> bool| effects.iter().filter(|e| find(e)).count();
        let now = self.sim.now;

        // ADR-0004, point 3: the completion comes first, so its limit counts no more.
        let timed_out = has(Timeout) && !has(Completion);
        let invalid = [
            Lock,
            Disconnect,
            UserStop,
            Geometry,
            AuthorizationLost,
            Capabilities,
            StreamUnsafe,
        ];
        let closes = timed_out || any(&invalid);
        let at_once = timed_out || any(&[Lock, Disconnect, UserStop, AuthorizationLost]);

        // The session.
        let view = state.snapshot().expect("a session");
        let stops = has(UserStop);
        let lifecycle = if stops {
            SessionLifecycle::Stopping
        } else {
            SessionLifecycle::Running
        };
        assert_eq!(view.lifecycle, lifecycle);
        assert_eq!(view.state == SessionState::Active, !closes);

        // Every cause is in the set, not only the first one.
        let causes = state.closing_causes().expect("a session");
        assert_eq!(causes.is_empty(), !closes, "{causes:?}");
        let is = |cause| causes.contains(cause);
        assert_eq!(is(ClosingCause::ReleasePending), closes);
        assert_eq!(is(ClosingCause::DeviceLocked), has(Lock));
        let unauthorized = is(ClosingCause::AuthorizationRequired);
        assert_eq!(unauthorized, has(AuthorizationLost));
        assert_eq!(is(ClosingCause::StreamStale), has(StreamUnsafe));
        // A session that ends does not ask for the new abilities any more.
        let lost = any(&[Disconnect, AuthorizationLost]) || has(Capabilities) && !stops;
        assert!(!lost || is(ClosingCause::ControlUnavailable));
        assert!(!has(Geometry) || is(ClosingCause::GeometryPending));

        // The running command.
        let drops = count(|e| matches!(e, Effect::DropCommand(_)));
        assert_eq!(drops, usize::from(!has(Completion) && at_once));
        assert!(state.doubt().is_none(), "only its result can say Unknown");

        // The waiting command.
        let results: Vec<_> = state.results().to_vec();
        assert_eq!(results.len(), usize::from(closes || has(Completion)));
        for result in results {
            assert_eq!(result.input, self.sim.input(self.waiting));
            let refused = CommandOutcome::NotSent(Refusal::Rejected(ErrorKind::Timeout));
            assert_ne!(result.outcome, refused, "it is in time");
            let dispatched = matches!(result.outcome, CommandOutcome::Dispatched(_));
            assert_eq!(dispatched, !closes);
        }
        let dispatches = count(|e| matches!(e, Effect::Dispatch(_)));
        assert_eq!(dispatches, usize::from(has(Completion) && !closes));
        assert_eq!(state.outgoing().is_some(), dispatches == 1);

        // One request at most. The stop and the limit come before the disconnect, so
        // their request is there too. It is never filtered out (CR-14), and the executor
        // calls nobody for a connection that is gone.
        let releases = count(|e| matches!(e, Effect::Release { .. }));
        let requested = closes && (!has(Disconnect) || stops || timed_out);
        assert_eq!(releases, usize::from(requested));
        assert_eq!(state.release_owner().is_some(), closes);
        let stopped = count(|e| matches!(e, Effect::StopReceiver { .. }));
        assert_eq!(stopped, usize::from(stops));
        // The link is closed after the release, or it is gone already.
        assert_eq!(count(|e| matches!(e, Effect::Disconnect { .. })), 0);

        // Until when the running command may go on, seen from outside.
        if !has(Completion) && closes && !at_once {
            let after = |time| {
                let later = reduce(state, Event::Tick, now + time).effects;
                later.iter().any(|e| matches!(e, Effect::DropCommand(_)))
            };
            assert!(!after(500 * MS - 1) && after(500 * MS), "the grace time");
        }
        let deadline = next_deadline(state);
        assert!(deadline.is_none_or(|at| at > now));
        if stops {
            // Without a link, there is no release to wait for.
            let limit = if has(Disconnect) { 2_000 } else { 1_000 };
            assert!(deadline.expect("a stop has a limit") <= now + limit * MS);
        }
        // What stops comes before what starts.
        let place = |find: fn(&Effect) -> bool| effects.iter().position(find);
        let drop = place(|e| matches!(e, Effect::DropCommand(_)));
        let release = place(|e| matches!(e, Effect::Release { .. }));
        if let (Some(drop), Some(release)) = (drop, release) {
            assert!(drop < release, "{effects:?}");
        }
        assert!(effects.len() <= MAX_BATCH_EFFECTS);
    }
}

/// Every order of `set`, one after another.
fn permutations(set: &mut Vec<Ready>, from: usize, visit: &mut impl FnMut(&[Ready])) {
    if from == set.len() {
        return visit(set);
    }
    for index in from..set.len() {
        set.swap(from, index);
        permutations(set, from + 1, visit);
        set.swap(from, index);
    }
}

/// Plays every order of every subset. Returns the number of subsets and of orders.
fn enumerate(all: &[Ready]) -> (u64, u64) {
    let scenes = [scene(false), scene(true)];
    let threads: u32 = 4;
    let work = |thread| {
        let (mut sets, mut orders) = (0, 0);
        for mask in (0..1_u32 << all.len()).filter(|mask| mask % threads == thread) {
            let mut set: Vec<Ready> = Vec::new();
            set.extend(
                (0..all.len())
                    .filter(|i| mask >> i & 1 == 1)
                    .map(|i| all[i]),
            );
            let scene = &scenes[usize::from(set.contains(&Timeout))];
            let expected = scene.play(&set);
            scene.judge(&set, &expected);
            sets += 1;
            permutations(&mut set, 0, &mut |order| {
                let result = scene.play(order);
                assert!(result == expected, "{order:?} differs");
                orders += 1;
            });
        }
        (sets, orders)
    };
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads).map(|t| scope.spawn(move || work(t))).collect();
        let results = threads.into_iter().map(|t| t.join().expect("no panic"));
        results.fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
    })
}

#[test]
fn rt_04_22_every_subset_in_every_order_gives_the_same_result() {
    assert_eq!(enumerate(&CONTRACT), (64, 1_957));
}

/// The same with the three other causes of ADR-0004, point 3.
#[test]
fn rt_04_22_holds_with_all_nine_reasons() {
    assert_eq!(enumerate(&ALL), (512, 986_410));
}

/// The causes that close input afterwards, and whether the waiting command goes out.
fn verdict(result: &Transition<State, Effect>) -> (Vec<ClosingCause>, bool) {
    let causes = result.next.closing_causes().expect("a session");
    let dispatches = |e: &Effect| matches!(e, Effect::Dispatch(_));
    (
        causes.iter().collect(),
        result.effects.iter().any(dispatches),
    )
}

/// What the error of a command closes on its own, by the table of the S3 record and not by
/// the reducer. A press that was not sent needs a release too, because the rest of its
/// gesture has no beginning (ADR-0003).
fn closed_by(kind: ErrorKind, delivery: Delivery, is_press: bool) -> Vec<ClosingCause> {
    let of_kind: &[ClosingCause] = match kind {
        ErrorKind::Transient
        | ErrorKind::Timeout
        | ErrorKind::Cancelled
        | ErrorKind::InvalidArgument
        | ErrorKind::InvalidSequence => &[],
        ErrorKind::DeviceLocked => &[ClosingCause::DeviceLocked],
        ErrorKind::AuthExpired => &[
            ClosingCause::AuthorizationRequired,
            ClosingCause::ControlUnavailable,
        ],
        ErrorKind::StaleGeometry => &[ClosingCause::GeometryPending],
        ErrorKind::HardwareUnsupported
        | ErrorKind::ProtocolMismatch
        | ErrorKind::PermissionDenied
        | ErrorKind::TransportLost
        | ErrorKind::StaleSession
        | ErrorKind::CapabilityChanged
        | ErrorKind::UnsupportedOperation
        | ErrorKind::Internal => &[ClosingCause::ControlUnavailable],
    };
    let mut causes = of_kind.to_vec();
    // Whatever closes input, and whatever the phone may have done in part, asks for a release.
    let is_harmless = of_kind.is_empty() && kind != ErrorKind::InvalidSequence;
    if is_press || !is_harmless || delivery != Delivery::NotSent {
        causes.push(ClosingCause::ReleasePending);
    }
    if delivery == Delivery::Unknown && !causes.contains(&ClosingCause::ControlUnavailable) {
        causes.push(ClosingCause::ControlUnavailable);
    }
    causes
}

/// Everything that is ready together with a command that failed (CR-16), in every order.
/// The error of the command and the other events both count. Neither one hides the other, and
/// neither one changes what the backend said about the delivery. The command is the press of
/// a drag or a tap. Returns the number of orders.
fn enumerate_with(all: &[Ready], kind: ErrorKind, delivery: Delivery, is_press: bool) -> u64 {
    let scene = || {
        if is_press {
            scene(false)
        } else {
            scene_with(None, tap(), false)
        }
    };
    let mut failed = scene();
    (failed.delivery, failed.error) = (delivery, Some(kind));
    let mut plain = scene();
    plain.delivery = delivery;
    let (alone, alone_sends) = verdict(&failed.play(&[Completion]));
    let own = closed_by(kind, delivery, is_press);
    let is_same = alone.len() == own.len() && own.iter().all(|cause| alone.contains(cause));
    assert!(is_same, "{kind:?} {delivery:?}: {alone:?} and not {own:?}");
    assert_eq!(alone_sends, own.is_empty(), "{kind:?} {delivery:?}");
    let mut orders = 0;
    for mask in 0..1_u32 << all.len() {
        let chosen = (0..all.len()).filter(|i| mask >> i & 1 == 1);
        let mut set: Vec<Ready> = chosen.map(|i| all[i]).collect();
        set.push(Completion);
        let expected = failed.play(&set);
        let (causes, sends) = verdict(&expected);
        let (others, others_send) = verdict(&plain.play(&set));
        let context = format!("{kind:?} {delivery:?} {set:?}: {causes:?}");
        for cause in &others {
            assert!(causes.contains(cause), "{context} lost {cause:?}");
        }
        // A link that is gone has no geometry to wait for. Everything else stays.
        let is_over = set
            .iter()
            .any(|ready| matches!(ready, UserStop | Disconnect));
        let stays = |cause: &&ClosingCause| !is_over || **cause != ClosingCause::GeometryPending;
        for cause in own.iter().filter(stays) {
            assert!(causes.contains(cause), "{context} lost {cause:?}");
        }
        assert!(!sends || (alone_sends && others_send), "{context} sends");
        if set.len() == 1 {
            assert_eq!(sends, alone_sends);
        }
        let is_unknown = delivery == Delivery::Unknown;
        assert_eq!(expected.next.doubt().is_some(), is_unknown, "{context}");
        let drops = |e: &Effect| matches!(e, Effect::DropCommand(_));
        assert!(!expected.effects.iter().any(drops), "{context}: it ended");
        assert!(expected.effects.len() <= MAX_BATCH_EFFECTS);
        permutations(&mut set, 0, &mut |order| {
            let result = failed.play(order);
            assert!(
                result == expected,
                "{kind:?} {delivery:?} {order:?} differs"
            );
            orders += 1;
        });
    }
    orders
}

#[test]
fn rt_04_22_holds_with_every_error_of_the_command() {
    const OTHERS: [Ready; 4] = [Lock, Disconnect, UserStop, Geometry];
    for kind in ERROR_KINDS {
        for delivery in [
            Delivery::NotSent,
            Delivery::Submitted,
            Delivery::BackendAcknowledged,
            Delivery::Unknown,
        ] {
            for is_press in [true, false] {
                let orders = enumerate_with(&OTHERS, kind, delivery, is_press);
                assert_eq!(orders, 261);
            }
        }
    }
}

/// The errors that close input for a reason of their own, with all seven other events.
#[test]
fn rt_04_22_holds_with_an_error_and_all_other_reasons() {
    const OTHERS: [Ready; 7] = [
        Lock,
        Disconnect,
        UserStop,
        Geometry,
        AuthorizationLost,
        Capabilities,
        StreamUnsafe,
    ];
    std::thread::scope(|scope| {
        for kind in [
            ErrorKind::DeviceLocked,
            ErrorKind::AuthExpired,
            ErrorKind::TransportLost,
            ErrorKind::InvalidSequence,
        ] {
            let work = move || enumerate_with(&OTHERS, kind, Delivery::BackendAcknowledged, true);
            scope.spawn(move || assert_eq!(work(), 95_901));
        }
    });
}

/// One event after another is not the same. This is why the batch exists.
#[test]
fn single_transitions_would_dispatch_between_ready_events() {
    let scene = scene(false);
    let mut state = scene.sim.state.clone();
    let mut dispatches = 0;
    for event in scene.events(&[Completion, Lock]) {
        let result = reduce(&state, event, scene.sim.now);
        let dispatch = |e: &&Effect| matches!(e, Effect::Dispatch(_));
        dispatches += result.effects.iter().filter(dispatch).count();
        state = result.next;
    }
    assert_eq!(dispatches, 1);
}
