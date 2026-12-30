//! CR-34: what may still go before a check that has waited for 1,000 ms while the user holds
//! something (ADR-0016, point 7, and ADR-0020).
//!
//! The movements of the held gesture and its end go on, because holding them back would cancel
//! a drag that works. Everything else waits for the check, like without a gesture. The judge
//! reads the calls of the backend and the results of the inputs, and knows the rule only from
//! the record.

#[path = "support/rig.rs"]
mod rig;
mod support;

use std::collections::HashMap;

use mirrorbridge_contracts::{
    Contact, ControlCommand, ControlState, CoordinateMode, Delivery, ErrorKind, Phase,
    PointerButton,
};
use mirrorbridge_control::mock::Fault;
use mirrorbridge_orchestrator::{ClosingCause, CommandOutcome, ControlEvent, Refusal, Subsystem};
use rig::{Mark, Method, Note, Rig};
use support::{
    button, capabilities, key, landscape, motion, reconnects, scroll, tap, Sim, CENTER, MS,
};

const S: u64 = 1_000 * MS;
/// The mock needs this long for the two parts of a check together.
const OWN: u64 = 2 * MS;

fn touch(gesture_id: u64, finger: u8, phase: Phase) -> ControlCommand {
    ControlCommand::Touch {
        gesture_id,
        contact: Contact {
            id: finger,
            point: CENTER,
            phase,
            offset_ms: 0,
        },
    }
}

fn text() -> ControlCommand {
    ControlCommand::Text { text: "x".into() }
}

/// What a command has to do with the gesture that is held when it is submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    /// It belongs to the gesture.
    Own,
    /// The end of the gesture or of a key.
    End,
    /// Something else that is new.
    Other,
}

type Input = (Role, Option<u64>, ControlCommand);
/// What the user does within one step of 1 ms.
type Act = Box<dyn FnMut(u64) -> Vec<Input>>;

/// What happened. Times are in microseconds.
#[derive(Debug, Default, Clone)]
struct Run {
    /// Submitted, done, expired and refused inputs of each role.
    counts: HashMap<&'static str, [usize; 4]>,
    /// Commands that have nothing to do with the held gesture, sent although a check had
    /// waited for 1,000 ms.
    went_before: usize,
    answered: usize,
    timed_out: usize,
    interrupted: usize,
    longest_wait: u64,
    /// The check that waits at the end has waited for this long.
    still_waits: u64,
    unknown: usize,
    releases: usize,
    is_lost: bool,
    length: u64,
}

const HEAD: &str = "input | check ms | s | own done % | other done % | other expired | \
    other refused | went before | checks | timed out | interrupted | longest wait ms | \
    still waits ms | unknown | releases | lost";

impl Run {
    fn of(&self, role: &'static str) -> [usize; 4] {
        self.counts.get(role).copied().unwrap_or_default()
    }

    fn share(&self, role: &'static str) -> f64 {
        let [submitted, done, ..] = self.of(role);
        done as f64 * 100.0 / submitted.max(1) as f64
    }
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [_, _, expired, refused] = self.of("other");
        write!(
            f,
            "{} | {:.2} | {:.2} | {expired} | {refused} | {} | {} | {} | {} | {:.1} | {:.1} | {} | {} | {}",
            self.length / S,
            self.share("own"),
            self.share("other"),
            self.went_before,
            self.answered,
            self.timed_out,
            self.interrupted,
            self.longest_wait as f64 / 1e3,
            self.still_waits as f64 / 1e3,
            self.unknown,
            self.releases,
            self.is_lost,
        )
    }
}

fn start(mode: CoordinateMode, reports_events: bool, check_us: u64) -> (Rig, u64) {
    let mut rig = Rig::active(mode, |script| script.reports_events = reports_events);
    rig.run(20 * MS);
    rig.clear();
    {
        let mut stage = rig.stage();
        stage.keeps_batches = false;
        stage.is_light = true;
        stage.health_us = check_us.saturating_sub(OWN);
    }
    while rig.calls(Method::Health) == 0 {
        rig.run(MS);
    }
    let began = rig.times(|m| m == Method::Health, Mark::Called)[0];
    rig.run(1_600 * MS - (rig.now() - began));
    rig.clear();
    assert!(rig.is_open());
    // This check, or a later one if it was quick.
    let last = rig.state();
    assert_eq!(last.failed_checks(), Some(0));
    (rig, began)
}

