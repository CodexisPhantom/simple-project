# Spike 7: DXGI present hook with each FG backend

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-host, type/spike, platform/windows
- Size: M
- Depends on: M1-001
- Budget: B2 (≤ 0.05 ms per present, initial)

## Context

The UI is drawn inside the game's present path, so the hook that draws it is both the feature and the
risk (R1). [ADR-0019](../decisions/0019-present-hook.md) decides *what* to hook: the code of `dxgi.dll`'s
swap-chain creation, `Present`, `Present1`, `ResizeBuffers` and `ResizeBuffers1`, never a per-object
vtable, because four owners (plain DXGI, Streamline, the XeSS-FG proxy on larp-amd, the FSR-FG proxy)
each end in a real DXGI swap chain, and `Present` may run on the title's thread or on
`larp-frame-pacer` (`third_party/larp/crates/larp-gpu/src/dlssfg.rs:1455-1463`,
`host.rs:16960-17345`, `slfg.rs:737-752`, `third_party/larp-amd/crates/larp-gpu/src/host.rs:13764-13781`).
What is not known: whether that survives each backend in practice, whether the composite fits B2, and
whether the UI is composited 1, 2 or 4 times per game frame with frame generation on.

## Scope

- `crates/adapters/host/src/present.rs`: creation detour installed from the worker before any device
  exists, the per-swap-chain registry keyed by `(swap chain, command queue, hwnd)`, the game-window
  predicate, the `Present`/`Present1`/`ResizeBuffers` detours installed from the first real swap chain,
  and the always-call-the-original rule.
- `crates/adapters/host/src/present/swap_chain.rs`: `PresentState` and retirement.
- `crates/adapters/host/src/present/pipeline.rs`: root signature, one quad pipeline state with two blend
  modes (premultiplied and straight), sampler, descriptor heap — the minimum to draw one textured quad
  from a file texture.
- `crates/adapters/host/src/present/composite.rs`: the command list — barriers, one quad, present — and
  the lock-free single-slot handoff, with "draw nothing, call the original" as the failure path.
- `crates/adapters/host/src/metrics.rs`: the `QueryPerformanceCounter` bracket around our draw, reported
  as p50/p99/max per 1 s window (the present half of the observability P5 row 9 brackets).
- In-game measurement harness: a visible and an invisible overlay toggle, so PresentMon captures can be
  taken with and without our draw on the same machine and scene.

## Out of scope

- CEF, shared textures and real UI pages: [M1-008](M1-008-cef-offscreen-shared-textures.md).
- The egui dev overlay: M2-M3, and only after this result
  ([observability.md P7](../observability.md#p7-spike-dependencies), its spike 7 row).
- Cursor drawing, DPI scaling and page rects: M7-005, M7-006.
- Fixing a backend by hooking larp's own code: a failing backend falls back to its outer swap chain as a
  host profile field, not to a new detour (ADR-0019 consequence).

## Acceptance criteria

- In-game with frame generation **off** on larp, larp-amd and ReVictory: our quad appears on the real
  frames, the game window predicate excludes the layer's own auxiliary swap chains, and alt-tab, a
  resolution change and `ResizeBuffers` produce no crash and no black frame longer than one present.
- In-game with each FG backend on (`LARP_FG_BACKEND=ngx` and `=streamline` on larp, the XeSS-FG proxy and
  `LARP_FSR_FG_PROXY=1` on larp-amd): the quad appears on generated frames too, or the record states
  which backend needed the outermost fallback.
- **PresentMon comparison**: frame-time p50 and p99 over 60 s with the hook drawing and with it not
  drawing, same scene, same settings, recorded in [performance.md B2](../performance.md#budgets); the
  delta is the measured composite cost and either confirms ≤ 0.05 ms per present or replaces it.
- Our own bracket reports composite CPU cost p50/p99/max per present and the number of times the
  composite ran per game frame with FG on; both are written into
  [ui.md §4](../ui.md#4-composite-in-the-present-hook) and the per-present budget is restated if the
  count is 4 rather than 2.
- `Present1` dirty-rect usage is recorded per layer, answering
  [ui.md open question 12](../ui.md#open-questions) and deciding whether the empty-list rule of §4.5 is
  reachable in practice.
- `cargo test -p sixm-host` includes `present::tests::window_predicate_ignores_aux_swap_chains` against a
  fake registry, so the predicate is proven without a device.
- Written result: a "Spike 7 result" subsection per layer and per backend in
  [ui.md §4](../ui.md#4-composite-in-the-present-hook) with the PresentMon numbers, the composite
  bracket, the composite-per-frame count and the dirty-rect finding;
  [ADR-0019](../decisions/0019-present-hook.md) confirmed or amended in its Status and Consequences.

## Notes / references

- The creation detour must be installed before the layer creates a device, and the spike must never
  create a device or a dummy swap chain itself: on ReVictory an early device can fix the process to the
  system D3D12 runtime before the bundled Agility SDK is selected
  (`third_party/ReVictory-RDNA3/apps/larp/src/agility.rs:1-60`).
- With FG on, the composite runs 2-4 times per game frame and the UI is deliberately never interpolated
  (ADR-0019). A reading of 4 is expected, not a defect.
- PresentMon is the source of truth for the frame-time comparison; our bracket is the source of truth
  for our own cost. Record both, and say which one B2 is read from.
- A failing backend is a host profile field (`present` column in
  [game-adapter.md §4](../game-adapter.md#4-host-profiles)), not a code branch in `present.rs`.
