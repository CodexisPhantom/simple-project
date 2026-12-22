# Resource developer guide

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, type/docs, status/provisional
- Size: M
- Depends on: M6-015 (CLI), M6-020 (stubs), M6-026 (signing), M6-027, M6-028, M6-029
- Budget: none

## Context

A FiveM developer should go from clone to a running, signed resource without reading the whole
plan. The pieces exist as issues and generated docs — `sixm new`/`lint`/`pack`/`sign` (M6-015),
Luau definitions (M6-020), `docs/api/*.md` generated from WIT — but no single hand-written guide ties
them together, and generated API reference is not a tutorial. This issue writes that guide in
`docs/`, hand-written where judgment is needed and linking generated material where it is not.

## Scope

- `docs/guide/resource-developer-guide.md`: the narrative path —
  1. getting started: `sixm new`, install the editor stubs, `sixm dev`, hot reload;
  2. the manifest: `resource.toml` field by field, with the §8 `phone` example annotated;
  3. scripts: shared/client/server split, `CreateThread`/`Wait`, errors with
     `resource:file:line`, `sixm test`;
  4. events, exports and commands: declaring schemas, calling exports, typed arguments,
     restricted commands and the `command.<name>` + player ACE rules (§10.8);
  5. the security model as a resource author feels it: capabilities (declare, operator grants,
     what a denial looks like), the sandbox limits that bite (memory/CPU caps, no `io`, payload
     caps), and state bags vs KVP (when each; KVP is server-side only, §10.7);
  6. shipping: `sixm lint`, `sixm pack`, `sixm sign`, the operator trust store, and what happens
     on the client at join (M6-027: fetch, verify, cache — and why a tampered package fails);
  7. a UI page pointer: `ui_page`, typed callbacks, and a link to [ui.md](../ui.md) rather than a
     second UI manual.
- Every code snippet in the guide is a file that compiles or runs as written: snippets live as
  real files under `docs/guide/examples/` (a minimal resource, the phone example's manifest) so
  CI can `sixm lint` and `sixm pack` them, instead of prose-only code fences that rot.
- Links, not copies: generated `docs/api/*.md` and `types/luau/*.d.luau` are referenced by
  path; the guide never restates a function signature that codegen owns.

## Out of scope

- The generated API reference itself: M6-020's `docs/api/` output. This guide links to it.
- The CLI implementations behind the commands used: M6-015.
- A FiveM→SixM migration guide beyond the §6 table of scripting.md: the differences table is the
  source; the guide explains the three differences a porter feels first (declared events,
  capabilities, no client-side KVP/HTTP) and links the table.
- Video, screenshots beyond one terminal transcript: install docs are the launcher's.

## Acceptance criteria

- `docs/guide/resource-developer-guide.md` exists with the seven sections above, and a reader
  following only it (plus linked generated docs) can scaffold, test, pack and sign the example
  resource — asserted by running the guide's own commands in CI against
  `docs/guide/examples/`.
- `sixm lint` and `sixm pack` pass on every example file in `docs/guide/examples/` in CI; a
  deliberate error in an example (undeclared event) fails lint with the message the guide quotes.
- No function signature is restated: a check greps the guide for generated function names and
  finds only links and prose mentions, quoted in the pull request.
- The security sections match the shipped behaviour word for word on the load-bearing points:
  capabilities deny by default with the paste-able `grant` line; KVP is server-side only;
  restricted commands need both grants; a downloaded package that fails its hash does not run.
  Each claim carries a link to its section of [scripting.md](../scripting.md) (or M6-027/028/029
  where the detail lives there), not a paraphrase that can drift.
- `cargo xtask codegen --check` stays green: the guide distinguishes hand-written files from
  generated ones in its first paragraph, so a contributor does not edit generated docs.

## Notes / references

- Spikes that can change this issue: none. Depends on M6-027/028/029 landing first so the guide
  describes the shipped join path, the store and ACE rather than the plan's intentions.
- Placement decided here: `docs/guide/`, beside (not inside) `docs/plan/`, because the guide is
  shipped product documentation, not plan material. The integrator adds it to the docs index if
  one exists outside the plan.
- Size note: M, not S — the examples must run, and the security-model section is the part readers
  copy behaviour from, so it is written against the tests of M6-027/028/029, not from memory.
