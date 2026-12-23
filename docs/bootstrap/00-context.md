# SixM — Shared context for bootstrap sessions A, B, C

Every bootstrap prompt (A, B, C) starts by reading this file. It is the single source for the
locked decisions (D1–D18). If a session finds a fact that contradicts this file, it records the conflict as
an open question. It never edits a locked decision on its own.

## 1. Project

SixM is a source-available multiplayer platform for GTA VI, in the spirit of FiveM.
The team is 2 developers plus AI agents. Size each issue so that one person plus AI can finish it
in 1–3 days. Everything is written in English. The work goes to GitHub later. Do not create
GitHub issues, milestones or PRs, and do not push.

Rules for every session:
- When a fact is uncertain, record it as an open question or a research spike. Never present a
  guess as a fact.
- Every claim about a third-party tool cites a file path, plus the line when it matters.
- Use the same term for the same thing everywhere (see the glossary, §6).
- Never modify anything under `third_party/`.
- Put scratch files in the session's scratchpad, not in the repo.

## 2. Game and runtime context

- GTA VI is only on consoles. PC players run the **Xbox Series build 1.0.2.1**
  (`game_scarlett_master.exe`, PE timestamp `1794606036`) through community compatibility layers.
  A native PC build will come later.
- `third_party/` holds git submodules. They are reference material and runtime dependencies.
  SixM code reaches them only through adapters. **ViceHook and Kerosene are demonstration and
  reference material only**: SixM never installs, loads or requires them at runtime. Everything
  ViceHook does (image discovery, native table scan, invoker, script thread election, tick,
  async spawn tasks, plugin loading) is reimplemented in pure Rust in `sixm-host` and `sixm-gta6`.
  Ported logic gets a `THIRD_PARTY_NOTICES.md` row (MIT). Licenses (verified):

  | Submodule | License |
  |---|---|
  | larp | GPL-3.0-or-later (`third_party/larp/Cargo.toml`) |
  | larp-amd | GPL-3.0 |
  | ReVictory-RDNA3 | GPL-3.0 |
  | victory-bogdy | GPL-3.0 |
  | vicehook | MIT |
  | Kerosene | MIT |