/// The checks that came to an end, as (began, ended), and how many were interrupted.
fn checks(rig: &Rig, mode: CoordinateMode) -> (Vec<(u64, u64)>, usize, usize) {
    let last = if mode.accepts_absolute() {
        Method::Metrics
    } else {
        Method::Health
    };
    let (mut ended, mut timed_out, mut interrupted) = (Vec::new(), 0, 0);
    let mut began = None;
    for &(at, method, mark) in &rig.stage().calls {
        match (method, mark) {
            (Method::Health, Mark::Called) => {
                interrupted += usize::from(began.replace(at).is_some());
            }
            (own, Mark::Returned) if own == last => {
                ended.extend(began.take().map(|began| (began, at)));
            }
            (Method::Health | Method::Metrics, Mark::Dropped) => {
                let Some(start) = began.take() else { continue };
                if at - start >= 1_500 * MS {
                    timed_out += 1;
                    ended.push((start, at));
                } else {
                    interrupted += 1;
                }
            }
            _ => {}
        }
    }
    (ended, timed_out, interrupted)
}

/// One user for some time. `act` is asked every millisecond.
fn play(mode: CoordinateMode, check_us: u64, length: u64, mut act: Act) -> Run {
    let (mut rig, _) = start(mode, true, check_us);
    // Everything before counts as one check that ends now, so the next one is due in 1 s at
    // the latest.
    let begin = rig.now();
    let mut roles = HashMap::new();
    for step in 0..length / MS {
        for (role, gesture_id, command) in act(step) {
            if let Ok(id) = rig.submit(gesture_id, command) {
                roles.insert(id, role);
            }
        }
        rig.run(MS);
        if reconnects(&rig.state(), Subsystem::Control) {
            break;
        }
    }
    let now = rig.now();
    let (ended, timed_out, interrupted) = checks(&rig, mode);
    // (from, until): a check had waited for longer than 1,000 ms between these times.
    let mut late = Vec::new();
    let mut run = Run::default();
    let mut due = begin + S;
    for (began, end) in &ended {
        run.longest_wait = run.longest_wait.max(began.saturating_sub(due));
        late.push((due + S, *end));
        due = (began + S).max(*end);
    }
    late.push((due + S, now));
    run.still_waits = now.saturating_sub(due);
    run.answered = ended.len() - timed_out;
    run.timed_out = timed_out;
    run.interrupted = interrupted;
    run.length = length;
    run.releases = rig.calls(Method::Release);
    run.is_lost = reconnects(&rig.state(), Subsystem::Control);
    let stage = rig.stage();
    for (at, result) in &stage.results {
        let Some(role) = roles.get(&result.input.input_id) else {
            continue;
        };
        let name = match role {
            Role::Own => "own",
            Role::End => "end",
            Role::Other => "other",
        };
        let counts = run.counts.entry(name).or_default();
        counts[0] += 1;
        let place = match result.outcome {
            CommandOutcome::Dispatched(_) | CommandOutcome::MergedInto(_) => 1,
            CommandOutcome::NotSent(Refusal::Rejected(ErrorKind::Timeout)) => 2,
            CommandOutcome::NotSent(_) => 3,
        };
        counts[place] += 1;
        let is_sent = matches!(result.outcome, CommandOutcome::Dispatched(_));
        let is_late = late
            .iter()
            .any(|(from, until)| (*from..*until).contains(at));
        run.went_before += usize::from(*role == Role::Other && is_sent && is_late);
    }
    run.unknown = stage
        .journal
        .iter()
        .filter(|(_, note)| matches!(note, Note::Heard(_, Delivery::Unknown, _)))
        .count();
    drop(stage);
    rig.check();
    run
}

fn holds_a_button(moves: bool, mut other: impl FnMut(u64) -> Vec<Input> + 'static) -> Act {
    Box::new(move |step| {
        let mut all = Vec::new();
        if step == 0 {
            all.push((Role::Own, Some(7), button(true)));
        } else if moves && step % 8 == 0 {
            all.push((Role::Own, Some(7), motion()));
        }
        if step > 100 {
            all.extend(other(step));
        }
        all
    })
}

fn holds_a_finger(moves: bool, mut other: impl FnMut(u64) -> Vec<Input> + 'static) -> Act {
    Box::new(move |step| {
        let mut all = Vec::new();
        if step == 0 {
            all.push((Role::Own, Some(7), touch(7, 0, Phase::Down)));
        } else if moves && step % 16 == 0 {
            all.push((Role::Own, Some(7), touch(7, 0, Phase::Move)));
        }
        if step > 100 {
            all.extend(other(step));
        }
        all
    })
}

fn every(period: u64, command: fn() -> ControlCommand) -> impl FnMut(u64) -> Vec<Input> {
    move |step| {
        if step % period == 5 {
            vec![(Role::Other, None, command())]
        } else {
            Vec::new()
        }
    }
}

fn typing(step: u64) -> Vec<Input> {
    match step % 50 {
        5 => vec![(Role::Other, None, key(true))],
        30 => vec![(Role::End, None, key(false))],
        _ => Vec::new(),
    }
}

fn clipboard(step: u64) -> Vec<Input> {
    match step % 60 {
        5 => vec![(Role::Other, None, ControlCommand::ClipboardRead)],
        35 => {
            let text = "x".into();
            vec![(Role::Other, None, ControlCommand::ClipboardWrite { text })]
        }
        _ => Vec::new(),
    }
}

