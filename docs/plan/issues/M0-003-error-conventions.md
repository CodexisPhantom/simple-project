# Error conventions: `error.rs` template and `thiserror`/`anyhow` lint guidance

- Milestone: M0 — Foundation
- Labels: owner/dev-a, area/sixm-common, area/xtask, type/docs
- Size: S
- Depends on: M0-007
- Budget: none

## Context

D16 fixes the split: `thiserror` in libraries, `anyhow` only in binaries. The per-crate layout already
requires one `error.rs` holding one `Error` enum and a `Result<T>` alias
([00-context.md §5.3](../../bootstrap/00-context.md#53-conventions-inside-every-crate)), but nothing in
the repository shows what that file looks like, and no lint stops a core crate from taking an
`anyhow::Error` into its public API. Every later milestone writes more `error.rs` files than any other
file type, so the shape is set once here ([architecture.md](../architecture.md#conventions-inside-every-crate)).

`xtask` already reads `cargo metadata` and classifies every crate by folder
(`xtask/src/layering.rs`), which is exactly the information the rule needs: a crate under
`crates/core/` or `crates/adapters/` may not depend on `anyhow`; apps and `xtask` may.

## Scope

- `crates/core/telemetry/src/error.rs`: the first instance of the template, `Error` + `Result<T>`, used
  by the other M0 telemetry issues.
- `crates/core/common/src/error.rs`: the second instance, for the config and logging paths.
- `docs/plan/architecture.md`: a new subsection under *Conventions inside every crate* stating the
  `error.rs` template (one enum per crate, variants carry context, `#[from]` only for errors this crate
  re-wraps, no `Box<dyn Error>`, `unwrap`/`expect` only in tests) and the `anyhow` rule with its reason.
- `xtask/src/layering.rs`: extend the pure check with the `anyhow` rule and a unit test beside the
  existing ones; the report prints the rule it applied.
- `Cargo.toml`: add `thiserror` to `[workspace.dependencies]`; `anyhow` stays for apps and `xtask`.

## Out of scope

- Rewriting `xtask`'s own `anyhow` usage: it is a tool binary and stays.
- Error enums for crates that do not exist yet, error codes for users, crash reporting.
- A `#[non_exhaustive]` policy debate: one variant set per crate, extended freely until a crate ships.
- The `xtask lints` command of M3 (no wall clock below the apps), which is a separate check.

## Acceptance criteria

- `cargo test -p xtask` includes `core_may_not_depend_on_anyhow`, built like the existing
  `core_may_not_depend_on_an_adapter` test: a graph with `sixm-common` depending on `anyhow` yields
  one violation naming both.
- `cargo test -p xtask` keeps `valid_graph_passes` green, so apps and `xtask` may still use `anyhow`.
- `cargo xtask layering` passes on the workspace and its output lists the violation count of the new
  rule (zero today).
- `cargo clippy --workspace --all-targets -- -D warnings` is clean with the two new `error.rs` files,
  including `undocumented_unsafe_blocks` and `unused_must_use` from the workspace lints.
- The template section exists in [architecture.md](../architecture.md#conventions-inside-every-crate)
  and both `error.rs` files follow it word for word in shape (review check).

## Notes / references

- Open question: no clippy lint forbids `anyhow` in a library, which is why the rule is mechanical in
  `xtask` rather than prose. If the owner prefers prose only, drop the `xtask` item and keep the
  section in `architecture.md`.
- `result_large_err` is enabled by clippy `all`; an `Error` enum with a large variant will fail the
  build rather than warn, so the template recommends boxing only the variant that needs it.
- Existing state: `xtask/src/layering.rs` already has six unit tests over an in-memory graph and no
  knowledge of dependency crates; the new rule is one more comparison against `dep.name`.
- Decision refs: D16 (base stack), [architecture.md](../architecture.md#conventions-inside-every-crate)
  convention 2 (small public surface).
