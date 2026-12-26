# Security

Threat model and the controls that answer it. Decisions live in
[ADR-0007](decisions/0007-security.md) (client never trusted) and [ADR-0009](decisions/0009-server-licensing.md)
(licensing in the services, developer mode in the binary); this document does not restate them.
Token and ticket formats are defined here; the transport is [networking.md](networking.md), the
sandbox and capability list are [scripting.md](scripting.md), the origins and CSP are
[ui.md](ui.md), update signing is [launcher.md](launcher.md) and [ADR-0027](decisions/0027-release-signing.md).

The one sentence to keep in mind: **SixM is a system where a player's machine and a server
operator's machine run each other's code, and neither is trusted by the other.** The controls are
built around that symmetry.

> **Since [ADR-0041](decisions/0041-open-servers.md) there are no server licenses.** Where the text below still speaks
> of a license, a certificate, a licensed server or the limit of 8 players, that is history. "Developer mode" is only
> about resources now: `[resources] dev_mode` in `server.toml`.

## 1. Scope

In scope: the four attackers named in [B §1](../bootstrap/B-architecture.md) — malicious client,
malicious server, malicious resource, compromised central service — and the controls that stop each
from crossing a boundary. Also in scope: what a *fork* can do, because the code is public
([ADR-0004](decisions/0004-license.md)).

Out of scope for v1, and documented as accepted risk instead (§13):

- Anti-cheat in any form — player-versus-player fairness, wallhacks, aim assist, memory tampering
  on the player's own machine ([ADR-0014](decisions/0014-later-scope.md)).
- Integrity of the layer and of the game image. A player who patches `larp` or the game can do
  anything; we do not detect it.
- Denial of service at the network edge (volumetric floods, QUIC handshake floods at line rate).
  Hosting-level mitigation, not application design.
- Resource content policy. SixM signs who published a package, not that it is safe to run.
- Confidentiality of a player's IP address from the server they join. The server, and the server
  operator, see it; so does every other platform of this kind.

## 2. Assets and trust boundaries

| Asset | Where it lives | Compromise means |
|---|---|---|
| Account password hash | `sixm-services` database (argon2id) | account takeover at scale |
| Session token | launcher memory only (never the credential store — that holds the refresh token, §7.1) | act as that account against the services, for ≤ 15 min |
| Join ticket | session file, then one connection | join one server once, as one player |
| Refresh token | launcher's OS credential store | mint session tokens until revoked |
| Publisher signing key | the publisher's machine, offline | ship a malicious package under a trusted name |
| Update signing key | SixM release process, offline | ship a malicious client DLL to every player |
| Resource package bytes | server store, client cache | run code the publisher did not sign |
| The player's game process | the player's machine | read that player's memory and everything in that process |
| Server world state | the server | griefing one session; never other sessions |
| Server console and convars | the server | hold a server; read its secrets |

```mermaid
flowchart LR
  subgraph PM["Player machine - untrusted by the server"]
    LAUNCH["Launcher<br/>session token, pinned root key"]
    SESS[("Session file<br/>address + join ticket")]
    GAME["Game process<br/>client DLL + sixm-host"]
    LUAC["Lua states<br/>one per resource"]
    CEFR["CEF frames<br/>one origin per resource"]
    LAUNCH -- "writes, single use" --> SESS
    SESS -- "read once" --> GAME
    GAME --> LUAC
    GAME --> CEFR
  end
  subgraph SRV["Dedicated server - untrusted by clients"]
    SERVER["sixm-server"]
    LUAS["Lua states<br/>one per resource"]
    STORE[("Resource store<br/>verified packages")]
    STORE -- "signed, verified" --> SERVER
    SERVER --> LUAS
  end
  subgraph SVC["Central services"]
    AUTH["auth"]
    MASTER["Master list"]
    LIC["Licenses"]
  end
  GAME -- "QUIC + TLS 1.3: ticket, events, snapshots, packages" --> SERVER
  LAUNCH -- "HTTPS: login, ticket, update manifest" --> AUTH
  LAUNCH -- "HTTPS: server list, server fingerprint" --> MASTER
  SERVER -- "HTTPS: heartbeat, verification keys" --> MASTER
  SERVER -- "HTTPS: license check" --> LIC
```

Three boundaries, three different rules:

1. **Game process ↔ server (mutually untrusted).** Everything on the wire is attacker-controlled in
   both directions. Controls are protocol-level: typed schema-validated events, server authority,
   signed resources, no secrets in either direction.
2. **Launcher ↔ services (trusted, if the services are not compromised).** TLS to the services, plus
   the root-pinned update chain ([ADR-0027](decisions/0027-release-signing.md): only the offline root
   key is pinned; a root-signed release-key certificate chains to the manifest), so a compromised
   service cannot push a client DLL.
3. **Launcher ↔ game process (same user, semi-trusted).** The game process runs code chosen by the
   remote server, so it must not hold anything reusable. That is why the session token stays in the
   launcher and only a single-use ticket crosses into the game process (§7).

## 3. Trust model in one view

| Party | Trusted for | Never trusted for |
|---|---|---|
| Server | its own world state, its own resources, deciding ownership (D6) | anything a player sees, any player's identity claim |
| Client | simulating the entities it owns | positions, speeds, state changes, event contents, its own identity |
| Resource | nothing until it is granted a capability | Capabilities it did not declare, capabilities it declared but was not granted |
| Central services | issuing tokens and tickets, publishing the master list | signing resources, signing the client update, holding any server's private key |
| Launcher | acting as the user's agent toward the services | reading a client's game memory or a player's play |

### 3.1 STRIDE by component

The per-attacker sections below (§4–§9) are the detail; this table is the completeness check that
every component was asked all six questions. S/T/R/I/D/E = spoofing, tampering, repudiation,
information disclosure, denial of service, elevation of privilege. Cells name the controlling
section; empty phrasing is not used — "accepted" points at §13.

| Component | S | T | R | I | D | E |
|---|---|---|---|---|---|---|
| Launcher | forged services (§9, pinned keys); forged update (root-pinned chain, §9/§12) | tampered DLL/manifest refused (§12) | account actions attributable to `AccountId` (§9.1) | no credential in logs/reports (§7, M8-008) | services down ⇒ offline state, game unaffected (§4F) | game process gets ticket only (§7.2) |
| Game client / DLL | ticket replay (§7.2); identity claim refused (§4) | malformed snapshots fail decode, never panic (§8) | per-player audit, rate-limited (§3 Data) | server learns IP only (§13 accepted) | malformed input closes session, not process (§8) | sandbox escape ⇒ nothing reusable in process (§7.2, §8.1) |
| Game server | forged address/fingerprint pinned (§7.3, §6.4 services) | signed resources only on licensed servers (§10, §13) | operator actions in server log; bans audited (§4.1 services) | no other player's credential present (§7) | hostile client bounded by buckets (§5.1) | resource capabilities deny-by-default (§5.3) |
| Services: account/session | credential stuffing, enumeration (§9.1) | refresh reuse revokes chain (§7.1) | audit log (account id, reason; never secrets) | uniform errors, dummy hash (§9.1) | argon semaphore + buckets (services §8) | admin token scope: licenses only (§5 services) |
| Services: license/listing | forged heartbeat/cert (§6.4 services) | address inside signature (§6.4) | license issuance/revocation rows with reason | browse whitelist, no operator email (§7 services) | heartbeat flood: verify cheapest-first (services §8) | moderation takedown ladder (services §6.4 item 8) |
| Services: report upload | access token required (services §8.1) | non-zip / pattern-hit rejected, nothing stored | uploader account id stored | admin-token-only fetch, 30-day delete | 5/h, 10/day, 100 MB (services §8.1) | upload grants no other privilege |
| Resource signing | publisher key id in operator policy (§10) | package digest + `resource.sig`, per-file sha256 (§10) | signature is the attribution | package bytes are the publisher's to publish | oversize package caps (scripting.md) | capabilities ∩ grants (§5.3) |
| CEF UI | per-resource origin (§11) | page cannot alter bridge schema (§11) | bridge messages schema-checked | `connect-src 'self'` (§11) | hung frame skipped (§8) | no game handle reaches a page (§11) |
| Supply chain (build) | signed releases (§9, ADR-0027) | locked deps; cargo-deny/cargo-audit gates (M0-011, ADR-0029) | CI provenance for release key | no secrets in build logs (§9 services) | advisory CI fails the build, not players | dependency compromise bounded by pinned pins (rule 7) |

## 4. Malicious client

**Capabilities.** Owns the machine. Owns the network path (it can speak QUIC by hand, replay
captures, set any byte it likes). Runs a modified `sixm-client.dll` if it wants to. Reads its own
process memory, including the client's keys. Cannot read another player's process or the server's
memory.

**Attacks.**

| Attack | Effect without a control |
|---|---|
| Send an event the resource never declared | drive arbitrary server Lua with an arbitrary payload |
| Send an oversized or deeply nested event | allocate unbounded memory, panic the decoder, or exhaust the tick |
| Flood events or snapshots | starve other players' updates, raise server CPU per player |
| Report a teleport, a speed above the game's, or a state change it does not own | griefing, duplication, position desync |
| Claim ownership of an entity it does not own | take over another player's ped, or a server-spawned vehicle |
| Replay a join ticket, or replay a captured event burst | join twice, replay an economic action |
| Hold a connection and never acknowledge | pin server memory for interest management |

**Controls.**

- **Declared, typed, validated events.** Every net event has a schema in the resource manifest
  (D7, [ADR-0018](decisions/0018-scripting-experience.md)). The server resolves
  `(resource, event name)` to a schema and validates the payload before any Lua sees it (§5.1).
  Undeclared names are dropped without a Lua call.
- **Rate limits with derived numbers**, per (connection, resource, event name), per connection, and
  per tick (§5.1 table).
- **Transport abuse limits before and after admission** are owned by
  [networking.md](networking.md) §2.4 (QUIC address validation and anti-amplification, half-open
  stub caps, handshake timeout, per-IP connection rate, datagram and control-stream buckets;
  implementation M3-003/M3-004/M3-005 and M4-018). Security restates no numbers here: a change
  there is one change, and excess is dropped or refused before state is allocated (fail closed).