fn nothing(_: u64) -> Vec<Input> {
    Vec::new()
}

/// Situations 1 to 11 without an end of the gesture. The name, whether the gesture moves, and
/// what the user does.
fn endless(name: &str) -> (bool, Act) {
    let other: Box<dyn FnMut(u64) -> Vec<Input>> = match name.split(" + ").nth(1) {
        None => Box::new(nothing),
        Some("taps") => Box::new(every(20, tap)),
        Some("text") => Box::new(every(20, text)),
        Some("keys") => Box::new(typing),
        Some("scroll") => Box::new(every(20, || scroll(Some(CENTER)))),
        Some("clipboard") => Box::new(clipboard),
        Some("pointer") => Box::new(every(10, motion)),
        Some(other) => panic!("{other}"),
    };
    let moves = name.contains("moves");
    if name.starts_with("button") {
        (moves, holds_a_button(moves, other))
    } else {
        (moves, holds_a_finger(moves, other))
    }
}

const ENDLESS: [&str; 17] = [
    "button moves",
    "button rests",
    "button moves + taps",
    "button rests + taps",
    "button moves + text",
    "button rests + text",
    "button moves + keys",
    "button rests + keys",
    "button moves + scroll",
    "button rests + scroll",
    "button rests + clipboard",
    "finger moves",
    "finger rests + taps",
    "finger moves + taps",
    "finger moves + clipboard",
    "finger rests + clipboard",
    "finger moves + pointer",
];

/// Everything that is wrong with one run.
fn wrong(name: &str, check_ms: u64, length_s: u64) -> Option<String> {
    let (moves, act) = endless(name);
    let run = play(CoordinateMode::Both, check_ms * MS, length_s * S, act);
    println!("{name} | {check_ms} | {run}");
    let [_, _, expired, refused] = run.of("own");
    // Two parts of a check and a movement every 8 ms: only a quick one fits in between.
    let has_bound = !moves || check_ms <= 2;
    // The end of a key can interrupt a check once.
    let limit = S + (check_ms + 60) * MS;
    let is_right = [
        run.went_before == 0,
        (run.unknown, run.releases) == (0, 0) && !run.is_lost,
        // Nothing of the gesture gets lost, whatever waits before it.
        (expired, refused) == (0, 0),
        if has_bound {
            run.longest_wait <= limit && run.still_waits <= limit + check_ms * MS
        } else {
            // The accepted limitation. Nothing bounds this wait, and the test says so.
            run.answered == 0 && run.still_waits >= (length_s - 2) * S
        },
    ];
    (is_right != [true; 4]).then(|| format!("{name} | {check_ms} | {is_right:?} {run}"))
}

fn assert_all(names: impl Iterator<Item = &'static str>, checks_ms: &[u64], length_s: u64) {
    println!("{HEAD}");
    let mut all = Vec::new();
    for name in names {
        for check_ms in checks_ms {
            all.extend(wrong(name, *check_ms, length_s));
        }
    }
    assert!(all.is_empty(), "{} wrong:\n{}", all.len(), all.join("\n"));
}

fn endless_for(length_s: u64) {
    assert_all(ENDLESS.into_iter(), &[2, 100, 500], length_s);
}

#[test]
fn only_the_held_gesture_goes_before_an_overdue_check_30_s() {
    endless_for(30);
}

#[test]
fn only_the_held_gesture_goes_before_an_overdue_check_60_s() {
    endless_for(60);
}

/// The longest runs, one after the other in as many tests as there are cores.
fn ten_minutes(part: usize) {
    assert_all(ENDLESS.into_iter().skip(part).step_by(4), &[100], 600);
}

#[test]
fn only_the_held_gesture_goes_before_an_overdue_check_10_min_1() {
    ten_minutes(0);
}

#[test]
fn only_the_held_gesture_goes_before_an_overdue_check_10_min_2() {
    ten_minutes(1);
}

#[test]
fn only_the_held_gesture_goes_before_an_overdue_check_10_min_3() {
    ten_minutes(2);
}

#[test]
fn only_the_held_gesture_goes_before_an_overdue_check_10_min_4() {
    ten_minutes(3);
}

// --- One gesture, step by step -------------------------------------------------------

/// The user moves something that is held, and a check of 100 ms has waited for 1,000 ms.
fn overdue(mode: CoordinateMode, reports_events: bool, is_finger: bool) -> (Rig, u64) {
    let (mut rig, _) = start(mode, reports_events, 100 * MS);
    let down = if is_finger {
        touch(7, 0, Phase::Down)
    } else {
        button(true)
    };
    rig.begin(Some(7), down);
    let end = rig.now() + 3 * S;
    while rig.now() < end {
        rig.submit(Some(7), own_move(is_finger)).expect("room");
        rig.run(8 * MS);
    }
    assert!(rig.is_open());
    let (ended, ..) = checks(&rig, mode);
    let last = ended.last().map_or(0, |(_, end)| *end);
    assert!(rig.now() > last + 2 * S, "a check is overdue");
    let now = rig.now();
    (rig, now)
}

