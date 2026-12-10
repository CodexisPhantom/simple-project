# Supply-chain checks: `cargo deny`, `cargo audit`, committed `Cargo.lock`

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/ci, type/chore, type/security
- Size: M
- Depends on: M0-006
- Budget: none

## Context

[M0-006](M0-006-windows-clippy-job.md) adds a Windows clippy job and puts `cargo deny` and
dependency policy explicitly out of scope; nothing else in the plan picks them up. SixM is
GPL-3.0-or-later ([ADR-0004](../decisions/0004-license.md)), so a license-incompatible crate is a
license defect, and every dependency's build scripts and proc macros run on maintainer and CI
machines before the result ships into players' game processes. [ADR-0029](../decisions/0029-supply-chain.md)
decides the policy; this issue implements it in CI.

## Scope

- `deny.toml`: the `cargo-deny` policy.
  - Licenses: explicit allow-list compatible with GPL-3.0-or-later — `MIT`, `Apache-2.0`
    (including the `Apache-2.0 WITH LLVM-exception` expression some crates use),
    `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0` and its older spelling
    `Unicode-DFS-2016`, `MPL-2.0` with the MPL file-level copyleft exception recorded, and
    `GPL-3.0-only` / `GPL-3.0-or-later` for a crate that is itself GPL. Every other expression
    is denied, not warned. An exception needs a row here with a reason and a link to the
    decision that allowed it.
  - Advisories: the RUSTSEC database; a vulnerability denies the build.
  - Bans: wildcard version requirements are denied; multiple versions of one crate are denied
    unless listed with a reason (build time and binary size, convention 7 in
    [architecture.md](../architecture.md#conventions-inside-every-crate)).
  - Sources: crates.io only. A git dependency is denied unless named here with a full commit
    revision and a reason; a branch or tag name never passes.
- `.github/workflows/ci.yml`: a `deny` job running `cargo deny check licenses advisories bans
  sources` on every pull request, and an `audit` job running `cargo audit` on a weekly schedule
  (and on the `deny` job's pull requests). Both use `--locked` where they take a lockfile.
- `Cargo.lock`: confirm it is tracked (`git ls-files Cargo.lock` prints it) and that no job or
  `.gitignore` rule can silently drop it; CI build and test steps pass `--locked`.
- `CONTRIBUTING.md`: the dependency review rule — a new dependency names what it replaces, its
  license, its maintenance state, and why std or an existing workspace dependency does not cover
  it; a `deny.toml` change is reviewed like code.

## Out of scope

- Licenses of native libraries reached through bindings (Lua via `mlua`, CEF): they stay in
  `THIRD_PARTY_NOTICES.md` rows ([ADR-0004](../decisions/0004-license.md)); `cargo deny` cannot
  see them.
- Publishing an SBOM: M8 release work, if it is wanted at all.
- MSRV policy, vendoring, and offline builds.
- The benches and clippy jobs (M0-004, M0-006).

## Acceptance criteria

- `cargo deny check` passes on the current workspace, and `deny.toml` is the only place the
  license allow-list lives; no crate-level allow attributes without a matching row.
- The `deny` job fails closed on demand: on a throwaway branch, adding a dependency whose license
  is outside the allow-list (or a git dependency without a pinned revision) turns the job red;
  the red run is linked in the pull request and the change reverted.
- `cargo audit` is green on the day it lands and runs weekly in CI (`audit.yml` or a scheduled
  job in `ci.yml`); a scheduled run that finds a vulnerability advisory opens (or fails) rather
  than passing silently.
- `git ls-files Cargo.lock` prints `Cargo.lock`; a pull request that edits only `Cargo.lock`
  shows the version changes in the diff, and `cargo build --locked --workspace` succeeds.
- `CONTRIBUTING.md` carries the dependency review rule and names `deny.toml` as the place an
  exception is recorded.

## Notes / references

- Trust boundary: dependency code executes at build time (build scripts, proc macros) on dev and
  CI machines, and the linked code runs inside players' game processes. The check failing closed
  is the control; a warning that nobody reads is not.
- `cargo deny`'s advisories check and `cargo audit` overlap on purpose: the deny job gates the
  pull request, the scheduled audit catches an advisory published after merge.
- Native-library licenses (CEF's BSD-style terms, Lua's MIT terms) are recorded in
  `THIRD_PARTY_NOTICES.md`; if a future native dep conflicts with GPL-3.0-or-later it fails that
  review, not this one.
- Decision refs: [ADR-0029](../decisions/0029-supply-chain.md),
  [ADR-0004](../decisions/0004-license.md), convention 7.
