# `sixm` CLI: scaffold, dev server, lint, pack and sign

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/cli, type/feature, status/provisional
- Size: M
- Depends on: M6-003, M6-004, M6-026
- Budget: none

## Context

The `sixm` binary is the resource author's entry point: `new`, `dev`, `lint`, `pack`, `sign`, `types`, and
`resmon`, each a thin call into a crate because apps hold no logic (`00-context.md` §5.3 rule 6). It is D18
item 8 ([ADR-0018](../decisions/0018-scripting-experience.md)) and the M6 exit criterion's exported
profiler output. This is work-order step 18, with the logic in `sixm-resources` and `sixm-scripting`
([scripting.md](../scripting.md#78-the-sixm-cli)).

## Scope

- `apps/cli/src/main.rs`, `command.rs`: clap parse, dispatch, exit codes.
- `apps/cli/src/command/new.rs` and `crates/core/resources/src/scaffold.rs`: the `basic`, `server` and `ui`
  templates — `resource.toml`, two scripts, the manifest-typed stub, `.luarc.json`, a `tests/` file.
- `apps/cli/src/command/dev.rs`: developer-mode server start, watching, hot reload, `resmon` printing.
- `apps/cli/src/command/lint.rs` and `crates/core/resources/src/lint.rs`: manifest validation, event name
  namespacing, capability plausibility, undeclared file reads, unused declared events, script syntax.
- `apps/cli/src/command/pack.rs` and `crates/core/resources/src/bundle.rs`: the canonical `.sixm` archive,
  digest, read and write.
- `apps/cli/src/command/types.rs`: installs `types/lua/sixm-api.lua` and the resource stub into the editor
  config.
- `apps/cli/src/command/resmon.rs`: calls M6-013's NDJSON printer.

## Out of scope

- `sixm sign`'s crypto and the trust store: M6-026. The command is wired here, the verification is there.
- `sixm test` and the headless runner: M7-011, moved from M6 by work-order step 21
  ([scripting.md](../scripting.md#5-work-order)). The `Command::Test` variant lands with that issue.
- The DAP debugger client: Later, work-order step 22.
- Generating the stubs: M6-020. This issue installs them.
- `full_moon` as the Lua parser: a candidate, not adopted here (below).

## Acceptance criteria

- `cargo test -p sixm-resources --test scaffold` renders all three templates, and each rendered resource
  passes `validate` and the manifest-only lint checks.
- `cargo test -p sixm-resources --test pack_round_trip` packs a package, reads it back through
  `load_archive`, and asserts the digest matches; a tampered byte in the archive fails with the two
  digests in the message.
- `cargo xtask` style end-to-end, quoted in the pull request: `sixm new demo`, `sixm lint demo` (clean),
  `sixm pack demo -o demo.sixm`, `sixm sign demo.sixm -k key` (crypto from M6-026), `sixm types demo`,
  each exit code 0, and `sixm lint` non-zero on a fixture with an unknown manifest key.
- `sixm dev` starts a developer-mode server, reloads a project file it touched, and prints a `resmon` line
  within 1 s of the reload.
- Pack of a 1 MB package stays <= 50 ms ([scripting.md](../scripting.md#6-tests-and-benchmarks) step 18).
- `apps/cli` contains no logic worth a test: a review check that every command body is a crate call, and
  `cargo xtask layering` green.

## Notes / references

- Spikes that can change this issue: none.
- Budget: none — the CLI is a developer tool; the pack figure is asserted because it is in the plan's test
  table.
- Open question: `sixm lint`'s script-syntax check needs a Lua parser (candidate `full_moon`). The plan
  says that if it cannot parse the 5.4 constructs we use, lint keeps the manifest-only checks and the
  parser becomes a spike ([scripting.md](../scripting.md#78-the-sixm-cli)). This issue ships lint without
  syntax checking unless the candidate is proven in the same pull request.
- Open question: `sixm lint` is also asked for script warnings ("undeclared file reads") which need the
  parsed chunk. Assumed manifest-only in v1, as above.
- No bench file is named for `sixm-resources`; the 50 ms pack figure is asserted in the integration test.