fn own_move(is_finger: bool) -> ControlCommand {
    if is_finger {
        touch(7, 0, Phase::Move)
    } else {
        motion()
    }
}

fn own_end(is_finger: bool) -> ControlCommand {
    if is_finger {
        touch(7, 0, Phase::Up)
    } else {
        button(false)
    }
}

/// The inputs that reached the backend since `from`, in order.
fn sent(rig: &Rig, from: u64, ids: &[u64]) -> Vec<u64> {
    let stage = rig.stage();
    let order: Vec<_> = stage
        .calls
        .iter()
        .filter(|(at, _, mark)| *at >= from && *mark == Mark::Called)
        .filter_map(|(_, method, _)| match method {
            Method::Execute(identity) => Some(*identity),
            _ => None,
        })
        .collect();
    drop(stage);
    let find = |identity| {
        ids.iter()
            .copied()
            .find(|id| rig.identity(*id) == Some(identity))
    };
    order.into_iter().filter_map(find).collect()
}

const DUE: Option<Refusal> = Some(Refusal::CheckIsDue);

/// Situations 9 and 10. The check begins as soon as the end was sent, and a second gesture that
/// begins in the same moment waits for it.
#[test]
fn the_check_follows_the_end_of_the_gesture_at_once() {
    for is_finger in [false, true] {
        for next_is_finger in [false, true] {
            let (mut rig, from) = overdue(CoordinateMode::Both, true, is_finger);
            let next = if next_is_finger {
                touch(8, 0, Phase::Down)
            } else {
                button(true)
            };
            let up = rig.submit(Some(7), own_end(is_finger)).expect("room");
            let down = rig.submit(Some(8), next).expect("room");
            rig.run(20 * MS);
            let up = rig.identity(up).expect("sent");
            assert_eq!(rig.outcome(down), None, "it waits, and is not refused");
            let over = rig.times(|m| m == Method::Execute(up), Mark::Returned)[0];
            assert!(over >= from);
            let health = rig.times(|m| m == Method::Health, Mark::Called);
            let began = *health.last().expect("a check");
            assert_eq!(began, over, "in the same moment");
            rig.run(110 * MS);
            assert!(rig.identity(down).is_some(), "{:?}", rig.outcome(down));
            let (ended, ..) = checks(&rig, CoordinateMode::Both);
            assert_eq!(ended.last().map(|(began, _)| *began), Some(began));
            rig.check();
        }
    }
}

/// The only press that may go: another finger or button of the held gesture. Without it, a
/// pinch would become a drag of one finger.
#[test]
fn another_finger_of_the_held_gesture_belongs_to_it() {
    let (mut rig, from) = overdue(CoordinateMode::Both, true, true);
    let ids: Vec<u64> = [
        (None, tap()),
        (Some(7), touch(7, 1, Phase::Down)),
        (Some(7), touch(7, 1, Phase::Move)),
        (Some(7), touch(7, 0, Phase::Move)),
        (Some(7), touch(7, 1, Phase::Up)),
    ]
    .into_iter()
    .map(|(gesture_id, command)| {
        let id = rig.submit(gesture_id, command).expect("room");
        rig.run(20 * MS);
        id
    })
    .collect();
    assert_eq!(rig.refusal(ids[0]), DUE);
    assert_eq!(sent(&rig, from, &ids), ids[1..]);
    // The same finger as another gesture does not.
    let other = rig.submit(Some(8), touch(8, 1, Phase::Down)).expect("room");
    rig.run(10 * MS);
    assert!(rig.refusal(other).is_some());
    assert_eq!(rig.calls(Method::Release), 0);
    rig.check();
}

/// Nothing at the front of the queue holds the gesture back, and nobody changes the order of
/// what is sent.
#[test]
fn what_waits_in_front_does_not_hold_the_gesture_back() {
    for is_finger in [false, true] {
        for ends in [false, true] {
            let (mut rig, from) = overdue(CoordinateMode::Both, true, is_finger);
            let mut submit = |gesture_id, command| rig.submit(gesture_id, command).expect("room");
            let others = [
                submit(None, tap()),
                submit(None, text()),
                submit(None, key(true)),
                submit(None, key(false)),
                submit(None, scroll(Some(CENTER))),
            ];
            let mut own = vec![submit(Some(7), own_move(is_finger))];
            if ends {
                own.push(submit(Some(7), own_end(is_finger)));
            }
            rig.run(25 * MS);
            assert_eq!(sent(&rig, from, &own), own, "{is_finger} {ends}");
            if !ends {
                for id in others {
                    let refused = rig.refusal(id).is_some();
                    assert!(refused, "{is_finger}: {:?}", rig.outcome(id));
                }
                assert_eq!(rig.refusal(others[0]), DUE);
            }
            rig.run(300 * MS);
            // The gesture is over, so the check was made, and what still lives goes after it.
            let expected = if ends { &others[..] } else { &[] };
            assert_eq!(sent(&rig, from + 25 * MS, &others), expected, "{is_finger}");
            assert_eq!(rig.calls(Method::Release), 0);
            rig.check();
        }
    }
}

