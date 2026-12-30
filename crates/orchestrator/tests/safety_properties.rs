//! Properties of ADR-0019 to ADR-0021: 100,000 random cases each, with a fixed seed.
//!
//! S1: an error of the metrics that is about the phone or the connection stops input, whoever
//! asked, and an error that is only about the metrics does not. S2: only a report that was made
//! in time speaks for the connection, and every report can speak against it. S3: only the held
//! gesture and its end go before an overdue check. S4: whatever an old connection says, and
//! however often a lock is reported, only a new check opens input.
//!
//! Each property has its own small model of the rule, which reads only the calls of the backend
//! and the results of the inputs. `SAFETY_SEED` and `SAFETY_CASES` choose other seeds and counts.

#[path = "support/rig.rs"]
mod rig;
#[path = "support/runner.rs"]
mod runner;
mod support;

use std::sync::atomic::{AtomicU64, Ordering};

use mirrorbridge_contracts::{
    BackendEventKind, Contact, ControlCommand, ControlError, ControlState, CoordinateMode,
    Delivery, ErrorKind, Phase, PointerButton,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_control::{backend_events, BackendEventReceiver, BackendEventSender};
use mirrorbridge_orchestrator::{
    ClosingCause, CommandOutcome, ControlEvent, Refusal, StateReading, Subsystem, UiEvent,
    UserEvent,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use rig::{Mark, Method, Rig};
use support::{button, dpi, motion, reconnects, scroll, tap, Sim, CENTER, MS};

const CASES: u32 = 100_000;
const SEED: u64 = 0x4D42_0741;
/// The cases of one property are split between this many threads, each with its own seed.
const PARTS: u32 = 4;
const S: u64 = 1_000 * MS;
const LIMIT: u64 = 1_500 * MS;

fn setting<T: std::str::FromStr>(name: &str, normal: T) -> T {
    std::env::var(name).map_or(normal, |value| {
        value.parse().ok().expect("a decimal number")
    })
}

/// How often something happened, over all threads.
struct Met(&'static str, AtomicU64);

impl Met {
    const fn new(what: &'static str) -> Self {
        Self(what, AtomicU64::new(0))
    }

    fn count(&self, met: bool) {
        self.1.fetch_add(u64::from(met), Ordering::Relaxed);
    }

    /// The number belongs to 100,000 cases. Fewer cases scatter more.
    fn at_least(&self, times: u64) {
        let met = self.1.load(Ordering::Relaxed);
        println!("  {}: {met} times", self.0);
        let cases = setting("SAFETY_CASES", CASES);
        let share = times * u64::from(cases) / u64::from(CASES);
        let least = if cases < CASES { share / 2 } else { share };
        assert!(met >= least, "{}: {met} times, and not {least}", self.0);
    }
}

fn check<T: Strategy>(
    name: &str,
    strategy: impl Fn() -> T + Sync,
    test: impl Fn(T::Value) -> Result<(), TestCaseError> + Sync,
) where
    T::Value: std::fmt::Debug,
{
    let cases = setting("SAFETY_CASES", CASES).div_ceil(PARTS);
    let seed = setting("SAFETY_SEED", SEED);
    std::thread::scope(|scope| {
        let part = |part| {
            let (name, strategy, test) = (format!("{name}, part {part}"), &strategy, &test);
            let seed = seed + (u64::from(part) << 32);
            scope.spawn(move || runner::check(file!(), seed, &name, cases, strategy(), test))
        };
        let parts: Vec<_> = (0..PARTS).map(part).collect();
        for part in parts {
            if let Err(panic) = part.join() {
                std::panic::resume_unwind(panic);
            }
        }
    });
}

fn positions() -> impl Strategy<Value = CoordinateMode> {
    select(vec![CoordinateMode::Absolute, CoordinateMode::Both])
}

fn state(rig: &Rig) -> ControlState {
    rig.state().snapshot().expect("a session").control.state
}

fn is_lost(rig: &Rig) -> bool {
    reconnects(&rig.state(), Subsystem::Control)
}

// --- S1 -------------------------------------------------------------------------------

const KINDS: [ErrorKind; 16] = [
    ErrorKind::Transient,
    ErrorKind::AuthExpired,
    ErrorKind::HardwareUnsupported,
    ErrorKind::TransportLost,
    ErrorKind::PermissionDenied,
    ErrorKind::UnsupportedOperation,
    ErrorKind::InvalidArgument,
    ErrorKind::InvalidSequence,
    ErrorKind::StaleSession,
    ErrorKind::StaleGeometry,
    ErrorKind::CapabilityChanged,
    ErrorKind::DeviceLocked,
    ErrorKind::Timeout,
    ErrorKind::Cancelled,
    ErrorKind::ProtocolMismatch,
    ErrorKind::Internal,
];

/// Only the user can go on.
const fn needs_user(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::AuthExpired
            | ErrorKind::HardwareUnsupported
            | ErrorKind::PermissionDenied
            | ErrorKind::ProtocolMismatch
    )
}

/// This connection is over.
const fn ends_link(kind: ErrorKind) -> bool {
    needs_user(kind) || matches!(kind, ErrorKind::TransportLost | ErrorKind::StaleSession)
}

fn other_input() -> impl Strategy<Value = ControlCommand> {
    select(vec![
        motion(),
        ControlCommand::Text { text: "x".into() },
        scroll(None),
        tap(),
    ])
}

#[test]
fn s1_a_fatal_error_of_the_metrics_stops_input_whoever_asked() {
    let fatal = Met::new("the connection is over");
    let harmless = Met::new("only the metrics are missing");
    let went_on = Met::new("a relative command went on without metrics");
    let went_on_later = Met::new("a new connection followed after its delay");
    let doubts = Met::new("a doubt stayed");
    let together = Met::new("the connection ended at the same time");
    let replaced = Met::new("a newer barrier did not need the answer");
    check(
        "S1",
        || {
            let settings = (positions(), any::<bool>(), select(KINDS.to_vec()));
            // Who asks: the heartbeat, a proof or the barrier. And what else is there.
            let world = (
                0..3_u8,
                any::<bool>(),
                any::<bool>(),
                0..40_u64,
                any::<bool>(),
            );
            (settings, world, vec((other_input(), 0..60_u64), 0..5))
        },
        |((mode, reports_events, kind), (who, replaces, in_doubt, at, disconnects), inputs)| {
            let mut rig = Rig::active(mode, |script| script.reports_events = reports_events);
            rig.run(20 * MS);
            if in_doubt {
                let command = if mode == CoordinateMode::Both {
                    motion()
                } else {
                    tap()
                };
                let error = ControlError::new(ErrorKind::Timeout, Delivery::Unknown);
                rig.stage().errors.push_back(error);
                rig.begin(None, command);
                rig.run(50 * MS);
                prop_assert!(rig.state().doubt().is_some());
            }
            rig.clear();
            rig.stage().metrics_fail = Some(Err(kind));
            rig.stage().metrics_us = 20 * MS;
            rig.stage().asks_first = disconnects;
            match who {
                0 => {}
                1 => rig.fault(Fault::EventsLost(1)),
                _ => rig.ui(UiEvent::DpiChanged(dpi(144))),
            }
            let start = rig.now();
            while rig.calls(Method::Metrics) == 0 && rig.now() < start + 3 * S {
                rig.frame();
                rig.run(5 * MS);
            }
            prop_assert!(rig.calls(Method::Metrics) > 0, "nobody asked");
            if who == 2 && replaces {
                rig.ui(UiEvent::DpiChanged(dpi(120)));
                replaced.count(true);
            }
            let had_doubt = rig.state().doubt().is_some();
            let epoch = rig.state().control_epoch();
            // Inputs around the answer. A command of a relative mode interrupts the read, so
            // most of them come after it.
            rig.run(at * MS);
            for (command, wait) in inputs {
                let _ = rig.submit(None, command);
                rig.run(wait * MS / 4);
            }
            // Every command interrupts the read, so its error comes after the last one.
            let has_failed = |rig: &Rig| {
                let stage = rig.stage();
                let mut all = stage.journal.iter();
                all.any(|(_, note)| *note == rig::Note::Failed(Method::Metrics))
            };
            let disconnects = disconnects && reports_events && !has_failed(&rig);
            if disconnects {
                // The connection ends in the same moment in which the read fails.
                let called = |rig: &Rig| rig.times(|m| m == Method::Metrics, Mark::Called);
                let closed = |rig: &Rig| rig.times(|m| m == Method::Metrics, Mark::Dropped);
                let start = rig.now();
                while called(&rig).len() <= closed(&rig).len() && rig.now() < start + 3 * S {
                    rig.frame();
                    rig.run(MS);
                }
                let began = *called(&rig).last().expect("a read");
                rig.run_until(began + 21 * MS - 1);
                rig.fault(Fault::Disconnect);
                rig.stall(1);
                if !has_failed(&rig) {
                    return Ok(()); // Something had interrupted the read once more.
                }
                together.count(true);
            }
            let start = rig.now();
            while !has_failed(&rig) && rig.now() < start + 3 * S {
                rig.frame();
                rig.run(20 * MS);
            }
            for _ in 0..12 {
                rig.frame();
                let _ = rig.submit(None, motion());
                rig.run(100 * MS);
            }
            let failed = {
                let stage = rig.stage();
                let mut all = stage.journal.iter().enumerate();
                all.find(|(_, (_, note))| *note == rig::Note::Failed(Method::Metrics))
                    .map(|(index, (at, _))| (index, *at))
            };
            let Some((failed, failed_at)) = failed else {
                return Err(TestCaseError::fail("the read never ended"));
            };
            let after = |method: fn(Method) -> bool| {
                let stage = rig.stage();
                let mut later = stage.journal[failed..].iter();
                later
                    .any(|(_, note)| matches!(note, rig::Note::Call(m, Mark::Called) if method(*m)))
            };
            let executes = after(|m| matches!(m, Method::Execute(_)));
            // What the dead connection still got, and when the next one began.
            let (ended, next_at) = {
                let stage = rig.stage();
                let calls = stage.journal[failed..].iter();
                let mut calls = calls.filter_map(|(at, note)| match note {
                    rig::Note::Call(method, Mark::Called) => Some((*at, *method)),
                    _ => None,
                });
                let mut ended = Vec::new();
                let next = calls.find(|(_, method)| {
                    if *method != Method::Connect {
                        ended.push(*method);
                    }
                    *method == Method::Connect
                });
                (ended, next.map(|(at, _)| at))
            };
            prop_assert_eq!(rig.state().doubt().is_some(), had_doubt);
            doubts.count(had_doubt);
            if ends_link(kind) || disconnects {
                fatal.count(true);
                let is_quiet = |m: &Method| matches!(m, Method::Release | Method::Disconnect);
                prop_assert!(ended.iter().all(is_quiet), "a call after {:?}", kind);
                if let Some(at) = next_at {
                    prop_assert!(!needs_user(kind), "a reconnect after {:?}", kind);
                    prop_assert!(at >= failed_at + 400 * MS, "a reconnect at {}", at);
                    went_on_later.count(true);
                    rig.check();
                    rig.check_replay();
                    return Ok(());
                }
                prop_assert!(!rig.is_open());
                prop_assert_eq!(needs_user(kind), !is_lost(&rig), "{:?}", state(&rig));
                prop_assert_ne!(state(&rig), ControlState::Ready);
            } else {
                harmless.count(true);
                prop_assert_eq!(rig.state().control_epoch(), epoch, "{:?}", kind);
                prop_assert!(!is_lost(&rig), "{:?}", kind);
                went_on.count(executes && kind != ErrorKind::CapabilityChanged);
            }
            // A position needs metrics, and there were none.
            let aimed = rig.stage().starts.iter().any(|start| start.at > failed_at);
            prop_assert!(mode == CoordinateMode::Both || !aimed, "{:?}", kind);
            rig.check();
            rig.check_replay();
            Ok(())
        },
    );
    fatal.at_least(30_000);
    harmless.at_least(50_000);
    went_on.at_least(5_000);
    went_on_later.at_least(5_000);
    doubts.at_least(10_000);
    replaced.at_least(10_000);
    together.at_least(5_000);
}

// --- S2 -------------------------------------------------------------------------------

/// What the backend says when the actor sleeps over the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    Good,
    Locked,
    Unclear,
    Disconnected,
    Unauthorized,
    Error(ErrorKind),
}

#[test]
fn s2_only_a_report_in_time_speaks_for_the_connection() {
    let late_good = Met::new("a good report was made too late");
    let good = Met::new("a good report was made in time and heard late");
    let bad = Met::new("bad news were late");
    let lost = Met::new("the third failure");
    let abilities = Met::new("a late report knew newer abilities");
    let metrics = Met::new("only the metrics were late");
    let limit = i64::try_from(LIMIT).expect("small");
    check(
        "S2",
        move || {
            let made = prop_oneof![
                4 => -3..=3_i64,
                3 => 0..=2_000_000_i64,
                2 => -limit - 5_000..=0_i64,
            ];
            let says = select(vec![
                Says::Good,
                Says::Good,
                Says::Good,
                Says::Locked,
                Says::Unclear,
                Says::Disconnected,
                Says::Unauthorized,
                Says::Error(ErrorKind::Transient),
                Says::Error(ErrorKind::Timeout),
                Says::Error(ErrorKind::DeviceLocked),
                Says::Error(ErrorKind::AuthExpired),
                Says::Error(ErrorKind::TransportLost),
            ]);
            let mode = select(vec![
                CoordinateMode::Relative,
                CoordinateMode::Absolute,
                CoordinateMode::Both,
            ]);
            // Whether the health part comes alone before, whether it knows newer abilities, and
            // whether the metrics come late and are different.
            let parts = (any::<bool>(), 0..4_u8, any::<bool>(), 0..4_u8);
            let settings = (mode, 0..3_u8, any::<bool>());
            (settings, says, made, 0..5_000_000_u64, parts)
        },
        |((mode, prior, was_locked), says, made, asleep, (in_parts, newer, late, other))| {
            let mut sim = Sim::active(mode);
            sim.auto.read_state = false;
            sim.wait(S);
            for _ in 0..prior {
                sim.control(ControlEvent::StateRead {
                    request_id: sim.state_request(),
                    began_us: sim.state_request_us(),
                    result: Err(ErrorKind::Transient.into()),
                });
                sim.wait(S);
            }
            prop_assert_eq!(sim.state.failed_checks(), Some(prior));
            let mut channel = Channel::new(&sim);
            if was_locked {
                // Now the forced check has to open input again, and only it can.
                channel.news(
                    &mut sim,
                    &[
                        BackendEventKind::DeviceLocked,
                        BackendEventKind::DeviceUnlocked,
                    ],
                );
            }
            let (request_id, began_us) = (sim.state_request(), sim.state_request_us());
            let was_open = sim.is_open();
            let made_us = (began_us + LIMIT).saturating_add_signed(made);
            let heard = made_us.max(sim.now) + asleep;
            let mut reading: StateReading = sim.state_reading();
            reading.health.observed_us = made_us;
            let (is_newer, are_late) = (newer == 0, late && mode.accepts_absolute());
            reading.capabilities.capability_revision += u64::from(is_newer);
            let revision = reading.capabilities.capability_revision;
            reading.are_metrics_late = are_late;
            if other == 0 {
                reading.metrics = Some(support::landscape());
            }
            let mut error = None;
            match says {
                Says::Good => {}
                Says::Locked => reading.health.device_locked = Some(true),
                Says::Unclear => reading.health.device_locked = None,
                Says::Disconnected => reading.health.connected = false,
                Says::Unauthorized => reading.health.authenticated = false,
                Says::Error(kind) => error = Some(kind),
            }
            // The picture goes on, so that it is no reason to close.
            sim.now = heard;
            sim.frame();
            let was_open = was_open && sim.is_open();
            if in_parts && error.is_none() && mode.accepts_absolute() {
                sim.control(ControlEvent::HealthChecked {
                    request_id,
                    began_us,
                    health: reading.health,
                    capability_revision: revision,
                });
                prop_assert!(was_open || !sim.is_open(), "half a check opened input");
            }
            let event = ControlEvent::StateRead {
                request_id,
                began_us,
                result: error.map_or_else(|| Ok(Box::new(reading)), |kind| Err(kind.into())),
            };
            sim.control(event);
            let is_in_time = (began_us..=began_us + LIMIT).contains(&made_us);
            let now_open = sim.is_open();
            let count = sim.state.failed_checks();
            let is_over = sim.reconnects(Subsystem::Control);
            let is_answer = matches!(says, Says::Good | Says::Locked | Says::Unclear);
            if is_answer && !is_in_time {
                late_good.count(says == Says::Good);
                // It counts as one more failure, and never as less.
                let expected = prior + 1;
                if is_over {
                    prop_assert!(
                        prior == 2 || was_locked,
                        "ended after {} failures",
                        expected
                    );
                } else {
                    // News of other abilities replace a check that is only half done. The next one
                    // knows them, so this happens once for each revision.
                    let is_replaced = in_parts && is_newer && count == Some(prior);
                    prop_assert!(is_replaced || count == Some(expected), "{:?}", count);
                }
                prop_assert!(!now_open || was_open, "opened by a late report");
                lost.count(is_over);
            }
            if says == Says::Good && is_in_time {
                good.count(heard > began_us + LIMIT);
                prop_assert_eq!(count, Some(0));
                prop_assert!(!is_over);
            }
            if is_answer && is_newer && now_open {
                prop_assert_eq!(
                    sim.state.capability_revision(),
                    Some(revision),
                    "old abilities"
                );
                prop_assert!(!was_open, "nothing was released");
            }
            abilities.count(is_answer && is_newer && !is_in_time);
            if is_answer && are_late {
                prop_assert!(was_open || !now_open, "opened with late metrics");
                prop_assert!(
                    !now_open || sim.state.geometry().is_none(),
                    "late, but in use"
                );
                metrics.count(says == Says::Good && is_in_time);
            }
            // Whatever speaks against the connection counts at any time.
            let is_locked = matches!(says, Says::Locked | Says::Error(ErrorKind::DeviceLocked));
            if is_locked {
                bad.count(!is_in_time);
                prop_assert!(!now_open);
                prop_assert!(is_over || sim.has(ClosingCause::DeviceLocked));
            }
            let is_gone = matches!(
                says,
                Says::Disconnected
                    | Says::Unauthorized
                    | Says::Error(ErrorKind::AuthExpired | ErrorKind::TransportLost)
            );
            if is_gone {
                bad.count(!is_in_time);
                prop_assert!(!now_open);
                let view = sim.state.snapshot().expect("a session").control;
                prop_assert_ne!(view.state, ControlState::Ready);
            }
            Ok(())
        },
    );
    late_good.at_least(10_000);
    good.at_least(3_000);
    bad.at_least(10_000);
    lost.at_least(3_000);
    abilities.at_least(3_000);
    metrics.at_least(3_000);
}

/// The event channel of one connection.
struct Channel {
    epoch: u64,
    sender: BackendEventSender,
    receiver: BackendEventReceiver,
}

impl Channel {
    fn new(sim: &Sim) -> Self {
        let epoch = sim.control_epoch();
        let (sender, receiver) = backend_events(sim.session, epoch);
        Self {
            epoch,
            sender,
            receiver,
        }
    }

    /// The backend reports these changes, and the actor hears them together.
    fn news(&mut self, sim: &mut Sim, kinds: &[BackendEventKind]) {
        if self.epoch != sim.control_epoch() {
            *self = Self::new(sim);
        }
        for kind in kinds {
            self.sender.send(*kind, sim.now);
        }
        sim.observe(self.receiver.read());
    }
}

// --- S3 -------------------------------------------------------------------------------

/// What the user does while something is held and a check is overdue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Moves,
    AnotherPress,
    Taps,
    Types,
    Scrolls,
    /// The pointer moves without the gesture.
    Wanders,
    BeginsAnother,
    Ends,
    Cancels,
    /// The key that is held besides the gesture goes up.
    ReleasesKey,
    PressesModifier,
}

