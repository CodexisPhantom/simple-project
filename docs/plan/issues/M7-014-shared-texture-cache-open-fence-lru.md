# Shared texture cache: open, fence and LRU

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-008, M7-003, M7-013
- Budget: B2 (<= 0.05 ms per present)

## Context

Work order row 11 of [ui.md](../ui.md#5-work-order). The composite must not open a device resource per
displayed frame: a `TextureToken` that is already open is a hash lookup, and the open happens once per
paint at most, on the game's device, from the present thread
([ui.md](../ui.md#4-composite-in-the-present-hook)). Synchronisation with CEF's GPU process is modelled as
a keyed-mutex acquire with a zero timeout, with a timed-out acquire keeping the previous paint, so the game
thread never blocks; spike 8 settles whether a handle or a fence is what CEF actually exposes, and the
module boundary does not change either way.

## Scope

- `crates/adapters/host/src/present/texture.rs`: `open` (`ID3D12Device::OpenSharedHandle`, descriptor-heap
  slot, cache entry), the LRU at `2 * max_pages` entries, `recycle_completed` against the composite fence,
  release and close on eviction and on swap-chain re-creation.
- The acquire path: `AcquireSync(key, timeout = 0)` for a new paint, with the release deferred to
  `sixm-host`'s worker thread once the composite fence for that paint has passed.
- Counters: opens, hits, evictions and timeouts per second (surfaced by M7-010).
- The fenced path spike 8 may prefer instead of a keyed mutex, behind the same `open`/`recycle_completed`
  signatures.

## Out of scope

- Allocating the textures; CEF owns them, we only open shared handles.
- Presenting or drawing: M7-005.
- The paint callback and the token bookkeeping: M7-003.
- Cross-adapter or cross-process sharing beyond what spike 8 found works.

## Acceptance criteria

- Opening a token twice calls `OpenSharedHandle` once: a unit test with a fake device counting calls, and a
  second lookup costing no device call.
- The LRU is bounded at 8 entries with `max_pages` 4: inserting a ninth token evicts exactly one, the
  oldest, and closes it; a test asserts the eviction order and the close call.
- A timed-out acquire never blocks: a mock handle that never acquires keeps the previous paint, increments
  the timeout counter, and the call returns within a measured microsecond budget; the test asserts a wall
  clock bound rather than trusting the timeout argument.
- `recycle_completed` frees only entries whose paint the completed fence value has passed: a test with an
  out-of-order fence sequence releases the older entry and keeps the newer.
- Open/close bookkeeping costs at most 5 µs per entry ([ui.md](../ui.md#6-tests)). No bench file for it
  exists in any module tree; candidate `crates/adapters/host/benches/texture_cache.rs` with benchmark
  `texture_cache/open_recycle`, to be added to [ui.md](../ui.md#1-crates-and-modules) before the issue
  starts.
- Leak: destroying every page closes every token, and a test asserts zero open handles and zero occupied
  descriptor-heap slots at the end.
- Swap-chain re-creation drops every cached token: the resize test of M7-013 re-opens each visible page's
  texture exactly once afterwards.
- B2, in game: with four pages oscillating between visible and hidden for 60 s, `sixm_client_present_cost_us`
  p99 stays at or below 50 µs and the open counter grows only with paints, not with presents.

## Notes / references

- Spikes that can change this issue: M1-008 (keyed-mutex handle or fence, what `OpenSharedHandle` requires
  across adapters, which format, and the handle's lifetime contract: ui.md open questions 1 and 2), M1-007
  (the present path these calls sit in), M1-012 (vkd3d-proton may refuse the shared handle entirely, which
  removes UI on Linux v1 rather than changing this module).
- Open question: the handle's lifetime is the risky part of the whole design. [ui.md](../ui.md#open-questions)
  question 2 puts it plainly: the current model tolerates a one-paint lag but not a handle reused under an
  open resource. If spike 8 cannot rule that out, the cache needs a per-paint generation check and this
  issue grows.
- Open question: the descriptor heap has 64 slots for at most 8 textures plus the cursor; whether the cursor
  texture lives in the same heap is M7-005's decision and this issue inherits it.
