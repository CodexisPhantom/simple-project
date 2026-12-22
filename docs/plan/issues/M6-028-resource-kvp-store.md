# Server-side per-resource KVP store (`SetResourceKvp` and friends)

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/resources, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-001 (kvp.wit), M6-019 (capabilities), M6-020 (glue), M6-004 (lifecycle)
- Budget: none (renames off the tick thread, rate-capped)

## Context

Resources need durable storage across restarts (ban lists, settings) and v1 had none: `io` is
removed from the sandbox ([scripting.md](../scripting.md#42-sandbox-the-exact-list)), there is no
database, and HTTP is absent in v1. FiveM's answer is the resource KVP store. This issue adds the
server-side store only — no client-side KVP in v1 (decided and justified in
[scripting.md](../scripting.md#107-per-resource-persistence-kvp-server-side-only): a client store
would be keyed by (server, resource) on the player's disk and needs its own cross-server quota
story; no M6 criterion needs it). HTTP (`PerformHttpRequest`) stays absent in v1 and is recorded
as Later in [ADR-0014](../decisions/0014-later-scope.md) by request to the foundation agent — see
Notes; nothing here depends on it.

## Scope

- `wit/api/kvp.wit` (server world only) and its `capabilities.toml` lines: `kvp.read` for get,
  `kvp.write` for set/delete. `kvp.read`/`kvp.write` join the capability enum (M6-019).
- `crates/core/resources/src/kvp.rs`: the store. Root `<server-data-dir>/kvp/<resource>/`, one
  file per key named by the key's SHA-256 hex; a write goes to a temporary file in the same
  directory, then renames over the target (old-or-new after a crash, never torn), without waiting for
  the disk. A checksum tells a file that a power cut tore. Values are read one by one when asked for;
  a thread of the store writes them in the order of the calls. Resource name validated
  (§8 of scripting.md) before it becomes a directory name.
- `apps/server/src/api.rs`: `Kvp` over the store. The Lua side is generated (M6-020).
- Quotas (§10.7): key ≤ 128 bytes UTF-8; value ≤ 64 KiB string; 1,024 keys and 16 MiB per
  resource; 256 MiB across all resources; 60 writes/s per resource. Over-any-cap is a host error
  naming the cap.
- `sixm kvp delete <resource>`: removes one resource's KVP directory on operator request
  (`KvpStore::clear`; the command itself comes with the CLI, M6-015). Uninstall alone does not delete.

## Out of scope

- Client-side KVP: rejected for v1 (above). Server-side state for a player travels as state bags
  or events.
- Cross-resource reads: no resource argument exists. Sharing is through `exports` (M6-008).
- Non-string values, TTL, transactions across keys: v1 stores strings, one key at a time,
  atomically per key. A resource needing structure encodes it in the string.
- HTTP fetch capability: Later ([ADR-0014](../decisions/0014-later-scope.md)), behind a capability
  with an allowlist. Requested there by the scripting route; not this issue.

## Acceptance criteria

- `cargo test -p sixm-resources --test kvp` covers each quota boundary (key length, value size,
  key count, per-resource bytes, server total) with the error naming the cap; a key with `/`,
  `..` or non-UTF-8 bytes never escapes the resource directory.
- Durability: set a key, drop the store without closing cleanly (simulated crash mid-write:
  temporary file left behind), reopen — the key holds the old or the new value, never a torn one,
  and the orphan temporary file is ignored or cleaned, asserted either way.
- Scope isolation: resource A's script cannot name B's store (there is no parameter to abuse);
  A's `GetResourceKvp` of a key only B set returns `nil`.
- Capability: a resource without `kvp.write` gets a capability error on set; with `kvp.read` only, get works and set still fails (security.md flow E shape).
- Restart survival end to end (`cargo test -p sixm-server --test kvp_restart`): a script sets a value,
  the server restarts the resource,
  a script reads the value back (also asserted in the M6-025 exit run).
- `cargo xtask codegen --check` green with `kvp.wit` in the server world only: a client-world
  build has no `kvp` globals.

## Notes / references

- Spikes that can change this issue: none.
- Quota derivations (all initial, tune in M6): 64 KiB value = the UI bridge's 64 KiB message cap
  order of magnitude, so a value can cross to a client through existing paths; 16 MiB per resource
  = 1,024 keys × a 16 KiB average value, and half the 32 MiB client scripting total is the wrong
  comparison — this is server disk, so the binding derivation is "a ban list and settings, not a
  database": past 16 MiB a resource wants a real store (Later). 60 writes/s bounds rename storms
  at one per 16 ms, still far above settings-write rates.
- Request to the foundation agent (ADR-0014 owner): add one line to
  [ADR-0014](../decisions/0014-later-scope.md) — "script HTTP fetch (`PerformHttpRequest`): Later,
  behind an `http.request` capability with an operator allowlist; absent in v1 (network path
  unverified under a layer, R3)". Scripting.md §6 already records the absence; the ADR is the
  list that must name it.
- `kvp.read` and `kvp.write` are capabilities in `CapabilitySet` (M6-019); [security.md](../security.md#2-public-interfaces)
  counts them.
