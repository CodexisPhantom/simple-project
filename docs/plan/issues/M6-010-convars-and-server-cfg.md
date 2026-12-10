# Convars and `server.cfg`

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/resources, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-019, M6-003
- Budget: none

## Context

`server.cfg` is line-oriented and parsed once: `ensure`, `start`, `stop`, `restart`, `set`, `setr`,
`grant`, `revoke`, `add_ace`, `add_principal` (§10.8, evaluation is M6-029), `sv_*` settings and
comments, with an unknown directive failing the boot instead of
being ignored ([scripting.md](../scripting.md#106-convars-and-servercfg),
[scripting.md](../scripting.md#6-fivem-concepts-kept)). Convars are the operator's surface: `set` never
leaves the process, `setr` is replicated and needs `convar.write`, and a convar marked secret is readable
by no client script. This issue has no row of its own in the scripting work order — it is milestone-list
item 10, and its two halves (the cfg grammar and the Lua convar view) are what `grant`/`revoke` and the
lifecycle both depend on.

## Scope

- `crates/core/resources/src/config.rs`: `parse_server_cfg`, `ServerConfig`, `ConvarSet`, `secrets`,
  `ensures`, directives with a line number on every error, `deny_unknown_fields`-equivalent behaviour for
  an unknown directive.
- `crates/core/resources/src/manifest/limits.rs` interaction: a `[limits]` raise needs an operator grant,
  checked here.
- `crates/core/scripting/src/convar.rs`: the read view a script sees (public convars, its own `setr`
  values, everything with `convar.read`), `GetConvar`, `GetConvarInt`, `SetConvar`,
  `SetConvarReplicated`, and the `*_secret` / `secret` refusal that never replicates.
- The `sv_trusted_key` trust-store lines are parsed here and consumed by M6-026.
- `crates/core/resources/tests/`: cfg fixtures — a valid file, one unknown directive, one bad line
  number case, one grant/revoke pair, one `add_ace`/`add_principal` pair (grammar and principal/ACE
  string shape only; resolution is M6-029).

## Out of scope

- The capability names and the effective set: M6-019. This issue only parses the lines.
- Signature verification against the trust store: M6-026.
- Console `set`/`setr` commands at runtime: the console is M3-011, wired to this crate's setter.
- Replicated delivery of `setr` values to clients over the wire: the event/reliable-message layer of
  M6-007 plus `sixm-proto`; only the local set and the refusal rules are here.

## Acceptance criteria

- `cargo test -p sixm-resources config::` parses the valid fixture into the expected `ServerConfig` and
  fails each invalid one with the directive and the line number.
- An unknown directive fails the boot: an in-process server test
  (`cargo test -p sixm-server --test server_cfg_boot`) starts a server with a typo'd directive and asserts
  exit non-zero with the line.
- `cargo test -p sixm-scripting --test convars` asserts a script reads a public convar without a grant, a
  secret convar is invisible to it (`GetConvar` returns `nil`, not the value), `SetConvar` without
  `convar.write` is a capability error, and `SetConvarReplicated` with the grant marks the value
  replicable while a `*_secret` name stays local.
- A `[limits]` request above the operator's cap fails at start with the cap in the message, not at the
  first allocation.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo xtask layering` green.

## Notes / references

- Spikes that can change this issue: none.
- Budget: none — the cfg is parsed once at boot and a convar read is a table lookup inside the resource's
  slice, measured by `lua/host_call` (M6-005) like every other host function.
- Open question: whether `sv_trusted_key` belongs to `sixm-resources::config` or to `trust.rs`
  (M6-026). [security.md](../security.md#1-crates-and-modules) puts the policy in `trust.rs` and
  [scripting.md](../scripting.md#3-data) writes the line into `server.cfg`; the split assumed here is
  grammar in `config.rs`, meaning in `trust.rs`.
- Open question: the plan says a convar whose name matches `*_secret` is never replicated and that
  `server.cfg` can also mark one with `secret`; the `secret` line is not in the directive list of
  [scripting.md](../scripting.md#106-convars-and-servercfg) step 1. Treated as a directive here, flagged
  for the owner.
