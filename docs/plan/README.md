# SixM plan

SixM is a source-available multiplayer platform, free for what is not commercial
([ADR-0040](decisions/0040-noncommercial-license.md)), for GTA VI, in the spirit of FiveM.
It runs on the Xbox Series build 1.0.2.1 through community compatibility layers on PC, and is
written in Rust only.

## Vision

A FiveM developer opens SixM and recognises resources, events, exports, commands, state bags and UI
pages within minutes, then finds typed APIs, hot reload, a profiler and a debugger that FiveM lacks.
A server operator gets more players per process, less bandwidth and less client overhead than FiveM
on comparable hardware, measured and published ([fivem-baseline.md](fivem-baseline.md)).

## Goals (v1)

1. The MVP of [ADR-0001](decisions/0001-mvp-scope.md): players and bots see each other, walk,
   sprint, drive, enter and leave vehicles, and rejoin, passing the recorded exit test.
2. Secure by design: the client is never trusted ([ADR-0007](decisions/0007-security.md)).
3. Performance budgets as requirements ([ADR-0015](decisions/0015-performance-budgets.md)).
4. FiveM concepts kept, developer experience improved ([ADR-0017](decisions/0017-fivem-spirit.md),
   [ADR-0018](decisions/0018-scripting-experience.md)).
5. Several game builds and layers without core changes ([ADR-0012](decisions/0012-game-builds.md),
   [ADR-0002](decisions/0002-runtime-layers.md)).

## Non-goals (v1)

Everything in [ADR-0014](decisions/0014-later-scope.md): content streaming, voice, anti-cheat, a
FiveM API shim, Discord/Steam login, the wasmtime host, a native PC build adapter, multi-process
worlds. Also never: touching the publisher's online services, shipping game assets (R5), or
loading ViceHook or Kerosene at runtime ([ADR-0003](decisions/0003-rust-only.md)).

## Documents

| Document | Content |
|---|---|
| [architecture.md](architecture.md) | tree, crates, layering, frame and tick walkthroughs, threads, budget split |
| [performance.md](performance.md) | D15 budgets and how each is measured; launcher budgets; M9 method |
| [fivem-baseline.md](fivem-baseline.md) | FiveM figures we compare against |
| [scaling.md](scaling.md) | How many players one server carries, measured, and what breaks first |
| [networking.md](networking.md) | transport, messages, snapshots, ownership, interest, bandwidth |
| [scripting.md](scripting.md) | mlua host, WIT, capabilities, FiveM mapping, developer tools |
| [ui.md](ui.md) | CEF UI pages, compositing, focus, script-UI bridge |
| [game-adapter.md](game-adapter.md) | `sixm-host` and `sixm-gta6`: discovery, build data, invoker, tick, spawning |
| [launcher.md](launcher.md) | layer detection, install, updates, connect, log export |
| [services.md](services.md) | accounts, join tickets, master list |
| [security.md](security.md) | threat model and controls |
| [observability.md](observability.md) | logs, dumps, metrics, record/replay |
| [risks.md](risks.md) | R1-R9 |
| [milestones.md](milestones.md) | M0-M10 and Later |
| [next-steps.md](next-steps.md) | Where the work stands, what can be tested now, what can go on side by side |
| [optimization.md](optimization.md) | What makes server, scripts and client faster and smaller, in which order |
| [decisions/](decisions/) | ADR-0001 to ADR-0043 (ADR-0001 to ADR-0018 are D1-D18; later numbers are added as decisions are made) |
| [research/third-party.md](research/third-party.md) | digest of the submodules |
| [../bootstrap/answers-A.md](../bootstrap/answers-A.md) | owner's answers to the digest's open questions |

## Glossary

One term per concept. Seed from `docs/bootstrap/00-context.md` §6, extended.

