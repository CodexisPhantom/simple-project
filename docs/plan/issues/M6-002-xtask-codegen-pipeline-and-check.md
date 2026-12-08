# `xtask codegen`: parse, validate, emit traits, `--check` in CI

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/xtask, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-001
- Budget: none

## Context

`cargo xtask codegen` is the single consumer of `wit/api` and the reason the Lua host, the stubs and the
docs cannot drift ([ADR-0005](../decisions/0005-scripting.md),
[scripting.md](../scripting.md#3-the-generator)). This issue is the second half of work-order step 1: the
pipeline, the validators and the two Rust outputs every later generator pass needs
(`generated/api.rs`, `generated/version.rs`), plus the generated `Capability` enum that
[security.md](../security.md#53-capabilities) requires to be generated so a capability cannot exist in
one place and be missing in the other. The Lua glue, `globals.rs`, the LuaLS stubs and the markdown are
M6-020.

## Scope

- `xtask/src/main.rs`: subcommand dispatch gains `codegen` and `codegen --check` next to `layering`.
- `xtask/src/codegen.rs`: orchestration, parse, validate, render, write or compare.
- `xtask/src/codegen/wit_model.rs`: the only module that touches the WIT parser crate (candidate
  `wit-parser`, [scripting.md](../scripting.md#31-pipeline)).
- `xtask/src/codegen/lua_names.rs`: models for `wit/lua-names.toml` and `wit/capabilities.toml`.
- `xtask/src/codegen/rust_glue.rs`: emit `crates/core/scripting/src/generated/api.rs`,
  `generated/version.rs` and `crates/core/security/src/generated/capability.rs`.
- `xtask/src/codegen/golden.rs`: write, compare, and the first-40-line unified diff `--check` prints.
- `.github/workflows/ci.yml`: `cargo xtask codegen --check` as a job step.
- The five validators of [scripting.md](../scripting.md#31-pipeline) step 2, each failing with a file
  and a line: package-only imports, doc on every function, capability tag on every function, Lua name
  for every name, no `lua`/`mlua` in a name, `handlers` completeness, generated file size budgets.

## Out of scope

- The Lua glue modules, `globals.rs`, `types.rs`, `types/lua/*.lua` and `docs/api/*.md`: M6-020.
- The `Capability` enum's Rust consumers (`CapabilitySet`, `effective`, `grant`/`revoke`): M6-019.
- Rendering wasm bindings: Later ([scripting.md](../scripting.md#11-the-later-wasmtime-host)).
- A generator for `docs/api/` indexes beyond the empty `README.md` shell.

## Acceptance criteria

- `cargo xtask codegen` writes `generated/api.rs`, `generated/version.rs` and
  `generated/capability.rs`; every file starts with the fixed header of
  [scripting.md](../scripting.md#31-pipeline) step 5.
- Determinism: `cargo test -p xtask codegen::golden::renders_twice_identically` renders the package
  twice and compares byte for byte; the run also passes with interfaces shuffled, so sorting is real.
- `cargo xtask codegen --check` exits 0 on a clean tree and non-zero after a hand edit to a generated
  file, printing the first differing file and a unified diff truncated to 40 lines; both transcripts in
  the pull request.
- Each validator has a test that removes one thing (a doc comment, a capability line, a Lua name, an
  `import` of a foreign interface, a `handlers` entry) and asserts the failure names the file and line:
  `cargo test -p xtask codegen::wit_model`.
- `generated/api.rs` declares `ServerApi` and `ClientApi` with one method per WIT function and the
  examples of [scripting.md](../scripting.md#2-public-interfaces) appear verbatim;
  `grep -c 'fn ' crates/core/scripting/src/generated/api.rs` matches the function count reported by the
  generator.
- Codegen of the whole package takes <= 2 s on the CI runner; the `codegen` step in
  `.github/workflows/ci.yml` is green on a pull request that touches no WIT file.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo xtask layering` stay green with the new `xtask` modules.

## Notes / references

- Spikes that can change this issue: none. The parser choice is a candidate, not a spike: if
  `wit-parser` drags in too much, the swap to `wit-bindgen-core` happens behind
  `codegen/wit_model.rs` and changes nothing outside it
  ([scripting.md](../scripting.md#7-spike-dependencies)).
- `crates/core/scripting` and `crates/core/security` must already exist with `src/generated/` before
  this issue can commit output; the directory is created by the first issue that needs it
  (`00-context.md` §5.1). M6-001 creates `wit/`, `sixm-scripting`'s skeleton is part of M6-005.
- The generated `capability.rs` path is fixed by [scripting.md](../scripting.md#32-outputs); the crate
  it lands in is M3's ([security.md](../security.md#1-crates-and-modules)).
- Open question: whether the capability enum lives in `sixm-security::capability`'s own module or in
  `generated/` re-exported by it. The plan says both, and the re-export form is the one that keeps
  `capability.rs` hand-written and the enum generated.
