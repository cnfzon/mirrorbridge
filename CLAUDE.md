# MirrorBridge agent guide

Rules for coding agents working in this repository. `AGENTS.md` points here.

## Read first

- `docs/specification.md` is the authoritative contract. Do not edit it.
- `docs/spec-amendments.md` says which contract is in force. Only `Accepted` ADRs override the specification.
- `docs/adr/` holds accepted decisions and open proposals. A proposal is not permission to implement it.
- `docs/progress.md` says which phase is active. Do not start a later phase.

## Commands

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

## Hard rules

- `[FROZEN]` items change only through an accepted ADR. Use the format in `docs/adr/README.md`.
- Keep Windows APIs out of the core crates. `control` and `stream` never depend on each other.
- The reducer performs no I/O, reads no system clock and uses no unseeded randomness.
- Never resend a command whose delivery is unknown. Never dispatch a command with stale geometry.
- A control failure never stops a healthy stream.
- Bound every queue, retry loop and timeout.
- Never log or commit keyboard text, clipboard contents, UDIDs, pairing records, credentials or screen recordings.
- Do not copy or link GPL code into MIT crates. Check `docs/feasibility-report.md#licensing` before you add a dependency.

## Evidence

- Report only tests that you ran. Use `PASS`, `FAIL`, `BLOCKED`, `UNVERIFIED` or `NOT_APPLICABLE`.
- Mock, CI and cloud results are never physical device evidence.
- Mark guesses `[ASSUMPTION]` and hardware requirements `[VERIFY_ON_DEVICE]`.

## Git

- Work on a branch, use Conventional Commits, and open one pull request per coherent change.
- Never commit to `main`, force-push it, merge a pull request or publish a release without the maintainer's approval.
- Update `docs/progress.md` and `docs/known-issues.md` when their facts change.

## Language

Write code, comments, commits and public documents in English. The specification stays in its original Traditional Chinese.
