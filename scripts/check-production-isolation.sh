#!/usr/bin/env bash
# Checks that a product build cannot create test evidence and contains no mock.
#
# `cargo test --no-default-features` proves nothing here, because the development
# dependencies of a crate turn `test-fixtures` on again for its own tests. So this
# script builds a separate program that depends on the crates as a product does.
#
# It checks the names that are known today. A new way to create evidence under another
# name needs a line of its own here.
#
# Every forbidden line must fail with the expected error. The lines that only the
# feature unlocks must also compile with the feature. This shows that they fail
# because of the feature and not because of a mistake in the line.
set -euo pipefail

cd "$(dirname "$0")/.."
root=$(pwd -W 2>/dev/null || pwd) # Git Bash on Windows needs a Windows path.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
status=0
fail() {
  echo "error: $*" >&2
  status=1
}

# 1. The feature is off in the graph of everything that the workspace builds for a product,
# also of an application that is added later. Each package is asked alone too, because Cargo
# unites the features of packages that are built together.
graph() {
  cargo tree --locked --edges normal,build --target all --prefix none --format '{p} [{f}]' "$@"
}
for_tests='test-fixtures|proptest'
metadata=$(cargo metadata --no-deps --locked --format-version 1)
packages=$(jq -r '.packages[].name' <<<"$metadata" | tr -d '\r')
for package in --workspace $packages; do
  if [[ $package == --workspace ]]; then tree=$(graph --workspace); else tree=$(graph --package "$package"); fi
  if grep -E "$for_tests" <<<"$tree" >&2; then
    fail "$package reaches a test feature or a test dependency"
  fi
done
# The same search has to find the feature where it is on.
tree=$(graph --package mirrorbridge-orchestrator --features test-fixtures)
if ! grep -qE "$for_tests" <<<"$tree"; then
  fail "the search for the test feature finds nothing, also where the feature is"
