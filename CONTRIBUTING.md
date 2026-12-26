# Contributing to MirrorBridge

The project is in Phase 0. Before you write a large change, open an issue so that it can be checked against the [roadmap](docs/roadmap.md) and the [open decisions](docs/adr/).

## Workflow

1. Create a branch from `main`, for example `feat/coordinate-mapping`.
2. Make one coherent change, with tests. A bug fix needs a regression test.
3. Run the four commands in [docs/testing.md](docs/testing.md#commands).
4. Use [Conventional Commits](https://www.conventionalcommits.org), for example `fix(coord): reject stale rotation`.
5. Open a pull request and fill in the template. The maintainer merges.

## Changing the contract

[docs/specification.md](docs/specification.md) is the contract. To change an item marked `[FROZEN]`, propose an ADR as described in [docs/adr/README.md](docs/adr/README.md).

## Dependencies

- Record the license of every new dependency in the pull request.
- MIT, Apache-2.0, BSD and similar licenses are acceptable.
- LGPL and GPL components need an ADR. GPL code must not be linked into or copied to MIT crates.

## Device results

State the Windows build, GPU, Bluetooth adapter, iPhone model and iOS version. Record them in [docs/compatibility.md](docs/compatibility.md). Remove UDIDs, serial numbers, Bluetooth addresses, account names and screen contents first.

By contributing you agree that your contribution is licensed under the MIT License.
