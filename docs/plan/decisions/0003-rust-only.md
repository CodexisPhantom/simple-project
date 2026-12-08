# ADR-0003: Rust only for SixM code

## Status
Accepted

## Context
ViceHook and Kerosene (C++) show how to scan natives, invoke them, tick a script thread and hook
present. Mixing C++ in SixM would add a second toolchain and an unsafe boundary.
Source: `docs/bootstrap/00-context.md` D3; `third_party/vicehook/src/core.cpp`.

## Decision
SixM code is Rust only. We write our own native-table scanner, invoker, script-thread tick hook,
DXGI present hook and input hook. Function hooking uses a pure-Rust detour crate on stable
(`retour` is the candidate, confirmed in M1). Prebuilt native libraries through Rust bindings are
allowed: Lua (vendored by mlua) and CEF.

## Consequences
- ViceHook and Kerosene are never installed, loaded or required at runtime.
- Ported logic gets a row in `THIRD_PARTY_NOTICES.md` ([ADR-0004](0004-license.md)).
- If `retour` fails on stable in M1, a replacement detour crate becomes a new ADR.

## Alternatives rejected
- Depend on ViceHook at runtime: ties SixM to its release cycle and its C++ ABI.
- C++ core with Rust bindings: two toolchains, larger unsafe surface.