/// A scroll acts where the pointer is. If a movement of the drag goes before it, it would hit
/// something else, so it is not sent any more.
#[test]
fn a_scroll_never_follows_the_pointer_to_another_place() {
    for ends in [false, true] {
        let (mut rig, _) = overdue(CoordinateMode::Relative, true, false);
        let wheel = rig.submit(None, scroll(None)).expect("room");
        let movement = rig.submit(Some(7), motion()).expect("room");
        if ends {
            rig.submit(Some(7), button(false)).expect("room");
        }
        rig.run(400 * MS);
        assert!(rig.identity(movement).is_some(), "{ends}");
        assert!(
            rig.refusal(wheel).is_some(),
            "{ends}: {:?}",
            rig.outcome(wheel)
        );
        assert_eq!(rig.calls(Method::Release), 0, "{ends}");
        rig.check();
    }
}

/// CR-38: the same without a check. The scroll waits for a sign of a fresh picture, and the end
/// of the drag does not.
#[test]
fn a_scroll_that_waits_for_the_picture_does_not_follow_the_pointer() {
    let mut rig = Rig::active(CoordinateMode::Relative, |_| {});
    rig.begin(Some(7), button(true));
    rig.run(400 * MS); // The last sign is too old for a new effect.
    let wheel = rig.submit(None, scroll(None)).expect("room");
    let movement = rig.submit(Some(7), motion()).expect("room");
    let up = rig.submit(Some(7), button(false)).expect("room");
    rig.run(300 * MS);
    let own = [movement, up].map(|id| rig.identity(id).expect("sent").sequence);
    let wheel = rig.identity(wheel).map(|identity| identity.sequence);
    assert!(
        wheel.is_none_or(|wheel| wheel < own[0]),
        "it was aimed before the movement: {wheel:?} {own:?}"
    );
    rig.check();
    rig.check_replay();
}

/// Situations 12 to 15. Whatever closes input counts at once, and only the release follows.
#[test]
fn news_during_the_gesture_count_at_once() {
    let mut turned = capabilities(CoordinateMode::Both);
    turned.capability_revision += 1;
    for is_finger in [false, true] {
        for (fault, cause) in [
            (
                Fault::AuthenticationExpired,
                ClosingCause::AuthorizationRequired,
            ),
            (Fault::DeviceLocked, ClosingCause::DeviceLocked),
            (
                Fault::GeometryChanged(Some(landscape())),
                ClosingCause::GeometryPending,
            ),
            (Fault::Disconnect, ClosingCause::ControlUnavailable),
            (
                Fault::CapabilitiesChanged(Box::new(turned.clone())),
                ClosingCause::ControlUnavailable,
            ),
        ] {
            let context = format!("{is_finger} {fault:?}");
            let (mut rig, _) = overdue(CoordinateMode::Both, true, is_finger);
            let is_gone = matches!(fault, Fault::Disconnect);
            rig.fault(fault);
            let waiting = [
                rig.submit(None, tap()).expect("room"),
                rig.submit(Some(7), own_move(is_finger)).expect("room"),
            ];
            rig.settle();
            let before = rig.executions();
            assert!(
                rig.has(cause),
                "{context}: {:?}",
                rig.state().closing_causes()
            );
            assert!(!rig.is_open(), "{context}");
            rig.run(500 * MS);
            for id in waiting {
                assert!(
                    rig.refusal(id).is_some(),
                    "{context}: {:?}",
                    rig.outcome(id)
                );
            }
            assert_eq!(rig.executions(), before, "{context}");
            // One more follows the reported end of a movement that was lost (KI-38).
            let ended = |(_, note): &&(u64, Note)| matches!(note, Note::OperationEnded);
            let ends = rig.stage().journal.iter().filter(ended).count();
            assert!(ends <= 1, "{context}");
            let expected = usize::from(!is_gone) + ends;
            assert_eq!(rig.calls(Method::Release), expected, "{context}");
            rig.check();
        }
    }
}