- Facts already verified (cite them, do not re-derive):
  - larp's `mods\` loader (`third_party/larp/apps/larp/src/mods.rs`, header doc) loads every
    `.dll`/`.asi` from `<larp-root>\mods`, `<exe-dir>\mods` and `%LOCALAPPDATA%\larp\mods`, removing
    duplicates by file name. `LARP_NO_MODS=1` disables it. `.asi` files next to `ViceHook.dll` are
    left to ViceHook. `LARP_HOST_NAME` changes the main module name that mods see.
  - larp presents frames through host D3D12/DXGI (`third_party/larp/crates/larp-gpu/src/host.rs`,
    `present_flags() -> DXGI_PRESENT`). It may also install frame-generation hooks (Streamline,
    the MFG unlocker, see `mods.rs`) on the same swapchain.
  - larp ships a `-linux-proton` release (`third_party/larp/README.md`).
  - Unverified: whether larp-amd, ReVictory-RDNA3 and victory-bogdy load DLLs from `mods\` the same
    way. Their READMEs do not say. This is a spike.

## 3. Locked decisions (do not re-open; session B writes one ADR per row)

| # | Topic | Decision |
|---|---|---|
| D1 | MVP | Two real players plus bots on one server see each other, walk, sprint and drive together, enter and leave vehicles (as driver and as passenger), and disconnect and rejoin. **Exit test** (initial thresholds, tuned in M4): 2 real clients + 6 `sixm-bot`s, a 30-minute session at 100 ms simulated round-trip time, no crash, remote position error ≤ 0.5 m on foot and ≤ 2 m in a vehicle (measured by comparing the owner's log with the observer's log), a join or leave visible to others within 2 s. |
| D2 | Runtime layers | Support larp and its forks first, VIctory second. Install path for larp: `%LOCALAPPDATA%\larp\mods` (per user, does not touch the layer's install). Install paths for the other layers come from a spike. |
| D3 | Language | **Rust only** for SixM code. We write our own native-table scanner, native invoker, script-thread tick hook, DXGI present hook and input hook. ViceHook and Kerosene (C++) are reference only. Function hooking uses a pure-Rust detour crate that works on the stable toolchain (retour is the candidate; confirm in M1). Prebuilt third-party native libraries used through Rust bindings are allowed: Lua (vendored by mlua) and CEF. |
| D4 | License | **Replaced by [ADR-0040](../plan/decisions/0040-noncommercial-license.md): PolyForm Noncommercial, no GPL code.** Before: SixM is **GPL-3.0-or-later**. We may reuse code from every `third_party` project (all are GPL-3 or MIT). Each reused piece gets a row in `THIRD_PARTY_NOTICES.md` (source, path, license, commit). |
| D5 | Scripting | v1: **Lua 5.4 through `mlua`** (vendored, the same Lua version FiveM uses), on the server and the client. The API is defined **once in WIT**. An `xtask` generator turns it into the mlua glue, LuaLS type stubs (`---@meta`) and API docs, so the later wasmtime host reuses the same definition. Each resource gets its own Lua state. Sandbox: no `io`, `os`, `debug`, `package.loadlib` or `ffi`; text chunks only (`load` refuses bytecode); a memory cap through mlua's memory limit; a CPU budget per tick through an instruction-count hook. Capabilities are checked in the host functions (D7). **Later:** a wasmtime host on the same WIT API adds Rust, JS/TS, C#, C/C++ and other guests safely; no API change for Lua resources. |
| D6 | Netcode | Our own sync on top of game natives. We do not reuse the game's online code. **Authority model:** the server decides who owns each entity; the owning client simulates it (game physics only run on clients); the server validates every update (speed, teleport, state changes) and can take ownership back. **Scale:** no fixed player number. The goal is the most players per server process that the hardware allows, measured and published in M9. v1 is one process. |
| D7 | Security | Secure by design. Anti-cheat is not in v1. The client is never trusted: events are declared, typed, schema-validated and rate-limited. The server decides ownership and authority. Resources are signed. Scripts only get the capabilities they are granted (deny by default). Session tokens are short-lived. Secrets never reach the client. |
| D8 | Identity | v1: **own accounts only** (email + password, argon2id, short-lived signed session tokens). Discord and Steam are Later. SixM hosts the central services: auth, master list, server browser, license keys. |
| D9 | Server licensing | Without an official license key, a server runs with at most **8 players** (developer mode). It can run without the central services (LAN/offline dev) under the same limit. The code is GPL, so a fork can remove the cap from the binary; we accept that. Real enforcement lives in the services: only licensed servers appear on the master list and can validate central-account session tokens. Document this. |
| D10 | In-game UI | The same model as FiveM's NUI: resource UI pages in **HTML/CSS/JS**, rendered by **CEF** (through the `cef` Rust bindings, tauri-apps/cef-rs) in **off-screen rendering mode with shared textures** (accelerated paint, no CPU copy). The texture is composited in our DXGI present hook on the game's D3D12 device. No separate window. Behind the `sixm-ui` trait (backend crate `sixm-ui-cef`). Performance rules, to beat FiveM: CEF starts only when a connected server has a resource with a UI page; one browser with one isolated frame per resource (its own origin); repaint only when dirty; UI frame rate capped (60 fps by default); renderer processes counted in the D15 budget. JS side keeps FiveM's shape: the page receives messages from client scripts and posts callbacks back to them (the `SendNUIMessage` / `RegisterNUICallback` pattern), with typed messages. egui allowed for developer tools only. Rejected: wry (separate window on top of the game), Ultralight (proprietary, conflicts with the GPL), a non-JS renderer (breaks the FiveM UI model). |
| D11 | Delivery | The **SixM Launcher** is what users install. It uses the runtime layer the user already installed: it detects the layer, installs the SixM client DLL into that layer's mods folder, checks versions and starts the game. The client DLL is required because SixM code must run inside the game process. The launcher UI uses **Slint** (native, low memory, GPL-3 license option, no webview). |
| D12 | Game builds | Plan for several game builds from day one. Every native id, hash, offset, signature and task token lives in per-build data files (`data/builds/<build-id>.toml`), selected at runtime. The build is identified by PE timestamp plus a hash of the image. Only 1.0.2.1 is filled in. An unknown build means the client refuses to start and logs the reason; it never guesses. |
| D13 | Platforms | Dedicated server and launcher: Windows and Linux. The client DLL is **always a Windows target** (`x86_64-pc-windows-msvc`). On Linux it runs inside larp's Proton release (spike). Crates that only make sense inside the game process start with `#![cfg(windows)]`, so the workspace still builds and lints on Linux. |
| D14 | Later (not v1) | Custom content streaming, voice chat, anti-cheat, a FiveM API compatibility shim, Discord and Steam login, the wasmtime host with more scripting languages, a native PC build adapter, splitting one world across several processes. Leave room in the architecture. Each gets a placeholder milestone with no issues. |
| D15 | Performance | Performance and memory are requirements, not later polish. Client budget: ≤ 1 ms CPU per frame added to the game thread; ≤ 150 MB extra RAM without UI; CEF processes measured in M1 and given their own budget (initial: ≤ 250 MB). Server: a fixed simulation tick (30 Hz to start) with a per-tick CPU budget; no allocation in hot loops; data-oriented state (structure of arrays plus generational ids, no ECS framework in v1). Every hot path gets a criterion benchmark. A budget regression fails review. |
| D16 | Base stack | `tracing` for logs. Config in TOML. `thiserror` in libraries, `anyhow` only in binaries. Server I/O on tokio; simulation on its own thread, never inside async tasks. Transport: QUIC through `quinn` (unreliable datagrams for snapshots, streams for reliable messages), behind a `sixm-net` interface so it can be replaced if M9 measurements say so. Wire format: hand-written, quantized, bit-packed snapshots and deltas; control messages in `bitcode`, with the exact version pinned and tied to the protocol version. Client threads talk through lock-free SPSC queues. Server allocator: mimalloc, kept only if a benchmark shows a gain. |
| D17 | FiveM spirit | A FiveM developer must recognize every concept, and most names, within minutes. The architecture supports these from v1: resources that start, stop and restart (`ensure`, `restart`); a declarative manifest `resource.toml` whose fields mirror `fxmanifest.lua` (`client_scripts`, `server_scripts`, `shared_scripts`, `ui_page`, `files`, `dependencies`); network events between client and server (`RegisterNetEvent`, `TriggerServerEvent`, `TriggerClientEvent`, `AddEventHandler`); exports between resources; commands; per-entity replicated state (state bags); routing buckets (separate worlds on one server); convars and `server.cfg`; coroutine threads with `Wait` (`CreateThread`); a server console. SixM differs only where it buys safety or a better developer experience (D18), and each difference is listed in `docs/plan/scripting.md`. Game access for client scripts goes through a typed, game-agnostic API; raw native calls are a capability that a resource must declare. |
| D18 | Scripting experience | Better than FiveM while staying close to it: (1) typed API: LuaLS stubs generated from WIT give autocomplete and type checks in any editor; (2) typed events: a resource declares its net events with a schema in the manifest, the server validates them (D7), and the stubs type the handlers; (3) hot reload in developer mode: file changes restart the resource automatically; (4) errors with `resource:file:line` and a Lua stack trace, on both sides, shown in the server console and an in-game dev console; (5) a per-resource profiler (CPU per tick, memory, event counts), like FiveM's `resmon` but on server and client, exportable; (6) a debugger through the Debug Adapter Protocol in developer mode; (7) headless resource tests: `sixm-bot` runs client scripts with no game and a test runner checks results; (8) a `sixm` CLI to scaffold a resource, run a dev server, lint and pack/sign. |

