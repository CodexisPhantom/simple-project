# `resource.toml` schema, package digest and path rules

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/resources, type/feature, status/provisional
- Size: M
- Depends on: M6-001
- Budget: none

## Context

`resource.toml` mirrors `fxmanifest.lua` with declarative TOML, so a downloaded package cannot execute
code at load time ([ADR-0017](../decisions/0017-fivem-spirit.md),
[scripting.md](../scripting.md#8-the-manifest)). The same model is what the event schemas, exports,
commands, capabilities and limits are declared in, so everything downstream of M6 reads it. This issue
covers work-order step 3 of [scripting.md](../scripting.md#5-work-order) and security work-order step 13
of [security.md](../security.md#5-work-order) (manifest plus `package/digest`), merged because the
digest's entry list is built from the manifest's file list and the two cannot be reviewed apart.

## Scope

- `crates/core/resources/src/lib.rs`, `error.rs`, `config.rs` (store roots, size caps, trust policy
  path): the crate skeleton, with `#![forbid(unsafe_code)]`.
- `crates/core/resources/src/manifest.rs` and `manifest/`: `dependency.rs`, `event.rs`, `export.rs`,
  `command.rs`, `limits.rs`, `schema.rs`; `deny_unknown_fields`; validation with field-named errors.
- `crates/core/resources/src/package.rs`: `ResourcePackage`, root, file list, per-file hashes, digest.
- `crates/core/resources/src/package/loader.rs`: load from a directory, resolve the file list.
- `crates/core/resources/src/package/digest.rs`: per-file `sha256` + size, canonical path rules
  (reject `..`, absolute paths, links), the canonical entry list sorted by path with the manifest's raw
  bytes included.
- The schema type language of [scripting.md](../scripting.md#8-the-manifest) (`u32`, `string:n..m`,
  `enum(a,b,c)`, `list<T>`, `optional<T>`) parsed into the model, including the whole-payload caps
  (32 fields, 1 KiB, 64-byte field names, 64 elements per list) and the manifest caps of
  [scripting.md](../scripting.md#3-data).
- `crates/core/resources/tests/`: fixtures — minimal, full (the `phone` example) and ten invalid
  manifests.

## Out of scope

- Signing and the trust store: M6-026.
- `server.cfg` parsing and the convar set: M6-010.
- The dependency graph and the lifecycle state machine: M6-004.
- `lint`, `pack`, `scaffold`: M6-015.
- Downloading a package over `sixm-net` (advertisement, fetch, verify, client cache): M6-027
  ([ADR-0032](../decisions/0032-resource-transfer-and-client-cache.md)). This issue's per-file
  sha256 + size entry list is the digest that transfer verifies against.

## Acceptance criteria

- `cargo test -p sixm-resources manifest::` passes with one test per validation rule, and every test
  asserts the error names the offending key (for example `unknown key ui_pages`).
- `cargo test -p sixm-resources --test manifest_fixtures` parses the minimal and full fixtures and
  rejects all ten invalid ones, each with the expected key and reason.
- Unknown keys are errors in every table, including inside `[[events]]`: asserted by a fixture that
  adds one key to each table.
- `cargo test -p sixm-resources digest::` proves `..`, an absolute path, a symlink and a duplicate entry
  are rejected, and that the digest of a directory and of its own pack are equal (pack itself lands in
  M6-015; the test builds the entry list directly meanwhile).
- Manifest parse of the full example stays <= 1 ms, asserted inside the test body
  ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 3).
- Fuzz target 4 (`fuzz_targets/manifest_parse.rs`) is wired per
  [security.md](../security.md#6-tests) and a 5-minute PR run is clean: arbitrary TOML never panics and
  never escapes the store root.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none.
- Budget/bench: decided by [M0-004](M0-004-criterion-bench-harness-ci-baseline.md) — the bench file is
  `crates/core/resources/benches/manifest_parse.rs`, bench id `manifest/parse`, registered in the crate's
  `Cargo.toml` as `[[bench]] name = "manifest_parse", harness = false`. The 1 ms figure stays asserted in
  the unit test as written; the criterion bench measures the same parse for the CI baseline.
- Open question: `signature.rs` and `trust.rs` are listed under `sixm-resources` in
  [security.md](../security.md#1-crates-and-modules) while
  [scripting.md](../scripting.md#1-crates-and-modules) names `signature.rs`, `bundle.rs`, `lint.rs` and
  `scaffold.rs` for the same crate; the two lists agree on `signature.rs` only. Both are used here as
  the tree for M6-026 and M6-015.
- The `ui_page` key implies `ui.page` ([scripting.md](../scripting.md#8-the-manifest)); the capability is
  computed here, the UI backend is M7.
