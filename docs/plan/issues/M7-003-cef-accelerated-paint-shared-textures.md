# `sixm-ui-cef`: accelerated paint and shared texture tokens

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui-cef, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M7-002, M7-012
- Budget: B4 (<= 250 MB for CEF processes), B2 (<= 0.05 ms per present)

## Context

Work order row 9 of [ui.md](../ui.md#5-work-order), verified against M1 spike 8's findings.
[ADR-0010](../decisions/0010-in-game-ui.md) rejects a CPU copy: the paint path is
`OnAcceleratedPaint` with a shared texture handle, and the renderer callback thread must never touch the
game's device or block, because the composite runs on the present thread
([ui.md](../ui.md#3-off-screen-rendering), [ADR-0019](../decisions/0019-present-hook.md)).

This issue is the CEF half of the handoff: paint in, one token out. Everything that opens, caches and
fences the handle on the game's device is M7-014.

## Scope

- `crates/adapters/ui-cef/src/handler/render.rs`: `GetViewRect`, `OnAcceleratedPaint`, `OnPaint`
  (counted and dropped), `WasResized`.
- `crates/adapters/ui-cef/src/shared_texture.rs`: `TextureToken` allocation and validity bookkeeping
  with no device access, per paint sequence number.
- `CefBrowserHost::SetWindowlessFrameRate(max_fps)`: the per-browser paint cap, 60 by default, lower on a
  resource's request, never higher.
- Single-slot handoff per page, written by the CEF callback thread and read by the composite; a slot value
  that was never consumed is dropped, not queued.

## Out of scope

- `OpenSharedHandle`, the descriptor heap, the fence, the LRU: M7-014.
- The composite command list, the quad pipeline and the cursor: M7-005.
- The keyed-mutex versus fence decision itself: spike 8 answers it; here we only implement what it says.
- A CPU paint fallback. If a widget a resource needs arrives only as CPU paint, the decision returns to
  [ADR-0010](../decisions/0010-in-game-ui.md) rather than a fallback being added here.

## Acceptance criteria

- `OnAcceleratedPaint` does O(1) work: a unit test feeds 1 000 paints through a fake callback and asserts
  the slot holds the newest sequence number and that the call allocates nothing (counting allocator).
- No device call is reachable from the paint path: `handler/render.rs` and `shared_texture.rs` compile
  without the D3D12 device types, checked by review and by the crate's dependency list at that module
  boundary.
- `OnPaint` increments a counter and drops the pixels: unit test asserts the counter moves and the Rust
  side raises at most one `UiEvent::CpuPaintDropped` per page per second.
- `WasResized` receives CSS pixels: a unit test with scale 1.5 and a 1920 px viewport yields 1280, and
  the call is issued from the UI thread only.
- `SetWindowlessFrameRate` follows `UiConfig::max_fps`: unit test over the settings path; a resource asking
  for 25 yields 25 and a request for 144 yields 60.
- B4, in game: the sum of CEF process working sets at 1 and 4 materialized pages is at or below 250 MB,
  read by the process-tree walk of M7-010, recorded with build id and layer in the M7 exit report. If the
  sum does not fit, the page cap is lowered, not the budget raised ([ui.md](../ui.md#8-lifecycle-process-model-and-install-layout)).
- B2, in game: an animating page produces paints at no more than `max_fps`, and the paint thread never
  delays a present by more than one paint (one frame of latency at most, observed with the timers of
  M7-010).
- A page with no content change produces no paint for 60 s (counter stays flat), which is what makes the
  composite cheap when idle.

## Notes / references

- Spikes that can change this issue: M1-008 (whether the handle is a keyed-mutex NT handle or CEF exposes
  a fence, whether one browser with cross-origin iframes gives one renderer per resource, and how much
  memory a paint retains), M1-012 (whether accelerated paint works under Proton at all).
- Open questions carried from [ui.md](../ui.md#open-questions): questions 1, 2, 3 and 4 are spike 8's and
  are answered before this issue starts; question 10 (does a hidden page keep its renderer) is answered
  by this issue's measurement together with M7-007.
- Alpha mode: both blend states exist in the pipeline (M7-005) and `CompositeFrame` carries the mode, so
  open question 3 picks a default and nothing here depends on the answer.