## 4. Known risks

- **R1 — Present hook under larp.** larp owns the swapchain and may stack frame generation
  (Streamline, DLSS FG, MFG unlocker) on it. Our present hook and UI drawing must coexist with
  those hooks without breaking frame pacing. Spike before any UI work.
- **R2 — Entity spawning.** GTA VI has no plain `CREATE_PED`. Entities are created by async natives
  that need task-type tokens bound to the calling script thread's program
  (`third_party/vicehook/docs/SPAWNING.md`). This is the first hard blocker for D1 and the first
  spike.
- **R3 — larp network sandbox.** `third_party/larp/crates/larp-hle/src/modules/net.rs` limits the
  *title's* Winsock/WinHTTP imports to loopback. A mod DLL that calls the host's Winsock directly
  should not be affected. Verify with a spike before any client network work.
- **R4 — Game entity limits.** The client can show only a limited number of peds and vehicles.
  Interest management must send each client only the nearest N entities, with N per build.
- **R5 — Legal.** The layers are built for offline story mode. A public multiplayer platform
  carries more risk under the publisher's terms. Never touch the official online service. Ship no
  game assets.
- **R6 — Linux client.** larp ships a Proton release. Whether its mods loader, our DLL, QUIC and
  the present hook work under Proton is unverified. Spike.
