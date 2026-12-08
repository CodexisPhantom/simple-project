# Typed UI WIT declarations and generated stubs

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/ui, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-002, M6-011, M7-001
- Budget: B1 (<= 1 ms per frame)

## Context

Work order row 13 of [ui.md](../ui.md#5-work-order), after M6 codegen exists. D10 and D18(1) make the
script-to-page bridge typed: `SendNUIMessage`, `RegisterNUICallback`, `SetNuiFocus` are declared once in `wit/`
and appear in Lua through the generated glue, with a schema for the payload, so a resource author gets
autocomplete and a checked message shape. The interface stub exists in
[scripting.md](../scripting.md#21-wit-layout) (`ui.wit`, interface `ui`, functions `send`,
`register-callback`, `set-focus`, capability `ui.page`); this issue completed it, wires it through the
generator and lands the stubs. The generator is
[scripting.md](../scripting.md#3-the-generator), and its outputs are listed once there.

## Scope

- `wit/api/ui.wit`: complete the interface: `send`, `register-callback`, `set-focus`, and the page
  visibility operation [ui.md](../ui.md#2-ui-pages-origins-and-file-serving) calls `SetNuiPageVisible`,
  with doc comments on every function and, in each one, the same arguments as the Lua function it backs.
- `wit/lua-names.toml`: the Lua names of those functions — `SendNUIMessage`, `RegisterNUICallback`,
  `SetNuiFocus`, `SetNuiPageVisible` — hand-edited, reviewed once.
- `wit/capabilities.toml`: `ui.page` on every function that needs it.
- `crates/core/scripting/src/generated/ui.rs`, `globals.rs`, `types.rs`, `api.rs`: regenerated and
  committed ([architecture.md](../architecture.md#conventions-inside-every-crate) convention 8: generated
  code committed, `--check` in CI).
- `types/lua/sixm-api.lua`: the `---@meta` class for `SixM.Ui` and the per-resource stub entry.
- `docs/api/ui.md`: generated API documentation.
- The page-side type declaration: `types/ui/<resource>.d.ts`, one declaration per declared `ui_callbacks`
  message and callback, generated from the same WIT
  ([ui.md §6](../ui.md#6-the-bridge-scripts-and-pages)); it is listed among the generator's outputs in
  [scripting.md §3.2](../scripting.md#32-outputs).

## Out of scope

- The Rust bridge module, envelope, limits and routing: M7-015.
- Net events and their schemas: M6.
- wasmtime or any non-Lua guest.
- Any widening of the message size caps: the 64 KiB limit is M7-015's.

## Acceptance criteria

- `cargo xtask codegen --check` passes and the generated files are committed; the CI job that runs it is
  green on the pull request.
- The generated `sixm-api.lua` contains one class for the UI interface with every function and the payload
  type, asserted by a codegen golden test (the `codegen/golden.rs` comparison), so a name change is a diff
  a reviewer sees.
- The Lua names are the FiveM names wherever the shape is the same (D17) — `SendNUIMessage(value)`,
  `RegisterNUICallback(name, fn)`, `SetNuiFocus(has_focus, has_cursor)` — plus the SixM-only
  `SetNuiPageVisible(visible)`; no function takes a page argument, because a resource declares one
  `ui_page`. `wit/lua-names.toml` carries them and a test asserts them on the Lua side.
- A resource calling a UI function without the `ui.page` capability raises `ui:capability_denied` and the
  call never reaches the page: integration test through the generated glue.
- A hello resource that calls `SendNUIMessage` with a value of the declared shape compiles against the stub
  and runs on the client host; a value with a field outside the schema is refused before the bridge
  (asserted by the M6 schema path, referenced from this issue's test).
- The `.d.ts` output lands at `types/ui/<resource>.d.ts` as
  [scripting.md §3.2](../scripting.md#32-outputs) lists it, rendered next to
  `xtask/src/codegen/lua_stub.rs`, and the page-side type for `value` is asserted in the same golden
  comparison.
- B1: the generated glue adds no per-call cost outside the M6 `lua/host_call` budget; the M6 benchmark is
  re-run and quoted.

## Notes / references

- Spikes that can change this issue: M1-008 (the message shape: a per-message size cap may move from
  scripting's `files` model into `ui.wit`, per [scripting.md](../scripting.md#7-spike-dependencies)), M1-007
  (whether the page visibility call is needed at all or follows from the composite).
- Resolved in session C: the four Lua names are `SendNUIMessage`, `RegisterNUICallback`, `SetNuiFocus`
  and the SixM-only `SetNuiPageVisible`, spelled once in the differences table of
  [scripting.md §2.3](../scripting.md#23-interfaces-at-a-glance) and in
  [ui.md §6](../ui.md#6-the-bridge-scripts-and-pages).
- Resolved in session C: `SetNuiPageVisible` is added to `wit/api/ui.wit` and to the scripting.md draft as
  a SixM-only call, because a hidden page is destroyed after `idle_page_secs`.
- Resolved in session C: a resource declares one `ui_page`, so no UI function takes a page argument and
  `ui.wit`'s `send` takes exactly the `value` that `SendNUIMessage` takes.