fn finger(gesture_id: u64, id: u8, phase: Phase) -> ControlCommand {
    let contact = Contact {
        id,
        point: CENTER,
        phase,
        offset_ms: 0,
    };
    ControlCommand::Touch {
        gesture_id,
        contact,
    }
}

#[test]
fn s3_only_the_held_gesture_goes_before_an_overdue_check() {
    let own = Met::new("the held gesture went before the check");
    let ends = Met::new("its end went before the check");
    let refused = Met::new("an unrelated command was refused");
    let after = Met::new("an unrelated command went after the check");
    let waited = Met::new("the end had others in front of it");
    let modified = Met::new("a modifier went with the gesture");
    let mixed = Met::new("a key went up while another press waited");
    check(
        "S3",
        || {
            let mode = select(vec![
                CoordinateMode::Relative,
                CoordinateMode::Absolute,
                CoordinateMode::Both,
                CoordinateMode::Both,
            ]);
            let does = select(vec![
                Does::Moves,
                Does::Moves,
                Does::Moves,
                Does::AnotherPress,
                Does::Taps,
                Does::Types,
                Does::Scrolls,
                Does::Wanders,
                Does::BeginsAnother,
                Does::Ends,
                Does::Cancels,
                Does::ReleasesKey,
                Does::ReleasesKey,
                Does::PressesModifier,
            ]);
            let steps = vec((does, 0..12_u64), 1..14);
            (
                mode,
                any::<bool>(),
                steps,
                0..5_000_u64,
                1..6_u64,
                0..14_usize,
            )
        },
        |(mode, prefers_touch, steps, extra, backend_ms, answered)| {
            let mut sim = Sim::active(mode);
            sim.auto.read_state = false;
            sim.backend_us = Some(backend_ms * MS);
            let by_touch = match mode {
                CoordinateMode::Relative | CoordinateMode::None => false,
                CoordinateMode::Absolute => true,
                CoordinateMode::Both => prefers_touch,
            };
            let press = |id, is_first: bool, is_down: bool| match (by_touch, is_down) {
                (true, true) => finger(id, u8::from(!is_first), Phase::Down),
                (true, false) => finger(id, 0, Phase::Up),
                (false, true) if !is_first => ControlCommand::PointerButton {
                    button: PointerButton::Secondary,
                    pressed: true,
                },
                (false, is_down) => button(is_down),
            };
            sim.run(MS); // A command has to be younger than the opening.
            let hold = |usage_id, pressed| ControlCommand::Key { usage_id, pressed };
            let first = sim.submit(None, hold(4, true));
            prop_assert!(sim.was_dispatched(first), "{:?}", sim.outcome(first));
            sim.run(50 * MS);
            let first = sim.submit(Some(7), press(7, true, true));
            prop_assert!(sim.was_dispatched(first), "{:?}", sim.outcome(first));
            // The check is asked for after 1,000 ms, and it is overdue 1,000 ms later. Without
            // an answer it stays so.
            sim.run((2_000 + extra) * MS);
            prop_assert!(sim.is_open(), "{:?}", sim.causes());
            let mut roles = Vec::new();
            // Nothing was released since the start, and only a lost movement may change that.
            let releases = sim.releases();
            let (mut has_ended, mut has_modifier, mut has_key) = (false, false, true);
            // The gesture goes on while another finger or button is down.
            let (mut has_cancelled, mut has_extra) = (false, false);
            let mut until = u64::MAX;
            for (index, (does, wait)) in steps.into_iter().enumerate() {
                if index == answered {
                    until = sim.now;
                    sim.control(ControlEvent::StateRead {
                        request_id: sim.state_request(),
                        began_us: sim.now,
                        result: Ok(Box::new(sim.state_reading())),
                    });
                }
                let (role, gesture, command) = match does {
                    Does::Moves if by_touch => (0, Some(7), finger(7, 0, Phase::Move)),
                    Does::Moves => (0, Some(7), motion()),
                    Does::AnotherPress => (0, Some(7), press(7, false, true)),
                    Does::Taps => (2, None, tap()),
                    Does::Types => (2, None, ControlCommand::Text { text: "x".into() }),
                    Does::Scrolls => (2, None, scroll(None)),
                    Does::Wanders => (2, None, motion()),
                    Does::BeginsAnother => (2, Some(8), press(8, true, true)),
                    Does::Ends => (1, Some(7), press(7, true, false)),
                    Does::Cancels => {
                        let cancel = ControlCommand::CancelGesture { gesture_id: 7 };
                        (1, Some(7), cancel)
                    }
                    Does::ReleasesKey if has_key => (3, None, hold(4, false)),
                    // It belongs to the gesture only while that is held.
                    Does::PressesModifier if !has_modifier => {
                        let is_over = has_cancelled || (has_ended && !has_extra);
                        (if is_over { 2 } else { 4 }, None, hold(0xE2, true))
                    }
                    Does::ReleasesKey | Does::PressesModifier => continue,
                };
                if has_ended && role < 2 {
                    continue;
                }
                has_ended |= role == 1;
                has_cancelled |= does == Does::Cancels;
                has_extra |= does == Does::AnotherPress;
                has_key &= role != 3;
                has_modifier |= does == Does::PressesModifier;
                roles.push((sim.submit(gesture, command), role, sim.now));
                sim.run(wait * MS);
            }
            sim.run(60 * MS);
            let sent_at = |id: u64| {
                let mut all = sim.results.iter();
                all.find(|(_, result)| result.input.input_id == id)
                    .filter(|(_, result)| matches!(result.outcome, CommandOutcome::Dispatched(_)))
                    .map(|(at, _)| *at)
            };
            let is_expired = |id| sim.refusal(id) == Some(Refusal::Rejected(ErrorKind::Timeout));
            // A movement lives for 50 ms, and a drag that lost one ends with a release.
            let has_lost = roles
                .iter()
                .any(|(id, role, _)| *role == 0 && is_expired(*id));
            if !has_lost {
                prop_assert_eq!(sim.releases(), releases, "something could not end");
            }
            for (id, role, submitted) in &roles {
                let sent = sent_at(*id);
                let is_before = sent.is_some_and(|at| at < until);
                match role {
                    2 => {
                        prop_assert!(!is_before, "an unrelated command went first");
                        after.count(sent.is_some());
                        refused.count(sim.refusal(*id) == Some(Refusal::CheckIsDue));
                    }
                    1 | 3 => {
                        // It waits for the running command and for what is sent before it. Until
                        // the check has ended, that is only the gesture. One takes at most 9 ms by
                        // the rate.
                        let in_front = roles.iter().filter(|(other, _, at)| {
                            at <= submitted && sent_at(*other).is_some_and(|at| at >= *submitted)
                        });
                        let limit = (in_front.count() as u64 + 1) * (backend_ms + 9) * MS;
                        let is_quick = sent.is_some_and(|at| at <= submitted + limit);
                        prop_assert!(is_quick || has_lost, "the end waited: {sent:?}");
                        ends.count(is_before);
                        let others = roles
                            .iter()
                            .any(|(_, role, at)| *role == 2 && at <= submitted);
                        waited.count(is_before && others);
                        let presses = roles
                            .iter()
                            .any(|(_, other, at)| *other == 0 && at == submitted);
                        mixed.count(*role == 3 && is_before && presses);
                    }
                    4 => {
                        // A cancellation goes before everything. Then the gesture is over.
                        let is_sent = sent.is_some() || has_lost || has_cancelled;
                        prop_assert!(is_sent, "{:?}", sim.outcome(*id));
                        modified.count(is_before);
                    }
                    _ => own.count(is_before),
                }
            }
            let mut names: Vec<_> = sim.sent.iter().map(|(_, sent)| sent.sequence).collect();
            let count = names.len();
            names.dedup();
            prop_assert_eq!(names.len(), count, "a command went out twice");
            Ok(())
        },
    );
    own.at_least(50_000);
    ends.at_least(10_000);
    refused.at_least(20_000);
    after.at_least(5_000);
    waited.at_least(5_000);
    modified.at_least(5_000);
    mixed.at_least(1_000);
}

