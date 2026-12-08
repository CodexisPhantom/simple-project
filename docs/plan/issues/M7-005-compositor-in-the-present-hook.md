# Compositor in the present hook

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-007, M2-005, M7-003, M7-012, M7-013
- Budget: B2 (<= 0.05 ms per present)

## Context

Work order row 10 of [ui.md](../ui.md#5-work-order).
[ADR-0019](../decisions/0019-present-hook.md) puts the composite at the innermost real `Present`, after
frame generation, once per displayed frame: with FG on that is two to four draws per game frame, the
accepted price of never interpolating the UI. Budget B2 is therefore per present, not per frame
([performance.md](../performance.md#budgets)).

The draw itself is one textured quad per visible page plus two barriers
([ui.md](../ui.md#4-composite-in-the-present-hook)). The detour that reaches this code and the
per-swap-chain state are M7-013; the texture cache the quads read from is M7-014.

## Scope

- `crates/adapters/host/src/present/pipeline.rs`: root signature, the quad and cursor pipeline states with
  both blend modes (premultiplied `ONE, INV_SRC_ALPHA` and straight `SRC_ALPHA, INV_SRC_ALPHA`), sampler,
  64-descriptor heap.
- `crates/adapters/host/src/present/composite.rs`: read the latest `CompositeFrame` from the lock-free
  slot; return immediately when there is none; one command list with the back-buffer transition
  `PRESENT -> RENDER_TARGET`, one quad per visible page in z-order with a per-quad scissor, the cursor
  quad last when `ui.cursor = "drawn"`, transition back; execute on the queue recorded at swap-chain
  creation.
- Empty dirty-rect list passed to `Present1` when we drew, so nothing the UI drew is clipped.
- Failure policy: a failed composite logs, increments a counter and the original `Present` runs anyway.

## Out of scope

- Installing the `Present`/`Present1` detours and the swap-chain registry: M7-013.
- Opening and caching shared textures, fences, LRU eviction: M7-014.
- The egui developer overlay: M7-016.
- Deciding alpha mode: spike 8; the frame carries the mode.

## Acceptance criteria

- The hidden-UI path is one atomic load: with no visible page the composite records no command list and
  the original `Present` runs; a test over 1 000 presents asserts zero lists recorded and zero device
  calls.
- `cargo bench -p sixm-ui --bench composite_frame` (benchmark `composite_frame/build_4_pages`, file
  `crates/core/ui/benches/composite_frame.rs`) asserts at most 10 µs to build a frame from four visible
  pages, the figure that feeds the 0.05 ms present budget.
- In game, B2: `sixm_client_present_cost_us` p99 at or below 50 µs over a 60 s run with one page visible,
  against the no-UI baseline on the same layer and build; the histogram and the build id go into the M7
  exit report.
- In game, frame generation on and off: the page appears on every displayed frame, in the right place,
  with the right alpha, matching a reference screenshot, with no smearing or duplicated UI on generated
  frames, and PresentMon p50/p99 within noise of the no-UI run (spike 7's method,
  [performance.md](../performance.md#how-each-budget-is-measured)).
- A unit test builds one frame per `AlphaMode` and asserts the pipeline selector picks the matching PSO,
  so a wrong blend is a failing test, not a screenshot.
- A unit test asserts a `Present1` call with a non-empty dirty-rect list and a drawn UI passes an empty
  list, and that the dirty-rect path without UI is untouched.
- Fault injection: a mock device returning an error from `ExecuteCommandLists` logs, bumps the counter,
  and the original `Present` is still called.
- `cargo clippy -p sixm-host --all-targets -- -D warnings` is clean with `// SAFETY:` on every new unsafe
  block.

## Notes / references

- Spikes that can change this issue: M1-007 (does the innermost hook coexist with each frame-generation
  backend, and what is the real composite cost; if a backend breaks, that host profile draws at the
  outermost swap chain per ADR-0019's consequence), M1-008 (alpha mode of the shared texture), M1-012
  (the same present path under Proton; if it fails, no UI on Linux v1).
- Open question: [ui.md](../ui.md#4-composite-in-the-present-hook) assumes one command list and two
  barriers per present; whether the recording itself fits in 0.05 ms on the layer's queue, or a
  pre-recorded list must be reused, is exactly what spike 7 measures.
- Open question (ui.md question 12, spike 7): does any supported layer pass a non-empty dirty-rect list,
  so that clearing it costs measurable bandwidth?
- Budget source: B2, [performance.md](../performance.md#budgets), initial value to be confirmed by spike 7.
