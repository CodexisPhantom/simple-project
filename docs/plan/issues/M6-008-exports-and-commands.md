# Exports and commands

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-021
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 hot-loop allocations per tick)

## Context

Exports are the only door between two resource states: a typed, validated, synchronous call whose callee
must not yield ([scripting.md](../scripting.md#102-exports),
[scripting.md](../scripting.md#4-flows)). Commands are the console and chat
surface, with declared argument types and a `command.<name>` grant for the restricted ones
([scripting.md](../scripting.md#103-commands)). This issue is work-order steps 10 and 11 merged: they are
two views of one registry-and-grant mechanism, both size S, and the export call is the primitive the
command handlers are invoked through.

## Scope

- `crates/core/scripting/src/export.rs`: two registries, typed signature check against the target's
  manifest declaration, synchronous cross-state call, depth limit of 8, `export-yielded` on a `Wait` in a
  handler, `not-found` listing the target's declared names, `invalid-argument` on a return-type mismatch.
  Argument/return conversion uses the bounded walker (2,048 visited values, then
  `invalid-argument`), and budget accounting follows the executing state while the caller's tick
  deadline still bounds the chain ([scripting.md](../scripting.md#102-exports)).
- `crates/core/scripting/src/command.rs`: command registry, typed arguments, enum literals, the
  `command.<name>` grant check, `ExecuteCommand`, `AddCommandSuggestion`. The *player* ACE check for
  a restricted command with a player source is M6-029's; this issue's check is the resource grant,
  and the console source path must stay callable when M6-029 lands on top.
- `crates/core/scripting/src/host.rs`: `run_command`. An error of a handler is caught, and noted for
  the resource that has it. `call_export` of the backend trait comes with M6-024, and the profiler row
  with M6-013.
- `crates/core/scripting/benches/export.rs`: `export/call` and `command/parse`.

## Out of scope

- The `exports(...)` global's Lua-side metatable, which the generator emits: M6-020.
- Net events, which have their own registry and their own rate limits: M6-007.
- Chat and console transport (the server console parser is M6-004's console wiring; chat is a net event).
- Capability grant parsing from `server.cfg`: M6-019 and M6-010.

## Acceptance criteria

- `cargo test -p sixm-scripting --test exports` asserts arity and type mismatch is a script error at the
  caller's own line, the depth limit errors at 9 with the depth in the message, `Wait` inside a handler
  is `export-yielded`, a stopped target errors carrying its state, and an unknown name lists what the
  target declares.
- Two-state test: resource A calls B, B's handler runs while A's thread waits for it, the return value is
  validated against `returns`, and B's error reaches A with B's `resource:file:line` while A keeps its
  own trace.
- Conversion bound: A passes a table with more than 2,048 values (or a deeply nested table) to an
  export; the call is `invalid-argument` at A's line and the walker stops at the cap rather than
  traversing the table (asserted by wall-time, not just the error). A→B→A reentrant calls are charged
  to the executing state's budget inside the caller's tick deadline.
- `cargo test -p sixm-scripting --test commands` asserts typed arguments (an `enum(dial,hangup)` literal
  accepted, a wrong one rejected), a restricted command without its grant refused, and
  `ExecuteCommand` reaching the registered handler.
- A bot-driven test (`cargo test -p sixm-server --test command_chat`) sends a chat command from a
  client over `sixm-net` and observes the handler. A line of the chat is a net event, so this one waits for
  M6-007.
- `cargo bench -p sixm-scripting --bench export` asserts `export/call` <= 5 µs and `command/parse`
  <= 5 µs in their bodies ([scripting.md](../scripting.md#6-tests-and-benchmarks) steps 10 and 11).
- Steady state: calls 8 deep leave nothing behind. A call needs a coroutine and its payload, so it does
  allocate.

## Notes / references

- Spikes that can change this issue: none. M1-010 only rescales the 5 µs figures.
- Budget mapping: both figures sit inside B5's 16.6 ms tick; a resource calling exports every tick is
  bounded by its own 0.5 ms slice, not by this number.
- `command/parse` has no bench file of its own in the plan's `benches/` list
  ([scripting.md](../scripting.md#1-crates-and-modules)); it is placed in `benches/export.rs` because the
  two registries share the file's setup. If M0-004 wants one bench file per concern, add
  `benches/command.rs` — open question.
- Settled: a resource counts the exports it answers now, and `Wait` refuses while that is not 0. A bare
  `coroutine.yield()` is seen when the coroutine of the call did not end.
