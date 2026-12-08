# Input hook: capture and release

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: S
- Depends on: M1-009, M2-005, M2-001
- Budget: none

## Context

The UI needs the keyboard and the mouse, and the game must keep them when the UI does not (D10).
[game-adapter.md §15](../game-adapter.md#15-input-hook) places the hook in `sixm-host::input`, as
function detours through the same module as everything else, and fixes the invariants: `capture()`
sets one atomic so game polls see "up" while our own polling sees the real state; `release()` clears
it; neither blocks; events go to a bounded SPSC queue drained by the UI backend; and a captured input
with no UI is a bug we assert against.

M1-009 established which functions the game actually polls and whether it uses raw input, which no
detour of `GetAsyncKeyState`/`XInputGetState` can suppress. This issue wires the production hook to
the `Input` trait.

## Scope

- `crates/adapters/host/src/input.rs`: `capture`, `release`, `captured`, `subscribe`, the detours on
  the functions M1-009 confirmed, the bounded SPSC event queue, the release-on-every-exit-path rule.
- `crates/adapters/gta6/src/lib.rs`: the `Input` implementation behind the host queue, so core never
  sees `sixm-host`.

## Out of scope

- The UI side (focus routing, which page receives the events): M7-006.
- `egui` and any drawing: the overlay is resolved to M7
  ([observability.md open question 4](../observability.md#open-questions)).
- A low-level hook or `RIDEV` handling, if M1-009 says the game uses raw input: that lands with the
  M1-009 result as an addition here, and
  [game-adapter.md §7](../game-adapter.md#7-spike-dependencies) is updated.

## Acceptance criteria

- In game, `capture()` makes the game stop reacting to keyboard and mouse while our own pump still
  reads both, and `release()` restores the game; recorded as an M2 entry in
  [game-adapter.md §6](../game-adapter.md#6-tests).
- In game, capture then release ten times in a row leaves `captured() == false` and the game
  responsive; the in-game check asserts that no capture survives a closed UI, a stopped resource or a
  lost connection ([§15](../game-adapter.md#15-input-hook)).
- `cargo test -p sixm-host` includes `capture_toggles_one_atomic`, `release_is_idempotent`,
  `queue_is_bounded_and_drops_oldest_with_a_counter`, and `detour_body_takes_no_lock` (a static
  assertion that the body holds no `Mutex` or `RwLock`).
- `cargo test -p sixm-host` includes `drain_returns_the_number_copied` and
  `events_are_ordered_as_captured`, so a consumer can size its buffer.
- `cargo clippy -p sixm-host --all-targets --target x86_64-pc-windows-msvc -- -D warnings` is clean
  with `// SAFETY:` on each detour.

## Notes / references

- No budget: the detour body is a constant return behind one atomic load, and it runs on the game's
  poll path, so "does not block" is the requirement rather than a time. If the in-game frame cost
  moves at all, that is a bug.
- Open question ([game-adapter.md OQ9](../game-adapter.md#open-questions)): the function list and the
  raw-input question are M1-009's answers; the detour set here follows them rather than the reference
  implementation's two functions.
- Digest gotcha: `XInputGetState` alone does not cover keyboard; `GetAsyncKeyState` alone does not
  cover pads. Both are detoured, and `GetKeyState` is added if M1-009 saw it polled.
- Decision refs: D10, [ADR-0023](../decisions/0023-detours.md), spike 9.
