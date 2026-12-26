# Spike 8: CEF off-screen shared textures in the present hook

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-ui-cef, type/spike, platform/windows
- Size: M
- Depends on: M1-007
- Budget: B4 (≤ 250 MB CEF processes, initial), B2 (≤ 0.05 ms per present)

## Context

D10 fixes CEF in off-screen rendering mode with shared textures and no CPU copy, one browser with one
isolated frame per resource, started only when a connected server has a UI page. None of that has run
inside a layer-run game, which is R7: larp loads every `.dll` in its mods folders, so CEF's DLLs must
never be installed there (`third_party/larp/apps/larp/src/mods.rs:391`), and CEF's shared texture must
open on a device it did not create ([ui.md §1](../ui.md#1-topology),
[§3](../ui.md#3-off-screen-rendering), [§4](../ui.md#4-composite-in-the-present-hook),
[ADR-0010](../decisions/0010-in-game-ui.md)). The per-process memory split in
[ui.md §8](../ui.md#8-lifecycle-process-model-and-install-layout) is a division of the 250 MB budget, not
a measurement, and B4 exists only to be set by this spike.

## Scope

Since #476 the browser runs in `sixm-ui-helper`, a program the client starts, with its sandbox on
([ui.md](../ui.md#8-lifecycle-process-model-and-install-layout)). What the list below says of CEF inside the
game process is that of the helper now; the questions about the running game stay open.

- `crates/adapters/ui-cef/src/install.rs`: the `%LOCALAPPDATA%\SixM\cef\<version>\` layout,
  `version.txt` last-written-first-checked, full-path library load.
- `crates/adapters/ui-cef/src/library.rs`, `app.rs`, `helper.rs`: `CefInitialize` once with
  `windowless_rendering_enabled`, `shared_texture_enabled`, `multi_threaded_message_loop` and
  `browser_subprocess_path`.
- `apps/ui-helper/src/main.rs`: the helper entry that runs `run_helper_process()`.
- `crates/adapters/ui-cef/src/browser.rs`, `frame.rs`, `handler/render.rs`: one host page, one
  full-viewport iframe, `OnAcceleratedPaint` doing O(1) handoff into a single slot, `OnPaint` counted and
  dropped.
- `crates/adapters/ui-cef/src/shared_texture.rs`: `TextureToken` allocation and validity only, no device
  access.
- `crates/adapters/host/src/present/texture.rs`: `OpenSharedHandle` on the game's device, the per-token
  cache, the acquire/release model (keyed mutex with zero timeout, or a fence), LRU close.
- A test page shipped beside the probe (a gradient plus a moving element), visible and invisible
  toggles, and a per-process working-set reporter.

## Out of scope

- The trait, the bridge, focus, resource origins and the file handler: M7-001, M7-004, M7-006, M7-009.
- The launcher's CEF bundle download: M5, sized by this result
  ([launcher.md §7](../launcher.md#7-spike-dependencies)).
- A CPU-copy paint path: §3 says a widget that needs one sends the decision back to ADR-0010, not to a
  quiet second path.
- Proton: [M1-012](M1-012-proton-spikes.md) repeats these checks there.

## Acceptance criteria

- In-game: the test page renders inside the game frame at the right size, position and alpha, through
  `OnAcceleratedPaint` only; `OnPaint` never delivers the visible surface, and the counter proves it.
  Recorded in [ui.md §3](../ui.md#3-off-screen-rendering).
- **Measured memory per CEF process** (game process browser side, GPU process, one renderer, utility) at
  1 page and at 4 pages, summed and recorded in [ui.md §8](../ui.md#8-lifecycle-process-model-and-install-layout)
  replacing the derived table, and in [performance.md B4](../performance.md#budgets) as the measured
  ceiling. If four pages exceed 250 MB, the measured value
  becomes the budget and `max_pages` stays 4 (owner, 2026-12-26).
- **Measured composite cost** with a live page, added to [ui.md §4](../ui.md#4-composite-in-the-present-hook)
  and checked against B2 with the PresentMon method of [M1-007](M1-007-present-hook-with-fg-backends.md).
- The acquire model is settled: the record states whether the handle is keyed, whether a fence is
  exposed, the timeout behaviour, and the lifetime contract (valid until the next paint, an explicit
  release, or browser destruction), answering
  [ui.md open questions 1 and 2](../ui.md#open-questions) in §4.
- The blend mode is settled with two screenshots (premultiplied and straight) of the same page, and the
  default is recorded in §4, answering open question 3.
- Renderer-per-origin is settled: the record lists the number of renderer processes with one page and
  with four pages, answering open question 4 and the claim in
  [security.md §11](../security.md#11-cef-hardening) that each resource gets its own renderer.
- Retention after `Draining` is measured (working set 30 s after the last page is destroyed and the
  request context is dropped), answering open questions 5 and 10 and the `idle_page_secs` default.
- Whether Chromium's sandbox starts inside a layer-run game is recorded, with the `no_sandbox` decision
  and its consequence for [security.md §11](../security.md#11-cef-hardening), answering
  [security.md open question 1](../security.md#open-questions).
- The pinned CEF and `cef`/`cef-rs` version that exposes `OnAcceleratedPaint`, `SetWindowlessFrameRate`,
  the subprocess path and the full-path library loader is named in
  [ui.md §8](../ui.md#8-lifecycle-process-model-and-install-layout); if no version exposes them, that is
  the recorded blocker.
- Written result: a "Spike 8 result" subsection in [ui.md §3, §4 and §8](../ui.md#implementation-plan)
  with the memory table, the cost figures, the acquire model and the version pin;
  [ADR-0010](../decisions/0010-in-game-ui.md) confirmed or amended, and
  [ADR-0019](../decisions/0019-present-hook.md) amended if the composite needs a different handoff;
  [ADR-0015](../decisions/0015-performance-budgets.md)'s B4 value replaced by the measurement.

## Notes / references

- Every number in §8's process table is derived from the budget today. Replace all four rows, and say
  which page count each row was measured at.
- This issue creates `crates/adapters/ui-cef` and `apps/ui-helper` a milestone early, because the
  version pin and the memory split are inputs to M7 rather than outputs of it. Neither holds more
  than Scope lists, and `apps/ui-helper` stays an entry point that calls one function.
- `OnAcceleratedPaint` must not open resources or touch the game's device: that happens on our own thread
  from the single slot (§3, §4 step 2-3).
- `CefInitialize`/`CefShutdown` are once per process; the disconnect-and-rejoin path of D1 is the reason
  `Draining` exists, so a spike that shuts CEF down must not be read as the design.
- This spike is the reason [M7-003](../milestones.md#m7--ui-v1) cannot start before M1 closes, and its
  findings are also the input to [scripting.md §2.3](../scripting.md#23-interfaces-at-a-glance)
  (`ui.wit` shapes and message caps).
