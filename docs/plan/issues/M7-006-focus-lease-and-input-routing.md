# Focus lease and input routing

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-host, area/sixm-ui, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M1-009, M2-014, M7-001, M7-012
- Budget: B1 (<= 1 ms per frame)

## Context

Work order row 14 of [ui.md](../ui.md#5-work-order). Focus is a lease held by one UI page at a time;
while it is held the input hook stops forwarding keys and mouse buttons to the game and forwards them to
the page instead, so the player does not walk while typing
([ui.md](../ui.md#7-focus-and-input)). The detours themselves come from M2-014, and their shape was
settled by M1 spike 9; ViceHook's approach (`third_party/vicehook/src/input.cpp:22-34`, `:109-115`) is the
reference, reimplemented in Rust per [ADR-0003](../decisions/0003-rust-only.md)
([game-adapter.md](../game-adapter.md#15-input-hook)).

The stake is not the feature but the anti-lockout rule: a hung page must never trap the player's keyboard.

## Scope

- `crates/core/ui/src/focus.rs`: the lease, its owner page, renewal, expiry and force release, and the
  `ui:focus_lost` event.
- `crates/core/ui/src/input.rs`: `UiInput` (key, mouse button, move, wheel, IME) and the `InputRouter`
  trait; window client pixels to CSS pixels of the focused page (divide by scale, subtract the page rect).
- `crates/adapters/host/src/input/capture.rs`: the forwarding decision (`Route::{Game, Ui, Drop}`), the
  capture switch and the bounded queue the backend drains.
- `crates/adapters/ui-cef/src/input.rs`: `UiInput` to `CefKeyEvent`, `CefMouseEvent`,
  `SendMouseWheelEvent`, `ImeSetComposition`/`ImeCommitText`.
- Release on all five paths: `SetNuiFocus(false, false)`, resource stop, disconnect, the dev console opening,
  focus moving to another page. A resource that stops while focused is force-released before its Lua state
  is torn down.

## Out of scope

- Installing the key/mouse polling detours: M2-014.
- The cursor quad's pixels: M7-005 draws it, this issue only tells it whether to.
- `cursor = "os"` handover beyond wiring the config value to the game window's cursor.
- Any `WM_INPUT` detour: spike 9 decides whether the game reads raw input; if it does, that detour is a
  follow-up row in [game-adapter.md](../game-adapter.md#15-input-hook), not silently added here.

## Acceptance criteria

- Unit tests in `focus.rs`: a renewal at 1 s keeps the lease; three missed renewals (3 s) expire, force
  release, log with the owner, and fire `ui:focus_lost`; expiry never happens before the third miss.
- A mock-backed test asserts `InputRouter::set_capture(true)` is called exactly once per grant and
  `set_capture(false)` exactly once per release, and that no second page can take the lease without the
  first being released.
- A table test over `input.rs` maps window client pixels to CSS pixels for two scale factors and two page
  rects, including a point outside the page rect (dropped).
- A test drives 100 grant and release cycles through the core types with no capture left set, which is the
  anti-lockout property in the form a test can hold.
- In game: a scripted sequence of 100 iterations, typing into a focused page produces no game action (the
  character does not move, fire or enter a vehicle), and after each release every key works again with no
  key lost ([ui.md](../ui.md#6-tests)).
- In game: with focus held, unfocused pages receive no key events and only the focused page receives mouse
  events.
- B1: `sixm_client_frame_cost_us` p99 stays within the no-UI baseline measured on the same layer while
  capture is held and mouse movement is forwarded, over a 60 s run; the numbers go into the M7 exit
  report.
- The routing decision has a criterion benchmark asserting at most 100 ns per event.

## Notes / references

- Spikes that can change this issue: M1-009 (which polling APIs the game uses and whether raw input bypasses
  a `GetAsyncKeyState` detour; item 14 of the work order grows by an extra detour if it does), M1-012 (the
  same hooks under Proton).
- Open question: no module tree lists a benchmark file for the routing decision or for `focus.rs`;
  `crates/adapters/host/benches/` lists only `tick_fast_path.rs`. Candidate
  `crates/adapters/host/benches/input_route.rs` with benchmark `input_route/decide`; needs one line in
  [ui.md](../ui.md#1-crates-and-modules) so the file is not invented by the implementer.
- Open question: `InputRouter::push` returns `bool` in [ui.md](../ui.md#2-public-interfaces), which reads as
  "queue full, dropped"; the drop policy (count and log, or swallow) is not stated. A dropped keydown
  while focused is a stuck key in the page, so the queue depth and the drop rule need a decision.
- The lease renewal comes from the host page, a different origin and normally a different renderer, which
  is what makes a hung resource page unable to block renewal.
