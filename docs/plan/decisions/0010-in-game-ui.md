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

## Amendment: the browser runs in a program of its own (#476)
CEF's browser process is `sixm-ui-helper`, started by the client, with Chromium's sandbox on. The game
process loads no CEF. It talks to the helper over two anonymous pipes, duplicates the handles of the
textures out of it, and checks everything that comes from it. There is no switch that turns the
sandbox off: if it cannot start, there are no pages.

Reason: CEF's sandbox has to be set up by the program that starts the browser (CEF's `bootstrap.exe`
since M138), which a library inside the game cannot do, so in the game pages of any server would run
unsandboxed.

Price: one more process, messages and input copied between processes, and handles to duplicate.
Unknown until the game shows it: whether a layer lets the client start a program; if not, the launcher
starts it. Not sandboxed: the helper's browser process runs with the player's rights. See
[ui.md](../ui.md) §1 and §8.

## Amendment: pages on Linux are painted on the CPU (#538)
The helper also runs as a native program on Linux, with the sandbox of Chromium (user namespaces and
seccomp) and no setuid program. It paints on the CPU, and the pictures go to the client through shared
memory, not through shared textures: the overlay of PengVIn takes bytes, and the headless browser has no
graphics card. Price: a copy of what changed in each picture. See [ui.md](../ui.md) §8.

## Alternatives rejected
- CEF's browser process inside the game, with `no_sandbox`: a page that takes over its renderer then
  owns the computer.
- wry: separate window on top of the game.
- Ultralight: proprietary, conflicts with the GPL.
- Non-JS renderer: breaks the FiveM UI model.
