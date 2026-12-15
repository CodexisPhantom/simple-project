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

## Rules the CI enforces

Read `docs/bootstrap/00-context.md` §5.3 and §5.4 before your first change: the crate doc with four
headings, `#![forbid(unsafe_code)]` in core crates, `// SAFETY:` on every `unsafe` block, and the
dependency direction `apps -> adapters -> core`. Never depend on a path under `third_party/`.

## Run the CI locally

The toolchain comes from `rust-toolchain.toml`. From the repository root:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --workspace --locked
cargo test --workspace --locked
cargo xtask layering
```

All five pass before a pull request. CI runs the same commands with `--profile ci` (no incremental
state, line tables only; see `Cargo.toml`) so a fresh runner does less work. Locally keep the default
`dev` profile: its incremental cache makes the edit-and-recheck loop faster. While iterating, run
`cargo clippy` alone: it already type-checks, so `cargo check` and `cargo build` add nothing. Do not check out the `third_party/` submodules for a build;
nothing compiles against them.
