# Detour module in `sixm-host` on `retour::RawDetour`

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: S
- Depends on: M1-001, M1-003
- Budget: none

## Context

Every hook SixM installs goes through one module: the tick carrier (M2-009), the input detours
(M2-014) and later the present hook (M7-005). [ADR-0023](../decisions/0023-detours.md) fixes the
choice to `retour::RawDetour` only, function pointers and trampolines in a `OnceLock`, no
`static_detour!` and no nightly features, all of it in `sixm-host`'s `detour` module. M1-001 and
M1-003 proved that `retour` loads and hooks inside a layer-run game; this issue is the production
shape: install, keep the trampoline, remove cleanly, and refuse to hook the same target twice.

The trampoline is what makes the carrier safe: `sixm-gta6`'s own calls to the carrier native must go
to the trampoline, not through the detour again
([game-adapter.md §2](../game-adapter.md#2-the-boundary-that-makes-rules-2-and-3-hold-at-once)).

## Scope

- `crates/adapters/host/src/detour.rs`: `Detour`, `install`, `remove`, `original()`, trampoline
  storage in `OnceLock`, per-target uniqueness, error type.
- `crates/adapters/host/src/ffi/mod.rs`: only what `retour` needs from Win32 (module handle,
  `VirtualProtect` fallbacks); `// SAFETY:` on every block.

## Out of scope

- The in-house `iced-x86` detour behind the same API: it is the fallback
  ([ADR-0023](../decisions/0023-detours.md) consequences) and is only built if M1-001, M1-003 or
  M1-012 report that `retour` fails. It is not part of M2.
- The callers: tick (M2-009), input (M2-014), present (M7-005).
- Unloading the DLL: `FreeLibrary` on ourselves is not in the MVP path; `remove` exists so the
  ordering is correct if it ever happens.

## Acceptance criteria

- `cargo test -p sixm-host --target x86_64-pc-windows-msvc` includes
  `install_and_remove_roundtrip` (hook a stub `fn(i32) -> i32`, observe the hook, remove, observe the
  original again), `original_passes_through_unchanged` (arguments and return value survive the
  trampoline) and `second_install_of_the_same_target_is_an_error`.
- `cargo test -p sixm-host --target x86_64-pc-windows-msvc` includes
  `remove_of_an_uninstalled_detour_is_an_error` and `trampoline_outlives_the_hook`, so a caller that
  kept `original()` does not call freed memory.
- `cargo clippy -p sixm-host --all-targets --target x86_64-pc-windows-msvc -- -D warnings` is clean,
  including `undocumented_unsafe_blocks`, and every `unsafe` block in `detour.rs` carries a `//
  SAFETY:` line.
- In game, the carrier detour of M2-009 installs and the game keeps running for 60 s with no
  `retour` error, logged once; recorded as part of the M2 in-game entry.
- `cargo xtask layering` passes: `sixm-host` holds no native id and no build data.

## Notes / references

- No criterion bench in this issue: install is a startup path. The hook *body* cost is benchmarked in
  M2-009 (`tick_fast_path`, B7) and the input body in M2-014 (no budget, must not block).
- Open question ([ADR-0023](../decisions/0023-detours.md), M1-003/M1-012): whether `retour` survives
  the Proton release is M1-012's answer, out of M2's dependency set. If it fails there, the fallback
  lands in M10-003 behind this same API, and nothing here changes.
- Decision refs: [ADR-0023](../decisions/0023-detours.md), D3, R10.
