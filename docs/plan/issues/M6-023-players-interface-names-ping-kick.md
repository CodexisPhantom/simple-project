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
  `GetPlayerPing`, `KickPlayer`, in `apps/server/src/api.rs` over the sessions the simulation knows and the round trip
  `sixm-net` measures.
- The capability split: reads behind `players.read`, `KickPlayer` behind `players.admin` (denied by
  default, so an ungranted script gets a capability error rather than a silent no-op).
- The player id type: `player-id` as the session's server-assigned id, stable for the session.

## Out of scope

- `GetPlayerRoutingBucket` and `SetPlayerRoutingBucket`: M6-009, which owns buckets and their effect on
  interest management.
- The wire side of a kick (a disconnect reason the client sees) beyond the call `sixm-net` already has:
  M3's session lifecycle.
- Player names from services, or any account identity: M8.
- The `players.wit` declaration and its capability lines: M6-001.

## Acceptance criteria

- `cargo test -p sixm-server --test players_api` asserts
  `GetPlayers` returns the connected ids in the order they came, `GetPlayerName` of a disconnected id is a host
  error rather than `nil`, and `GetPlayerPing` reports the session's measured ping.
- Two scripts, one granted `players.admin` and one not: the ungranted one calling `KickPlayer` gets a
  capability error naming the grant, and the player stays connected; asserted there with a client over
  `sixm-net`.
- A kick disconnects the client: it gets close code `0x24` with the words of the script, the others hear
  that it was kicked, and it is gone from a later `GetPlayers`.
- `cargo xtask codegen --check` green: the implemented methods match the generated trait exactly, so a WIT
  change without an implementation fails the build.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none.
- Budget: none — every function is a table lookup or one field read inside the resource's slice, measured
  by `lua/host_call` (M6-005) and counted by the profiler (M6-013).
- `GetPlayerPing` is the smoothed round trip of the QUIC connection, read once per second.