// --- S4 -------------------------------------------------------------------------------

/// What the backends say, and what the user does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Locks,
    Unlocks,
    NewAbilities,
    /// The answer to the running check: what it says about the lock, and whether the report was
    /// made before the check.
    Answer(Option<bool>, bool),
    Fails(ErrorKind),
    /// An answer to an older check of this connection, which says that the phone is unlocked.
    OldAnswer,
    /// The same from the connection before this one, or that it is gone.
    OldLink(bool),
    AnotherBackend,
    Doubt,
    Wait(u64),
}

#[test]
fn s4_only_a_new_check_opens_input_after_a_lock() {
    let opened = Met::new("a new check opened input after a lock");
    let ignored = Met::new("an old connection said something");
    let repeated = Met::new("a lock was reported again");
    let changed = Met::new("another backend was chosen");
    check(
        "S4",
        || {
            let errors = select(vec![
                ErrorKind::DeviceLocked,
                ErrorKind::DeviceLocked,
                ErrorKind::Transient,
                ErrorKind::Timeout,
            ]);
            let turn = prop_oneof![
                2 => Just(Turn::Locks),
                1 => Just(Turn::Unlocks),
                1 => Just(Turn::NewAbilities),
                6 => (select(vec![Some(false), Some(false), Some(false), Some(true), None]), 0..5_u8)
                    .prop_map(|(lock, old)| Turn::Answer(lock, old == 0)),
                2 => errors.prop_map(Turn::Fails),
                1 => Just(Turn::OldAnswer),
                2 => any::<bool>().prop_map(Turn::OldLink),
                1 => Just(Turn::AnotherBackend),
                1 => Just(Turn::Doubt),
                3 => select(vec![0, 1, 300 * MS, S]).prop_map(Turn::Wait),
            ];
            let mode = select(vec![CoordinateMode::Relative, CoordinateMode::Both]);
            (mode, any::<bool>(), vec(turn, 1..16))
        },
        |(mode, reports_events, turns)| {
            let mut sim = Sim::new(mode);
            sim.reports_events = reports_events;
            sim.verify(support::ALL_VERIFIED);
            sim.start(Some(support::target()));
            sim.go_live();
            sim.confirm();
            prop_assert!(sim.is_open());
            sim.auto.read_state = false;
            // Whether the phone was seen unlocked after the last news of a lock, and the last
            // check that was asked before these news.
            let (mut is_proven, mut before) = (true, 0);
            let mut was_locked = false;
            // Every new connection has to be checked, also if no lock is known.
            let mut is_checked = true;
            let mut channel = Channel::new(&sim);
            let (mut is_other, mut done) = (false, 0);
            for turn in turns {
                // A backend that reports no events sends none.
                if !reports_events
                    && matches!(turn, Turn::Locks | Turn::Unlocks | Turn::NewAbilities)
                {
                    continue;
                }
                if sim.reconnects(Subsystem::Control) {
                    sim.attempt(Subsystem::Control);
                    (is_checked, before) = (false, 0);
                }
                let was_open = sim.is_open();
                let asked = sim.state_request();
                let waits = asked > before && asked != done;
                if matches!(turn, Turn::Answer(..) | Turn::Fails(_)) {
                    done = asked;
                }
                let read = |sim: &Sim, lock, is_old: bool| {
                    let mut reading = sim.state_reading();
                    reading.health.device_locked = lock;
                    if is_old {
                        reading.health.observed_us = sim.state_request_us() - 1;
                    }
                    Ok(Box::new(reading))
                };
                match turn {
                    Turn::Locks => {
                        repeated.count(!is_proven);
                        (is_proven, was_locked, before) = (false, true, asked);
                        channel.news(&mut sim, &[BackendEventKind::DeviceLocked]);
                    }
                    Turn::Unlocks => {
                        channel.news(&mut sim, &[BackendEventKind::DeviceUnlocked]);
                        is_proven = true;
                    }
                    Turn::NewAbilities => {
                        sim.capabilities.capability_revision += 1;
                        let capability_revision = sim.capabilities.capability_revision;
                        let change = BackendEventKind::CapabilitiesChanged {
                            capability_revision,
                        };
                        channel.news(&mut sim, &[change]);
                    }
                    Turn::Answer(lock, is_old) => {
                        let result = read(&sim, lock, is_old);
                        let began_us = sim.state_request_us();
                        if lock == Some(true) {
                            repeated.count(!is_proven);
                            (is_proven, was_locked, before) = (false, true, asked);
                        } else if !is_old && waits {
                            is_checked = true;
                            is_proven |= lock == Some(false);
                        }
                        sim.control(ControlEvent::StateRead {
                            request_id: asked,
                            began_us,
                            result,
                        });
                        opened.count(was_locked && !was_open && sim.is_open());
                    }
                    Turn::Fails(kind) => {
                        if kind == ErrorKind::DeviceLocked {
                            repeated.count(!is_proven);
                            (is_proven, was_locked, before) = (false, true, asked);
                        }
                        sim.control(ControlEvent::StateRead {
                            request_id: asked,
                            began_us: sim.state_request_us(),
                            result: Err(kind.into()),
                        });
                    }
                    Turn::OldAnswer => {
                        let result = read(&sim, Some(false), false);
                        sim.control(ControlEvent::StateRead {
                            request_id: asked.saturating_sub(1),
                            began_us: sim.now,
                            result,
                        });
                        prop_assert!(was_open || !sim.is_open(), "an old answer opened input");
                    }
                    Turn::OldLink(is_good) => {
                        let old = sim.control_epoch() - 1;
                        let result = if is_good {
                            read(&sim, Some(false), false)
                        } else {
                            Err(ErrorKind::HardwareUnsupported.into())
                        };
                        let view = (sim.view(), sim.causes(), sim.state.failed_checks());
                        sim.send_control(
                            old,
                            ControlEvent::StateRead {
                                request_id: asked,
                                began_us: sim.now,
                                result,
                            },
                        );
                        let same = (sim.view(), sim.causes(), sim.state.failed_checks());
                        prop_assert_eq!(view, same, "an old connection changed the new one");
                        ignored.count(true);
                    }
                    Turn::AnotherBackend => {
                        is_other = !is_other;
                        let next = if is_other {
                            support::other_target()
                        } else {
                            support::target()
                        };
                        sim.user(UserEvent::SelectControl(next));
                        // The new connection has to show it again.
                        (is_checked, before) = (false, asked);
                        changed.count(true);
                    }
                    Turn::Doubt if sim.is_open() && !sim.state.doubt().is_some() => {
                        sim.lose_a_command();
                    }
                    Turn::Doubt => {}
                    Turn::Wait(time) => sim.run(time),
                }
                if sim.is_open() {
                    prop_assert!(is_proven && is_checked, "input is open after {:?}", turn);
                }
            }
            Ok(())
        },
    );
    opened.at_least(5_000);
    ignored.at_least(50_000);
    repeated.at_least(30_000);
    changed.at_least(20_000);
}
