# Error reporting with `resource:file:line`; in-game dev console

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/feature, status/provisional
- Size: S
- Depends on: M6-005
- Budget: none

## Context

Every chunk is loaded with the chunk name `@<resource>/<path>`, so Lua's own messages already read
`phone/server/main.lua:42`; the host wraps chunks and handlers in `xpcall` with a traceback handler and
rewrites the trace to resource-relative lines, so no absolute build path ever reaches a log
([scripting.md](../scripting.md#74-errors-with-resourcefileline-and-a-trace)). D18 item 4 asks for the same
shape on both sides and in an in-game console, which is why this is one issue and not two
([ADR-0018](../decisions/0018-scripting-experience.md)). This is work-order step 16.

## Scope

- `crates/core/scripting/src/diagnostics.rs`: `ScriptError` construction (the eight fields of §7.4),
  chunk naming, trace rewriting to resource-relative lines, the console one-liner and the dev-overlay
  block shape.
- The `kind` mapping: `Runtime`, `Budget`, `MemoryLimit`, `Sandbox`, `CapabilityDenied`, `Schema`, each
  reaching the same renderer.
- The syntax-error shape: the same `file:line` before anything runs.
- The server console's error renderer (the console itself is M3-011), plus the client dev overlay's data
  source: the ordered list of the last N errors per resource, which M7's compositor draws.
- `crates/core/scripting/tests/`: a resource with a deliberate error at a known line, on both sides.

## Out of scope

- The overlay's pixels and layout: M7-005's compositor, developer builds only. This issue supplies the data
  and the text rendering the console already has.
- A log sink or rotation: M0-001, M0-009.
- The DAP debugger, which reads the same state: Later
  ([scripting.md](../scripting.md#76-debugger-over-the-debug-adapter-protocol)).
- Panic and crash records for a Rust fault: M0-010.

## Acceptance criteria

- `cargo test -p sixm-scripting --test diagnostics` asserts an error at a known line of a known chunk
  yields exactly `server/main.lua:42` plus the three trace lines of the §7.4 example, and that no absolute
  path appears in the rendered string.
- `cargo test -p sixm-scripting --test diagnostics_kinds` produces one error of each `kind` and asserts
  each renders with its own prefix and keeps the trace.
- A syntax error in a chunk is reported with the same `file:line` shape at the parse stage, before
  `on-start` runs; asserted in the same test.
- In-game check, recorded in the M6 exit report: an error raised at a known line appears in the in-game
  dev overlay with the same `resource:file:line` and trace the server console shows.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none. M1-010 decides whether a virtual-memory error report is
  distinguishable from a normal one, which only affects how the `MemoryLimit` kind is phrased.
- Budget: none — an error path is off the hot path; the profiler counts errors (M6-013) but does not time
  the renderer.
- Overlap to record: D18 item 4 says "in-game dev console" and the scripting plan says "dev overlay list"
  plus "console rendering". The overlay is M7's compositor; until M7 lands the surface is the metrics log
  line and the server console, as [observability.md](../observability.md#open-questions) question 4 already
  states for the egui overlay. This issue must not grow a second renderer.
- Open question: whether the dev overlay list is a bounded ring per resource (depth?) — the plan says "the
  last N errors" without N. Assumed 16 per resource, flagged for the owner.
