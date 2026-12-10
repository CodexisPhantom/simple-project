# ADR-0029: Supply-chain checks in CI (cargo-deny and cargo-audit)

## Status
Accepted

## Context
SixM is under the PolyForm Noncommercial License 1.0.0 ([ADR-0004](0004-license.md)), and every dependency's build scripts and
proc macros run with maintainer and CI privileges, then ship code into players' game processes.
A license-incompatible crate breaks the license; a crate with a known advisory (RUSTSEC) breaks
players. CI currently checks none of this ([M0-006](../issues/M0-006-windows-clippy-job.md) puts
`cargo deny` explicitly out of scope).

## Decision
- `cargo deny` runs in CI on every pull request: licenses (allow-list compatible with
  the license of SixM, see M0-011 for the list), advisories (RUSTSEC database), bans (no wildcard
  versions, no duplicate versions of a crate without a recorded reason) and sources (crates.io
  only, plus git sources named in `deny.toml` at a pinned revision).
- `cargo audit` runs in CI on a weekly schedule, so an advisory published after a merge is caught
  even when no code changed. It fails on a vulnerability advisory; unmaintained and yanked
  warnings are reported and triaged, not silently ignored.
- `Cargo.lock` is committed and CI builds with `--locked`; a lockfile change is reviewed like a
  code change.
- A new dependency needs a reason in the pull request: what it replaces, its license, and why
  the standard library or an existing dependency does not cover it (convention 7).

## Consequences
- [M0-011](../issues/M0-011-supply-chain-cargo-deny-and-cargo-audit.md) implements this decision
  (`deny.toml`, the CI jobs, the dependency review rule in `CONTRIBUTING.md`).
- An incompatible license or a known vulnerability fails the build closed rather than shipping.
- Native libraries reached through bindings (Lua via `mlua`, CEF) are not covered by `cargo deny`;
  their licenses stay in `THIRD_PARTY_NOTICES.md` ([ADR-0004](0004-license.md)).

## Alternatives rejected
- `cargo audit` only: hand-maintained license and source policy drifts, and nothing checks it
  per pull request.
- License review by eye: does not scale past a handful of crates, and misses transitive deps.
- Vendoring every dependency: hides updates and advisories instead of surfacing them.