/// Situation 16, the accepted limitation: only a health check knows the lock, and the user
/// never lets go. While the button moves nobody finds out, and at the end the next check does.
/// While it rests, a check is never late.
#[test]
fn a_backend_that_only_answers_questions_is_blind_during_an_endless_drag() {
    for moves in [true, false] {
        let (mut rig, _) = start(CoordinateMode::Both, false, 100 * MS);
        rig.begin(Some(7), button(true));
        rig.run(1_500 * MS);
        rig.fault(Fault::DeviceLocked);
        let locked = rig.now();
        while rig.now() < locked + 60 * S && !rig.has(ClosingCause::DeviceLocked) {
            if moves {
                rig.submit(Some(7), motion()).expect("room");
            }
            rig.run(8 * MS);
        }
        let blind = rig.now() - locked;
        println!("moves: {moves}, blind for {} ms", blind / MS);
        if moves {
            assert!(blind >= 60 * S);
            // The mock itself refuses this command, so it is the light movement that ends here.
            rig.run(210 * MS);
        } else {
            assert!(blind <= 1_200 * MS, "{blind}");
        }
        assert!(rig.has(ClosingCause::DeviceLocked));
        assert!(!rig.is_open());
        let control = rig.state().snapshot().expect("a session").control;
        assert_eq!(control.state, ControlState::Ready, "the connection is fine");
        assert_eq!(rig.calls(Method::Release), 1);
        rig.check();
    }
}

/// Another button of the held gesture, with unrelated input in front of it.
#[test]
fn another_button_of_the_held_gesture_belongs_to_it() {
    let (mut rig, from) = overdue(CoordinateMode::Relative, true, false);
    let second = |pressed| ControlCommand::PointerButton {
        button: PointerButton::Secondary,
        pressed,
    };
    let other = rig.submit(None, text()).expect("room");
    let own = [
        rig.submit(Some(7), second(true)).expect("room"),
        rig.submit(Some(7), second(false)).expect("room"),
        rig.submit(Some(7), motion()).expect("room"),
    ];
    rig.run(40 * MS);
    assert_eq!(sent(&rig, from, &own), own);
    assert_eq!(rig.refusal(other), DUE);
    rig.check();
}

fn hold_key(usage_id: u16, pressed: bool) -> ControlCommand {
    ControlCommand::Key { usage_id, pressed }
}

/// A key and a gesture are held, the gesture moves, and a check is overdue.
fn overdue_with_a_key(usage_id: u16, is_finger: bool) -> (Rig, u64) {
    let (mut rig, _) = start(CoordinateMode::Both, true, 100 * MS);
    rig.begin(None, hold_key(usage_id, true));
    let press = if is_finger {
        touch(7, 0, Phase::Down)
    } else {
        button(true)
    };
    rig.begin(Some(7), press);
    let end = rig.now() + 3 * S;
    while rig.now() < end {
        rig.submit(Some(7), own_move(is_finger)).expect("room");
        rig.run(8 * MS);
    }
    let now = rig.now();
    (rig, now)
}

/// Nothing of the held gesture waits behind the press of another one. It is refused at once all the
/// same, and the caller does not have to wait until it expires. A finger and a button are two
/// gestures, also if they have the same ID.
#[test]
fn the_press_of_another_gesture_is_refused_at_once() {
    for is_finger in [false, true] {
        for id in [7, 8] {
            let (mut rig, from) = overdue(CoordinateMode::Both, true, is_finger);
            rig.run(10 * MS);
            let press = if is_finger {
                button(true)
            } else {
                touch(id, 0, Phase::Down)
            };
            let press = rig.submit(Some(id), press).expect("room");
            rig.run(10 * MS);
            assert_eq!(rig.refusal(press), DUE, "finger: {is_finger}, ID {id}");
            assert_eq!(sent(&rig, from, &[press]), []);
            rig.check();
        }
    }
}

fn another_press(is_finger: bool) -> ControlCommand {
    if is_finger {
        touch(7, 1, Phase::Down)
    } else {
        ControlCommand::PointerButton {
            button: PointerButton::Secondary,
            pressed: true,
        }
    }
}

/// The end of a key waits in front of another press of the held gesture. An end is never
/// refused: that would leave the key pressed, and only a release of everything helps then.
#[test]
fn the_end_of_a_key_goes_before_another_press_of_the_gesture() {
    for is_finger in [false, true] {
        for has_other in [false, true] {
            let context = format!("finger: {is_finger}, unrelated input: {has_other}");
            let (mut rig, from) = overdue_with_a_key(4, is_finger);
            let other = has_other.then(|| rig.submit(None, tap()).expect("room"));
            let own = [
                rig.submit(None, hold_key(4, false)).expect("room"),
                rig.submit(Some(7), another_press(is_finger)).expect("room"),
                rig.submit(Some(7), own_move(is_finger)).expect("room"),
            ];
            rig.run(35 * MS);
            assert_eq!(sent(&rig, from, &own), own, "{context}");
            assert_eq!(rig.calls(Method::Release), 0, "{context}");
            assert!(rig.is_open(), "{context}");
            assert!(other.is_none_or(|id| rig.refusal(id) == DUE), "{context}");
            rig.check();
        }
    }
}