fi
# No other feature may unlock something, and none is on by default.
features=$(jq -r '.packages[] | .name as $name | .features | to_entries[]
  | select(.key != "test-fixtures" and (.key != "default" or .value != []))
  | "\($name): \(.key)"' <<<"$metadata")
if [[ -n $features ]]; then
  fail "a feature that this script does not know: $features"
fi
# The feature only adds things. Code that exists only without it, or only in one build
# profile, would run in a product and in no test.
# `debug_assert!` stays allowed: it may only check something.
while IFS= read -r manifest; do
  source="$(dirname "${manifest//\\//}")/src"
  if [[ ! -d $source ]]; then
    fail "$source does not exist, so its code is not checked"
  elif grep -rnE '(cfg.*|^ *)not\(|cfg!|debug_assertions|overflow_checks' "$source" >&2; then
    fail "code that no test can reach, because it depends on a missing feature or the profile"
  fi
done < <(jq -r '.packages[].manifest_path' <<<"$metadata" | tr -d '\r')

# 2. An external program can use the product interface.
mkdir -p "$work/src/bin"
cat >"$work/Cargo.toml" <<TOML
[package]
name = "isolation-check"
version = "0.0.0"
edition = "2021"
publish = false

[workspace]

[features]
fixtures = [
  "mirrorbridge-control/test-fixtures",
  "mirrorbridge-orchestrator/test-fixtures",
]

[dependencies]
mirrorbridge-contracts = { path = "$root/crates/contracts" }
mirrorbridge-control = { path = "$root/crates/control" }
mirrorbridge-coord = { path = "$root/crates/coord" }
mirrorbridge-orchestrator = { path = "$root/crates/orchestrator" }
async-trait = "0.1.92"
TOML
cp Cargo.lock "$work/Cargo.lock"
cat >"$work/src/bin/product.rs" <<'RUST'
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use mirrorbridge_contracts::{Clock, ErrorKind};
use mirrorbridge_control::ControlBackend;
use mirrorbridge_orchestrator::{
    inbox, next_deadline, reduce, Actor, ControlTarget, Effect, Event, Ports, State, Timer,
    UserEvent,
};

struct Zero;

impl Clock for Zero {
    fn now_us(&self) -> u64 {
        0
    }
}

impl Timer for Zero {
    fn set(&mut self, _: Option<u64>, _: &Waker) {}
}

impl Ports for Zero {
    fn backend(&mut self, _: &ControlTarget) -> Result<Box<dyn ControlBackend>, ErrorKind> {
        Err(ErrorKind::UnsupportedOperation)
    }

    fn device_ref(&mut self, _: &ControlTarget) -> String {
        String::new()
    }

    fn perform(&mut self, _: Effect) {}
}

/// The actor starts a mirror-only session and ends when the last sender is gone.
fn run_actor() {
    let (sender, inbox) = inbox();
    let mut actor = pin!(Actor::new(State::new(), inbox, Zero, Zero, Zero).run());
    let mut cx = Context::from_waker(Waker::noop());
    sender.send(Event::Start { session_id: 1, control: None, retry_seed: 7 }).expect("room");
    assert!(actor.as_mut().poll(&mut cx).is_pending());
    sender.send(Event::User { session_id: 1, event: UserEvent::Stop }).expect("room");
    sender
        .send(Event::Stream {
            session_id: 1,
            stream_epoch: 1,
            event: mirrorbridge_orchestrator::StreamEvent::Stopped,
        })
        .expect("room");
    drop(sender);
    let Poll::Ready(end) = actor.as_mut().poll(&mut cx) else {
        panic!("the actor goes on");
    };
    assert!(end.snapshot().is_some());
}

fn main() {
    run_actor();
    let start = Event::Start { session_id: 1, control: None, retry_seed: 7 };
    let started = reduce(&State::new(), start, 1);
    assert!(matches!(started.effects[..], [Effect::StartReceiver { .. }]));
    assert!(started.next.closing_causes().is_some_and(|causes| !causes.is_empty()));
    assert!(next_deadline(&started.next).is_some_and(|at_us| at_us > 1));
}
RUST

run() {
  cargo "$1" --quiet --manifest-path "$work/Cargo.toml" --target-dir "$work/target" "${@:2}"
}
if run run --release --bin product; then
  echo "ok: an external program works without the feature"
else
  fail "the product interface does not compile or work"
fi

# 3. The compiled product libraries contain no mock and no virtual clock.
contains_mock() {
  grep -r -a -l -E 'MockBackend|VirtualClock|ScheduledFault' "$work/target/release"
}
if contains_mock >&2; then
  fail "the product build contains the mock"
else
  echo "ok: the product build contains no mock"
fi

# 4. Control works in a product, and the feature only adds things. No test of the workspace
# can show this, because every test program is built with the feature. A backend of the
# program's own goes from the first picture to `Ready`, to a lost connection and to the next
# one, and what happens has to be the same with and without the feature. It sends no command:
# nothing in a product can confirm the target yet (P3), so input never opens.
cat >"$work/src/bin/control.rs" <<'RUST'
use std::cell::Cell;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Waker};

use async_trait::async_trait;
use mirrorbridge_contracts::{
    BackendKind, Capabilities, Clock, CommandAck, CommandEnvelope, ConnectContext, ControlError,
    ControlState, CoordinateMode, DeviceMetrics, ErrorKind, HealthReport,
};
use mirrorbridge_control::ControlBackend;
use mirrorbridge_coord::PixelSize;
use mirrorbridge_orchestrator::{
    inbox, Actor, ControlTarget, Crop, Effect, Event, EvidenceSupport, Frame, Ports,
    SenderAppearance, State, StreamEvent, Subsystem, Timer, Turn, UserEvent,
};

/// Virtual time in microseconds.
static NOW: AtomicU64 = AtomicU64::new(1_000);

fn now_us() -> u64 {
    NOW.load(Ordering::Relaxed)
}

struct Virtual;

impl Clock for Virtual {
    fn now_us(&self) -> u64 {
        now_us()
    }
}

impl Timer for Virtual {
    fn set(&mut self, _: Option<u64>, _: &Waker) {}
}

fn abilities() -> Capabilities {
    let mut abilities = Capabilities::none(1);
    abilities.coordinate_mode = CoordinateMode::Relative;
    abilities
}

/// The third health check finds that the link is gone.
struct Backend(u32);

#[async_trait]
impl ControlBackend for Backend {
    fn kind(&self) -> BackendKind {
        BackendKind::Wda
    }

    fn capabilities(&self) -> Capabilities {
        abilities()
    }

    async fn connect(&mut self, _: ConnectContext) -> Result<Capabilities, ControlError> {
        println!("{} connect", now_us());
        Ok(abilities())
    }

    async fn health_check(&mut self) -> Result<HealthReport, ControlError> {
        println!("{} health", now_us());
        self.0 += 1;
        if self.0 == 3 {
            return Err(ControlError::not_sent(ErrorKind::TransportLost));
        }
        Ok(HealthReport {
            connected: true,
            authenticated: true,
            device_locked: Some(false),
            rtt_ms: None,
            observed_us: now_us(),
        })
    }

    async fn device_metrics(&mut self) -> Result<Option<DeviceMetrics>, ControlError> {
        Ok(None)
    }

    async fn execute(&mut self, _: CommandEnvelope) -> Result<CommandAck, ControlError> {
        Err(ControlError::not_sent(ErrorKind::UnsupportedOperation))
    }

    async fn release_all(&mut self) -> Result<(), ControlError> {
        println!("{} release", now_us());
        Ok(())
    }

    async fn disconnect(&mut self) -> Result<(), ControlError> {
        println!("{} disconnect", now_us());
        Ok(())
    }
}

/// What the state shows after a turn.
type Shown = (Option<ControlState>, bool);

struct Application(Rc<Cell<Shown>>);

impl Ports for Application {
    fn backend(&mut self, _: &ControlTarget) -> Result<Box<dyn ControlBackend>, ErrorKind> {
        Ok(Box::new(Backend(0)))
    }

    fn device_ref(&mut self, _: &ControlTarget) -> String {
        String::new()
    }

    fn perform(&mut self, effect: Effect) {
        println!("{} {effect:?}", now_us());
    }

    fn transitioned(&mut self, state: &State, _: &Turn) {
        let control = state.snapshot().map(|view| view.control.state);
        let shown = (control, state.needed_attempt(Subsystem::Control).is_some());
        if self.0.replace(shown) != shown {
            println!("{} {shown:?}", now_us());
        }
    }
}

fn main() {
    let shown = Rc::new(Cell::new((None, false)));
    let (sender, inbox) = inbox();
    let ports = Application(Rc::clone(&shown));
    let mut actor = pin!(Actor::new(State::new(), inbox, Virtual, Virtual, ports).run());
    let mut cx = Context::from_waker(Waker::noop());
    // The clock moves only here, and every deadline is found in time.
    let mut run = |ms: u32| {
        for _ in 0..ms {
            for _ in 0..4 {
                let _ = actor.as_mut().poll(&mut cx);
            }
            NOW.fetch_add(1_000, Ordering::Relaxed);
        }
    };
    let stream = |event| Event::Stream { session_id: 1, stream_epoch: 1, event };
    let backend = BackendKind::Wda;
    let target = ControlTarget { backend, device: None, allow_experimental: false };
    sender.send(Event::Start { session_id: 1, control: Some(target), retry_seed: 7 }).expect("room");
    run(1);
    let connected = StreamEvent::SenderConnected {
        support: EvidenceSupport::default(),
        same_device: None,
        appearance: SenderAppearance::default(),
    };
    let size = PixelSize { width_px: 996, height_px: 2160 };
    let picture = StreamEvent::FramePresented(Frame {
        frame_id: 1,
        received_us: now_us(),
        geometry_revision: 1,
        size,
        crop: Crop { left_px: 0, top_px: 0, size },
        random_access: true,
    });
    sender.send(stream(connected)).expect("room");
    sender.send(stream(picture)).expect("room");
    run(100);
    assert_eq!(shown.get(), (Some(ControlState::Ready), false));
    run(2_000);
    assert_eq!(shown.get(), (Some(ControlState::Recovering), true), "the link is gone");
    run(700);
    assert_eq!(shown.get(), (Some(ControlState::Ready), false), "it reconnects by itself");
    sender.send(Event::User { session_id: 1, event: UserEvent::Stop }).expect("room");
    run(2_100);
}
RUST
if ! without=$(run run --release --bin control) || [[ -z $without ]]; then
  fail "control does not work in a product"
fi
if ! with=$(run run --release --features fixtures --bin control); then
  fail "control does not work with the feature"
elif [[ $without == "$with" ]]; then
  echo "ok: control does the same in a product as with the feature"
else
  fail "the feature changes what control does"
fi
# The build with the feature is there now, so the search of step 3 has to find the mock.
if ! contains_mock >/dev/null; then
  fail "the search for the mock finds nothing, also where the mock is"
fi

# 5. Forbidden lines. "both" fails with and without the feature.
checked=0
forbid() {
  local name=$1 code=$2 kind=$3 body=$4 output
  printf '#![allow(unused)]\nfn main() {\n%s\n}\n' "$body" >"$work/src/bin/$name.rs"
  if output=$(run check --release --bin "$name" 2>&1); then
    fail "$name compiles in a product"
  elif ! grep -q "error\[$code\]" <<<"$output"; then
    fail "$name fails for another reason than $code: $output"
  fi
  if [[ $kind == feature ]] && ! output=$(run check --release --features fixtures --bin "$name" 2>&1); then
    fail "$name does not compile with the feature either: $output"
  fi
  checked=$((checked + 1))
}

o=mirrorbridge_orchestrator
forbid confirmation_for_test E0599 feature "$o::TargetConfirmation::for_test(1, 1, 1);"
forbid proof_for_test E0599 feature "$o::SameDeviceProof::for_test();"
versions="$o::Versions { receiver: 1, backend: 1, ios_major: 18, model_class: 1 }"
forbid records_for_test E0599 feature "$o::OrientationRecords::for_test($versions, [None; 4]);"
forbid counter_near_its_end E0433 feature \
  "$o::State::new().with_remaining($o::TestCounter::CleanupId, 0);"
forbid derivation_inputs E0599 feature "$o::State::new().session_inputs();"
forbid evidence_view E0599 feature "$o::State::new().evidence_view();"
forbid no_merging E0599 feature "$o::State::new().without_merging();"
forbid command_dispatched E0599 feature "let f = $o::ControlEvent::CommandDispatched;"
forbid attempt_due E0599 feature \
  "let due = $o::Event::AttemptDue { session_id: 1, subsystem: $o::Subsystem::Control, attempt_id: 1 };"
forbid question_for_test E0599 feature "$o::RecoveryQuestion::for_test(1, 1, (1, 1), None, None);"
forbid mock_backend E0433 feature \
  "let clock = mirrorbridge_control::mock::VirtualClock::new();
   mirrorbridge_control::mock::MockBackend::new(Default::default(), &clock);"
forbid fault_injection E0433 feature "let fault = mirrorbridge_control::mock::Fault::Disconnect;"

forbid confirmation_literal E0451 both \
  "$o::TargetConfirmation { session_id: 1, stream_epoch: 1, control_epoch: 1 };"
forbid confirmation_default E0277 both \
  "let value: $o::TargetConfirmation = Default::default();"
forbid proof_literal E0423 both "$o::SameDeviceProof(());"
forbid proof_default E0277 both "let value: $o::SameDeviceProof = Default::default();"
forbid records_literal E0451 both \
  "$o::OrientationRecords { versions: $versions, passed: [None; 4] };"
forbid question_literal E0451 both \
  "let q: $o::RecoveryQuestion = todo!(); $o::RecoveryQuestion { request_id: 1, ..q };"
forbid question_default E0277 both "let value: $o::RecoveryQuestion = Default::default();"
forbid answer_literal E0451 both \
  "let a: $o::RecoveryConfirmation = todo!(); $o::RecoveryConfirmation { question: todo!(), ..a };"
forbid answer_default E0277 both "let value: $o::RecoveryConfirmation = Default::default();"
# The report of the end is a part of the command.
forbid doubt_command E0451 both "let d: $o::Doubt = todo!(); $o::Doubt { command: todo!(), ..d };"
forbid doubt_limit E0451 both "let d: $o::Doubt = todo!(); $o::Doubt { limit_us: Some(0), ..d };"
forbid obligation E0603 both "use $o::recovery::Obligation;"
forbid proof_of_recovery E0603 both "use $o::recovery::Clearing;"
forbid retry_budget E0603 both "use $o::retry::Retry;"
forbid state_field E0616 both "$o::State::new().core;"
forbid geometry_literal E0451 both \
  "let g: $o::GeometrySnapshot = todo!(); $o::GeometrySnapshot { validity: $o::TransformValidity::Valid, ..g };"

if [[ $status -eq 0 ]]; then
  echo "ok: $checked forbidden programs do not compile"
fi
exit "$status"
