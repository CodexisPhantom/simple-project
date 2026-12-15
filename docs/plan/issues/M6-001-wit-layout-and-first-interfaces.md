# `wit/` layout and first interfaces

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: none
- Budget: none

## Context

The API is defined once in WIT and everything else is generated from it ([ADR-0005](../decisions/0005-scripting.md)),
so the first thing M6 needs is the package itself: one `sixm:api` package, one interface per
domain, two worlds, one file per interface ([scripting.md](../scripting.md#21-wit-layout),
[scripting.md](../scripting.md#22-worlds-and-which-side-is-the-guest)). This is the first half of
work-order step 1 of [scripting.md](../scripting.md#5-work-order); the generator that consumes it is
M6-002. The split exists because step 1 is a single M in the plan and because the package can be
reviewed, and its interface set frozen, before a line of generator exists.

The names come from FiveM ([ADR-0017](../decisions/0017-fivem-spirit.md)); the type model is
deliberately flat (no recursive types, no `any`) so the later WebAssembly host can implement the same
contract ([scripting.md](../scripting.md#24-wit-types-to-lua-values)).

## Scope

- `wit/api/world.wit`: the only file with a `package` declaration; `world server` and `world client`.
- `wit/api/types.wit`: `player-id`, `entity-id`, `resource-id`, `vector3`, `entity-kind`, `side`,
  `resource-state`, `host-error`, `payload`, `scalar`.
- `wit/api/resources.wit`, `events.wit`, `exports.wit`, `commands.wit`, `players.wit`,
  `entities.wit`, `server-entities.wit` (server world only: `create` returning `entity-id` and
  `delete`, `game.spawn`; distinct from the client-local `entities.spawn`, per
  [networking.md §7.7](../networking.md#77-replication-rule-for-script-spawned-entities) and
  [ADR-0031](../decisions/0031-server-authoritative-entity-creation.md)),
  `timers.wit`, `state-bags.wit`, `kvp.wit` (server world only, three functions,
  `kvp.read`/`kvp.write`), `convars.wit`, `log.wit`, `ui.wit`. `players.wit` also declares
  `is-player-ace-allowed` (`players.read`, §10.8). `entity-kind` is `ped`/`vehicle` only in v1
  (no `object` arm, no `CreateObject`): objects are Later L12 (ADR-0014).
- `wit/api/` `handlers` interface: the six lifecycle/event/command/export entry points plus
  `on-callback`, which dispatches registered event, command, UI, thread, or timeout handlers.
- `wit/lua-names.toml`: WIT name to Lua name, hand-curated, every function present.
- `wit/capabilities.toml`: WIT function to required capability, every function present.
- `wit/schema-version`: the package version the generated code will be built from.
- `ui.wit` carries the four client functions of [scripting.md](../scripting.md#23-interfaces-at-a-glance)
  with `ui.page` as their capability; only the interface is in scope, not its implementation (M7).

## Out of scope

- The generator: parse, validate, render, `--check` (M6-002), and the Lua glue, `globals.rs`, stubs
  and API markdown (M6-020).
- Any Rust or Lua implementation of these functions; any host state.
- The UI bridge behaviour and CEF (M7-001 onward); `ui.wit` is a declaration here only.
- `wit/deps/`: stays absent in v1 ([scripting.md](../scripting.md#21-wit-layout)).

## Acceptance criteria

- `wit/api/world.wit` is the only file under `wit/api/` containing a `package` line: a test
  `cargo test -p sixm-scripting --test wit_layout` asserts it over the directory listing.
- The same test asserts every interface of [scripting.md](../scripting.md#21-wit-layout) exists as a
  file, every world imports only interfaces of the package, and `handlers` declares all documented
  entry points including the registered-callback dispatcher.
- Every function has a `///` doc comment, a line in `wit/capabilities.toml` and a line in
  `wit/lua-names.toml`; the test fails with the file and the function name when one is missing. This
  is the check M6-002 turns into a codegen failure, so the two must agree.
- No interface, type or function name contains `lua` or `mlua`; no WIT `resource` handle is used where
  a plain integer will do. Asserted by the same test.
- `cargo xtask codegen --check` (delivered by M6-002) reports zero findings for the package; until it
  lands, the pull request quotes the four checks above run through the test binary.
- `entities.wit` declares the 15 client functions of [scripting.md](../scripting.md#23-interfaces-at-a-glance)
  (its `get-spawn-status` result's `ready` case carries a game-local `u32` handle, not an `entity-id`), and
  `server-entities.wit` (server world only) declares `create`/`delete` returning the server
  `entity-id`; no generated file would exceed the 400-line budget of
  [scripting.md](../scripting.md#3-data) once M6-020 renders it; checked by M6-002's size validator.

## Notes / references

- Spikes that can change this issue: M1-010 (mlua in the DLL with the D5 sandbox). If `timers.wait`
  cannot be a coroutine yield, or the sandbox cannot keep `debug.traceback`, the `timers` and
  `handlers` shapes change. M1-003 and M1-005 do not affect the package.
- The candidate `wit-parser` must accept one package spread over a directory with a single
  `package` declaration and the `use types.{…}` form ([scripting.md](../scripting.md#open-questions)
  question 6). Callbacks cross the WIT boundary as registered handler ids and dispatch through
  `handlers.on-callback`; WIT function-valued parameters are not part of the interface.
- `log.wit` is the one interface beyond the brief's list, and the reason is recorded in
  [scripting.md](../scripting.md#21-wit-layout): D18 needs a levelled, structured logging entry point
  that `print` cannot be.
- The capability names in `capabilities.toml` are the source of the generated `Capability` enum
  ([scripting.md](../scripting.md#32-outputs)); M6-019 owns that enum, this issue owns the spelling.
