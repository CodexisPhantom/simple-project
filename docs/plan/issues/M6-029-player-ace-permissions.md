# Player permissions: minimal ACE model (`add_ace`, `IsPlayerAceAllowed`)

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/security, area/resources, area/scripting, type/feature, status/provisional
- Size: M
- Depends on: M6-019 (capability module), M6-010 (server.cfg grammar), M6-008 (commands)
- Budget: none (set membership over a session-resolved set)

## Context

Capabilities are per *resource* ([scripting.md](../scripting.md#5-capabilities)): the
`command.<name>` grant lets a resource *handle* a restricted command, but nothing decided which
*player* may *run* one — any connected player could type `kick`. FiveM's answer is ACEs and
principals. This issue adds the minimal model of
[scripting.md](../scripting.md#108-player-permissions-a-minimal-ace-model), decided in
[ADR-0033](../decisions/0033-player-permissions-ace.md). It also adds `IsPlayerAceAllowed` to the
`players` interface, so resources can gate their own sensitive events the same way.

## Scope

- `crates/core/security/src/ace.rs`: principal parsing (`identifier:<type>:<value>`,
  `group:<name>`), `add_ace`/`add_principal` rule model, transitive membership resolution with a
  visited set (cycles resolve, never hang), and the per-session effective set: default deny, any
  explicit `deny` wins over every `allow`. Resolved once at admission from the session's
  identifier; stored on the session, not recomputed per check.
- `crates/core/resources/src/config.rs` (M6-010's file, extended here): grammar for
  `add_ace <principal> <ace> allow|deny` and `add_principal <subject> <group>` in `server.cfg`,
  line-numbered errors like every other directive. ACE changes apply at boot (restart needed in
  v1, stated in the boot log).
- Identifier sources: `identifier:account:<u128>` from the verified session token in licensed
  mode; `identifier:dev:<name>` in developer/offline mode, with the one-time boot warning that it
  is spoofable and not a security boundary. No automatic group membership in any mode.
- `players.is-player-ace-allowed` in WIT (server world, `players.read`) and its `ServerApi`
  implementation over the session's effective set.
- The restricted-command gate: in `command.rs`'s dispatch (M6-008), a player-source restricted
  command additionally requires `IsPlayerAceAllowed(source, "command.<name>")`. Source is
  attributed by the session layer. Console source (`none`) bypasses the ACE check. A player
  refusal is counted (`sixm_server_commands_denied_total`), logged at most once per second, and an
  error for the chat resource, which answers its player.

## Out of scope

- ACEs outside commands are not enforced by the platform: a resource gating its own net event
  calls `IsPlayerAceAllowed` itself (that is the point of exposing it). The platform enforces
  only the restricted-command path.
- Runtime `add_ace` from the console or a script, and cfg reload without restart: Later if missed.
- Group administration UI, web panels, per-player ACE editing: operator edits `server.cfg`.
- Anything in `CapabilitySet`: ACEs are player permissions, not resource capabilities (ADR-0033).

## Acceptance criteria

- `cargo test -p sixm-security --test ace`: default deny (empty set allows nothing); allow via
  direct principal and via transitive group membership; a `deny` beating an `allow` for the same
  ACE through a different group, in both file orders; a membership cycle (`a→b→a`) resolves to a
  finite set; a malformed principal or ACE line is a parse error naming the line.
- `cargo test -p sixm-resources config::` parses the §10.8 fixture (`add_ace`, `add_principal`,
  one deny) into the expected rules and fails a typo'd directive with its line number.
- End to end (`cargo test -p sixm-server --test command_chat`): a client whose dev identifier holds `command.kick` (via a group) runs a
  restricted sample command; the same bot without the line is refused, counted, and stays
  connected; from the server console the same command runs with no ACE line at all. A second bot
  forged to claim the first bot's identifier through a client payload still resolves to its own
  session identifier (source attribution cannot be spoofed by payload).
- `IsPlayerAceAllowed` from a script: allowed ace → `true`, denied ace → `false`, a player id
  that is not connected → host error, not `false`. Without `players.read` → capability error.
- `cargo xtask codegen --check` green: no ACE name appears in `capabilities.toml` or the generated
  `Capability` enum (asserted by the codegen validator rejecting an unlisted function, quoted in
  the pull request).

## Notes / references

- Spikes that can change this issue: none.
- Identifiers depend on admission (M3-005/security.md §2): licensed sessions carry
  `SessionClaims.account`; dev auth carries a name. If offline mode gains a distinct identifier
  type later, it slots into the same `identifier:<type>:` shape; v1 uses `dev` for both named
  modes so cfg files do not fork.
- Request to the security owner: [security.md](../security.md#1-crates-and-modules) lists no
  `ace` module. Add `ace.rs` beside `capability.rs` there (exact text in the scripting agent's
  report); this issue creates the module either way and the docs catch up.
- The boot warning for dev identifiers is load-bearing wording: without it, a dev-mode operator
  reasonably believes `identifier:dev:<name>` lines protect a public server. The test asserts the
  line is emitted once when any dev ACE rule exists.