- **Server-side bounds on every update** — speed, teleport, state transitions — with the caps in
  build data and snap-back instead of a kick (§5.2).
- **Ownership is granted, never claimed** (D6, [ADR-0006](decisions/0006-netcode-authority.md)). The
  client sends a *request* for an entity; the server grants it against distance, the interest set,
  the holder's lease, and the resource's capabilities.
- **Single-use tickets with a server-side redemption cache** (§7.2). Replay is a rejected handshake
  plus an audit record, not a second session.
- **Cheap checks first in the handshake**: ALPN and TLS, then protocol version, then the ticket, then
  the developer-mode player cap. A rejected client costs one packet, not any world state.
- **The connection is not the identity.** A session is bound to a `PlayerId` from the ticket; a
  second connection with the same `PlayerId` replaces the first only after the first is fenced out
  of the world.
- **Per-server bans.** After identity is established and before the capacity check, admission consults
  the operator's ban list (services §4.1): `AccountId` in licensed mode, persisted local id in
  developer mode; a hit rejects with `Banned` (`0x14`) and the stored reason/expiry. Bans are
  server-local state — there is no global list to spoof or appeal (ADR-0034) — and a ban never drops
  an already-admitted player (that is a kick's job).

## 5. Controls on the data path

### 5.1 Events

An event message is an envelope plus a payload:

```
message = resource : u32 | event : u32 | payload : [u8]
```

It is a control message (`NetEvent`) on the reliable stream, which already keeps the order and loses
nothing, so it has no sequence number. The server assigns `resource` when the resource starts and tells
the clients; `event` is the place in the resource's manifest. A message never carries an
attacker-chosen name. `sixm-proto` enforces
`payload.len() <= MAX_EVENT_PAYLOAD` at decode, of a frame of at most 4 KiB: the cap is **1 KiB serialized,
32 fields, field names ≤ 64 bytes** — one protocol constant both sides compile in, so a decoder
cannot be driven to allocate more, and one number shared with the payload model in
[scripting.md](scripting.md) §8 instead of two that could drift. A resource may declare a smaller
`max_payload`; it cannot declare larger.

Validation order, cheapest first: length → declared id exists → rate bucket → schema decode → Lua.
A payload that fails decoding is dropped and counted; it never reaches a Lua call.

The limits below are [scripting.md](scripting.md) §10.1's, restated here because they are this
document's controls; that section owns the defaults.

| Subject | Limit | Derivation |
|---|---|---|
| One declared event, one client | the manifest `rate`, default **8/s**, burst `2 x rate` | A script that fires once per frame needs 60/s and declares it; the default suits chat-like events |
| All inbound events, one client | **64/s** sustained, **128** burst | Eight default-rate events at 8/s; a client cannot exceed it whatever its manifest declares |
| State one client writes, as sent on to those who see it | **256 KiB/s**, **512 KiB** burst, counted as key and value times viewers | 1 KiB seen by 128 players is 128 KiB: by the count alone 64 of those a second were 8 MB/s |
| Payload | **1 KiB** serialized, 32 fields, name ≤ 64 B | The flat-record payload model; a bigger value belongs in a replicated state bag (8 KiB cap) or in `files` |
| Server CPU per event | 5 µs validate plus dispatch | 8 players x 64 events/s is 17 per tick x 5 µs = 86 µs, 2 % of the 4 ms scripting slice; M9 measures 64 players |
| Violations from one client | 64 rate or 16 schema rejections in 60 s -> disconnect | Room for a legitimate burst after a hitch, tight enough that a fuzzer trips it quickly |

A refused event is dropped without a reply — a reply is an oracle — counted, and logged at most once
per second per client, never once per event: an attacker-controlled log line is itself a denial of
service. The client applies the same buckets locally, so an honest client never sends what the server
would drop.

### 5.2 Ownership and movement validation

[networking.md](networking.md) §7.3 owns the mechanism and this section states the same policy; there
is no second, window-based check. Every `StateUpdate` record passes `validate_update` per tick
before it reaches the world: ownership must match the sender, `dist(Δpos) / Δt` must not exceed
`max_speed[kind][movement] × 1.25 + 0.5 m/s`, a teleport beyond `max_speed × Δt + 2 m` is rejected,
movement/seat transitions must be legal, and tick values must be monotonic and not stale or future.
Quantised values must also stay inside their codec ranges.

Caps come from M2 measurements and live in `SyncConfig`, not in code
([ADR-0012](decisions/0012-game-builds.md)). Initial values, all *initial, tune in M2/M4*:

| Value | Initial | Derivation |
|---|---|---|
| Ped walk | 3.0 m/s | Networking §7.3 initial value; replaced by the M2 measurement on 1.0.2.1 |
| Ped sprint | 8.0 m/s | Networking §7.3 initial value (per-tick `Δt`, not a 1 s window); tune in M2, checked on the D1 trace in M4-004 |
| Vehicle | 60 m/s | Networking §7.3 initial value, 216 km/h; an assumption until M2 measures the fastest vehicle on 1.0.2.1 |
| Speed slack | `× 1.25 + 0.5 m/s` | Quantisation, tick jitter and simulation order (networking §7.3); a speed hack must exceed the limit every tick, so it is caught on the third tick |
| Teleport allowance | `+ 2 m` | Same slack source; a legal respawn (`dead` to `idle` within 2 s) is classified legal in M4-004 |

A rejected record is not corrected: the server keeps its last accepted state, does not interpolate
the rejected value, counts the violation, and the accepted state goes out in the next snapshot
(snap-back by omission, with take-back per networking §7.4 on the third violation in 30 ticks).
**Snap-back, not a kick**: the D1 exit test is 30 minutes with 2 clients and 6 bots, and a
legitimate client should show zero rejections; the policy needs real data before it can be punitive.
A disconnect follows only at a rate no legitimate client reaches (initial: 20 rejections in 60 s,
tune in M4 once the recorded session shows the distribution; M4-004).

This validation lives in `sixm-sync`, not `sixm-security`, because provenance checking belongs with
the snapshot decoder and the crate order in `00-context.md` §5.2 puts `sixm-sync` below
`sixm-security`. Wire caps live in `sixm-proto` for the same reason: both ends must agree. The
reconciliation with networking open question 15 is recorded there and in M4-004: per-tick checks are
the v1 mechanism, and M2/M4 may tune the caps, not resurrect a 1 s-window policy.

### 5.3 Capabilities

Deny by default, checked inside the generated host function, not in the Lua wrapper. The `Capability`
enum and the `CapabilitySet` (the one name for the granted set, as in [scripting.md](scripting.md))
live in `sixm-security::capability`; `wit/capabilities.toml` maps every WIT
function to the capability it requires, and [scripting.md](scripting.md) §5 owns the list. That list is
**seventeen named capabilities**, including `kvp.read` and `kvp.write` (M6) and `players.ban` (M8-020)
(plus the per-command `command.<name>` family), as listed in [scripting.md](scripting.md) §5. Player ACEs are
not capabilities and never enter `CapabilitySet`: evaluation lives in `sixm-security::ace`
([ADR-0033](decisions/0033-player-permissions-ace.md), M6-029). Four rules make
the check unforgeable:

1. The effective set is `requested ∩ granted`, computed at resource load: a requested capability with
   no grant fails the start and prints the missing list, and a grant nobody requested is a lint
   warning. Fail closed, never "probably fine".
2. Every generated host function calls `capabilities.check(CAP)` before touching an argument, so a new WIT
   function cannot be added without a capability tag — `cargo xtask codegen` fails otherwise.
3. Each Lua state owns its `CapabilitySet`. No API reads or mutates another resource's set, and no API lets
   Lua mutate its own; grants come from `server.toml` (`[capabilities.<resource>]`) and the developer-mode
   auto-grant only.
4. **Absence beats denial.** The strongest control is a function that does not exist: v1 has no
   `http.request` capability at all ([scripting.md](scripting.md) §6), so there is no primitive to
   exfiltrate a secret with, and no check that can be got wrong. Where a function must exist on both
   sides and behave differently, the two sides are generated as different functions with different
   capabilities, not one function that decides.

## 6. Malicious resource

**Capabilities.** Runs as Lua inside the server process, or inside the players' game processes. Is
a signed package — but signing says *who*, not *safe*. Can also be a legitimate package that a
compromised publisher account updated.

**Attacks and controls.**

| Attack | Control |
|---|---|
| Call a host function it did not declare | §5.3; the effective set is computed at load and immutable from Lua |
| Escape the sandbox through a host function that trusts an argument | capability check first, then argument validation; fuzzed (§8.1, R9) |
| Escape through the Lua VM or bytecode | stripped standard library, text chunks only, latest Luau release (R9, [ADR-0038](decisions/0038-luau.md)) |
| Burn CPU and starve the tick | per-state time budget per tick through an interrupt; a resource that exhausts its budget is suspended for the rest of the tick, and stopped after N consecutive violations |
| Allocate until the server OOMs | mlua memory limit per state; a state that hits the limit fails the call, and stops after N failures |
| Exfiltrate secrets over the network | absence in v1: there is no HTTP primitive to reach for ([scripting.md](scripting.md) §6, no `http.request` capability). Convars marked secret are never serialized to a client and are readable on the server only with `convar.read` |
| Read another resource's files or state | one store root per package, path resolution rejects `..` and symlinks; exports are the only cross-resource API and both sides declare them |
| Ship a UI page that talks to the internet | nothing but the package's own origin is reachable: every other scheme is aborted before the socket layer ([ui.md](ui.md) §2) |
| Act as the operator (change convars, stop other resources) | `convar.write`, `resources.manage` and `command.<name>` are separate grants, given in `server.toml` per resource |

The CPU and memory limits are `sixm-scripting`'s numbers ([scripting.md](scripting.md)); security's
part is that exhausting them is a *stop*, never a degraded-but-running state, because a resource that
runs half its script is unpredictable.

## 7. Identity on the wire

Two credentials, deliberately different shapes. The point of the split (D7): **no reusable
credential ever reaches a game server or the game process.** The artifacts themselves are defined in
[services.md](services.md) §3.1; the field tables below are the security view of the same bytes,
and the byte counts are the ones that document derives.

### 7.1 Session token — launcher to services, 15 minutes

Fixed **115 bytes**. Fixed width so parsing allocates nothing and a wrong length is rejected before
any field is read.

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | `version = 1` |
| 1 | 2 | `kid` — `u16` signing key id, so one release carries several public keys |
| 3 | 8 | `issued_at` — unix seconds |
| 11 | 8 | `expires_at` — unix seconds |
| 19 | 16 | `account` — `u128` |
| 35 | 16 | `session` — `u128`, the chain the refresh token rotates inside |
| 51 | 64 | Ed25519 signature over `bytes[0..51]` |

Lifetime **15 minutes**, refreshed at 5 minutes remaining: a stolen bearer token is worthless after
15 minutes while refresh traffic stays at one request per 10 minutes per player
([services.md](services.md) §3). Clock-skew allowance is **per artifact, `min(60 s, lifetime / 6)`**
([services.md](services.md) §3.3): 60 s here (900/6 = 150, capped), **10 s on the 60-second join
ticket** (§7.2), 60 s on certificates. An earlier draft of this section allowed a flat 60 s on
"tokens, tickets and certificates" on the argument that 60 s is 4 % of the shortest lifetime — that
arithmetic was wrong for the ticket (60 s is 100 % of its lifetime, tripling its usable window and
defeating revocation-within-a-minute). Hosts are NTP-synced and a resumed VM drifts by seconds;
10 s covers that without buying an attacker three ticket lifetimes. Initial, tune in M8.

The refresh token is separate: 32 random bytes, 30 days, **rotated on every use with reuse
detection** — a rotated token presented again revokes the whole session chain, which is the theft
signal. It lives in the launcher's OS credential store (DPAPI on Windows; on Linux the Secret
Service, else a `0600` file that only the user can read, else memory only, M10-009) and never reaches
the game process.

