# Fuzz targets for host functions and the loader

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/security, type/test, status/provisional
- Size: S
- Depends on: M6-005, M6-020, M6-022
- Budget: none

## Context

R9 is "Lua sandbox escape", and the mitigation the plan commits to is fuzzing the host boundary, not
promising it is safe ([risks.md](../risks.md),
[security.md](../security.md#81-the-lua-sandbox-and-host-function-fuzzing-r9)). Two targets: every host
function with arbitrary argument lists and the capability granted, and the loader with arbitrary text
chunks. This is work-order step 23 of [scripting.md](../scripting.md#5-work-order) and security work-order
step 16 merged, because they are the same hit: one crate, two targets, one CI job.

## Scope

- Fuzz targets 5 `lua_chunk` and 6 `host_function` per [security.md](../security.md#6-tests): arbitrary
  text chunks into `load`; arbitrary argument lists into a real Lua state with the capability granted.
- The four surfaces step 23 names as the R9 mitigation: Lua argument conversion, state-bag keys and values,
  event payload decode, and `load`'s refusal path.
- A corpus seeded from the existing test fixtures (the §2.4 conversion table, the state-bag caps, the
  schema fixtures).
- The CI job: a 60 s budget per PR and a 300 s weekly run, the separate workspace that
  cargo-fuzz's nightly need forces ([security.md](../security.md#6-tests)).
- The patch-release tracking note in `sixm-scripting`'s crate doc: the vendored Lua pin and where it is
  recorded ([security.md](../security.md#81-the-lua-sandbox-and-host-function-fuzzing-r9) item 4).

## Out of scope

- Targets 1-4 and 7 (`token_decode`, `ticket_decode`, `event_payload`, `manifest_parse`, `ui_bridge`): M3,
  M6-003 and M7-009 own them.
- Fixing what the fuzzer finds beyond the sandbox reach; a real Lua CVE is a security release
  ([security.md](../security.md#53-capabilities) and R9).
- Performance or correctness fuzzing of the scheduler: not a security surface.

## Acceptance criteria

- `cargo fuzz run host_function` and `cargo fuzz run lua_chunk` each run 100 000 executions clean in CI,
  and the job logs the target name, the corpus size and the seed.
- The five assertions of [security.md](../security.md#6-tests) hold under fuzzing: no panic, no `mlua` error
  crossing the FFI unsafely, no write outside the package store root, no Lua call produced from a fuzzed
  payload, and no chunk name escaping the resource prefix.
- A deliberately broken argument converter (a throwaway commit) makes `host_function` fail within the
  60 s pull request budget, quoted in the pull request as proof the target bites.
- The nightly job exists in `.github/workflows/` and its first scheduled run is green, linked in the issue.
- `sixm-scripting`'s crate doc names the vendored Lua version and the place a patch bump is recorded.

## Notes / references

- Spikes that can change this issue: M1-010. It fixes the `mlua` pin and the Lua patch release, so the
  corpus and the crash triage start from a known version; if the pin changes, the targets are re-run before
  the issue closes.
- Budget: none. The targets run out of process under cargo-fuzz.
- Path note: [security.md](../security.md#1-crates-and-modules) shows a `fuzz/` directory for
  `sixm-security` and `sixm-resources` in their module trees, and
  [scripting.md](../scripting.md#1-crates-and-modules) shows none for `sixm-scripting`. The scripting crate
  therefore has no planned `fuzz/` path — open question for the owner, with the two candidates being
  `crates/core/scripting/fuzz/` by symmetry or one workspace-wide fuzz crate.
- Dependency note: step 23 depends on steps 4 and 8, so M6-005 (sandbox, budget) and M6-022 (schema
  decode). M6-020 is added because the generated glue is the surface being fuzzed; without it there is no
  host function to call.
