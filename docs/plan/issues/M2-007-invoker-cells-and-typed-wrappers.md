# Invoker: cells, native context, typed call wrappers

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-004, M2-002, M2-006, M0-004
- Budget: B1 (≤ 1 ms per frame; ≤ 20 µs per native call, initial)

## Context

[game-adapter.md §9](../game-adapter.md#9-invoker) fixes the ABI: a 24-byte `NativeContext`
(`args`, `ret`, `argc`, `retc`), a 32-cell argument staging buffer, a 32-cell return buffer zeroed per
call, `retc = 4` as the reference passes it, and refusals instead of faults. Three rules pay for
themselves here: argument cell counts from build data turn a wrong argument list into
`Error::ArgCells` instead of a crash ([ADR-0020](../decisions/0020-fault-policy.md)); a call outside
the elected tick is `Error::NotOnScriptThread`; a native missing from the scan is
`Error::NotInBuild { name }` with a name, never an id.

M1-004 proved the call path and the `retc` variants in game. This issue is the production shape plus
the typed wrappers the rest of M2 calls through, and the `invoker_call` bench the budget names.

## Scope

- `crates/adapters/gta6/src/cell.rs`: `Cell`, `CELL_BYTES`, `EntityHandle`, `NativeVector3`, staging
  and decoding of the entity and vector encodings (two cells).
- `crates/adapters/gta6/src/invoker.rs`: `NativeContext`, `Invoker`, the thread guard, the call path,
  cell-count checks, the zeroed return buffer, typed wrappers for the natives the client calls.
- `crates/adapters/gta6/src/natives.rs`: resolve a name through build data to `Bindings`, build the
  `Carrier` value for `sixm-host` ([game-adapter.md §2](../game-adapter.md#2-the-boundary-that-makes-rules-2-and-3-hold-at-once)).
- `crates/adapters/gta6/benches/invoker_call.rs`: criterion group `single_call`.

## Out of scope

- The tick that grants the right to call: M2-009.
- The specific native semantics (spawn templates, player state): M2-011, M2-012, M2-018.
- Recording or replaying calls: not planned.

## Acceptance criteria

- `cargo bench -p sixm-gta6 --bench invoker_call` reports `single_call` p50 ≤ 20 µs on a synthetic
  handler (*initial*, [game-adapter.md §9](../game-adapter.md#9-invoker)), and the number is written
  into that section, which is what budgets 25 calls per frame inside the 500 µs batch.
- `cargo test -p sixm-gta6` includes `arg_cells_mismatch_returns_arg_cells` (staged cells differ from
  `args_cells`; the native handler is never entered), `call_outside_elected_tick_returns_not_on_script_thread`,
  `missing_native_returns_not_in_build_without_id` (the error carries the name), and
  `return_buffer_is_zeroed_per_call` (a second call sees no leftovers).
- `cargo test -p sixm-gta6` includes `retc_variants_0_1_and_2_cells` and
  `arg_cell_cap_is_32_and_exceeding_it_is_an_error`, the two facts M1-004 established.
- In game, four natives with 0, 1 and 2 return cells and varied `retc` return the values M1-004
  recorded; recorded as an M2 entry in [game-adapter.md §6](../game-adapter.md#6-tests).
- The carrier's own map entry points at the trampoline, so a call through the invoker never re-enters
  the carrier detour: asserted by a test that counts detour entries around one carrier call.

## Notes / references

- Budget B1 with the 20 µs per call is the *initial* figure; M1-004's measurement replaces it and
  this section of [game-adapter.md](../game-adapter.md#9-invoker) is edited, not the code.
- Open question ([game-adapter.md OQ2](../game-adapter.md#open-questions)): what `retc = 4` means and
  whether a native wants another value. Until it is answered the invoker passes 4 and reads only
  `returns_cells`.
- Open question ([game-adapter.md OQ1](../game-adapter.md#open-questions)): if an entity handle is
  not stable for the entity's life, the wrappers gain a `DOES_ENTITY_EXIST` guard; the bench then
  covers the guard too and B1 is re-checked.
- Decision refs: [ADR-0020](../decisions/0020-fault-policy.md), [ADR-0021](../decisions/0021-tick-without-fibers.md),
  D3, D15.