/// The same for the cancellation of a gesture of the other kind.
#[test]
fn a_cancellation_goes_before_another_press_of_the_other_gesture() {
    let (mut rig, _) = start(CoordinateMode::Both, true, 100 * MS);
    rig.begin(Some(7), touch(7, 0, Phase::Down));
    rig.begin(Some(8), button(true));
    let end = rig.now() + 3 * S;
    while rig.now() < end {
        rig.submit(Some(7), own_move(true)).expect("room");
        rig.run(8 * MS);
    }
    let from = rig.now();
    let cancel = ControlCommand::CancelGesture { gesture_id: 8 };
    let ids = [
        rig.submit(Some(8), cancel).expect("room"),
        rig.submit(Some(7), touch(7, 1, Phase::Down)).expect("room"),
    ];
    rig.run(30 * MS);
    assert_eq!(sent(&rig, from, &ids), ids);
    assert_eq!(rig.calls(Method::Release), 0);
    assert!(rig.is_open());
    rig.check();
}

/// A modifier changes what the end of the drag does: with it, a file is copied and not moved.
/// Refusing it alone would let the drop happen with another meaning.
#[test]
fn a_modifier_pressed_during_the_gesture_belongs_to_it() {
    for is_finger in [false, true] {
        for has_other in [false, true] {
            let context = format!("finger: {is_finger}, unrelated input: {has_other}");
            let (mut rig, from) = overdue(CoordinateMode::Both, true, is_finger);
            let other = has_other.then(|| rig.submit(None, key(true)).expect("room"));
            let own = [
                rig.submit(None, hold_key(0xE2, true)).expect("room"),
                rig.submit(Some(7), own_move(is_finger)).expect("room"),
                rig.submit(Some(7), own_end(is_finger)).expect("room"),
            ];
            rig.run(35 * MS);
            assert_eq!(sent(&rig, from, &own), own, "{context}");
            assert!(other.is_none_or(|id| rig.refusal(id) == DUE), "{context}");
            rig.run(300 * MS);
            assert_eq!(rig.calls(Method::Release), 0, "{context}");
            rig.check();
        }
    }
}

/// Without a gesture a modifier has nothing to belong to, so it waits for the check, also if a
/// key is held.
#[test]
fn a_modifier_without_a_gesture_waits_for_the_check() {
    let mut sim = Sim::active(CoordinateMode::Both);
    sim.auto.read_state = false;
    sim.backend_us = Some(MS);
    sim.run(MS);
    let held = sim.submit(None, hold_key(4, true));
    assert!(sim.was_dispatched(held));
    sim.run(2_100 * MS);
    let modifier = sim.submit(None, hold_key(0xE1, true));
    sim.run(20 * MS);
    assert_eq!(sim.outcome(modifier), None, "it waits");
    sim.control(ControlEvent::StateRead {
        request_id: sim.state_request(),
        began_us: sim.now,
        result: Ok(Box::new(sim.state_reading())),
    });
    sim.run(20 * MS);
    assert!(sim.was_dispatched(modifier), "{:?}", sim.outcome(modifier));
}

/// The release of a modifier changes what an earlier movement of the drag means, so it does not
/// go before that movement.
#[test]
fn the_end_of_a_modifier_stays_behind_an_earlier_movement() {
    for is_finger in [false, true] {
        let (mut rig, from) = overdue_with_a_key(0xE1, is_finger);
        let other = rig.submit(None, tap()).expect("room");
        let own = [
            rig.submit(Some(7), own_move(is_finger)).expect("room"),
            rig.submit(None, hold_key(0xE1, false)).expect("room"),
        ];
        rig.run(30 * MS);
        assert_eq!(sent(&rig, from, &own), own, "{is_finger}");
        assert!(rig.refusal(other).is_some());
        assert_eq!(rig.calls(Method::Release), 0);
        rig.check();
    }
}

/// The screen is static, so a modifier has to wait for the answer to a probe. The movements of
/// the held gesture live only for 50 ms and do not wait behind it.
#[test]
fn a_modifier_that_waits_for_the_picture_does_not_hold_the_gesture_back() {
    for is_finger in [false, true] {
        for is_overdue in [false, true] {
            for latency in [20 * MS, 80 * MS, 200 * MS] {
                let context = format!("{is_finger}, overdue: {is_overdue}, probe: {latency}");
                let check_us = if is_overdue { 100 * MS } else { OWN };
                let (mut rig, _) = start(CoordinateMode::Both, true, check_us);
                rig.stage().probe_latency = Some(latency);
                let press = if is_finger {
                    touch(7, 0, Phase::Down)
                } else {
                    button(true)
                };
                rig.begin(Some(7), press);
                let end = rig.now() + 3 * S;
                while rig.now() < end || rig.state().has_recent_evidence(rig.now()) {
                    rig.submit(Some(7), own_move(is_finger)).expect("room");
                    rig.run(8 * MS);
                }
                let modifier = rig.submit(None, hold_key(0xE2, true)).expect("room");
                let mut own = Vec::new();
                for _ in 0..40 {
                    own.push(rig.submit(Some(7), own_move(is_finger)).expect("room"));
                    rig.run(8 * MS);
                }
                own.push(rig.submit(Some(7), own_end(is_finger)).expect("room"));
                rig.run(300 * MS);
                for id in own {
                    assert_eq!(rig.refusal(id), None, "{context}");
                }
                assert_eq!(rig.calls(Method::Release), 0, "{context}");
                let is_sent = rig.identity(modifier).is_some();
                assert!(is_sent, "{context}: {:?}", rig.outcome(modifier));
                rig.check();
            }
        }
    }
}

