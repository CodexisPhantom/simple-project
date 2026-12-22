# Codegen: Lua glue, `globals.rs`, LuaLS stubs and API docs

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/xtask, type/feature, status/provisional
- Size: M
- Depends on: M6-002, M6-005
- Budget: B1 (<= 1 ms per frame), B5 (<= 16.6 ms CPU per tick)

## Context

The generator's second half: one Rust glue module per interface, the global installation pass, the value
conversions, the `---@meta` stubs and the markdown, proved by a hello-world resource that runs on both
sides ([scripting.md](../scripting.md#32-outputs),
[scripting.md](../scripting.md#24-wit-types-to-lua-values)). This is scripting work-order step 5 and
security work-order step 15: the capability check inside every generated function and the audit hook are
the same code path, so they land together. The glue is deliberately thin — a capability check, an argument
conversion, the call — so a reviewer who reads one generated function knows all sixty
([scripting.md](../scripting.md#32-outputs)).

## Scope

- `xtask/src/codegen/rust_glue.rs`: `crates/core/scripting/src/generated/<domain>.rs` per interface and
  `generated/types.rs` (the §2.4 conversion table, row by row).
- `xtask/src/codegen/rust_glue.rs`: `generated/globals.rs`, installing every interface's globals into a
  state with the resource's `CapabilitySet`, at most 200 lines by construction.
- `xtask/src/codegen/luau_stub.rs`: `types/luau/sixm-server.d.luau` and `sixm-client.d.luau` for
  `luau-lsp` ([ADR-0038](../decisions/0038-luau.md)), with `integer` versus `number` from the WIT type and
  enum literals as unions. The stub of one resource comes with `sixm types` (M6-015).
- `xtask/src/codegen/docs_md.rs`: `docs/api/<domain>.md` and `docs/api/README.md`.
- The per-function capability prefix — `capabilities.check(CAP)` before touching an argument — and the
  audit record for a denied call, in every generated function.
- `crates/core/scripting/src/host.rs`: `LuaHost` installing the globals, plus the first-pass glue for
  `types`, `log`, `resources` and `timers`, exercised by the hello-world resource.
- `crates/core/scripting/benches/vm.rs`: `lua/globals_install`.

## Out of scope

- The pipeline, the validators, `api.rs`, `version.rs` and the capability enum: M6-002.
- The `events`, `state-bags`, `entities` and `convars` host implementations: M6-007, M6-009, M6-011,
  M6-010. Their glue modules are generated here; their behaviour is theirs.
- Wasm bindings: Later ([scripting.md](../scripting.md#11-the-later-wasmtime-host)).
- Editor installation of the stubs: M6-015.

## Acceptance criteria

- One test per row of the §2.4 table, `cargo test -p sixm-scripting --test type_conversion`, including the
  range-check refusal that never wraps, `f32` narrowing, invalid UTF-8 refused as a host error, a table
  hole refused, `nil` becoming `none`, and a record field name mapped by `lua-names.toml` rather than
  inferred.
- The hello-world resource runs on both sides through the host: `cargo test -p sixm-scripting --test
  hello_world` starts it on the server host and on the client host, prints through `log`, returns a value
  through `types`, and reads `GetCurrentResourceName`.
- Capability coverage: an integration test (`cargo test -p sixm-scripting --test capability_glue`) drives one
  denied call per capability and asserts the error names the capability and writes an audit record; a
  review check that no generated function lacks the check, asserted by a test over the generated text.
- Generated file size budgets: no glue module exceeds 400 lines, `globals.rs` 200; codegen fails if one
  would, quoted in the pull request.
- `cargo bench -p sixm-scripting --bench vm` asserts globals installation costs <= 200 µs per state in its
  body ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 5), and that installing globals into
  8 client states stays well inside the 0.4 ms client slice.
- `luau-lsp analyze` accepts a script against `types/luau/*.d.luau` and names a wrong argument, and a
  developer in VS Code completes `TriggerServerEvent` on the first keystroke; the stub is also asserted
  to compile in CI once M6-015 installs it.

## Notes / references

- Spikes that can change this issue: M1-010 (the host-call round trip decides whether the generated
  getters batch; above 1 µs the per-frame share or the shape of the conversion changes).
- Budget mapping: globals installation happens once per state at start, so its cost lands in the start
  path, not the frame; the host-call cost it enables lands in B1 and B5, measured by `lua/host_call`
  (M6-005).
- No bench file is named for `lua/globals_install` in the plan's list; it is placed in `benches/vm.rs`
  next to `lua/state_create` because both measure state construction — open question if M0-004 wants one
  file per concern.
- The audit hook's shape is `sixm-security::audit`'s (M3, [security.md](../security.md#1-crates-and-modules));
  this issue adds the call site in generated code. Its rate limiting is M3's.
