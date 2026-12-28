#!/usr/bin/env bash
# Checks that a product build cannot create test evidence and contains no mock.
#
# `cargo test --no-default-features` proves nothing here, because the development
# dependencies of a crate turn `test-fixtures` on again for its own tests. So this
# script builds a separate program that depends on the crates as a product does.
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

# 1. The feature is off in the graph of the product.
crates=(contracts control coord orchestrator)
for crate in "${crates[@]}"; do
  tree=$(cargo tree --locked --package "mirrorbridge-$crate" --edges normal,build \
    --target all --prefix none --format '{p} [{f}]')
  if grep -E 'test-fixtures|proptest' <<<"$tree" >&2; then
    fail "mirrorbridge-$crate reaches a test feature or a test dependency"
  fi
done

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
mirrorbridge-orchestrator = { path = "$root/crates/orchestrator" }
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
    sender.send(Event::Start { session_id: 1, control: None }).expect("room");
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
    let start = Event::Start { session_id: 1, control: None };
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
if grep -r -a -l -E 'MockBackend|VirtualClock|ScheduledFault' "$work/target/release" >&2; then
  fail "the product build contains the mock"
else
  echo "ok: the product build contains no mock"
fi

# 4. Forbidden lines. "both" fails with and without the feature.
checked=0
forbid() {
  local name=$1 code=$2 kind=$3 body=$4 output
  printf '#![allow(unused)]\nfn main() {\n%s\n}\n' "$body" >"$work/src/bin/$name.rs"
  if output=$(run check --bin "$name" 2>&1); then
    fail "$name compiles in a product"
  elif ! grep -q "error\[$code\]" <<<"$output"; then
    fail "$name fails for another reason than $code: $output"
  fi
  if [[ $kind == feature ]] && ! output=$(run check --features fixtures --bin "$name" 2>&1); then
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
forbid state_field E0616 both "$o::State::new().core;"
forbid geometry_literal E0451 both \
  "let g: $o::GeometrySnapshot = todo!(); $o::GeometrySnapshot { validity: $o::TransformValidity::Valid, ..g };"

if [[ $status -eq 0 ]]; then
  echo "ok: $checked forbidden programs do not compile"
fi
exit "$status"