/// The same for everything else that waits for the picture. It is sent after the movements that
/// passed it, or not at all if it was aimed with the pointer.
#[test]
fn nothing_that_waits_for_the_picture_holds_the_gesture_back() {
    for is_finger in [false, true] {
        for latency in [20 * MS, 80 * MS, 200 * MS] {
            for front in 0..4 {
                let context = format!("finger: {is_finger}, probe: {latency}, front: {front}");
                let (mut rig, _) = start(CoordinateMode::Both, true, OWN);
                rig.stage().probe_latency = Some(latency);
                let press = if is_finger {
                    touch(7, 0, Phase::Down)
                } else {
                    button(true)
                };
                rig.begin(Some(7), press);
                while rig.state().has_recent_evidence(rig.now()) {
                    rig.submit(Some(7), own_move(is_finger)).expect("room");
                    rig.run(8 * MS);
                }
                let inputs = match front {
                    0 => vec![key(true)],
                    1 => vec![text()],
                    2 => vec![scroll(None)],
                    _ => vec![key(true), hold_key(0xE1, true)],
                };
                let others: Vec<_> = inputs
                    .into_iter()
                    .map(|input| rig.submit(None, input).expect("room"))
                    .collect();
                let from = rig.now();
                let mut own = Vec::new();
                for _ in 0..40 {
                    own.push(rig.submit(Some(7), own_move(is_finger)).expect("room"));
                    rig.run(8 * MS);
                }
                own.push(rig.submit(Some(7), own_end(is_finger)).expect("room"));
                rig.run(300 * MS);
                for id in &own {
                    assert_eq!(rig.refusal(*id), None, "{context}");
                }
                assert_eq!(rig.calls(Method::Release), 0, "{context}");
                assert!(sent(&rig, from, &own).len() >= 30, "{context}");
                let is_aimed = front == 2 && !is_finger && latency > 20 * MS;
                for id in others {
                    let is_sent = rig.identity(id).is_some();
                    let found = rig.outcome(id);
                    // A key lives for 200 ms, so the slowest probe comes too late for it.
                    let may_expire = front == 2 || (latency == 200 * MS && front != 1);
                    assert!(is_sent || may_expire, "{context}: {found:?}");
                    assert!(!is_sent || !is_aimed, "{context}: {found:?}");
                }
                rig.check();
            }
        }
    }
}

/// While the screen is static, another button of the held gesture waits for the picture like
/// every press. The movements behind it wait too, because they would mean something else without
/// it. Neither goes past the key in front.
#[test]
fn a_press_of_the_gesture_waits_for_the_picture_and_keeps_its_movements() {
    for has_key in [false, true] {
        let (mut rig, _) = start(CoordinateMode::Both, true, OWN);
        rig.stage().probe_latency = Some(80 * MS);
        rig.begin(Some(7), button(true));
        while rig.state().has_recent_evidence(rig.now()) {
            rig.submit(Some(7), own_move(false)).expect("room");
            rig.run(8 * MS);
        }
        let from = rig.now();
        if has_key {
            rig.submit(None, key(true)).expect("room");
        }
        let press = ControlCommand::PointerButton {
            button: PointerButton::Secondary,
            pressed: true,
        };
        let press = rig.submit(Some(7), press).expect("room");
        let movement = rig.submit(Some(7), own_move(false)).expect("room");
        rig.run(40 * MS);
        assert_eq!(sent(&rig, from, &[press, movement]), [], "key: {has_key}");
        rig.check();
    }
}

/// Nothing is held. Only the movements of a held gesture may pass what waits for the picture, so
/// a free movement of the pointer keeps its place.
#[test]
fn a_free_movement_never_passes_a_press_that_waits_for_the_picture() {
    for latency in [80 * MS, 120 * MS, 160 * MS] {
        let (mut rig, _) = start(CoordinateMode::Both, true, OWN);
        rig.stage().probe_latency = Some(latency);
        while rig.state().has_recent_evidence(rig.now()) {
            rig.run(MS);
        }
        let from = rig.now();
        let press = rig.submit(Some(9), touch(9, 0, Phase::Down)).expect("room");
        let mut all = vec![press];
        for _ in 0..25 {
            all.push(rig.submit(None, motion()).expect("room"));
            rig.run(8 * MS);
        }
        let order = sent(&rig, from, &all);
        assert_eq!(
            order.first(),
            Some(&press),
            "{latency}: {:?}",
            rig.outcome(press)
        );
        rig.check();
    }
}
