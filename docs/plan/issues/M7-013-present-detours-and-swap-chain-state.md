# Present and `ResizeBuffers` detours, per-swap-chain state

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-007, M2-005
- Budget: B2 (<= 0.05 ms per present)

## Context

[ADR-0019](../decisions/0019-present-hook.md) fixes the placement: detour the code of `dxgi.dll`'s
swap-chain creation, `Present`, `Present1`, `ResizeBuffers` and `ResizeBuffers1` with function-level
detours, track real swap chains by `(swap chain, command queue, hwnd)`, act only on the game window, and
never create a device or a dummy swap chain ourselves
([game-adapter.md](../game-adapter.md#16-present-hook-placement)). [ui.md](../ui.md#4-composite-in-the-present-hook)
assumes a `PresentState` per swap chain behind a mutex and describes what happens on
`ResizeBuffers`/`ResizeBuffers1`.

No work-order row in [ui.md](../ui.md#5-work-order) or in
[game-adapter.md](../game-adapter.md#5-work-order) claims this code: row 10 is the pipeline and the
composite, and the M2 issues stop at the detour module. This issue is the gap, written out so the install
order and the retirement rule are reviewable on their own.

## Scope

- `crates/adapters/host/src/present.rs`: the creation detour installed by the worker before any device
  exists; `Present`/`Present1` detours installed once from the first real swap chain; `ResizeBuffers` and
  `ResizeBuffers1` detours; call-through on every path; `attach_frame_source` and the
  `Arc<dyn FrameSource>` handoff.
- `crates/adapters/host/src/present/swap_chain.rs`: `PresentState` (device, command queue recorded at
  creation, hwnd, back-buffer views, retirement flag), the registry, the window predicate from the host
  profile, and the stale path that drops views and cached textures.
- Both files use the detour module from M2-005 ([ADR-0023](../decisions/0023-detours.md)); no new detour
  mechanism is introduced here.

## Out of scope

- The quad pipeline, the composite command list and the cursor: M7-005.
- The shared texture cache: M7-014.
- The tick carrier detour: M2-009.
- Any outermost-swap-chain profile switch: that follows spike 7's result and is a host profile change in
  [game-adapter.md](../game-adapter.md#4-host-profiles).

## Acceptance criteria

- Install order: a unit test over the registry plus a recorded log sequence shows the creation detour
  installed before any device exists and the `Present` detour installed exactly once, from the first real
  swap chain (ADR-0019).
- Window predicate: three registrations, one of them for a foreign hwnd, and only the game window's swap
  chain is acted on; the other two call through untouched.
- `ResizeBuffers` and `ResizeBuffers1` drop the back-buffer views and every cached texture token, mark the
  state stale and request `WasResized` on the UI thread without waiting; a unit test with a mock device
  asserts no wait on the present thread and one `WasResized` per resize.
- In game: `ResizeBuffers`, alt-tab and a resolution change with a page visible produce no crash and no
  black frame longer than one present, and the texture is re-opened exactly once
  ([ui.md](../ui.md#6-tests)).
- Retirement: a swap chain destroyed without a detour call is retired when its COM refcount reaches zero on
  the next present, and the leak counter asserts zero.
- The original `Present` is called on every path, including a stale state, a missing frame source and a
  composite error: four tests, one per path.
- B2: with the UI hidden, the detour's own overhead keeps `sixm_client_present_cost_us` p99 within noise of
  the same build without the hook (`SIXM_NO_PRESENT_HOOK=1` or a feature flag, decided in the issue), over a
  60 s run; the table goes into the M7 exit report.
- `cargo clippy -p sixm-host --all-targets -- -D warnings` clean with `// SAFETY:` on every new unsafe
  block, and the module keeps its raw FFI in `ffi/mod.rs` per
  [architecture.md](../architecture.md#conventions-inside-every-crate) rule 4.

## Notes / references

- Spikes that can change this issue: M1-007 (which backend breaks the innermost hook, whether the creation
  detour sees Streamline's or a proxy's swap chain, and the real per-present cost), M1-012 (whether these
  detours work under Proton; if not, the Linux client ships without UI).
- Open question: the plan lists no benchmark for the present detour; `crates/adapters/host/benches/` has
  only `tick_fast_path.rs`. B2 is measured in game through `sixm_client_present_cost_us`, which is the
  budget's own stated method in [performance.md](../performance.md#how-each-budget-is-measured), so this
  issue needs no criterion bench; a bench for the registry lookup would still be cheap.
- Open question: installing `Present` detours "once from the first real swap chain" means a client that
  starts after every swap chain exists (reconnect) must not double-install; the plan does not say how that
  is detected on the second swap chain. Named here so the implementer does not discover it in a crash.
- Prior art for the refusal: [ADR-0019](../decisions/0019-present-hook.md)'s rejected alternatives (vtable
  patch, hooking larp's queue slot 30, a dummy device at `DllMain`) are all one edit away from looking
  helpful; keeping this issue's scope narrow is the guard.
