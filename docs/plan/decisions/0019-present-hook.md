# ADR-0019: Present hook on the real DXGI implementation

## Status
Accepted (M1 spike 7: harness implemented and local checks pass, 2026-12-20; in-game verification on
larp, larp-amd and ReVictory with each FG backend pending because the game, layers and GPU
frame-generation backends are unavailable in the spike environment)

## Context
The title never calls DXGI; larp owns the swap chain, which may be wrapped by Streamline, an
XeSS-FG proxy or an FSR-FG proxy, and Present can run on the title's thread or a frame-pacer thread
(`third_party/larp/crates/larp-gpu/src/queue.rs:1354-1374`, `src/host.rs:16960-17345`,
`src/dlssfg.rs:1455-1463`, `src/slfg.rs:737-752`; `third_party/larp-amd/crates/larp-gpu/src/host.rs:13764-13781`).
Answers Q2-Q4 in `docs/bootstrap/answers-A.md`.

## Decision
- Detour the code of `dxgi.dll`'s swap-chain creation, `Present`, `Present1`, `ResizeBuffers` and
  `ResizeBuffers1` with function-level detours ([ADR-0023](0023-detours.md)); never patch a
  per-object vtable.
- Track real swap chains by `(swap chain, command queue, hwnd)`; act only on the game window.
- Composite the UI on every displayed frame at the innermost real Present (after frame generation).
- Install the creation detour from the client's worker thread before any device exists; install
  Present detours on the first real swap chain. Never create a D3D12 device or dummy swap chain
  ourselves before the layer does (Agility SDK selection,
  `third_party/ReVictory-RDNA3/apps/larp/src/agility.rs:1-60`).
- Per-swap-chain state behind a mutex; UI frames handed over through a lock-free single slot; the
  original Present is always called.

## Consequences
- The UI is never interpolated by frame generation. It is composited 2-4x per game frame with FG
  on; the composite CPU cost must stay <= 0.05 ms per present (initial, measured in spike 7).
- Spike 7 result (2026-12-20, harness only): the creation detour installs on real `dxgi.dll`
  without creating a device, and the window predicate, registry, lock-free single-slot handoff,
  quad pipeline and QPC bracket pass local checks (see ui.md §4 "Spike 7 result"). The in-game
  coexistence per backend and the PresentMon/B2 numbers are still pending, so this decision and
  the <= 0.05 ms initial budget are unchanged. The first in-game run either confirms them or
  amends this ADR: a backend that breaks with the innermost hook switches its host profile to the
  outermost swap chain (draw on real frames before FG), never a code branch in `present.rs`.

## Alternatives rejected
- Patch the vtable of the swap chain larp holds: misses generated frames, differs per FG backend.
- Hook larp's queue slot 30: couples SixM to larp internals (layering rule 3 would still allow it, but it differs per fork).
- Dummy device at DllMain to read vtables: risks fixing the D3D12 runtime before the layer's Agility SDK.
- Separate overlay window (ViceHook's approach, `third_party/vicehook/src/overlay.cpp:173-272`): rejected by D10.