- **R7 — CEF inside a layer-run game.** CEF spawns helper processes, needs its DLLs and resources
  on disk, and its shared textures must reach the game's D3D12 device. Gotcha: larp loads **every**
  `.dll` in the mods folders (`mods.rs`), so CEF's DLLs must never be installed there; they live in
  a SixM folder (for example `%LOCALAPPDATA%\SixM\cef\`) and are loaded by full path. Unknown under
  Proton. Spike before UI work.
- **R9 — Lua sandbox escape.** mlua runs Lua natively in the server process and, for scripts the
  server sends, in the game process of players. A Lua VM bug or an unsafe host function can escape
  the sandbox (FiveM carries the same risk). Mitigation: stripped standard library, no bytecode
  loading, latest Lua patch release, capability checks in every host function, fuzzing of host
  functions, and the later wasmtime host for untrusted languages.
- **R8 — Game build churn.** A new game build moves offsets and signatures. Mitigation:
  per-build data (D12), signature scans with checks, and a tool that diffs two builds.

## 5. Target architecture and crate structure

One Cargo workspace. **The folder a crate lives in is its layer**, so the tree alone shows the
architecture, and the layering check works on paths.

### 5.1 Repository tree

```
sixm/
  apps/                 binaries only; thin: parse args and config, wire crates, run
    client/             sixm-client      cdylib loaded into the game (Windows only)
    server/             sixm-server      dedicated server
    bot/                sixm-bot         headless client for tests and load tests
    launcher/           sixm-launcher    Slint desktop app                        (M5)
    cli/                sixm-cli         `sixm` resource developer CLI            (M6)
    ui-helper/          sixm-ui-helper   CEF subprocess executable                (M7)
    services/           sixm-services    central services                         (M8)
  crates/
    core/               game-agnostic; never depends on crates/adapters
      telemetry/        sixm-telemetry                                            (M0)
      common/           sixm-common
      proto/            sixm-proto
      net/              sixm-net
      sync/             sixm-sync
      world/            sixm-world
      game-api/         sixm-game-api
      client/           sixm-client-core
      security/         sixm-security                                             (M3+)
      resources/        sixm-resources                                            (M6)
      scripting/        sixm-scripting                                            (M6)
      ui/               sixm-ui                                                   (M7)
      central/          sixm-central                                              (M8)
    adapters/           the only code that knows a third-party tool or the game
      host/             sixm-host
      gta6/             sixm-gta6
      layers/           sixm-layers                                               (M2/M5)
      ui-cef/           sixm-ui-cef                                               (M7)
  wit/                  the scripting API, defined once (D5)                     (M6)
  data/builds/          per-game-build data files (D12)
  xtask/                repo tooling: layering check, codegen, packaging
  docs/                 plan, ADRs, bootstrap prompts
  third_party/          submodules, reference only (never a path dependency)
```

Directory names drop the `sixm-` prefix; package names keep it. Session A creates every entry with
no milestone tag; the others are created by the first issue that needs them.

### 5.2 What each crate owns

| Package | Layer | Owns |
|---|---|---|
| `sixm-client` | app | the DLL entry point; wires `sixm-host` + `sixm-gta6` + `sixm-client-core` |
| `sixm-server` | app | the server binary; no game-specific code |
| `sixm-bot` | app | a headless client with a fake game; tests, load tests, resource tests |
| `sixm-launcher` | app | layer detection, DLL install, connect, start the game |
| `sixm-cli` | app | scaffold, dev server, lint, pack and sign resources |
| `sixm-ui-helper` | app | the CEF subprocess, installed outside the mods folder |
| `sixm-services` | app | auth, master list, license keys |
| `sixm-telemetry` | core | metrics registry, crash record, position log, log paths, the load-test step-up (ADR-0025) |
| `sixm-common` | core | logging setup, config loading, shared ids; nothing else |
| `sixm-proto` | core | wire messages, protocol version, bit-packing |
| `sixm-net` | core | transport (quinn), sessions, handshake |
| `sixm-sync` | core | ownership, interest management, snapshots and deltas, interpolation |
| `sixm-world` | core | server world state, data-oriented |
| `sixm-game-api` | core | traits in game terms (Game, World, Entity, Ped, Vehicle, Player, Camera, Input, Tick, Frame); no native ids, addresses or third-party types |
| `sixm-client-core` | core | client logic, using only game-api, net, sync, proto (and ui, scripting later) |
| `sixm-security` | core | split by concern when first needed (tokens, event schemas, rate limits) |
| `sixm-resources` | core | resource packages, `resource.toml`, signing, download |
| `sixm-scripting` | core | mlua host, API glue generated from `wit/`, capabilities, resource lifecycle, profiler |
| `sixm-ui` | core | the UI trait and the script <-> UI message bridge |
| `sixm-central` | core | central services logic: accounts, sessions, licenses, listing (ADR-0024) |
| `sixm-host` | adapter | entry into the game process: DllMain, image discovery, tick, present and input hooks; one profile per layer |
| `sixm-gta6` | adapter | `sixm-game-api` on GTA VI natives: scanner, invoker, script thread, async spawn tasks, build data loader |
| `sixm-layers` | adapter | layer filesystem facts from `data/layers/*.toml`, shared by host and launcher (ADR-0026) |
| `sixm-ui-cef` | adapter | CEF off-screen rendering, shared textures, input forwarding |

Dependency direction: `apps -> adapters -> core`, and `apps -> core`. Inside core, a crate depends
only on crates listed above it in the table (`telemetry` at the bottom, then `common`).

### 5.3 Conventions inside every crate

Layout:
```
<crate>/
  Cargo.toml
  src/
    lib.rs          crate doc + `mod` lines + `pub use` of the public API; no logic
    error.rs        one `Error` enum (thiserror) and `pub type Result<T>`
    config.rs       only if the crate has settings: a serde struct with documented defaults
    <concept>.rs    one module per concept, named after it (`snapshot.rs`, `invoker.rs`)
    <concept>/      sub-modules when a concept grows; `<concept>.rs` + `<concept>/`, no `mod.rs`
    generated/      code written by `cargo xtask codegen`; header "generated, do not edit"
  tests/            integration tests through the public API only
  benches/          criterion benchmarks for hot paths (D15)
  examples/         runnable usage, when it helps a reader
```

Rules:
1. **Crate doc first.** `lib.rs` starts with a `//!` block with four headings: *Owns*, *Must not*,
   *Depends on*, *Entry points*. It is the crate's only README.
2. **Small public surface.** Everything is `pub(crate)` unless another crate needs it. The public
   API is re-exported from `lib.rs`, so a reader sees it in one file.
3. **Names in domain terms.** No `utils`, `helpers`, `manager`, `misc` or `common` modules inside a
   crate. A module name is a noun from the glossary.
4. **`unsafe` stays in adapters.** Every core crate has `#![forbid(unsafe_code)]`. In adapters,
   each `unsafe` block has a `// SAFETY:` comment (clippy `undocumented_unsafe_blocks = deny`), and
   raw FFI sits in a module named `ffi` or `raw`, wrapped by safe functions.
5. **Platform code is visible.** Windows-only crates start with `#![cfg(windows)]`. Inside a
   cross-platform crate, platform code lives in `platform/windows.rs` and `platform/linux.rs`, not
   in scattered `cfg` attributes.
6. **Apps hold no logic.** `main.rs` reads args and config, builds the crates' types and runs
   them. Anything worth a test lives in a crate.
7. **One place for versions.** Every external dependency is declared in `[workspace.dependencies]`;
   crates use `dep = { workspace = true }`. No default features that pull in heavy dependencies.
8. **Generated code is committed** and CI runs `cargo xtask codegen --check` to keep it in sync.
9. **Size.** Split a file over about 500 lines or a function over about 60 lines unless the
   split hurts reading.
10. **Tests next to code.** Unit tests in a `#[cfg(test)] mod tests` at the end of the file;
    cross-crate behavior in `tests/`; every bug fix adds a regression test.

### 5.4 Layering rules (written into `docs/plan/architecture.md`, enforced by `xtask`)

1. Nothing under `crates/core/` depends on anything under `crates/adapters/` or `apps/`.
   `cargo xtask layering` reads `cargo metadata`, classifies each crate by its path, and fails on
   a violation or on a crate outside `apps/`, `crates/core/`, `crates/adapters/` and `xtask/`.
2. Only `sixm-gta6` knows native ids, hashes, offsets or the 16-byte cell layout
   (`third_party/vicehook/sdk/inc/types.h`).
3. Only `sixm-host` and `sixm-layers` know how a layer loads DLLs and where its folders are (ADR-0026).
4. A new layer is a new host profile (a new crate only if its loading contract differs). A new game
   build is a new data file. A native PC build is a new host profile plus build data. None of these
   change core crates.
5. The server binary contains no game-specific code.
6. No crate depends on a path under `third_party/`.

## 6. Glossary (seed; session B completes it)

- **Layer**: a compatibility layer that runs the Xbox build on PC (larp, its forks, VIctory).
- **Host**: SixM code that enters the game process through a layer (`sixm-host`).
- **Adapter**: a crate that knows a third-party tool or the game (`sixm-host`, `sixm-gta6`, `sixm-ui-cef`).
- **UI page**: a resource's HTML/CSS/JS page, rendered by the UI backend (FiveM calls it NUI).
- **Capability**: a permission a resource declares in its manifest and the server operator grants.
- **Core**: game-agnostic crates.
- **Build data**: per-game-build file with native ids, offsets, signatures and task tokens.
- **Resource**: a signed package of scripts, UI and data loaded by a server.
- **Owner**: the client that simulates an entity, as assigned by the server.
- **Interest management**: choosing which entities each client receives.
- **Snapshot / delta**: the full state, or the change since a state the client acknowledged.
- **Developer mode**: a server without a license key, capped at 8 players.
