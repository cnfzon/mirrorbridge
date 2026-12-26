//! Property tests: 100,000 random cases each, with a fixed seed.
//!
//! `proptest` shrinks a failure to a small case and stores its seed next to this
//! file. Commit that file together with the fix. A case is one random input and
//! not a separate test contract.

mod support;

use std::cell::Cell;
use std::fmt::Debug;
use std::future::Future;
use std::pin::pin;
use std::task::Poll;
use std::time::Instant;

use mirrorbridge_contracts::{
    BackendEvent, BackendEventKind, Capabilities, Clock, CommandAck, CommandEnvelope,
    CommandIdentity, Contact, ControlCommand, ControlError, CoordinateMode, Delivery, ErrorKind,
    GestureMode, NormalizedPoint, OperationIsolation, Phase, PointerButton, RelativeMotion,
    Support,
};
use mirrorbridge_control::mock::{
    Answer, CommandScript, Fault, MockBackend, MockCounters, MockScript, Outcome, RemoteBehavior,
    ScheduledFault, TraceEntry, TraceStep, VirtualClock,
};
use mirrorbridge_control::{
    backend_events, BackendPolicy, CommandValidator, ControlBackend, EventSnapshot, NOTICE_CAPACITY,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::{FileFailurePersistence, RngAlgorithm, RngSeed, TestRunner};
use support::{context, SESSION};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0B01;

/// Runs exactly `CASES` cases and prints the count, so that a log proves it.
fn check<S: Strategy>(name: &str, strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: Debug,
{
    let started = Instant::now(); // Only for the report, never for a result.
    let passed = Cell::new(0_u32);
    let mut runner = TestRunner::new(ProptestConfig {
        cases: CASES,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(SEED),
        source_file: Some(file!()),
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..ProptestConfig::default()
    });
    let result = runner.run(&strategy, |value| {
        test(value)?;
        passed.set(passed.get() + 1);
        Ok(())
    });
    if let Err(error) = result {
        panic!("{name}: {error}");
    }
    println!(
        "{name}: {} cases, seed {SEED:#x}, {:.1} s",
        passed.get(),
        started.elapsed().as_secs_f64()
    );
    assert!(passed.get() >= CASES);
}

/// Any bit pattern, with extra weight on the interesting values.
fn coordinate() -> impl Strategy<Value = f64> {
    prop_oneof![
        6 => 0.0..=1.0_f64,
        1 => any::<u64>().prop_map(f64::from_bits),
        1 => prop::sample::select(vec![
            f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.0, -f64::EPSILON, 1.0 + f64::EPSILON,
        ]),
    ]
}

fn point() -> impl Strategy<Value = NormalizedPoint> {
    (coordinate(), coordinate()).prop_map(|(x, y)| NormalizedPoint { x, y })
}

fn duration() -> impl Strategy<Value = u32> {
    prop_oneof![4 => 10..=5_000_u32, 1 => any::<u32>()]
}

fn contact() -> impl Strategy<Value = Contact> {
    let phase = prop::sample::select(vec![Phase::Down, Phase::Move, Phase::Up, Phase::Cancel]);
    let id = prop_oneof![8 => 0..3_u8, 1 => any::<u8>()];
    (id, point(), phase, duration()).prop_map(|(id, point, phase, offset_ms)| Contact {
        id,
        point,
        phase,
        offset_ms,
    })
}

/// Up to three fingers that go down together and up together, which is valid if
/// the positions and the duration are.
fn plausible_multi_touch() -> impl Strategy<Value = Vec<Contact>> {
    (1..=3_u8, point(), duration()).prop_map(|(fingers, point, duration_ms)| {
        [(Phase::Down, 0), (Phase::Up, duration_ms)]
            .into_iter()
            .flat_map(|(phase, offset_ms)| {
                (0..fingers).map(move |id| Contact {
                    id,
                    point,
                    phase,
                    offset_ms,
                })
            })
            .collect()
    })
}

fn gesture_id() -> impl Strategy<Value = u64> {
    prop_oneof![8 => 1..3_u64, 1 => any::<u64>()]
}

fn command() -> impl Strategy<Value = ControlCommand> {
    let buttons = vec![
        PointerButton::Primary,
        PointerButton::Secondary,
        PointerButton::Middle,
    ];
    prop_oneof![
        1 => point().prop_map(|at| ControlCommand::Tap { at }),
        1 => (point(), point(), duration()).prop_map(|(from, to, duration_ms)| {
            ControlCommand::Swipe {
                from,
                to,
                duration_ms,
            }
        }),
        1 => (point(), duration())
            .prop_map(|(at, duration_ms)| ControlCommand::LongPress { at, duration_ms }),
        1 => prop_oneof![vec(contact(), 0..5), plausible_multi_touch()]
            .prop_map(|contacts| ControlCommand::MultiTouch { contacts }),
        3 => (gesture_id(), contact())
            .prop_map(|(gesture_id, contact)| ControlCommand::Touch { gesture_id, contact }),
        1 => (any::<i32>(), any::<i32>()).prop_map(|(dx_counts, dy_counts)| {
            ControlCommand::MoveRelative {
                motion: RelativeMotion {
                    dx_counts,
                    dy_counts,
                },
            }
        }),
        3 => (prop::sample::select(buttons), any::<bool>())
            .prop_map(|(button, pressed)| ControlCommand::PointerButton { button, pressed }),
        1 => (any::<i32>(), any::<i32>(), prop::option::of(point())).prop_map(
            |(horizontal_detents, vertical_detents, at)| ControlCommand::Scroll {
                horizontal_detents,
                vertical_detents,
                at,
            }
        ),
        1 => (any::<u16>(), any::<bool>())
            .prop_map(|(usage_id, pressed)| ControlCommand::Key { usage_id, pressed }),
        1 => vec(any::<char>(), 0..4).prop_map(|text| ControlCommand::Text {
            text: text.into_iter().collect()
        }),
        1 => Just(ControlCommand::ClipboardRead),
        1 => vec(any::<char>(), 0..4).prop_map(|text| ControlCommand::ClipboardWrite {
            text: text.into_iter().collect()
        }),
        1 => gesture_id().prop_map(|gesture_id| ControlCommand::CancelGesture { gesture_id }),
        1 => Just(ControlCommand::ReleaseAll),
    ]
}

/// A command whose envelope mostly has the gesture ID it needs.
fn envelope_for(command: ControlCommand, other: Option<u64>, use_other: bool) -> CommandEnvelope {
    let fitting = match &command {
        ControlCommand::Touch { gesture_id, .. } | ControlCommand::CancelGesture { gesture_id } => {
            Some(*gesture_id)
        }
        ControlCommand::Swipe { .. }
        | ControlCommand::LongPress { .. }
        | ControlCommand::MultiTouch { .. }
        | ControlCommand::PointerButton { .. } => Some(1),
        _ => None,
    };
    let gesture_id = if use_other { other } else { fitting };
    support::envelope(1, gesture_id, command)
}

fn envelope() -> impl Strategy<Value = CommandEnvelope> {
    (
        command(),
        prop::option::of(gesture_id()),
        prop::bool::weighted(0.2),
    )
        .prop_map(|(command, other, use_other)| envelope_for(command, other, use_other))
}

fn support_level() -> impl Strategy<Value = Support> {
    prop::sample::select(vec![
        Support::Unsupported,
        Support::Experimental,
        Support::Supported,
    ])
}

fn capabilities() -> impl Strategy<Value = Capabilities> {
    let coordinate_mode = prop::sample::select(vec![
        CoordinateMode::None,
        CoordinateMode::Relative,
        CoordinateMode::Absolute,
        CoordinateMode::Both,
    ]);
    let gesture_mode = prop::sample::select(vec![
        GestureMode::None,
        GestureMode::Atomic,
        GestureMode::Continuous,
        GestureMode::Both,
    ]);
    (
        coordinate_mode,
        gesture_mode,
        prop::array::uniform12(support_level()),
        0..4_u8,
    )
        .prop_map(
            |(coordinate_mode, gesture_mode, s, max_contacts)| Capabilities {
                coordinate_mode,
                gesture_mode,
                tap: s[0],
                swipe: s[1],
                long_press: s[2],
                multi_touch: s[3],
                pointer_button: s[4],
                relative_move: s[5],
                scroll: s[6],
                keyboard: s[7],
                unicode_text: s[8],
                clipboard_read: s[9],
                clipboard_write: s[10],
                cancel_gesture: s[11],
                release_all: s[11],
                max_contacts,
                ..Capabilities::none(1)
            },
        )
}

/// All positions inside a command.
fn points(command: &ControlCommand) -> Vec<NormalizedPoint> {
    match command {
        ControlCommand::Tap { at } | ControlCommand::LongPress { at, .. } => vec![*at],
        ControlCommand::Swipe { from, to, .. } => vec![*from, *to],
        ControlCommand::MultiTouch { contacts } => contacts.iter().map(|c| c.point).collect(),
        ControlCommand::Touch { contact, .. } => vec![contact.point],
        ControlCommand::Scroll { at, .. } => at.iter().copied().collect(),
        _ => Vec::new(),
    }
}

/// At most 8 commands in a row on one connection.
#[test]
fn invalid_input_never_panics_and_is_never_accepted() {
    let accepted = Cell::new(0_u32);
    check(
        "invalid input, up to 8 commands",
        (vec(envelope(), 1..=8), any::<bool>(), any::<bool>()),
        |(envelopes, reports_events, allow_experimental)| {
            let mut validator = CommandValidator::new(BackendPolicy {
                reports_events,
                allow_experimental,
            });
            validator.connected(SESSION, 1);
            let capabilities = MockScript::full_capabilities();
            for envelope in envelopes {
                let _ = format!("{envelope:?}");
                let _ = envelope.command.timeout_ms();
                if validator.check(&envelope, &capabilities).is_err() {
                    continue;
                }
                accepted.set(accepted.get() + 1);
                for p in points(&envelope.command) {
                    prop_assert!(p.x >= 0.0 && p.x <= 1.0 && p.y >= 0.0 && p.y <= 1.0);
                }
                if let Some(ms) = envelope.command.duration_ms() {
                    prop_assert!((10..=5_000).contains(&ms) && reports_events);
                }
                validator.record_dispatch(&envelope);
            }
            Ok(())
        },
    );
    // Otherwise the property would hold for a validator that refuses everything.
    println!("accepted commands: {}", accepted.get());
    assert!(accepted.get() > CASES / 2);
}

/// Written separately from the product code, as a second opinion.
fn is_available(command: &ControlCommand, c: &Capabilities, allow_experimental: bool) -> bool {
    let on = |support| {
        support == Support::Supported || (allow_experimental && support == Support::Experimental)
    };
    let absolute = [CoordinateMode::Absolute, CoordinateMode::Both].contains(&c.coordinate_mode);
    let relative = [CoordinateMode::Relative, CoordinateMode::Both].contains(&c.coordinate_mode);
    let atomic = [GestureMode::Atomic, GestureMode::Both].contains(&c.gesture_mode);
    let continuous = [GestureMode::Continuous, GestureMode::Both].contains(&c.gesture_mode);
    match command {
        ControlCommand::Tap { .. } => on(c.tap) && absolute,
        ControlCommand::Swipe { .. } => on(c.swipe) && absolute && atomic,
        ControlCommand::LongPress { .. } => on(c.long_press) && absolute && atomic,
        ControlCommand::MultiTouch { contacts } => {
            let mut ids: Vec<u8> = contacts.iter().map(|c| c.id).collect();
            ids.sort_unstable();
            ids.dedup();
            on(c.multi_touch) && absolute && atomic && ids.len() <= c.max_contacts.into()
        }
        ControlCommand::Touch { .. } => absolute && continuous && c.max_contacts > 0,
        ControlCommand::MoveRelative { .. } => on(c.relative_move) && relative,
        ControlCommand::PointerButton { .. } => on(c.pointer_button) && (absolute || relative),
        ControlCommand::Scroll { .. } => on(c.scroll) && (absolute || relative),
        ControlCommand::Key { .. } => on(c.keyboard),
        ControlCommand::Text { .. } => on(c.unicode_text),
        ControlCommand::ClipboardRead => on(c.clipboard_read),
        ControlCommand::ClipboardWrite { .. } => on(c.clipboard_write),
        ControlCommand::CancelGesture { .. } => on(c.cancel_gesture),
        ControlCommand::ReleaseAll => on(c.release_all),
    }
}

/// One command for each case, sent through the whole mock backend.
#[test]
fn unsupported_commands_never_cause_a_side_effect() {
    let dispatched = Cell::new(0_u64);
    check(
        "unsupported capabilities, 1 command",
        (capabilities(), envelope(), any::<bool>()),
        |(capabilities, envelope, allow_experimental)| {
            let available = is_available(&envelope.command, &capabilities, allow_experimental);
            let (clock, mut backend, handle) = support::connected(MockScript {
                capabilities,
                allow_experimental,
                ..MockScript::default()
            });
            let result = clock.block_on(backend.execute(envelope));
            clock.advance_by(10_000_000);
            let counters = handle.counters();
            dispatched.set(dispatched.get() + counters.dispatched);
            match result {
                Ok(_) => prop_assert!(available),
                Err(error) => {
                    prop_assert_eq!(error.delivery, Delivery::NotSent);
                    prop_assert_eq!(counters.dispatched, 0);
                    prop_assert_eq!(counters.remote_executions, 0);
                    prop_assert_eq!(handle.pressed(), 0);
                }
            }
            Ok(())
        },
    );
    println!("dispatched commands: {}", dispatched.get());
    assert!(dispatched.get() > u64::from(CASES) / 20);
}

/// One command for each case. Small ranges make both matches and mismatches
/// frequent.
#[test]
fn only_the_current_identity_and_revision_are_accepted() {
    let accepted = Cell::new(0_u32);
    let ids = || (0..3_u128, 0..3_u64, 0..3_u64);
    check(
        "identity and revision, 1 command",
        (
            ids(),
            ids(),
            prop_oneof![0..3_u64, any::<u64>()],
            any::<u64>(),
        ),
        |(current, sent, sequence, geometry_epoch)| {
            let mut validator = CommandValidator::new(BackendPolicy {
                reports_events: true,
                allow_experimental: false,
            });
            validator.connected(current.0, current.1);
            let capabilities = Capabilities {
                capability_revision: current.2,
                ..MockScript::full_capabilities()
            };
            let envelope = CommandEnvelope {
                session_id: sent.0,
                control_epoch: sent.1,
                capability_revision: sent.2,
                geometry_epoch,
                ..support::envelope(sequence, None, support::tap())
            };
            let expected = if (current.0, current.1) != (sent.0, sent.1) {
                Err(ErrorKind::StaleSession)
            } else if current.2 != sent.2 {
                Err(ErrorKind::CapabilityChanged)
            } else if sequence == 0 {
                Err(ErrorKind::InvalidSequence)
            } else {
                accepted.set(accepted.get() + 1);
                Ok(())
            };
            prop_assert_eq!(validator.check(&envelope, &capabilities), expected);
            let id = envelope.identity();
            prop_assert_eq!(
                (id.session_id, id.control_epoch, id.sequence),
                (sent.0, sent.1, sequence)
            );
            validator.record_dispatch(&envelope);
            prop_assert_eq!(validator.check(&envelope, &capabilities), expected);
            validator.disconnected();
            prop_assert_eq!(
                validator.check(&envelope, &capabilities),
                Err(ErrorKind::TransportLost)
            );
            Ok(())
        },
    );
    println!("accepted commands: {}", accepted.get());
    assert!(accepted.get() > CASES / 100);
}

fn fault() -> impl Strategy<Value = Fault> {
    prop_oneof![
        Just(Fault::Disconnect),
        Just(Fault::SilentDisconnect),
        Just(Fault::AuthenticationExpired),
        Just(Fault::Reauthorized),
        Just(Fault::DeviceLocked),
        Just(Fault::DeviceUnlocked),
        Just(Fault::GeometryChanged(None)),
        capabilities().prop_map(|c| Fault::CapabilitiesChanged(Box::new(c))),
        (0..40_u32).prop_map(|count| Fault::Notices {
            count,
            diagnostic_code: "SYNTHETIC"
        }),
        (0..3_u64).prop_map(Fault::EventsLost),
        (1..5_u64).prop_map(|command_sequence| Fault::OperationEnded { command_sequence }),
        Just(Fault::StaleCallback(BackendEvent {
            session_id: SESSION,
            control_epoch: 0,
            sequence: 1,
            observed_us: 0,
            kind: BackendEventKind::Disconnected,
        })),
    ]
}

fn command_script() -> impl Strategy<Value = CommandScript> {
    let delay = || prop_oneof![Just(0_u64), 0..5_000_u64, 0..3_000_000_u64];
    let remote = prop_oneof![
        3 => Just(RemoteBehavior::Execute),
        1 => delay().prop_map(RemoteBehavior::ExecuteAfterUs),
        1 => Just(RemoteBehavior::NeverArrives),
        1 => Just(RemoteBehavior::Refuse(ErrorKind::PermissionDenied)),
    ];
    let answer = prop_oneof![
        2 => Just(Answer::AfterCompletion),
        1 => delay().prop_map(Answer::DelayedUs),
        1 => Just(Answer::OnArrival),
        1 => Just(Answer::NotExpected),
        1 => Just(Answer::Lost),
    ];
    (delay(), delay(), remote, answer).prop_map(
        |(dispatch_delay_us, submit_delay_us, remote, answer)| CommandScript {
            dispatch_delay_us,
            submit_delay_us,
            remote,
            answer,
        },
    )
}

fn outcomes() -> impl Strategy<Value = Vec<Outcome>> {
    let outcome = prop_oneof![
        Just(Outcome::Succeed),
        (0..2_000_000_u64).prop_map(Outcome::SucceedAfterUs),
        Just(Outcome::Fail(ErrorKind::Transient)),
        Just(Outcome::Hang),
    ];
    vec(outcome, 0..2)
}

#[derive(Debug, Clone)]
enum Call {
    /// Runs the command for at most this time and then drops its future.
    Execute(CommandEnvelope, u64),
    ReleaseAll,
    HealthCheck,
    Reconnect,
    Wait(u64),
}

fn calls() -> impl Strategy<Value = Vec<Call>> {
    let limit = prop_oneof![3 => Just(u64::MAX), 1 => 0..3_000_000_u64];
    let call = prop_oneof![
        5 => (envelope(), limit).prop_map(|(envelope, limit)| Call::Execute(envelope, limit)),
        1 => Just(Call::ReleaseAll),
        1 => Just(Call::HealthCheck),
        1 => Just(Call::Reconnect),
        1 => (0..5_000_000_u64).prop_map(Call::Wait),
    ];
    vec(call, 1..=5)
}

fn mock_script() -> impl Strategy<Value = MockScript> {
    let faults = vec(
        (0..6_000_000_u64, fault()).prop_map(|(at_us, fault)| ScheduledFault { at_us, fault }),
        0..=3,
    );
    let commands = prop::collection::btree_map(
        (1..3_u64, 1..6_u64).prop_map(|(control_epoch, sequence)| CommandIdentity {
            session_id: SESSION,
            control_epoch,
            sequence,
        }),
        command_script(),
        0..5,
    );
    (
        any::<u64>(),
        0..20_000_u64,
        any::<bool>(),
        faults,
        commands,
        [outcomes(), outcomes(), outcomes()],
    )
        .prop_map(|(seed, jitter_us, verified, faults, commands, outcomes)| {
            let [cleanups, health_checks, disconnects] = outcomes.map(Into::into);
            MockScript {
                seed,
                jitter_us,
                isolation: if verified {
                    OperationIsolation::Verified
                } else {
                    OperationIsolation::NotGuaranteed
                },
                faults,
                commands,
                cleanups,
                health_checks,
                disconnects,
                ..MockScript::default()
            }
        })
}

type CommandOutcome = Option<Result<CommandAck, ControlError>>;

#[derive(Debug, PartialEq)]
struct Replay {
    trace: Vec<TraceEntry>,
    counters: MockCounters,
    results: Vec<CommandOutcome>,
    events: Vec<EventSnapshot>,
    end_us: u64,
}

fn replay(script: MockScript, calls: &[Call]) -> Replay {
    let clock = VirtualClock::new();
    let (mut backend, handle) = MockBackend::new(script, &clock);
    let mut epoch = 1;
    let _ = clock.block_on(backend.connect(context(epoch)));
    let mut receiver = backend.take_events();
    let mut results = Vec::new();
    let mut events = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        match call {
            Call::Execute(envelope, limit_us) => {
                let envelope = CommandEnvelope {
                    control_epoch: epoch,
                    sequence: index as u64 + 1,
                    capability_revision: backend.capabilities().capability_revision,
                    ..envelope.clone()
                };
                let until_us = clock.now_us().saturating_add(*limit_us);
                let call = pin!(backend.execute(envelope));
                results.push(match clock.poll_until(until_us, call) {
                    Poll::Ready(result) => Some(result),
                    Poll::Pending => None,
                });
            }
            Call::ReleaseAll => {
                let _ = clock.block_on(backend.release_all());
            }
            Call::HealthCheck => {
                let _ = clock.block_on(backend.health_check());
            }
            Call::Reconnect => {
                let _ = clock.block_on(backend.disconnect());
                epoch += 1;
                let _ = clock.block_on(backend.connect(context(epoch)));
                receiver = backend.take_events();
            }
            Call::Wait(duration_us) => clock.advance_by(*duration_us),
        }
        events.extend(receiver.as_mut().map(|receiver| receiver.read()));
    }
    clock.advance_by(60_000_000);
    events.extend(receiver.as_mut().map(|receiver| receiver.read()));
    Replay {
        trace: handle.trace(),
        counters: handle.counters(),
        results,
        events,
        end_us: clock.now_us(),
    }
}

/// At most 5 calls, 3 faults and 4 scripted commands for each case.
#[test]
fn the_same_scenario_gives_the_same_trace() {
    let unknown = Cell::new(0_u32);
    check(
        "deterministic replay, up to 5 calls and 3 faults",
        (mock_script(), calls()),
        |(script, calls)| {
            let first = replay(script.clone(), &calls);
            prop_assert_eq!(&first, &replay(script, &calls));

            // The mock never adds a dispatch or an execution of its own.
            let c = first.counters;
            prop_assert_eq!(c.duplicate_dispatches, 0);
            prop_assert!(c.remote_executions <= c.submitted);
            prop_assert!(c.submitted <= c.dispatched && c.dispatched <= c.accepted);
            prop_assert!(c.accepted <= c.received && c.acknowledgements <= c.submitted);
            for sequence in 1..=calls.len() as u64 {
                let executions = first
                    .trace
                    .iter()
                    .filter(|entry| entry.sequence == Some(sequence))
                    .filter(|entry| entry.step == TraceStep::RemoteExecuted)
                    .count();
                prop_assert!(executions <= 1);
            }
            let results = first.results.iter().flatten();
            let is_unknown = |r: &&Result<CommandAck, ControlError>| matches!(r, Err(error) if error.delivery == Delivery::Unknown);
            unknown.set(unknown.get() + results.filter(is_unknown).count() as u32);
            Ok(())
        },
    );
    println!("unknown results: {}", unknown.get());
    assert!(unknown.get() > CASES / 100);
}

#[derive(Debug, Clone)]
enum ChannelStep {
    Send(BackendEventKind),
    Lose(u64),
    Read,
}

/// At most 60 steps. Compares the channel with a simple list of everything sent.
#[test]
fn the_event_channel_accounts_for_every_event() {
    let state = vec![
        BackendEventKind::Disconnected,
        BackendEventKind::DeviceLocked,
        BackendEventKind::DeviceUnlocked,
        BackendEventKind::GeometryChanged,
    ];
    let notice = BackendEventKind::Notice {
        diagnostic_code: "SYNTHETIC",
    };
    let step = prop_oneof![
        3 => prop::sample::select(state).prop_map(ChannelStep::Send),
        12 => Just(ChannelStep::Send(notice)),
        1 => (0..4_u64).prop_map(ChannelStep::Lose),
        1 => Just(ChannelStep::Read),
    ];
    check(
        "event channel, up to 60 steps",
        vec(step, 0..=60),
        |steps| {
            let (sender, mut receiver) = backend_events(1, 1);
            let mut sent: Vec<BackendEventKind> = Vec::new();
            let mut lost = 0;
            let mut last_lock = None;
            for step in steps.iter().chain([&ChannelStep::Read]) {
                match step {
                    ChannelStep::Send(kind) => {
                        sender.send(*kind, 0);
                        sent.push(*kind);
                    }
                    ChannelStep::Lose(count) => {
                        sender.report_lost(*count);
                        lost += count;
                    }
                    ChannelStep::Read => {
                        let snapshot = receiver.read();
                        let is_lock = |kind: &BackendEventKind| {
                            matches!(
                                kind,
                                BackendEventKind::DeviceLocked | BackendEventKind::DeviceUnlocked
                            )
                        };
                        let locks: Vec<_> =
                            sent.iter().copied().filter(|kind| is_lock(kind)).collect();
                        let notices = sent.iter().filter(|kind| **kind == notice).count();
                        last_lock = locks.last().copied().or(last_lock);

                        prop_assert_eq!(snapshot.lock.latest.map(|e| e.kind), last_lock);
                        prop_assert_eq!(snapshot.lock.new_events, locks.len() as u64);
                        if locks.contains(&BackendEventKind::DeviceLocked) {
                            prop_assert!(snapshot.lock_occurred());
                        }
                        prop_assert_eq!(snapshot.notices.len(), notices.min(NOTICE_CAPACITY));
                        prop_assert_eq!(
                            snapshot.dropped_notices,
                            notices.saturating_sub(NOTICE_CAPACITY) as u64
                        );
                        prop_assert_eq!(snapshot.lost_events, lost);
                        sent.clear();
                        lost = 0;
                    }
                }
            }
            Ok(())
        },
    );
}

/// One step of a program for the virtual clock. Times are relative to the start.
#[derive(Debug, Clone, Copy)]
enum ClockStep {
    Schedule(u64),
    Sleep(u64),
    CancelSleep(usize),
    AdvanceTo(u64),
    AdvanceBy(u64),
}

fn clock_steps(length: std::ops::Range<usize>) -> impl Strategy<Value = Vec<ClockStep>> {
    vec(
        prop_oneof![
            4 => (0..12_u64).prop_map(ClockStep::Schedule),
            7 => (0..12_u64).prop_map(ClockStep::Sleep),
            6 => (0..2_usize).prop_map(ClockStep::CancelSleep),
            4 => (0..14_u64).prop_map(ClockStep::AdvanceTo),
            1 => prop_oneof![0..5_u64, Just(u64::MAX)].prop_map(ClockStep::AdvanceBy),
        ],
        length,
    )
}

/// A start time, steps from outside, and steps for the timers in the order in
/// which they run. Half of the cases end at the end of time.
fn clock_program() -> impl Strategy<Value = (u64, Vec<ClockStep>, Vec<Vec<ClockStep>>)> {
    let start = prop::sample::select(vec![0, 5, u64::MAX - 8, u64::MAX]);
    (start, clock_steps(0..8), vec(clock_steps(1..4), 0..6))
}

#[derive(Default)]
struct ClockRecord {
    /// Every time that a step or a timer saw, in order.
    times: Vec<u64>,
    /// For each timer: when it is due, and how often it ran.
    timers: Vec<(u64, u32)>,
    /// Timers in the order in which they began to run.
    started: Vec<usize>,
    sleeps: Vec<Option<ActiveSleep>>,
    cancelled: Vec<usize>,
    programs: std::collections::VecDeque<Vec<ClockStep>>,
    /// How often a timer moved the time.
    nested_advances: u64,
}

struct ActiveSleep {
    timer: usize,
    /// Only held, so that dropping it cancels the timer.
    _sleep: std::pin::Pin<Box<mirrorbridge_control::mock::Sleep>>,
}

type SharedRecord = std::sync::Arc<std::sync::Mutex<ClockRecord>>;

/// Counts a run of a timer that belongs to a `Sleep`.
struct SleepWaker(SharedRecord, usize);

impl std::task::Wake for SleepWaker {
    fn wake(self: std::sync::Arc<Self>) {
        let mut record = self.0.lock().unwrap();
        record.timers[self.1].1 += 1;
        record.started.push(self.1);
    }
}

fn run_clock_steps(
    clock: &VirtualClock,
    start: u64,
    steps: Vec<ClockStep>,
    record: &SharedRecord,
    in_timer: bool,
) {
    let lock = || record.lock().unwrap();
    for step in steps {
        let before = clock.now_us();
        lock().times.push(before);
        match step {
            ClockStep::Schedule(offset) => {
                let at_us = start.saturating_add(offset);
                let timer = {
                    let mut record = lock();
                    record.timers.push((at_us.max(clock.now_us()), 0));
                    record.timers.len() - 1
                };
                let record = record.clone();
                clock.schedule(at_us, move |clock| {
                    let program = {
                        let mut record = record.lock().unwrap();
                        record.times.push(clock.now_us());
                        record.timers[timer].1 += 1;
                        record.started.push(timer);
                        record.programs.pop_front().unwrap_or_default()
                    };
                    run_clock_steps(clock, start, program, &record, true);
                });
            }
            ClockStep::Sleep(offset) => {
                let at_us = start.saturating_add(offset);
                if at_us <= clock.now_us() {
                    continue; // Ready at once, without a timer.
                }
                let timer = {
                    let mut record = lock();
                    record.timers.push((at_us, 0));
                    record.timers.len() - 1
                };
                let waker = std::sync::Arc::new(SleepWaker(record.clone(), timer)).into();
                let mut sleep = Box::pin(clock.sleep_until(at_us));
                let poll = sleep
                    .as_mut()
                    .poll(&mut std::task::Context::from_waker(&waker));
                assert!(poll.is_pending());
                lock().sleeps.push(Some(ActiveSleep {
                    timer,
                    _sleep: sleep,
                }));
            }
            ClockStep::CancelSleep(index) => {
                let sleep = {
                    let mut record = lock();
                    let sleep = record.sleeps.get_mut(index).and_then(Option::take);
                    if let Some(sleep) = &sleep {
                        // One that already ran cannot be cancelled any more.
                        if record.timers[sleep.timer].1 == 0 {
                            record.cancelled.push(sleep.timer);
                        }
                    }
                    sleep
                };
                drop(sleep);
            }
            ClockStep::AdvanceTo(offset) => clock.advance_to(start.saturating_add(offset)),
            ClockStep::AdvanceBy(duration_us) => clock.advance_by(duration_us),
        }
        let now = clock.now_us();
        let mut record = lock();
        record.times.push(now);
        record.nested_advances += u64::from(in_timer && now > before);
    }
}

/// Runs a program and then everything that is left.
fn run_clock_program(
    (start, steps, programs): (u64, Vec<ClockStep>, Vec<Vec<ClockStep>>),
) -> ClockRecord {
    let clock = VirtualClock::new();
    clock.advance_to(start);
    let record = SharedRecord::default();
    record.lock().unwrap().programs = programs.into();
    run_clock_steps(&clock, start, steps, &record, false);
    clock.advance_to(u64::MAX);
    record.lock().unwrap().times.push(clock.now_us());
    let sleeps = std::mem::take(&mut record.lock().unwrap().sleeps);
    drop(sleeps);
    let mut record = record.lock().unwrap();
    std::mem::take(&mut *record)
}

/// P1. At most 8 outer steps and 5 timer programs with 3 steps each.
#[test]
fn virtual_time_never_moves_back() {
    let nested = Cell::new(0_u64);
    check("clock is monotonic", clock_program(), |program| {
        let record = run_clock_program(program);
        prop_assert!(record.times.is_sorted(), "{:?}", record.times);
        nested.set(nested.get() + record.nested_advances);
        Ok(())
    });
    println!("nested advances: {}", nested.get());
    assert!(nested.get() > 5_000);
}

/// P2. Every timer runs exactly once, unless its sleep was cancelled before.
#[test]
fn every_timer_runs_once_or_is_cancelled() {
    let cancelled = Cell::new(0_usize);
    check("timers run once", clock_program(), |program| {
        let record = run_clock_program(program);
        for (timer, (_, runs)) in record.timers.iter().enumerate() {
            let expected = u32::from(!record.cancelled.contains(&timer));
            prop_assert_eq!(*runs, expected, "timer {}", timer);
        }
        cancelled.set(cancelled.get() + record.cancelled.len());
        Ok(())
    });
    println!("cancelled timers: {}", cancelled.get());
    assert!(cancelled.get() > 10_000);
}

/// P3. Timers begin in the order of their time, then of their creation, however
/// deeply the advances are nested.
#[test]
fn timers_begin_in_a_fixed_order() {
    check("timer order", clock_program(), |program| {
        let record = run_clock_program(program);
        let keys: Vec<_> = record
            .started
            .iter()
            .map(|timer| (record.timers[*timer].0, *timer))
            .collect();
        prop_assert!(keys.is_sorted(), "{keys:?}");
        Ok(())
    });
}

#[derive(Debug, Clone, Copy)]
enum EvidenceStep {
    Send(BackendEventKind),
    /// Difference of the session and the epoch, never both 0.
    Stale(u128, u64, BackendEventKind),
    Lose(u64),
    Read,
}

fn event_kind() -> impl Strategy<Value = BackendEventKind> {
    prop_oneof![
        1 => prop::sample::select(vec![
            BackendEventKind::Disconnected,
            BackendEventKind::DeviceLocked,
            BackendEventKind::DeviceUnlocked,
            BackendEventKind::AuthorizationLost,
            BackendEventKind::GeometryChanged,
            BackendEventKind::CapabilitiesChanged { capability_revision: 2 },
            BackendEventKind::Notice { diagnostic_code: "SYNTHETIC" },
        ]),
        1 => prop_oneof![4 => 0..4_u64, 1 => Just(u64::MAX)]
            .prop_map(|command_sequence| BackendEventKind::OperationEnded { command_sequence }),
    ]
}

fn evidence_steps() -> impl Strategy<Value = Vec<EvidenceStep>> {
    let other = prop::sample::select(vec![(0, 1), (0, u64::MAX), (1, 0), (u128::MAX, 0), (1, 1)]);
    vec(
        prop_oneof![
            4 => event_kind().prop_map(EvidenceStep::Send),
            3 => (other, event_kind())
                .prop_map(|((session, epoch), kind)| EvidenceStep::Stale(session, epoch, kind)),
            1 => (0..3_u64).prop_map(EvidenceStep::Lose),
            3 => Just(EvidenceStep::Read),
        ],
        0..40,
    )
}

const EPOCH: u64 = 5;

fn stale_event(session: u128, epoch: u64, kind: BackendEventKind) -> BackendEvent {
    BackendEvent {
        session_id: SESSION.wrapping_add(session),
        control_epoch: EPOCH.wrapping_add(epoch),
        sequence: 1,
        observed_us: 0,
        kind,
    }
}

/// P4. A channel with events of other connections shows the same as one without
/// them, except for the slot `stale`, which counts them all.
#[test]
fn events_of_other_connections_change_only_their_own_slot() {
    let forwarded = Cell::new(0_u64);
    check("stale events stay apart", evidence_steps(), |steps| {
        let (sender, mut receiver) = backend_events(SESSION, EPOCH);
        let (clean_sender, mut clean_receiver) = backend_events(SESSION, EPOCH);
        let (mut unread, mut total, mut latest) = (0, 0, None);
        for step in steps.into_iter().chain([EvidenceStep::Read]) {
            match step {
                EvidenceStep::Send(kind) => {
                    sender.send(kind, 1);
                    clean_sender.send(kind, 1);
                }
                EvidenceStep::Lose(count) => {
                    sender.report_lost(count);
                    clean_sender.report_lost(count);
                }
                EvidenceStep::Stale(session, epoch, kind) => {
                    let event = stale_event(session, epoch, kind);
                    sender.forward_stale(event);
                    (unread, total, latest) = (unread + 1, total + 1, Some(event));
                }
                EvidenceStep::Read => {
                    let snapshot = receiver.read();
                    let stale = snapshot.stale;
                    prop_assert_eq!((stale.new_events, stale.counter), (unread, total));
                    prop_assert_eq!(stale.latest, latest);
                    unread = 0;
                    let clean = clean_receiver.read();
                    let expected = EventSnapshot { stale, ..clean };
                    prop_assert_eq!(snapshot, expected);
                }
            }
        }
        forwarded.set(forwarded.get() + total);
        Ok(())
    });
    println!("stale events: {}", forwarded.get());
}

/// P5. A snapshot proves the end of exactly the command that the last new
/// `OperationEnded` of this connection names.
#[test]
fn only_the_latest_new_end_is_evidence() {
    let proofs = Cell::new(0_u64);
    check("operation evidence", evidence_steps(), |steps| {
        let (sender, mut receiver) = backend_events(SESSION, EPOCH);
        let mut ended = None;
        for step in steps.into_iter().chain([EvidenceStep::Read]) {
            match step {
                EvidenceStep::Send(kind) => {
                    sender.send(kind, 1);
                    if let BackendEventKind::OperationEnded { command_sequence } = kind {
                        ended = Some(command_sequence);
                    }
                }
                EvidenceStep::Lose(count) => sender.report_lost(count),
                EvidenceStep::Stale(session, epoch, kind) => {
                    sender.forward_stale(stale_event(session, epoch, kind));
                }
                EvidenceStep::Read => {
                    let snapshot = receiver.read();
                    for (session_id, control_epoch) in
                        [(SESSION, EPOCH), (SESSION + 1, EPOCH), (SESSION, EPOCH + 1)]
                    {
                        for sequence in [0, 1, 2, 3, 4, u64::MAX] {
                            let proven = snapshot.proves_end_of(CommandIdentity {
                                session_id,
                                control_epoch,
                                sequence,
                            });
                            let expected = (session_id, control_epoch) == (SESSION, EPOCH)
                                && ended == Some(sequence);
                            prop_assert_eq!(proven, expected);
                            proofs.set(proofs.get() + u64::from(proven));
                        }
                    }
                    ended = None;
                }
            }
        }
        Ok(())
    });
    println!("proofs: {}", proofs.get());
    assert!(proofs.get() > 10_000);
}

/// P6. A command whose future is dropped at any moment starts no new I/O, runs at
/// most once, and leaves the backend usable.
#[test]
fn a_cancelled_command_never_runs_twice_or_blocks_the_backend() {
    let (before, after) = (Cell::new(0_u64), Cell::new(0_u64));
    let input = (
        command_script(),
        vec(fault(), 0..2),
        0..2_000_000_u64,
        0..3_u8,
    );
    check(
        "cancellation",
        input,
        |(command, faults, wait_us, polls)| {
            let id = CommandIdentity {
                session_id: SESSION,
                control_epoch: 1,
                sequence: 1,
            };
            let script = MockScript {
                commands: [(id, command)].into(),
                ..MockScript::default()
            };
            let (clock, mut backend, handle) = support::connected(script);
            let start = clock.now_us();
            for (index, fault) in faults.into_iter().enumerate() {
                let handle = handle.clone();
                clock.schedule(start + 700 * (index as u64 + 1), move |_| {
                    handle.inject(fault)
                });
            }
            let mut ended = false;
            {
                let mut call = pin!(backend.execute(support::envelope(1, None, support::tap())));
                // Not polled at all, polled once, or in two steps.
                for part in (1..=u64::from(polls)).rev() {
                    let limit = start + wait_us / part;
                    if !ended {
                        ended = clock.poll_until(limit, call.as_mut()).is_ready();
                    }
                }
            }
            let at_drop = handle.counters();
            clock.advance_by(60_000_000);
            let later = handle.counters();
            prop_assert_eq!(at_drop.dispatched, later.dispatched, "no new I/O");
            prop_assert!(later.dispatched <= 1 && later.remote_executions <= later.dispatched);
            prop_assert_eq!(at_drop.acknowledgements, later.acknowledgements);
            if !ended {
                prop_assert_eq!(later.acknowledgements, 0, "nobody took a result");
                let counter = if later.dispatched == 0 {
                    &before
                } else {
                    &after
                };
                counter.set(counter.get() + 1);
            }

            handle.inject(Fault::Reauthorized);
            handle.inject(Fault::DeviceUnlocked);
            clock.block_on(backend.disconnect()).unwrap();
            clock.block_on(backend.connect(context(2))).unwrap();
            let mut next = support::envelope(1, None, support::tap());
            next.control_epoch = 2;
            next.capability_revision = backend.capabilities().capability_revision;
            let result = clock.block_on(backend.execute(next)).map(|_| ());
            if let Err(error) = result {
                // A fault may have taken the ability away, but nothing hangs.
                prop_assert_eq!(error.delivery, Delivery::NotSent);
            }
            Ok(())
        },
    );
    println!(
        "dropped before the dispatch: {}, after it: {}",
        before.get(),
        after.get()
    );
    assert!(before.get() > 1_000 && after.get() > 1_000);
}
