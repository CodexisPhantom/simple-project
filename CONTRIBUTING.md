# Contributing

## Project documents

- [Code of conduct](CODE_OF_CONDUCT.md): expected behaviour, and how to report a violation.
- [Security policy](SECURITY.md): how to report a vulnerability privately, never in a public issue.
- [Governance](GOVERNANCE.md): who maintains the project, how decisions are made, who holds keys.
- [Dependency review rule](#dependencies): what a new dependency must justify.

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

## Dependencies

A new dependency needs a reason in the pull request: name what it replaces, its license, its
maintenance state, and why the standard library or an existing workspace dependency does not cover
it (rule 7 in [docs/plan/architecture.md](docs/plan/architecture.md#conventions-inside-every-crate),
[ADR-0029](docs/plan/decisions/0029-supply-chain.md)). Declare it in `[workspace.dependencies]`.
`cargo deny` gates every pull request against `deny.toml`, and `cargo audit` runs weekly; a
lockfile change is reviewed like a code change. An exception (a duplicate version, a pinned git
source, a license outside the allow-list) is recorded in `deny.toml` with a reason and a link to
the decision that allowed it, and a `deny.toml` change is reviewed like code.

## Review checklist

- A change to the UI or to the present hook is measured in the game before a release: B2, at most
  0.05 ms per present (`sixm_client_present_cost_us`, p99 ≤ 50), and B4, at most 250 MB for all
  processes of the browser (`sixm_client_ui_ram_private_mb` and `…_working_set_mb`).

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