**Platform and process**
- **Layer**: a compatibility layer that runs the Xbox build on PC (larp, its forks, VIctory).
- **Mods folder**: a folder whose `.dll`/`.asi` files a layer loads at start (larp: three folders, `research/third-party.md` § Mods loader).
- **Host**: SixM code that enters the game process through a layer (`sixm-host`).
- **Host profile**: the per-layer loading contract in `sixm-host` (timing, module-name hints, present-path quirks).
- **Layer data**: a layer's folders and executables in `data/layers/<layer>.toml`, read by `sixm-layers` ([ADR-0026](decisions/0026-layer-data.md)).
- **Adapter**: a crate that knows a third-party tool or the game (`sixm-host`, `sixm-gta6`, `sixm-ui-cef`).
- **Core**: game-agnostic crates.
- **Client DLL**: `sixm-client.dll`, the `cdylib` the layer loads.
- **Launcher**: the Slint desktop app users install.
- **Spike**: an M1 experiment that produces throwaway code and a written result.

**Game access**
- **Game image**: the mapped `game_scarlett_master` module inside the layer's process.
- **Build**: one release of the game image; **build id**: PE timestamp + image hash ([ADR-0022](decisions/0022-build-identity.md)).
- **Build data**: per-build file with native ids, offsets, signatures and task tokens (`data/builds/`).
- **Native**: a game script function, identified by a 64-bit **native id**.
- **Cell**: one 8-byte argument or result slot of a native call; entities and vectors take two.
- **Invoker**: the code that calls a native with cells.
- **Script thread**: the game script thread SixM runs on, chosen by **election**.
- **Tick carrier**: the native handler whose detour drives SixM's per-frame **client tick** ([ADR-0021](decisions/0021-tick-without-fibers.md)).
- **Spawn task**: the async game task behind a create native; **late pin**: a spawn task still pinned after its timeout.
- **Present hook**: our detour on DXGI `Present` ([ADR-0019](decisions/0019-present-hook.md)); **compositor**: the code in it that draws UI pages.
- **Frame generation (FG)**: DLSS-G, FSR-FG or XeSS-FG inserting generated frames between rendered ones.
- **Frame**: one displayed image on the client.

**Networking and world**
- **Session**: one authenticated client connection to a server.
- **Server tick**: one step of the server's fixed-rate simulation (30 Hz initial).
- **Entity**: a replicated ped, vehicle or object; **entity id**: its generational id on the server.
- **Owner**: the client that simulates an entity, as assigned by the server.
- **Snapshot / delta**: the full state, or the change since a **baseline** the client acknowledged.
- **Interest management**: choosing which entities each client receives.
- **Interpolation buffer**: the observer's delay buffer that smooths remote entities.
- **Routing bucket**: a separate world on one server; entities and players see only their bucket.
- **Recording**: a file of a session's network traffic that `sixm-bot` can replay.

**Scripting and UI**
- **Resource**: a signed package of scripts, UI and data loaded by a server, described by `resource.toml`.
- **Net event**: a declared, typed event between client and server.
- **Export**: a function one resource exposes to others.
- **State bag**: replicated key-value state attached to an entity, player or the server.
- **Convar**: a server configuration variable, set in `server.toml` or by a script.
- **Capability**: a permission a resource declares in its manifest and the server operator grants.
- **UI page**: a resource's HTML/CSS/JS page, rendered by the UI backend (FiveM calls it NUI).
- **Focus**: the state where a UI page receives keyboard and mouse input instead of the game.

**Services**
- **Account**: a SixM identity (email + password).
- **Session token**: a short-lived signed proof of an account.
- **Join ticket**: a short-lived proof of an account, for one server.
- **Server identity**: the key pair a server makes for itself; players and services know it by the public half ([services.md](services.md) §5).
- **Guest**: a player without an account, known by a name that nothing proves. The operator decides whether guests may join.
- **Developer mode**: a server that starts unsigned resources (`sv_dev_mode`). It says nothing about players.
- **Master list**: the services' list of servers that asked to be on it; **heartbeat**: a server's periodic report to it.