### 7.2 Join ticket — launcher to server, 60 seconds, single use

Fixed **163 bytes**. It does not repeat the session token's shape: what a game server needs is a
proof for *this* server, and the cleanest such proof binds the ticket to the server's own identity
key.

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | `version = 1` |
| 1 | 2 | `kid` |
| 3 | 8 | `issued_at` |
| 11 | 8 | `expires_at` |
| 19 | 16 | `nonce` — random, the redemption key |
| 35 | 16 | `account` |
| 51 | 16 | `session` |
| 67 | 32 | `server_key` — the target server's identity public key (§7.3) |
| 99 | 64 | Ed25519 signature over `bytes[0..99]` |

Lifetime **60 seconds** (skew allowance 10 s, §7.1 — so the usable window is at most 80 s even for a
ticket minted at the edge), minted by the services for one `server_key` (the all-zero key is refused
at mint, so no wildcard ticket exists), and verified **locally** by that
server with the keys it got from the services: no per-join round trip, so a server keeps accepting players while
`auth` is unreachable. The ticket names no protocol version — `protocol` is checked in the `Hello`
that carries the ticket ([networking.md](networking.md) §3), which keeps one field with one owner.

60 s is short, and that is the point: revocation becomes visible within a minute
([services.md](services.md) §4). It also means the window must cover the launcher's ticket request
through the first QUIC connect, which on Windows includes layer start, four mods loads and the image
map. That interval is unmeasured (open question 4), which is exactly why the handoff below can mint a
second ticket.

Redemption: the server keeps a `RedemptionCache` of seen `nonce` values, one ticket lifetime long.
At most `players x 2` live entries are possible inside 60 s; the cache is capped at 4096 and swept at
`2 x lifetime`, and an entry can be dropped early only because the ticket itself has expired. A second
presentation of a `nonce` is rejected and audited.

**Handoff into the game process.** The launcher writes the address and the ticket into the
single-use session file that [launcher.md](launcher.md) §9.2 already defines, with an owner-only
ACL; the client DLL reads it once. Nothing else crosses. If the ticket expires before the DLL
connects (a slow layer start), the DLL writes `ticket_expired` to the status file and waits; the
launcher mints a new ticket and rewrites the session file. That keeps the refresh token and the
session token in the launcher process — where the server's scripts cannot reach — and adds no new IPC
surface. This is the answer to the question launcher.md §9.2 leaves open; a session token in the game
process, or a long-lived token in the session file, is rejected because that process runs remote code.

**What a compromised game process yields.** The player's own spent ticket, and the ability to ask
the launcher for another as the player who is already sitting at the machine. It cannot act as
another player, and it cannot reach the account's services credential. That is the property worth
having.

### 7.3 Transport

QUIC means TLS 1.3 ([ADR-0016](decisions/0016-base-stack.md)): confidentiality and integrity are
given, and the *server* is authenticated by its certificate. There is **no client certificate** —
a client certificate would be exactly the reusable credential §7.1 removes; the client proves itself
with a ticket at the application layer instead.

This paragraph is the answer to [networking.md](networking.md) open question 8 ("how is the server's
TLS identity established"): self-signed, pinned, no CA and no certificate from the services. Self-hosted
servers cannot get a public CA certificate, a CA does not solve the problem anyway (any operator can buy
a certificate for a name nobody verified), and a certificate issued by the services would make the
services the trust root for every connection, and no server needs them
([ADR-0041](decisions/0041-open-servers.md)). The keypair is generated on the server machine and its
private half never leaves it ([services.md](services.md) §3.3). The model is **key pinning**:

- The server's QUIC certificate is self-signed with the **server identity key itself** — the same
  keypair that signs its messages to the master list ([services.md](services.md) §5, §6.1). One keypair, decided
  here to close the open question in M8-013: the listing needs no second key field, and a fingerprint
  mismatch can never be "the other key". Its identity is the SHA-256
  fingerprint of the SubjectPublicKeyInfo, 32 bytes, shown in the server console at every start:
  `server fingerprint: sha256:<hex>`. The key is in `server-identity.toml` and not in `server.toml`:
  that file is the operator's, and the server never writes it.
- The master list entry for a listed server carries that fingerprint; the client checks the
  presented certificate against it through a `quinn` `ServerCertVerifier`.
- The list has the public key, and `sixm_net::Fingerprint::of_ed25519` makes the fingerprint of it. The
  launcher compares that when the client reports a new server, and pins the server without a question.
  Not before: anybody may list an address that is not theirs, and must not get their key pinned to it.
- A direct connect to an address with no pinned fingerprint uses trust-on-first-use: the launcher
  shows the fingerprint, the user confirms once, it is stored per `(host, port)` in `servers.txt` in the
  data folder (`sixm-telemetry::paths::known_servers_file`). The first attempt is
  refused and reports the fingerprint; the client connects again once it is pinned. A *changed*
  fingerprint on a known server is a hard stop with both values shown — that is the case that
  matters.
- LAN: same mechanism, fingerprint copied from the server console or discovered by mDNS. No
  plaintext mode exists at all; there is nothing to configure down.

## 8. Malicious server

**Capabilities.** Chooses every resource it loads, therefore every client script and every UI page
that runs in the player's game process (D5: the server sends client scripts — this is the FiveM
model, and it cannot be removed without removing the model). Sees the player's IP and everything the
client sends. Can crash the client by sending malformed data, and can try to harvest credentials.

This is the honest part of the document: **a server can run code in your game process. The controls
are containment and consent, not prevention.**

| Attack | Control |
|---|---|
| Send client Lua that escapes the sandbox and owns the game process | same sandbox as the server side (R9, §8.1); the exposure is bounded by §7.2: nothing valuable is in that process |
| Send a UI page that reads files or phones home | per-resource origin, no `file://`, no node-style bindings, navigation blocked, CSP with `connect-src 'self'` ([ui.md](ui.md) §2) |
| Harvest a session token | there is none in the game process (§7.2) |
| Harvest the refresh token | never leaves the launcher |
| Replay the player's credential to another server | a ticket is bound to one server identity key and is single use (§7.2) |
| Lie about what a resource asks for | the launcher's server profile lists what the server's resources declare, from the signed manifests, not from anything the server says at runtime |
| Send malformed snapshots to crash or corrupt the client | `sixm-proto` decodes all bounds first; a decode error closes the session with a reason, never a panic (fuzz §8.1) |
| Freeze the client with a hung UI frame | the compositor never blocks on the UI ([ui.md](ui.md)); a stale frame is skipped |
| Fingerprint or track the player | accepted: the server sees the IP, and the client sends nothing else about the machine |

### 8.1 The Lua sandbox and host-function fuzzing (R9)

