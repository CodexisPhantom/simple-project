# ADR-0023: Function detours with retour RawDetour

## Status
Accepted (spike 1 confirmed `RawDetour` builds and fires on the pinned stable toolchain; the detours in the game and
under Proton: [#553](https://github.com/CodexisPhantom/simple-project/issues/553))

## Context
D3 requires a pure-Rust detour crate on stable; `retour` is the candidate. Answers Q14.

## Decision
- Use only `retour::RawDetour` (function pointers; trampolines stored in `OnceLock`), no
  `static_detour!`, no nightly features. All detours live in `sixm-host`'s `detour` module.
- No `GetModuleFileName` detour (ViceHook needed it for `.asi` plugins, `third_party/vicehook/src/core.cpp:465-517`; SixM loads none).

## Consequences
- If `retour` fails on stable or under Proton, `sixm-host` gets an in-house x64 detour using
  `iced-x86` for instruction decoding, behind the same module API.

## Alternatives rejected
- MinHook bindings: C code ([ADR-0003](0003-rust-only.md)).
- `static_detour!`: nightly-only features.
