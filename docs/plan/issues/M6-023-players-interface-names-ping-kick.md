# `players` interface: list, names, ping, kick

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/scripting, area/net, type/feature, status/provisional
- Size: S
- Depends on: M6-019, M6-020
- Budget: none

## Context

A server script needs the player list, a name, a ping, and the ability to kick: the `players` interface of
[scripting.md](../scripting.md#23-interfaces-at-a-glance), behind `players.read` and `players.admin`
([scripting.md](../scripting.md#5-capabilities)). The routing-bucket functions of the same interface land
with M6-009, which owns the bucket partition; the read side and `KickPlayer` have no home otherwise, and
the frozen M6 list has no players issue. The interface itself is declared in M6-001 and its glue generated
by M6-020, so this issue is the server-side implementation behind `ServerApi`.

## Scope

- The `players` implementation behind the generated `ServerApi`: `GetPlayers`, `GetPlayerName`,
  `GetPlayerPing`, `KickPlayer`, each over `sixm-world`'s player table and the session's ping.
- The capability split: reads behind `players.read`, `KickPlayer` behind `players.admin` (denied by
  default, so an ungranted script gets a capability error rather than a silent no-op).
- The player id type: `player-id` as the session's server-assigned id, stable for the session.
- `crates/core/scripting/src/host.rs`: the hosted implementation the generated glue calls, with the
  profiler's per-call counters.

## Out of scope

- `GetPlayerRoutingBucket` and `SetPlayerRoutingBucket`: M6-009, which owns buckets and their effect on
  interest management.
- The wire side of a kick (a disconnect reason the client sees) beyond the call `sixm-net` already has:
  M3's session lifecycle.
- Player names from services, or any account identity: M8.
- The `players.wit` declaration and its capability lines: M6-001.

## Acceptance criteria

- `cargo test -p sixm-world players::` plus `cargo test -p sixm-scripting --test players_api` assert
  `GetPlayers` returns the connected ids in a stable order, `GetPlayerName` of a disconnected id is a host
  error rather than `nil`, and `GetPlayerPing` reports the session's measured ping.
- Two scripts, one granted `players.admin` and one not: the ungranted one calling `KickPlayer` gets a
  capability error naming the grant to paste, and the player stays connected; asserted in an integration
  test with a `sixm-bot` client.
- A kick disconnects the bot: the `sixm-bot` scenario observes the disconnect reason and the client is gone
  from a later `GetPlayers`.
- `cargo xtask codegen --check` green: the implemented methods match the generated trait exactly, so a WIT
  change without an implementation fails the build.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none.
- Budget: none — every function is a table lookup or one field read inside the resource's slice, measured
  by `lua/host_call` (M6-005) and counted by the profiler (M6-013).
- `GetPlayerPing` needs a ping figure the session already measures; if `sixm-net` does not expose one, the
  function returns the last known value and the gap is recorded — open question, since neither plan names
  a ping source.
- Size note: 4 functions over existing tables is a day. If `sixm-world`'s player table does not yet expose
  a stable session ordering, the ordering decision belongs here and could push this to M.
