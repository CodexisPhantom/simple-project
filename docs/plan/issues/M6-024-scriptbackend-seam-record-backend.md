# `ScriptBackend` seam and the `RecordBackend` test

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: S
- Depends on: M6-004
- Budget: none

## Context

The later wasmtime host is a second implementation of one contract, and the four obligations that keep that
door open have to hold before M6 closes
([scripting.md](../scripting.md#11-the-later-wasmtime-host)): every host-to-guest entry point in
`handlers`, no Lua type in `wit/`, `wait` as a WIT operation implemented today by a coroutine yield, and
flat scalar payloads. The cheap proof is a second backend that runs the same lifecycle, event and export
paths in Rust. This is scripting work-order step 20.

## Scope

- `crates/core/scripting/src/lib.rs` / `host.rs`: the `ScriptBackend` trait as written in
  [scripting.md](../scripting.md#2-public-interfaces) (`start`, `stop`, `tick`, `dispatch_event`,
  `call_export`, `run_command`, `snapshot`), and `LuaHost` implementing it.
- The `handlers` trait side: the six entry points as the only host-to-guest calls, so a backend that does
  not implement one cannot start (M6-002's validator already enforces the WIT side).
- A `RecordBackend` in `crates/core/scripting/tests/` (or a `#[cfg(test)]` module) implementing `handlers`
  in Rust, recording every call.
- The shared test suite the plan asks for: the same lifecycle, event and export integration tests run
  against both backends, parameterised by the backend.

## Out of scope

- Any wasmtime code, `StoreLimits`, epoch interruption or fuel: Later
  ([scripting.md](../scripting.md#11-the-later-wasmtime-host), [ADR-0014](../decisions/0014-later-scope.md)).
- Wasm bindings from codegen: M6-002 emits Rust and LuaLS only.
- Changing the lifecycle, event, export, command or state-bag layers: their contract is what this issue
  proves, not what it edits.
- A third backend for `sixm-bot`: the bot reuses `LuaHost` with a fake game (M7-011).

## Acceptance criteria

- `cargo test -p sixm-scripting --test backends` runs the shared lifecycle suite (start, stop, restart,
  failed start with rollback), the shared event suite (local dispatch, a failing handler, net dispatch
  through a stub) and the shared export suite against `LuaHost` and `RecordBackend`, and asserts both
  record the same ordered call sequence for the same script.
- A test asserts `ScriptBackend` has exactly the seven methods of the plan and that every `handlers` entry
  point has a corresponding test call, so a new entry point cannot be added to one side only.
- The trait is object-safe: `let _: &dyn ScriptBackend = &host;` compiles, quoted in the pull request,
  because a second backend is the point.
- `RecordBackend` needs no Lua: the test binary runs its half with `LuaHost`'s tests skipped and still
  passes, proving the layers above the backend are backend-agnostic.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none. The wasmtime open question
  ([scripting.md](../scripting.md#open-questions) question 7) about expressing `wait` as an async component
  call is later work; if it fails, `handlers` gains a yield-status entry point, which this trait has room
  for.
- Budget: none — the seam is a trait plus a test backend; the hot paths it wraps are measured in M6-005,
  M6-006 and M6-008.
- Open question, deliberately flagged: `LuaHost` is built as a concrete type by M6-005 and M6-020 and called
  concretely by M6-004's lifecycle, because step 12 does not depend on step 20. Extracting the trait at the
  end is a refactor across those three issues; the alternative is to land the trait early and treat this
  issue as the `RecordBackend` half only. The order says step 20 depends on 12, so the refactor is assumed.
