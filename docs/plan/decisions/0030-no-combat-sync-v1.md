# ADR-0030: No combat synchronization in v1

## Status
Accepted

## Context
Weapons, damage and death are the largest unsolved sync surface: hit validation needs server
authority over events the game simulates client-side, plus lag compensation, weapon state and
death/respawn rules. None of that is in the D1 MVP scope. Source: `docs/bootstrap/00-context.md` D1,
D14; [networking.md](../networking.md) §5.3 (health field), §7.3.

## Decision
- v1 syncs no combat. Health is a cosmetic display value: the owning client reports it, the server
  stores and forwards it, and nothing gameplay-facing may consume another player's health.
- Damage from other players is disabled client-side in v1; a local player cannot be killed by
  remote-player damage, and death shown to observers is the owner's reported state only.
- Full combat sync (weapons, damage events, death/respawn authority) is Later, as L9 in
  [ADR-0014](0014-later-scope.md).

## Consequences
- The ped `health` field (8 bits) and `dead` movement/flags stay on the wire for animation and
  state display; they carry no authority.
- Anti-cheat remains Later (L3); nothing in v1 pretends a cosmetic health value is validated.
- Server scripts in v1 cannot rely on replicated damage; local script effects stay local
  ([networking.md §7.7](../networking.md#77-replication-rule-for-script-spawned-entities)).

## Alternatives rejected
- Trusting client-reported damage: any player could kill any other at will.
- Partial sync (damage without weapons/death rules): the same authority problem, half the game.