The engine is Luau, which is made for scripts of strangers ([ADR-0038](decisions/0038-luau.md)). The
sandbox is detailed in [scripting.md §4.2](scripting.md#42-sandbox-the-exact-list): no `io`, `package`
or `ffi`; text chunks only; one state per resource; a memory limit; a time budget per tick. Security
adds the verification obligations:

1. **Absence, not denial, is preferred.** The client-side WIT surface contains no function that
   could read a secret, so there is no check to get wrong. Where a function must exist on both sides
   and behave differently (for example `files`), the server variant is a different generated
   function with a different capability.
2. **Every host function is fuzzed** (`fuzz_targets/host_function.rs`, §Tests): a real Lua state with
   the capability granted, arbitrary argument lists, checking for panics, for `mlua` errors that
   cross the FFI boundary unsafely, and for any write outside the package store root.
3. **The loader is fuzzed** with arbitrary text chunks, so a pathological chunk becomes a Lua error
   and not a process abort.
4. **The vendored Luau is pinned through `mlua` and tracked.** A CVE in Luau is a SixM security
   release; the codegen and `sixm` CLI checks must not assume a specific patch.
5. **Host functions are written in Rust and `unsafe`-free** (`#![forbid(unsafe_code)]` on
   `sixm-scripting`), so the unsafe surface is `mlua`'s vendored C++ and Chromium's for CEF. Those two
   are the residual risk, stated as such.

## 9. Compromised central service

**Capabilities.** Can mint session tokens and tickets for any account, serve a forged master list,
deny service, and read what it stores. Cannot: sign a client update (only the offline root key is
pinned in the launcher binary; the CI release key that signs manifests sits in a protected
environment and chains to that root, and neither key is on a service
([ADR-0027](decisions/0027-release-signing.md), [launcher.md](launcher.md) §7.1)), sign a resource
package (publisher keys never leave the publisher), or read a server's world.

| Attack | Control |
|---|---|
| Forge a session token | possible — the services hold the signing key. Bounded by the 15-minute TTL and by refresh revocation |
| Forge a join ticket for any server | possible for the same reason. Bounded by the 60 s lifetime, single use, and the server's nonce cache ([services.md](services.md) §4) |
| Push a malicious client DLL | impossible: the launcher pins only the offline root key (`TRUST_ANCHORS`, [ADR-0027](decisions/0027-release-signing.md)); the signature file carries a root-signed release-key certificate (checked for signature and `not_before <= now <= not_after`), and the manifest signature must verify under that certified release key ([launcher.md](launcher.md) §7.1 steps 1–3; M5-005; the revocation list, M8-018). An unknown root `key_id`, an expired or revoked release-key certificate, or a manifest signed by any other key is a hard failure, not a fallback |
| Push a malicious resource | impossible: resources are signed by publishers, and the operator's trust policy names the publisher keys it accepts (§10) |
| Serve a forged master list or a wrong server fingerprint | possible. Consequence: a player connects to the wrong server and sees a fingerprint warning on a known server. The mitigation is that the fingerprint check is the *only* thing the master list is believed about |
| Deny service | accepted. The design tolerates it: a running session needs no service (flow F in the implementation plan); dev-auth and LAN mode need none at all |
| Read account data | accepted for the data the service stores (email, hash, licence links). No plaintext passwords, no game data |

The structural answer is **key separation**: there are five kinds of key, and a compromise of one
does not imply another (the update root and the CI release key are separate tiers of one chain,
[ADR-0027](decisions/0027-release-signing.md)).

| Key | Signs | Held by | Trusted through |
|---|---|---|---|
| Session/ticket key | session tokens, join tickets | auth service | the public keys a server gets from its services, selected by `kid`; none is built in ([services.md](services.md) §3.3) |
| Update root key | release-key certificates only (never a manifest directly) | SixM maintainers, offline on hardware tokens | pinned in the launcher binary (`sixm-layers::manifest::TRUST_ANCHORS`, [launcher.md](launcher.md) §7.1) |
| Release key | update manifests (launcher and client DLL) | CI protected environment, maintainer approval per release job | a root-signed certificate in the signature file of the manifest, verified against the pinned root ([ADR-0027](decisions/0027-release-signing.md), [launcher.md](launcher.md) §7.1 steps 2–3; M5-005) |
| Publisher key | resource packages | the publisher, offline | the server operator's trust policy; the client's per-server profile (§10) |
| Server key | the server's QUIC certificate and its join tickets bind to it | the server | the master list entry, or the launcher's pinned set (§7.3) |

Two identifier schemes, deliberately, because the two kinds of key live in different worlds:

- **Registered keys** (the services': session, ticket, licence) carry a `u16` `kid`, because a central
  authority enumerates them and two bytes are enough.
- **Self-certifying keys** (updates, resources, servers) carry an 8-byte `key_id` equal to the first
  bytes of the key's fingerprint (SHA-256 of its SubjectPublicKeyInfo, §7.3), because there is no registry to look them up in: the id names
  the key by itself, so a trust decision can be stored as a bare string in a config file or a master
  list row.

Either way, rotation is additive: a verifier keeps a set, a new key is published one release (or one
`retires_after` date) before it is used, and no key is ever trusted because it appears in a message.

### 9.1 Account takeover: passwords, reset, enumeration, stuffing

The account edge is where a compromised-service or internet attacker actually shops. Controls
([services.md](services.md) §3, §8, flows F1/F4; M8-002, M8-003, M8-011):

- **Credential stuffing.** Argon2id m=64 MiB/t=3/p=1 under a `2 × cores` semaphore bounds guessing
  throughput server-side; per-account 5/15 min + per-IP 30/h buckets bound it per target; lockout
  after 10 consecutive failures (15 min doubling to 24 h). Accepted cost: targeted lockout DoS
  against a known email (§13) — bounded by the reset path needing the mailbox, which is the same
  possession the lockout is protecting.
- **Enumeration.** Login: identical body *and* dummy-hash timing for unknown account vs wrong
  password. Registration: identical `202`, plus an "already registered" mail to the existing address
  (the requester learns nothing; the owner learns someone tried). Password-reset request: always
  `202`, and over-limit requests silently skip the mail rather than `429` (services §8) — a visible
  `429` on this route is an existence oracle. Display name is never an identifier (§3 services).
- **Password reset / takeover.** Secret is 32 random bytes, SHA-256 at rest, **30-minute single-use**
  expiry (24 h for the verification secret — different lifetime, different risk). Confirming a reset:
  new password hashed at current parameters, **every session of the account revoked** (refresh chain
  included; already-minted access tokens die within their 15 min, stated bound), and a "password
  changed" mail to the address — a takeover that resets silently is half a takeover. Mailbox
  compromise is therefore account compromise, accepted and stated: email *is* the recovery factor in
  v1 (ADR-0008); a second factor is Later scope, not a v1 promise.
- **Refresh rotation and reuse.** Every use rotates (`SELECT … FOR UPDATE`, one winner under
  concurrency, M8-003); presenting a rotated token revokes the whole chain and mails the account.
  Residual, stated: access tokens already minted in that chain remain valid until their 15-minute
  expiry — reuse detection bounds theft to that window, it does not retroactively shorten it.
- **Secrets in logs.** `Authorization` and token fields redacted by name with an asserting test
  (services §9); mail payloads cleared on send (services §9).
  A log line is a disclosure decision: account ids and reason codes, never credentials, emails, or
  ticket bytes.

## 10. Resource signing

Aligned with the implementing documents ([scripting.md](scripting.md) §3 Data and §4.6; M6-026;
[ADR-0032](decisions/0032-resource-transfer-and-client-cache.md)): Ed25519 over the **package
digest**, not over a generated manifest file's bytes. An earlier draft of this section specified a
detached signature over `MANIFEST.toml` exact bytes, as the update manifest does
([launcher.md](launcher.md) §7.1); that artifact is withdrawn here because the package digest is the
value the advertisement at join, the operator trust store, and the client cache all key on.

- The package digest covers one entry `(path, sha256, size)` per file, the manifest's raw bytes
  (`resource.toml`) included: it is SHA-256 over the sorted SHA-256 of the entries (scripting.md §3
  Data; M6-003). A client that gets a part of the files checks this part against the signed digest with
  the hashes of the other entries (M6-027).
- `sixm sign` signs that digest with Ed25519 and writes `resource.sig` beside the manifest
  (`version`, `key-id`, `signature`, TOML). There is no `MANIFEST.toml` and no `.sig` file over it.
- The digest covers the file list, so it covers client scripts, server scripts, UI pages and data
  together. A publisher cannot sign a package and have a file swapped later: any changed file
  changes its entry hash, the digest, and therefore what the signature must verify against.
- The update manifest keeps its own rule (detached signature over exact `manifest.toml` bytes,
  [launcher.md](launcher.md) §7.1): two artifacts, two rules, each matching its verifier. No
  canonicalisation step exists for the update manifest; the package digest is a hash over a sorted
  entry list, which is a different, named construction, not a canonicalisation of TOML.

What each party verifies, and when:

| Verifier | Verifies | On |
|---|---|---|
| Server operator, at install (`sixm res add`) | publisher `key_id` is in the trust policy; `resource.sig` verifies over the package digest; every file's `sha256` matches its entry | every install and every update (M6-026) |
| Server, at resource start | the enabled `(name, version, digest)` triple in the trust policy matches the installed package digest | every start (M6-026) |
| Client, before running a package | the advertised digest and signature at the tier a trust source supports (local trust store, or the operator policy signed under the server identity key; otherwise the authenticated server channel with the operator's server-side check already done, or digest-only with a warning in developer mode); then each fetched file's `sha256` against the advertisement | every join and every resource version change (M6-027, scripting.md §4.6) |

The client's trust input is the **operator's statement**, signed with the server key whose fingerprint
the client already pinned (§7.3): "I accept this publisher key for the package with this name, version
and digest." It is sent with each signed package, so there is no policy to distribute, and a client
learns nothing about packages it does not get. The client therefore verifies the operator's *statement*
and the publisher's *package*, and trusts neither alone. The server signs these bytes:

```text
"sixm operator statement 1\0" | package digest (32) | publisher key (32) | name | "\0" | version
```

Integrity on the wire is not enough on its own: TLS protects the bytes in flight, but a malicious
server is one who chooses what to send. The signature is what makes a package the *publisher's*.

## 11. CEF hardening

Owned by [ui.md](ui.md) §2; the security requirements it must satisfy are:

1. **One origin per resource**, `https://<resource>.sixm`, serving only that package's `files`
   through a scheme handler. Never `file://`, never `http`.
2. **No page gets a handle to the game, a native, or another origin.** The typed message bridge is
   the only channel, in both directions.
3. **Every other scheme aborted before the socket layer** (`http`, real `https`, `ftp`, `ws`), because
   the layer's sandbox filters the *title's* imports, not Chromium's.
4. **Navigation blocked** to anything but the resource's own origin; new windows and downloads
   refused; dev tools compiled out of release builds.
5. **CSP injected by the response**, not by the page: `default-src 'none'; script-src 'self';
   style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'`
   ([ui.md](ui.md) §2, M7-009). `connect-src 'self'` is the only widening and it opens no socket: it
   admits only this origin's own `/__callback/` requests, which the scheme handler answers
   in-process. An earlier draft of this item required the empty policy for this directive; that wording would also
   block the page's own callback fetch, so `'self'` is correct and `'none'` is withdrawn. Every
   other scheme is aborted before the socket layer (item 3), so a page still cannot reach any
   network host and can exfiltrate nothing even if the renderer is compromised. `'unsafe-inline'`
   for style only is a concession to inline stylesheets in the FiveM ecosystem; a resource that
   needs no inline style can tighten it. A later `ui.network` capability would have to name its
   origins in the manifest and be granted, and that is a new decision, not an extension of this one.
6. **Message bridge limits**: 64 KiB in both directions ([ui.md](ui.md)), schema-checked like any
   other declared message.
7. **Renderer sandbox: on, always.** The browser runs in a program of its own,
   `sixm-ui-helper` ([ui.md](ui.md) §8), because Chromium's sandbox cannot be set up from inside the
   game. There is no switch that turns it off: where it cannot start, there are no pages, and none where it
   starts and restricts nothing, as under Wine: the helper tries a restricted token before it loads
   anything ([ui.md](ui.md) §8, §9). What it does
   **not** hold is the helper's own browser process, which runs with the player's rights: a page that
   takes over its renderer still has to escape the sandbox, and one that takes over the browser process
   can do what any program of that user can.
8. **The client believes nothing the helper says**: fixed limits on every frame, bounded queues, no
   call of the game waits for it, texture handles and numbers from it are claims to be checked, and it
   gets no handle to the game and no path into the client's cache ([ui.md](ui.md) §8).

## 12. Controls matrix

| Threat | Control | Crate | Milestone | Test |
|---|---|---|---|---|
| Undeclared or malformed event | declared id + schema decode before Lua | `sixm-security` (`event`), `sixm-proto` | M3, M6 | fuzz `event_payload`; integration: 1 000 malformed payloads, zero Lua calls |
| Oversized payload | `MAX_EVENT_PAYLOAD` (1 KiB, 32 fields), checked before allocation | `sixm-proto` (`limits`) | M3, M6 | unit at cap-1, cap, cap+1; fuzz |
| Event flood | per-event and per-client buckets, disconnect at 64 rate violations in 60 s | `sixm-security` (`rate`), `sixm-scripting` | M3, M6 | unit: bucket arithmetic; `sixm-bot` flood, tick stays inside budget |
| Teleport / speed | per-tick delta bound (networking §7.3), snap-back, counter | `sixm-sync` (`validate`) | M4 | recorded-session replay with injected teleports |
| Ownership claim | request + distance + lease + capability | `sixm-sync` (`ownership`) | M4 | integration: two bots claim one ped, one wins deterministically |
| Ticket replay | nonce redemption cache, 60 s lifetime | `sixm-security` (`ticket`, `redemption`) | M3 | unit + integration: second connect rejected, audited |
| Token replay against another server | ticket bound to the server's identity key, single use | `sixm-security` (`ticket`) | M3, M8 | unit: a ticket for server A is refused by server B |
| Forged token or ticket | Ed25519 over domain-separated bytes, key set by `key_id` | `sixm-security` (`signature`, `key`) | M3 | known-answer vectors; fuzz `token_decode`, `ticket_decode` |
| Impersonation via the game process | no reusable credential in the game process | `sixm-launcher`, `sixm-security` | M3, M5 | integration: the client process never holds the token; grep test on the crate's types |
| Capability escalation | `requested ∩ granted`, immutable `CapabilitySet` per state, check inside the generated host function | `sixm-security` (`capability`), `sixm-scripting` | M6 | codegen test: an unannotated WIT function fails the build; unit: a denied call returns `CapabilityDenied` |
| Sandbox escape via a host function | capability first, argument validation, fuzz | `sixm-scripting` | M6 | fuzz `host_function`, `lua_chunk` |
| Lua CPU or memory exhaustion | time budget, memory limit, stop on exhaust | `sixm-scripting` | M6 | integration: a while-true resource is suspended, the tick keeps its budget |
| Resource tampering in transit or at rest | Ed25519 over the package digest (`resource.sig`) + per-file `sha256` | `sixm-resources` (`signature`, `package`) | M6 | fuzz `manifest_parse`; integration: one flipped byte refuses the package |
| Untrusted publisher | operator trust policy names the accepted publisher keys and enabled digests | `sixm-resources` (`trust`) | M6 | unit: unknown `key_id` fails closed; policy edit invalidates the digest |
| Taken-over browser helper | every frame limited and checked, no handle to the game, files by name only | `sixm-ui-cef` (`wire`, `client`) | M7 | fuzz `helper_frame`; a helper that dies, hangs or talks nonsense costs only the pages |
| Malicious UI page | Chromium's sandbox, per-resource origin, blocked navigation, CSP, scheme allowlist | `sixm-ui-cef` (`origin`, `browser`) | M7 | integration: page attempts `fetch` to a remote host, request never leaves |
| Cross-resource UI read | one origin and one response context per package | `sixm-ui-cef` | M7 | integration: page A cannot read B's origin |
| Malicious client update | root-pinned chain (root → release-key certificate → manifest; [launcher.md](launcher.md) §7.1, ADR-0027), unknown root `key_id` fatal, expired/revoked certificate refused, anti-downgrade via `sequence`/`expires_at` | `sixm-security` (`signature`), `sixm-launcher` | M5, M8 | unit: bad signature, unknown root key, expired certificate, older `sequence` (M5-005), revoked key (M8-018) |
| Server identity | certificate fingerprint pin, hard stop on change | `sixm-net` (`identity`) | M3 | integration: self-signed server, wrong fingerprint rejected |
| Secrets reaching the client | absent client-side API, redacted types, no `Serialize` on credentials | `sixm-scripting`, `sixm-security` | M6 | unit: `Debug` output of every credential type contains `<redacted>`; integration: client snapshot has no secret field |
| Compromised master list | fingerprint is the only trusted datum; forged entry stops at the fingerprint mismatch | `sixm-launcher`, `sixm-net` | M8 | integration: forged list entry, warning shown |
| Log flooding as a denial of service | per-source rate-limited logging for security events | `sixm-security` (`audit`) | M3 | unit: 10 000 denials produce a bounded number of lines |
| Banned player rejoins | per-server ban list checked in admission after identity, before cap (`Rejection::Banned`, `0x14`) | `sixm-security` (`admission`, ban store), `sixm-server` | M8 | unit: banned account/local id refused with reason+expiry; expired entry admits; console and script (`players.ban`) paths both covered (M8-020) |
| Account takeover via reset or stuffing | 30-min single-use reset secret, all sessions revoked, change mail; uniform login/reset responses; lockout + argon semaphore (§9.1) | `sixm-central` (`account`, `session`) | M8 | integration: reset kills old sessions; unknown vs known account responses byte-identical (M8-002, M8-003, M8-011) |
| Listing abuse (impersonation, slurs, fake counts) | reserved names, self-reported counts bounded by cap + anomaly metric, report-a-server with flag/hide/review ladder (services §6.4 item 8) | `sixm-central` (`listing`, moderation) | M8 | integration: 5-reporter flag hides listing; admin clear/delist/revoke paths (M8-023) |
| Malicious diagnostics upload | authenticated, 100 MB / 5-h caps, zip-shape and credential-pattern scan, nothing stored on reject, admin-only fetch, 30-day delete (services §8.1) | `sixm-central` (`report`) | M8 | integration: pattern-hit zip rejected and unstored; oversize 413 (M8-021) |
| Compromised/vulnerable dependency | pinned workspace deps (rule 7) plus `cargo audit` + `cargo deny` gates (M0-011, [ADR-0029](decisions/0029-supply-chain.md)) | workspace CI (M0) | M0 | CI job fails on known-vulnerable or unlicensed crate (M0-011 acceptance criteria) |
| Services signing-key compromise | purpose-separated kid sets, retire-by-deadline, revoke-all-sessions action, runbook (services §3.3, §13) | `sixm-central` (`signing`), `sixm-security` (`key`) | M8 | two-key overlap test; retired kid fails closed (M8-015) |

## 13. Accepted risks

| Risk | Why it stays | Compensating statement |
|---|---|---|
| No anti-cheat ([ADR-0014](decisions/0014-later-scope.md)) | A layer-level cheat tool is indistinguishable from our injection; effort buys little | Server validation bounds what a modified client can *affect* (position, speed, state changes) even when it cannot be caught |
| A server can run code in the player's game process | It is the FiveM model (D5); removing it removes the platform | Containment (§8), no reusable credential in that process (§7.2), a visible server profile |
| The UI helper's browser process is not sandboxed (§11 item 7) | Chromium sandboxes its children, not the process that drives them | Pages run in sandboxed renderers, and per-resource origin, blocked navigation and CSP keep a page from getting that far |
| The services can see who plays where | They issue tickets and list servers | Documented; offline and LAN modes do not need them |
| A resource publisher can ship a malicious update | Signing is identity, not safety | Operator trust policy plus client-side verification; a review step is the operator's |
| Ticket replay across a server restart | The nonce redemption cache is in memory; a restart forgets seen nonces | Window is the ticket's remaining ≤ 60 s life (§7.2, services §4); persisting nonces costs a write per join to close it |
| Targeted account lockout | 10-failure lockout lets a known-email attacker lock the victim out repeatedly (§9.1) | IP bucket bounds the rate; the mailbox reset path is the unlock; no-lockout is strictly worse |
| Mailbox compromise = account compromise | Email is the only recovery factor in v1 (ADR-0008) | Reset is single-use, 30 min, revokes all sessions, and mails on change; a second factor is Later |
| Developer-mode ban evasion by regenerating a local id | Local ids are client-held and unsigned (services §11) | Dev mode is unlisted and carries no central identity; licensed mode bans by `AccountId` (services §4.1) |
| No global ban list | A banned player reappears on other servers (services §4.1, ADR-0034) | Deliberate: per-server lists plus central account disabling for services abuse; a shared list needs an appeal design first |

## Implementation plan

### 1. Crates and modules

`sixm-security` (core, M3). `#![forbid(unsafe_code)]`. Depends on `sixm-common`, `sixm-proto`; used
by `sixm-resources`, `sixm-scripting`, `sixm-ui`, and both apps.

```
crates/core/security/
  Cargo.toml
  src/
    lib.rs          crate doc (Owns / Must not / Depends on / Entry points), `mod` lines, `pub use`
    error.rs        `Error` (thiserror) + `pub type Result<T>`
    config.rs       `Limits`: TTLs, rate defaults, cache sizes, with documented defaults
    key.rs          `KeyId`, `PublicKey`, `KeySet`, fingerprint, `key_id` derivation
    signature.rs    Ed25519 sign/verify over a byte slice; domain separation; key-set lookup
    token.rs        the signed envelope the three formats share
    token/session.rs   session token: `SessionClaims`
    token/ticket.rs    join ticket: `TicketClaims`
    admission.rs    `Gate`: accounts, places, tickets and bans (ADR-0041)
    identity.rs     `ServerIdentity`: the key a server makes for itself
    redemption.rs   `RedemptionCache`: seen ticket nonces, sweep, cap
    event.rs        `EventSchema`, `DeclaredEvents`, `validate`
    event/schema.rs field types, decoding, per-field bounds
    rate.rs         `RateLimiter` (token bucket), `BucketKey`, `RatePolicy`
    capability.rs   `Capability`, `CapabilitySet` (`grant`/`revoke`/`allows`), `effective` (seventeen named capabilities, scripting.md §5)
    ace.rs          player ACE evaluation beside `capability.rs` (ADR-0033, M6-029): principals, `add_ace`/`add_principal` resolution, deny-wins; not a capability, never in `CapabilitySet`
    audit.rs        `AuditRecord` + the rate-limited emitter
    ban.rs          `Bans`, the ban list of one server
  tests/
    token_vectors.rs      known-answer vectors for both formats
    ticket_replay.rs      second presentation of one ticket nonce
    admission.rs          accounts required, optional and off, the places of the server
    event_validation.rs   schema table, size bounds, nested-table depth
    rate_buckets.rs       arithmetic at the boundaries
  fuzz/
    Cargo.toml            its own workspace; nightly toolchain, CI job only
    fuzz_targets/token_decode.rs
    fuzz_targets/ticket_decode.rs
    fuzz_targets/event_payload.rs
```

`sixm-resources`, signing part (core, M6). The package, manifest and trust policy; the signature
*primitive* stays in `sixm-security` so the launcher and resources verify the same way.

```
crates/core/resources/
  src/
    lib.rs
    error.rs
    config.rs       store roots, size caps, trust policy path
    manifest.rs     `resource.toml`: scripts, files, `ui_page`, capabilities, event schemas
    package.rs      `Package`, `Manifest`, load/unpack, the `resource.toml` + `resource.sig` view
    package/digest.rs  package digest over the canonical entry list, per-file `sha256` + `size`, path canonicalisation (reject `..`, links)
    signature.rs    sign/verify the package digest (`resource.sig`, `sixm_security::signature`)
    trust.rs        operator policy: accepted `KeyId`s, enabled `(name, version, digest)`
    trust/client.rs the player's `publishers.toml`, the operator's statement, the tiers of §10
    store.rs        the packages a server has
    store/cache.rs  the client's cache: staging, promotion, eviction
    transfer.rs     advertisement and serving of client files
    fetch.rs        download over `sixm-net` streams
  tests/
    manifest_signature.rs
    trust_policy.rs
    tampered_file.rs
  fuzz/
    fuzz_targets/manifest_parse.rs
```

Enforcement points elsewhere, named so this document's controls have an owner: `sixm-proto::limits`
(wire caps), `sixm-net::identity` (certificate fingerprint verification), `sixm-sync::validate`
(movement bounds) and `sixm-sync::ownership`, `sixm-scripting` (host functions, the sandbox, the
capability argument), `sixm-ui-cef::origin` and `browser` (origins, navigation, CSP),
`sixm-ui` (bridge schemas), `sixm-launcher` (session file, update verification), `sixm-services`
(key custody, argon2id, licence enforcement).

One junction needs saying because two documents name it: [networking.md](networking.md) puts
`try_admit(&Hello, peer)` in `sixm-net`, and [services.md](services.md) puts the decision in
`sixm-security::admission`. `sixm-net` sits below `sixm-security` in the crate order
(`00-context.md` §5.2) and must not call it, so `try_admit` takes a `&dyn AdmissionPolicy` supplied by
`sixm-server` and implemented by `sixm-security::admission`. The handshake owns the order of the
checks; security owns what each check decides.

### 2. Public interfaces

```rust
// sixm-security::key — TWO id types, do not merge them (see §9):
// registered keys (services) use a u16 kid; self-certifying keys use an 8-byte key_id.
pub struct RegisteredKid(u16);          // token/ticket/certificate `kid` field
pub struct KeyId([u8; 8]);              // self-certifying: first 8 bytes of the fingerprint
pub use sixm_net::Fingerprint;          // SHA-256(SubjectPublicKeyInfo), defined by sixm-net::identity
pub struct PublicKey(/* a decoded, non-weak Ed25519 point */);
impl PublicKey { pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self>;
                 pub fn fingerprint(&self) -> Fingerprint; pub fn key_id(&self) -> KeyId; }
pub struct KeySet<Id> { /* Id is RegisteredKid or KeyId; an unknown id is an error */ }
impl<Id> KeySet<Id> { pub fn get(&self, id: Id) -> Result<&PublicKey>;
                      pub fn verify(&self, id: Id, message: &[u8], signature: &[u8; 64])
                          -> Result<&PublicKey>; }

// sixm-security::signature
pub fn verify_detached(key: &[u8; 32], message: &[u8], signature: &[u8; 64])
    -> Result<()>;
impl SigningKey { pub fn sign(&self, message: &[u8]) -> [u8; 64]; }
// No domain byte: artifact kinds are separated by disjoint key sets, which is the
// property a domain prefix would only imitate.

// sixm-security::token  (services.md §3.1 owns the layouts)
pub const SESSION_TOKEN_LEN: usize = 115;
pub struct SessionClaims { pub kid: RegisteredKid, pub validity: Validity,
                           pub account: u128, pub session: u128 }
impl SessionClaims {
    pub fn encode(&self, key: &SigningKey) -> [u8; SESSION_TOKEN_LEN];
    pub fn verify(bytes: &[u8], keys: &KeySet<RegisteredKid>, now: u64, skew: u64) -> Result<Self>;
}
pub const JOIN_TICKET_LEN: usize = 163;
pub struct TicketClaims { pub kid: RegisteredKid, pub validity: Validity, pub nonce: u128,
                          pub account: u128, pub session: u128, pub server_key: [u8; 32] }
impl TicketClaims {
    pub fn encode(&self, key: &SigningKey) -> [u8; JOIN_TICKET_LEN];
    pub fn verify(bytes: &[u8], keys: &KeySet<RegisteredKid>, own_key: &[u8; 32], now: u64,
                  skew: u64) -> Result<Self>;
    /// `verify`, then spends the nonce until the end of the skew allowance.
    pub fn redeem(/* the arguments of `verify`, */ seen: &mut RedemptionCache) -> Result<Self>;
}
pub const LICENSE_CERTIFICATE_LEN: usize = 135;
pub struct LicenseClaims { pub kid: RegisteredKid, pub validity: Validity, pub license: u128,
                           pub server_key: [u8; 32], pub max_players: u32 }

// sixm-security::redemption
pub struct RedemptionCache { /* seen nonces, expiry, capped at 4096 */ }
impl RedemptionCache {
    pub fn new(capacity: usize) -> Self;
    pub fn check_and_insert(&mut self, nonce: u128, expires: u64, now: u64)
        -> Result<(), ReplayError>;
}

// sixm-security::admission  (services.md §3.2)
pub enum ResourceMode { Developer, Strict }          // about resources only
pub enum Accounts { Required, Optional, Off }        // about players
pub enum Admission<'a> { Admitted { account: u128, name: &'a str },
                         Rejected(Rejection) }
pub trait AdmissionPolicy {
    fn admit(&self, accounts: Accounts, ticket: Option<&TicketClaims>, dev_name: Option<&str>,
             players: usize) -> Admission<'_>;
}

// sixm-security::event   (`Payload` and `Scalar` are scripting.md §3's types, same crate)
pub struct EventSchema { /* name, direction, fields, max_payload, rate */ }
impl EventSchema {
    pub fn declare(declaration: EventDeclaration, limits: &Limits) -> Result<Self>;
    /// Borrows from the payload: nothing is allocated, accepted or refused.
    pub fn validate<'a>(&'a self, payload: &'a [u8]) -> Result<Payload<'a>, SchemaViolation>;
}
pub struct DeclaredEvents { /* one resource's events; an `EventId` is an index */ }
impl DeclaredEvents {
    /// The schema of a received event and the bucket to charge before `validate`.
    pub fn lookup(&self, event: EventId, direction: Direction, client: SessionId)
        -> Result<Lookup<'_>>;
}

// sixm-security::rate
pub enum BucketKey { Event { resource: ResourceId, event: EventId, client: SessionId },
                     Client { session: SessionId }, Join { peer: SocketAddr } }
pub struct RateLimiter { /* token buckets, swept */ }
impl RateLimiter { pub fn take(&mut self, key: BucketKey, policy: &RatePolicy, now: Instant)
                       -> Result<(), RateError>; }

// sixm-security::capability  (scripting.md §3)
pub enum Capability { /* the seventeen named capabilities in scripting.md §5 (incl. kvp.read/kvp.write
                        and players.ban; plus per-command command.<name>),
                        parsed from wit/capabilities.toml */ }
pub struct GrantRule { pub grant: Grant, pub allow: bool }   // one `grant` or `revoke` line
pub struct CapabilitySet { /* capability bits plus per-command grants */ }
impl CapabilitySet {
    /// The defaults, then the developer-mode grant, then what `server.toml` grants and revokes.
    pub fn granted(declared: &Self, side: Side, mode: ResourceMode, rules: &[GrantRule]) -> Self;
    /// `Err` holds every missing name and prints the `grant` lines to paste.
    pub fn effective(declared: &Self, granted: &Self) -> Result<Self, MissingGrants>;
    pub fn grant(&mut self, capability: Capability);
    pub fn revoke(&mut self, capability: Capability);
    pub fn grants(&self, capability: Capability) -> bool;
    pub fn check(&self, capability: Capability) -> Result<()>;
    pub fn grants_command(&self, name: &str) -> bool;
}

// sixm-security::audit
pub fn record(record: AuditRecord);   // rate-limited per (kind, subject)

// sixm-resources::signature
pub fn verify_package(package: &Package, manifest_sig: &[u8; 64], publisher: &[u8; 32])
    -> Result<(), Error>;
// sixm-resources::trust
pub struct TrustPolicy { /* accepted KeyId -> PublicKey, enabled (name, version, digest) */ }
pub fn load(path: &Path) -> Result<TrustPolicy>;
pub fn permits(policy: &TrustPolicy, name: &str, digest: &[u8; 32], key: KeyId) -> bool;
```

### 3. Data

**Event schema**, declared in `resource.toml` (the rest of the manifest is
[scripting.md](scripting.md)'s; these fields are security's):

```toml
[[events]]
name = "bank:deposit"          # resource-prefixed, resolved to a declared id at join
direction = "client_to_server"
max_payload = 256              # bytes, <= the protocol cap; default 1024
rate = 5                       # per second per connection, default 8 (§5.1; an earlier "default 15" here disagreed with §5.1 and scripting.md §10.1)
burst = 5                      # default = 2 x rate
fields = { amount = "u32", account = "string" }   # strings are bounded by max_payload
```

**Event payload**, the bytes `EventSchema::validate` reads. Numbers are little-endian:

```
payload = table
table   = count : u8 | (name_len : u8 | name | value) * count
value   = tag : u8 | body
```

| Tag | Type | Body |
|---|---|---|
| `0x00`, `0x01` | `bool` false, true | none |
| `0x02` to `0x05` | `u8`, `u16`, `u32`, `i64` | 1, 2, 4, 8 bytes |
| `0x06`, `0x07` | `f32`, `f64` | 4, 8 bytes |
| `0x08` | `string` | `len : u16`, then UTF-8 |
| `0x09`, `0x0A` | `player`, `entity` | 4 bytes |
| `0x0B` | `vector3` | three `f32` |
| `0x0C` | `enum` | index of the literal, 1 byte |
| `0x0D` | `list` | element tag, `count : u8`, then the bodies |
| `0x0E` | nested table | a `table` |

The tag must be the declared type's: a `u8` sent as a `u32` is refused, so a value has one encoding.
A dotted field name (`target.id`, [scripting.md](scripting.md) §2.4) travels as nested tables and
never as a name with a dot in it, for the same reason. Names have at most **4 levels** and 64 bytes,
dots included; the decoder stops at the fifth level. An `optional` field is absent when it is `nil`.

**Package digest and signature** (§10; scripting.md §3 Data, M6-026). The digest is SHA-256 over
the sorted SHA-256 of the entries `(path, sha256, size)`, manifest raw bytes included;
`sixm sign` signs that digest and writes `resource.sig` beside `resource.toml`:

```toml
# resource.sig (TOML; signature is Ed25519 over the 32-byte package digest)
version = 1
key_id = "0d1f3a9c7b2e4418"
signature = "base64:64 bytes"

# the entry list the digest is computed over (one [file] per packaged file)
# [[file]] path = "client.lua"     size = 18432  sha256 = "9f2c…"
# [[file]] path = "ui/index.html"  size = 2170   sha256 = "41ab…"
```

**Operator trust policy**, `trust.toml` next to `server.toml`:

```toml
[[publisher]]
key_id = "0d1f3a9c7b2e4418"
public_key = "base64:32 bytes"
name = "example team"
revoked = false               # optional; true refuses everything this key signed

[[enabled]]
name = "bank"
version = "1.4.2"
key_id = "0d1f3a9c7b2e4418"   # the publisher this version must be signed by
digest = "sha256:…"           # the package digest (§10); a changed digest is a changed resource
```

A key of `[trusted_keys]` in `server.toml` is a `[[publisher]]` without a name. It does not enable
anything: a signed resource starts only with its `[[enabled]]` entry. Developer mode only makes up
for a missing signature, so one that is wrong is refused there too.

**Session token and join ticket**: the byte layouts in §7.1 and §7.2 — **115** and **163** bytes,
fixed width, from [services.md](services.md) §3.1. The fixed size is deliberate: parsing is
allocation-free, a wrong length is refused before any field is read, and the length carries no
information. A server holds one `KeySet`, one `RedemptionCache` (4096 entries, swept at
`2 x lifetime`) and its own identity keypair.

**Audit record** (log-only, never on the wire): kind, subject (`PlayerId` or peer address), resource,
detail, count. Rate-limited per `(kind, subject)` to one line per 5 s with a suppressed count, so a
flood cannot become a log flood.

### 4. Flows

**A. Join a listed server.**

1. Launcher: account logged in, access token fresh (refresh at 10 min, TTL 15 min). Refresh rejected
   -> the user is asked to log in again; the game is not started.
2. Launcher asks the services for a join ticket bound to that server's identity key. The services
   issue a ticket only for a listed, licensed server; a developer-mode server is joined in dev auth
   mode instead, with no ticket (D9).
3. Launcher installs or verifies the client DLL against the update manifest (root-pinned chain:
   pinned root → root-signed release-key certificate, in date and not revoked → manifest signature
   under the certified release key; then `sha256` and `sequence`/`expires_at` anti-rollback,
   [launcher.md](launcher.md) §7.1), then writes the session file with the address and the ticket.
   Any chain failure installs nothing and keeps the installed DLL.
4. Game starts, layer loads the DLL, the DLL reads the session file once.
5. QUIC handshake: TLS 1.3 with the server certificate; the fingerprint must match the pinned value
   for that server. **Mismatch -> abort** with both fingerprints in the launcher; the player is not
   connected and nothing is sent.
6. Application handshake, in this order: `Hello`'s protocol version (**mismatch -> reject**, reason
   shown by the launcher, no state allocated), ticket verify (signature under a known `kid`,
   `server_key` == our identity key, expiry within the 10 s ticket skew (§7.1), nonce unseen), then admission
   (`sixm-security::admission`: licensed, developer or offline, with the 8-player cap in the last two).
7. **Ticket expired** -> the DLL writes `ticket_expired` to the status file and retries once after
   the launcher rewrites the session file. **Nonce seen** -> rejected and audited, no retry.
8. Admitted: `PlayerId` from the ticket, display name, resources with their signed manifests.

**B. Event rejected by its schema.** Client script calls `TriggerServerEvent`. The client validates
against the same schema and fails the call with `resource:file:line` (no packet). If a modified
client sends it anyway, the server decodes the envelope, resolves the declared id, takes the rate
bucket, decodes the payload: **invalid -> dropped before any Lua call**, one audit record, one
profiler counter. An honest client and a hostile one are indistinguishable to the resource, which is
the point: the resource never sees a malformed payload.

**C. Rate limit hit.** Bucket empty -> the event is dropped, counted, and logged once per second. The
tick does not slow down: dropping is O(1) and allocates nothing. A client over its limit is
disconnected at the 64th event refused within 60 s (§5.1) — initial, tune with the resources of real servers.

**D. Resource signature mismatch.** Server start: the installed digest is not the enabled digest, or
the signature does not verify against a trusted publisher -> **the resource does not start**, with
`resource.toml:1` and the reason; the server keeps running. Client, at join (scripting.md §4.6,
M6-027): a *completed* file whose hash mismatches the advertised size/`sha256`, a signature failure,
or an over-cap advertisement -> the staged package is deleted, the resource and its dependents do
not start on that client, the reason (resource, file, expected and actual digest) is shown in the
launcher's server profile and the client log, other resources continue, and **there is no refetch**
— the same digest would fail the same way, so a retry loop buys an attacker repeated work at the
player's expense. Distinct case: a *cached* package whose files no longer match the cache index
when re-hashed before its client scripts start (a tampered or corrupt cache, where the server did
nothing wrong) -> the package is deleted and **refetched once**; the refetch either verifies and
promotes atomically (`cache/packages/<package-digest>/`, one rename, nothing partially verified
ever run) or fails as a completed-file mismatch above. Neither side ever runs part of a package.

**E. Capability denied.** Lua calls a host function without the effective capability -> the function
returns `Err` to Lua (never `nil`, never a panic), the call is audited with resource and function
name, the profiler counts it. Denials are throttled in the log, never suppressed silently, because a
resource that keeps asking for what it did not declare is either broken or probing. Three *distinct*
denied capabilities inside the first second of a resource's life means its manifest does not describe
its code: it is stopped, which is the fail-closed version of "the declaration is the contract".

**F. Token expired mid-session.** Nothing happens to the game session: it was admitted by a ticket and
the server needs no service to keep it running. The launcher refreshes in the background; a failed
refresh only stops new joins, the server list and the server profile. A running session outliving
the services is a design property, not an accident.

**G. Teleport rejected.** A client reports a position beyond the per-tick teleport bound (§5.2) -> the server keeps its
last accepted state, snap-backs the entity on the next snapshot, counts the rejection. 20 in 60 s ->
disconnect with reason `validation`, audited. The owner is not changed by a rejection, which keeps the
common case (a hitch) cheap.

### 5. Work order

Each step is one or two issues of size S or M. Mapped to the milestones in
[milestones.md](milestones.md).

| # | Step | Milestone | Size | Done when |
|---|---|---|---|---|
| 1 | `sixm-security` skeleton: crate doc, `error.rs`, `config.rs` with documented `Limits`, `audit.rs` | M3 | S | crate builds, defaults are in one file, `cargo xtask layering` passes |
| 2 | `key.rs` + `signature.rs`: Ed25519 verify and sign, `kid` and `key_id`, `KeySet`, no domain byte | M3 | S | known-answer vectors; an unknown `kid` and an unknown `key_id` both fail closed |
| 3 | `token.rs` + `ticket.rs`: the 115-byte session token and the 163-byte join ticket, encode and verify | M3 | M | known-answer vectors for both; wrong length and unknown `kid` refused; fuzz targets 1 and 2 in CI |
| 4 | `redemption.rs`: nonce cache, lifetime sweep, cap, eviction order | M3 | S | replay rejected; sweep does not leak; bounded memory under 10 000 inserts |
| 5 | `event.rs` + `event/schema.rs`: schema model, decoding, per-field bounds | M3 | M | table-driven tests; depth and size limits; fuzz target 3 |
| 6 | `rate.rs`: token buckets, three key kinds, sweep | M3 | S | boundary arithmetic; 1 M takes in one second stays O(1) each |
| 7 | `admission.rs`: the three modes and the 8-player cap, exposed as the `AdmissionPolicy` that `sixm-net::try_admit` calls | M3 | S | unit: licensed, developer and offline; the ninth player is rejected |
| 8 | Wire the gates into the handshake and the event path: `Hello` version, ticket, buckets, the two violation thresholds; developer mode without services | M3 | M | `sixm-bot` joins a dev server with no services; ticket mode rejects a replayed nonce and a ticket for another server |
| 9 | `sixm-net::identity`: certificate fingerprint verification for `quinn`, pinned set, TOFU record | M3 | M | self-signed test server; wrong fingerprint rejected; changed fingerprint is a hard stop |
| 10 | `sixm-sync::validate`: per-tick bounds (networking §7.3), caps from `SyncConfig`/build data, counters, snap-back (M4-004 owns the checks; M2 measures the caps) | M4 | M | recorded replay with injected teleports; zero false positives on the D1 trace |
| 11 | `sixm-sync::ownership`: request, distance, lease, capability, deterministic hand-over | M4 | S | two bots claim one ped; exactly one wins |
| 12 | `capability.rs` + the generated `Capability` enum; codegen fails on an unannotated WIT function | M6 | M | codegen test in CI; `effective()` fails closed both ways |
| 13 | `sixm-resources::manifest` + `package/digest`: parse, canonical paths, file hashing | M6 | M | fuzz target 4; `..`, absolute paths and links rejected |
| 14 | `sixm-resources::signature` + `trust`: package verification, operator policy, enabled digests | M6 | M | tampered file, unknown `key_id`, edited policy all fail closed |
| 15 | Host-function capability argument in the generated glue, and the audit hook | M6 | M | one denied call per capability in an integration test; no unguarded `pub fn` remains |
| 16 | Sandbox verification obligations (§8.1): fuzz targets 5 and 6, patch-release tracking note in `sixm-scripting` | M6 | M | fuzz corpus runs 100 k executions clean in CI |
| 17 | CEF origin, navigation and CSP enforcement, scheme allowlist | M7 | M | integration: a page cannot reach a remote host, another origin, or a file |
| 18 | Auth service: argon2id parameters, token minting, refresh rotation with reuse detection, `kid` rotation with overlap | M8 | M | unit + integration; a retired `kid` stops verifying once the overlap ends |
| 19 | Ticket key distribution and licence enforcement at the master list | M8 | M | unlicensed server absent from the list and its tickets refused |
| 20 | Update-manifest verification in the launcher against the pinned root anchors (with `sixm-security::signature`): the chain, the manifest and the channel rules are M5-005, revocation is M8-018 | M5 (M5-005); M8 (revocation, M8-018) | S | bad signature, unknown root key, expired/revoked release-key certificate, downgrade (`sequence`/`expires_at`) all refuse and keep the old DLL |

Steps 1-9 are the M3 security core and are the only ones that can block the network core; 10-11 ride
on M4's sync work; 12-16 are M6 with [scripting.md](scripting.md)'s own order; 17 depends on spike 8's
result; 18-19 are M8, 20 spans M5 (manifest, M5-005) and M8 (chain, M8-018), and none unblocks
anything before it.

### 6. Tests

| Kind | Where | What |
|---|---|---|
| Unit | `crates/core/security/src/**` `mod tests` | bucket arithmetic, token and ticket round-trip, wrong length, unknown `kid`, `effective()` both ways, cache sweep, the 8-player cap |
| Unit | `crates/core/resources/src/**` | manifest parse, path canonicalisation, digest comparison |
| Integration | `crates/core/security/tests/`, `crates/core/resources/tests/` | replay, tampered package, unknown key, edited policy |
| Integration | loopback QUIC with a test server | handshake order, protocol mismatch, ticket rejection, fingerprint mismatch |
| `sixm-bot` | `apps/bot` scenarios | flood an event name, flood the aggregate, send malformed payloads, claim an entity it does not own, teleport, reconnect with a spent ticket |
| Fuzz | `cargo-fuzz`, one crate per surface, nightly CI job | 1 `token_decode`, 2 `ticket_decode`, 3 `event_payload`, 4 `manifest_parse` (M6), 5 `lua_chunk` and 6 `host_function` (M6), 7 `ui_bridge` (M7) |
| In-game | `sixm-client` in the layer | the client process holds no credential; a UI page reaches no network, no other origin and no file (§11 item 5) |

Fuzz targets 1-3 land with step 3/5 (M3), 4-6 with M6 (step 15), 7 with M7. Each target runs a
60 s budget per PR and a 300 s run on the weekly schedule, targets 5 and 6 four times as long because
each of their runs starts a whole host; the `fuzz` crates are separate workspaces because
cargo-fuzz needs nightly and the project toolchain is pinned stable.

### 7. Spike dependencies

| Spike | Question this document depends on | If the answer is not the expected one |
|---|---|---|
| M1 spike 8 (CEF with the game) | Does a layer let the client start the UI helper, and does OSR give one renderer per origin? | If the client may not start it, the launcher does ([ui.md](ui.md) §8); if one renderer per origin does not hold, the per-resource origin claim weakens and [ui.md](ui.md) open question 4 decides between per-resource browsers and frames |
| M1 spike 12 (Proton) | The same question on Linux, plus where a refresh token can be stored without DPAPI | If the sandbox cannot run under Wine, there are no pages there (§11 item 7) and Linux UI is off in v1 ([answers-A](../bootstrap/answers-A.md) Q6); refresh-token storage on Linux is M10-009 either way (open question 5) |
| M1 spike 6 (QUIC under larp) | Whether the client DLL reaches the server directly. It does ([networking.md](networking.md) §2.3) | If traffic must go through a launcher relay, the TLS peer becomes the relay: server fingerprint verification moves to an application-layer check, and §7.3's model changes (marked here, decided in [networking.md](networking.md)) |
| M1 spike 10 (mlua in the DLL) | The cost of the interrupt on Windows | If a look at the clock is too expensive there, it happens less often, which changes the granularity of the stop policy (§6) |
| M1 spike 11 (VIctory loader) | Nothing in v1; VIctory is M10 | No change |

## Open questions

1. **Renderer sandbox: decided** (§11 item 7): the browser runs in a program of its own with the
   sandbox on, and there are no pages where it cannot start. Still open: whether a layer lets the client
   start that program, and whether the sandbox starts under Wine ([ui.md](ui.md) open questions 5 and 8).
2. Server identity for an unlisted server: resolved. Listed servers use the master-list fingerprint; an unlisted server (developer mode, LAN) uses trust on first use, with the fingerprint shown in the launcher and a hard error if it later changes. No mDNS in v1.
3. **Ticket handoff mechanics.** §7.2 puts the ticket in the launcher's single-use session file and
   refreshes it through the status file. With a 60 s ticket lifetime that round trip is on the
   critical path of every slow join, so: is it fast enough, or is a local broker (a named pipe in the
   launcher) worth the extra local surface? M5 measurement, [launcher.md](launcher.md) §9.2.
4. **How long a layer start actually takes**, from the launcher's Play to the first QUIC connect —
   the interval the 60 s ticket lifetime must cover, and the one number that decides open question 3.
   Unmeasured. M5.
5. **Refresh-token storage on Linux: resolved (M10-009).** The Secret Service where one answers,
   chosen at each start; else a `0600` file under `$XDG_CONFIG_HOME/sixm`; else the launcher keeps
   the session until it is closed. Windows uses DPAPI.
6. **Event schema versioning.** A client and a server can run different versions of the same resource,
   so two schemas for one event name can be live at once. Is a version field in the envelope enough,
   or must the handshake exchange a schema digest per resource and refuse a mismatch? M6.
7. Signed operator policy for clients: resolved (M6-027). The server signs one statement per signed
   package with its identity key and sends it with the advertisement (§10).
8. **Vehicle and ped speed caps.** The initial per-tick caps (ped sprint 8.0 m/s, vehicle 60 m/s,
   networking §7.3, §5.2 here) are assumptions. Measure the fastest ped movement and vehicle on
   1.0.2.1 in M2, and check on the D1 trace whether legitimate movement exceeds the per-tick cap
   during a network hitch (M4-004; networking open question 15). Until then the rejection policy is
   deliberately non-punitive, and caps are tuned in M2/M4, not in this document.
9. Answered: Luau's `debug` library has no function that reaches into another one's variables or sets
   a hook ([ADR-0038](decisions/0038-luau.md)).
10. Unsigned packages: resolved. Allowed only on a developer-mode server, which logs a warning per resource and tells each client in the handshake; clients show a "developer server" banner. A licensed server refuses unsigned resources.
11. **Does one event validation cost 5 µs** as [scripting.md](scripting.md) §10.1 assumes? If a
    schema decode plus a bucket check is more expensive, the 64/s per-client cap has to drop before
    M9 rather than at M9, because the cap exists to bound the tick, not to be tuned by it. M6
    benchmark, re-measured in M9.
