# ADR-0033: Player permissions are ACEs, separate from resource capabilities

## Status
Accepted

## Context
Capabilities ([ADR-0007](0007-security.md)) are granted per *resource* in `server.cfg`
(`grant <resource> <capability>`). They decide what a script may do, not which *player* may ask it
to. Nothing decided who may run a restricted chat command (FiveM's `kick` shape): the
`command.<name>` grant says a resource may handle restricted commands, but any connected player
could then invoke one. FiveM answers this with ACEs and principals (`add_ace`, `add_principal`,
`IsPlayerAceAllowed`), which SixM otherwise lacks.

## Decision
A minimal ACE model in M6 (issue M6-029, design in
[scripting.md](../scripting.md#108-player-permissions-a-minimal-ace-model)):

- Principals are `identifier:<type>:<value>` and `group:<name>`; `server.cfg` gains
  `add_ace <principal> <ace> allow|deny` and `add_principal <subject> <group>` lines. Membership
  is transitive and resolved once per session at admission.
- Default deny; an explicit `deny` for any held principal wins over every `allow`.
- Identifiers come from the authenticated session: `identifier:account:<u128>` from the session
  token in licensed mode, `identifier:dev:<name>` in developer/offline mode (spoofable by design,
  stated at boot, never a licensed-mode boundary). No automatic group membership in any mode.
- `IsPlayerAceAllowed(player, ace)` is a server-side host function (`players.read`). A restricted
  command from a player source requires the resource's `command.<name>` grant **and** the player's
  ACE. The console source (operator at the server) always passes the ACE check.
- ACEs are not capabilities: they never enter `CapabilitySet` or `capabilities.toml`. Evaluation
  lives in `sixm-security::ace`; grammar in `sixm-resources::config`.

## Consequences
- Two independent grants gate a restricted command: operator→resource and operator→player. Either
  alone is insufficient, which is the point — a resource author cannot mint player permissions,
  and a player permission cannot make an undeclared handler exist.
- `server.cfg` ACE changes need a restart in v1 (config is parsed once at boot, like grants).
- Dev-mode ACE lines are convenience only; documentation and the boot log must keep saying so,
  or operators will mistake a spoofable name for a boundary.

## Alternatives rejected
- Reusing `command.<name>` as the player check: conflates "this resource may handle kick" with
  "this player may kick"; one grant line would silently do both jobs.
- Per-player grant lines in the manifest: the manifest is publisher-supplied data; player
  permissions are operator policy and belong in `server.cfg` only.
- A deny-free allow-list (FiveM also has explicit allows only in the common case): a broad group
  allow with one refused player is the standard operator need; deny-wins is one rule, not two.
