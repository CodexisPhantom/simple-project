# ADR-0010: CEF off-screen UI composited in the present hook

## Status
Accepted

## Context
FiveM resources build UI in HTML/CSS/JS (NUI). The game runs under a layer that owns the
swapchain (`third_party/larp/crates/larp-gpu/src/host.rs`, `present_flags`). Source:
`docs/bootstrap/00-context.md` D10, R1, R7.

## Decision
Resource UI pages are HTML/CSS/JS rendered by CEF through the `cef` Rust bindings
(tauri-apps/cef-rs), in off-screen rendering mode with shared textures, composited in our DXGI
present hook on the game's D3D12 device. Behind the `sixm-ui` trait, backend `sixm-ui-cef`.
Rules: CEF starts only when a connected server has a resource with a UI page; one browser with one
isolated frame per resource; repaint only when dirty; UI frame rate capped (60 fps default);
renderer processes counted in the D15 budget. JS keeps FiveM's message/callback shape, typed.
egui only for developer tools.

## Consequences
- Depends on M1 spikes 7, 8, 9. CEF files live outside the mods folder (R7). See [ui.md](../ui.md).

## Alternatives rejected
- wry: separate window on top of the game.
- Ultralight: proprietary, conflicts with the GPL.
- Non-JS renderer: breaks the FiveM UI model.
