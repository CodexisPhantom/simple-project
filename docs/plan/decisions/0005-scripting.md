# ADR-0005: Lua 5.4 through mlua, API defined in WIT

## Status
Accepted. [ADR-0038](0038-luau.md) replaces Lua 5.4 by Luau, and with it the instruction hook and the
sandbox list below.

## Context
FiveM developers know Lua 5.4. A later wasmtime host must expose the same API without breaking
Lua resources. Source: `docs/bootstrap/00-context.md` D5, R9.

## Decision
v1 scripting is Lua 5.4 through `mlua` (vendored), on server and client. The API is defined once in
WIT; `cargo xtask codegen` generates the mlua glue, LuaLS stubs (`---@meta`) and API docs. One Lua
state per resource. Sandbox: no `io`, `os`, `debug`, `package.loadlib` or `ffi`; `load` refuses
bytecode; memory cap through mlua's memory limit; CPU budget per tick through an instruction-count
hook. Capabilities are checked in host functions ([ADR-0007](0007-security.md)).

## Consequences
- Details in [scripting.md](../scripting.md). A later wasmtime host is a second backend on the same WIT.
- Lua VM bugs remain a risk (R9); mitigated by fuzzing host functions and tracking Lua patch releases.

## Alternatives rejected
- LuaJIT: Lua 5.1 semantics, FFI is a sandbox hole, different from FiveM's Lua 5.4.
- Hand-written bindings: API drifts between Lua, stubs and docs.
- wasmtime first: slower path to the FiveM-familiar experience.
