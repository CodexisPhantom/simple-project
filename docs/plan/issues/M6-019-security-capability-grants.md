# `sixm-security::capability`: `Capability`, `CapabilitySet`, `grant`/`revoke`

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/security, type/feature, status/provisional
- Size: M
- Depends on: M6-002
- Budget: none

## Context

Deny by default, checked inside the generated host function rather than in a Lua wrapper, so a new WIT
function cannot exist without a capability tag: `cargo xtask codegen` fails otherwise
([security.md](../security.md#53-capabilities)). The effective set is `requested ∩ granted`, computed at
load, and a requested capability with no grant fails the start while printing the exact `grant` line to
paste. This is scripting work-order step 2, which has no home among the frozen M6 titles, merged with
security work-order step 12 (the module plus the generated enum). The enum generation is M6-002's; this
issue owns the module, the set arithmetic and the parsing.

## Scope

- `crates/core/security/src/capability.rs`: `Capability` re-exported from `generated/capability.rs`,
  `parse`, `as_str`, `CapabilitySet` (capability bits plus per-command grants),
  `effective(declared, granted)`, `grants`, `check`, `grants_command`.
- `CapabilitySet` carrying the per-command grants of [scripting.md](../scripting.md#5-capabilities)
  (`command.<name>`) and the prioritised grant sources: `server.cfg` first, then the developer-mode
  auto-grant of declared capabilities, then the built-in defaults of the §5 table.
- The missing-capability error: the whole missing list, not the first item, plus the ready-to-paste
  `grant` lines the console prints.
- `crates/core/security/tests/capability.rs`: round trip per capability, deny by default, unknown name,
  and `effective()` failing closed in both directions.
- `crates/core/security/src/generated/capability.rs` is consumed here, not edited.

## Out of scope

- Generating the enum and the codegen failure for an unannotated WIT function: M6-002.
- The generated glue's `capability.check(CAP)` prefix in every host function: M6-020, and the audit hook
  is `sixm-security::audit`'s (M3).
- Parsing `grant`/`revoke` lines out of `server.cfg` text: M6-010. This issue defines `GrantRule`'s
  meaning, M6-010 owns the grammar of the file it comes from.
- Developer-mode admission and the 8-player cap: M3-005.

## Acceptance criteria

- `cargo test -p sixm-security --test capability` asserts `Capability::parse` round trips every name of
  [scripting.md](../scripting.md#5-capabilities), that an unknown name fails with the name in the message,
  and that an empty set grants nothing.
- `effective()` fails closed both ways: a declared-but-not-granted capability is an error listing every
  missing name; a granted-but-not-declared capability is accepted and reported as a lint warning input
  (asserted as a value, the warning itself is M6-015's).
- A `grant phone game.spawn` line on a started resource makes `game.spawn` allowed and a `revoke` line
  after it denies again: an integration test through the lifecycle start (M6-004) with the developer-mode
  auto-grant path and the `server.cfg` path each exercised.
- `command.kick` is granted by name: `grants_command("kick")` is true only when that exact grant exists,
  and `command.kickx` does not satisfy it.
- `cargo xtask codegen --check` stays green with the enum derived from `wit/capabilities.toml`, and a WIT
  function added without a capability line fails in M6-002's validator, quoted in the pull request.

## Notes / references

- Spikes that can change this issue: none.
- Budget: none — a capability check is a bit test inside the generated function, measured by the
  `lua/host_call` bench of M6-005.
- Deviation from the work order, recorded on purpose: step 2's "Depends on" is empty, but the enum is
  generated from `wit/capabilities.toml` by the generator
  ([scripting.md](../scripting.md#32-outputs)), so this issue depends on M6-002. Nothing else in the order
  moves, since steps 1-4 are the batch that unblocks the rest.
- The type is `CapabilitySet` in both [security.md](../security.md#53-capabilities) and
  [scripting.md](../scripting.md#2-public-interfaces), because the manifest and `resource.toml` say "capability".
- Capability count: seventeen resource capabilities. `kvp.read` and `kvp.write` join the original
  fourteen for the KVP store ([scripting.md](../scripting.md#107-per-resource-persistence-kvp-server-side-only),
  M6-028), and `players.ban` joins in M8 ([M8-020](M8-020-per-server-ban-list.md)); all are generated from
  `wit/capabilities.toml`, so codegen is unaffected. This issue implements the M6 sixteen; M8-020 adds
  the enum member. security.md uses the same name (`CapabilitySet`) and count.
- Player ACEs (§10.8) are not capabilities: no ACE name enters `Capability`, `capabilities.toml` or
  `CapabilitySet`. M6-029 adds `sixm-security::ace` beside this module.
