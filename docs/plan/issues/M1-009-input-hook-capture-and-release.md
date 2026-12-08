# Spike 9: input hook capture and release

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-host, type/spike, platform/windows
- Size: M
- Depends on: M1-001
- Budget: B1 (≤ 1 ms per frame)

## Context

A UI page that takes focus must take the keyboard and the mouse away from the game and give them back
(D10). ViceHook blocks game input by detouring `GetAsyncKeyState` and `XInputGetState`
(`third_party/vicehook/src/input.cpp:22-34`, `:109-115`), which is the starting placement in
[game-adapter.md §15](../game-adapter.md#15-input-hook). Two things are unknown: whether those two
functions are where this game actually polls, and whether it reads raw input (`WM_INPUT`), which no
detour of them can suppress. A capture that is never released is a stuck game; that is the failure mode
this spike is about.

## Scope

- `crates/adapters/host/src/input.rs`: function detours through the shared detour module on
  `GetAsyncKeyState`, `GetKeyState`, `GetKeyboardState` and `XInputGetState`, plus any further polling
  API the enumeration finds; the single capture atomic; the guest-polling path that returns "up" for the
  game and the real state to us, without ever blocking.
- `crates/adapters/host/src/input/capture.rs`: the forwarding decision (game, UI sink, or nobody) and
  the bounded SPSC queue drained by the UI backend.
- A diagnostic mode that logs every distinct input API the game calls with the caller module and RVA, so
  the enumeration is evidence and not a guess.
- The mandatory release triggers: UI close, resource stop, connection loss, and process shutdown.

## Out of scope

- Focus leases, the cursor and the CSS-pixel mapping of `UiInput`: [M7-006](../milestones.md#m7--ui-v1).
- The `Input` trait implementation and the game-facing invariants: M2-014.
- A low-level `WH_KEYBOARD_LL` hook or `RIDEV` handling: only as a written recommendation if the
  enumeration shows the game reads raw input; the code is M2 work.
- Blocking the game's input by alt-tabbing or window tricks: rejected as a design (D10).

## Acceptance criteria

- In-game: capture blocks the game (a scripted key sequence produces no game action) and release restores
  it, over 100 capture/release iterations with no key left swallowed; recorded in
  [game-adapter.md §15](../game-adapter.md#15-input-hook).
- In-game: the enumeration lists every API the game polls for keyboard and mouse, with the calling
  module and RVA, and states whether `WM_INPUT` is used; the list is the new capture list in §15 and it
  answers [game-adapter.md open question 9](../game-adapter.md#open-questions) and
  [ui.md open question 6](../ui.md#open-questions).
- A forced fault path: killing the UI side while captured triggers the release trigger and the game
  gets its input back within one frame; the log names the trigger, recorded in
  [ui.md §7](../ui.md#7-focus-and-input).
- The detour's per-call cost while captured is measured and stated against B1 (a press/release storm must
  not add measurable frame time); recorded in §15 and, if it is material, in
  [observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread).
- `cargo test -p sixm-host` includes `input::tests::capture_release_round_trip` and
  `input::tests::release_is_idempotent` against a fake polling table, so the state machine is proven
  without the game.
- Written result: a "Spike 9 result" subsection in [game-adapter.md §15](../game-adapter.md#15-input-hook)
  listing the APIs to detour, the raw-input verdict, and the release-trigger list; the same list in
  [ui.md §7](../ui.md#7-focus-and-input). No ADR is opened by this spike; the detour engine decision
  stays [ADR-0023](../decisions/0023-detours.md).

## Notes / references

- Routing detail for the queue belongs to [ui.md §6-§7](../ui.md#6-the-bridge-scripts-and-pages); this
  spike only proves capture and release and the API list.
- Releasing does not replay swallowed keys: the game reads current hardware state, so nothing has to be
  un-swallowed. Assert that instead of synthesising events.
- If the game reads raw input, the recommendation written into §15 is a low-level hook plus `RIDEV`
  removal on capture, with its cost measured; do not build it here.
- The reference's kernelbase `GetModuleFileName` detour is not part of this (ADR-0023, no `.asi`
  plugins).
