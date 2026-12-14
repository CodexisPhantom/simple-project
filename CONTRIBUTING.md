# Contributing

## Branches

`dev` is the main branch; `main` only ever holds a release. Work on a feature branch cut from
`dev`, named `<area>/<topic>` after the layer or the crate you touch:

```sh
git switch -c core/snapshot-deltas
```

Small, reviewable changes. A branch that edits more than one layer needs a reason.

## Commits

One commit per coherent group of a few related files, never one commit for everything:

- A short imperative subject, at most 72 characters: "add snapshot delta encoding", not "added".
- At most one body line, only when it carries what the subject cannot.
- A conventional prefix: `feat:`, `fix:`, `docs:`, `chore:`, `refactor:`, `test:`, `ci:`.
- No trailers and no attribution lines.

## Issues

Open an issue before a large change, using the `feature`, `bug`, or `spike` template in
`.github/ISSUE_TEMPLATE/`. It asks for:

- **Context**: what the change is for, and which area or crate it lands in.
- **Acceptance criteria**: how a reviewer tells it is done, in checkable terms.
- **Risk and decision refs**: the risks `R1-R14` in `docs/plan/risks.md` and
  locked decisions `D1-D18` in `docs/bootstrap/00-context.md` it touches.

Size the work so that one person plus an AI agent finishes it in 1–3 days. No issue carries a
milestone tag until its milestone exists.

Record a decision as a new ADR: copy `docs/plan/decisions/TEMPLATE.md` to
`docs/plan/decisions/NNNN-<slug>.md`, taking the next free number.

## Dependencies

A new dependency is reviewed like code, and the pull request introducing it names:

- what it replaces,
- its license,
- its maintenance state, and
- why the standard library or an existing workspace dependency does not cover it.

Declare it once in `[workspace.dependencies]` in the root `Cargo.toml` and use it as
`dep = { workspace = true }`, with no wildcard version requirement and no heavy default
features (convention 7 in `docs/plan/architecture.md`). Commit the resulting `Cargo.lock`
change in the same pull request: CI builds and tests with `--locked`, so the lockfile in
the pull request is exactly what CI checks.

`deny.toml` is the supply-chain policy (ADR-0029) and the only place the license
allow-list lives. A change to it is reviewed like code. An exception to the allow-list
needs a row there: a per-crate entry under `[licenses] exceptions` with the reason and a
link to the decision that allowed it in the comment above the entry. Allowing a second
version of one crate needs a `skip` row under `[bans]` with a reason. Only crates.io
sources are allowed; a git dependency must be pinned to a full commit revision in its
manifest (`rev = "<full sha>"`) and named in `[sources] allow-git` with the same
revision — a branch or tag name never passes.

Native libraries reached through bindings (Lua, CEF) are not covered by `cargo deny`;
their licenses stay as rows in `THIRD_PARTY_NOTICES.md` (ADR-0004).

## Rules the CI enforces

Read `docs/bootstrap/00-context.md` §5.3 and §5.4 before your first change: the crate doc with four
headings, `#![forbid(unsafe_code)]` in core crates, `// SAFETY:` on every `unsafe` block, and the
dependency direction `apps -> adapters -> core`. Never depend on a path under `third_party/`.

## Run the CI locally

The toolchain comes from `rust-toolchain.toml`. From the repository root:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test --workspace
cargo xtask layering
cargo deny --locked check -A license-not-encountered -D vulnerability -D unlicensed -D rejected licenses advisories bans sources
cargo audit --file Cargo.lock
```

All pass before a pull request. `cargo deny` and `cargo audit` are separate tools, not
part of `rust-toolchain.toml`; CI installs pinned versions of them. Do not check out the
`third_party/` submodules for a build; nothing compiles against them.
