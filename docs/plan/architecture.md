# Architecture

Decisions are in [decisions/](decisions/); this file shows how they fit together. Terms are from
the [glossary](README.md#glossary).

## Repository tree

```text
sixm/
  apps/                 binaries only: parse args and config, wire crates, run
    client/             sixm-client      cdylib loaded into the game (Windows only)
    server/             sixm-server      dedicated server
    bot/                sixm-bot         headless client: tests, load tests
    launcher/           sixm-launcher    Slint desktop app                       (M5)
    cli/                sixm-cli         `sixm` resource developer CLI           (M6)
    ui-helper/          sixm-ui-helper   CEF subprocess executable               (M7)
    services/           sixm-services    central services                        (M8)
  crates/
    core/               game-agnostic; never depends on adapters or apps
      common/ proto/ net/ sync/ world/ game-api/ client/
      security/ (M3)  resources/ (M6)  scripting/ (M6)  ui/ (M7)  spec/ (M7)  central/ (M8)
      telemetry/ (M0)
    adapters/           the only code that knows a third-party tool or the game
      host/ gta6/ layers/  ui-cef/ (M7)
  wit/                  scripting API, defined once (M6)
  data/builds/          build data (D12)
  xtask/                layering check, bench comparison, codegen, M3 exit run, packaging, build diff
  docs/                 plan, ADRs, bootstrap prompts
  third_party/          submodules, reference only
```

Session A created every untagged entry (`Cargo.toml` members `apps/*`, `crates/core/*`,
`crates/adapters/*`, `xtask`). Tagged entries are created by the first issue that needs them.

**`<server-data-dir>`** is the dedicated server's one writable, durable root directory: set by the
operator in server config (`[server] data_dir`), defaulting to `data/` under the server's working
directory, created at boot if absent. Every server-side store lives under it and nowhere else —
the per-resource KVP store at `<server-data-dir>/kvp/<resource>/` ([scripting.md §10.7](scripting.md#107-per-resource-persistence-kvp-server-side-only)),
the local resource store, logs and crash records. Nothing outside it is written except paths the
operator names explicitly in config; a resource can never name a path outside it.

## Crates

| Package | Layer | Owns | Milestone |
|---|---|---|---|
| `sixm-client` | app | DLL entry; wires host + gta6 + client-core | M1/M2 |
| `sixm-client-pengvin` | app | the same as a mod of PengVIn, a native Linux library ([ADR-0042](decisions/0042-native-client-for-pengvin.md)) | #505 |
| `sixm-server` | app | server binary, no game code | M3 |
| `sixm-bot` | app | headless client with a fake game | M3 |
| `sixm-launcher` | app | layer detection, install, connect | M5 |
| `sixm-cli` | app | scaffold, dev server, lint, pack, sign | M6 |
| `sixm-ui-helper` | app | CEF subprocess | M7 |
| `sixm-services` | app | accounts, master list | M8 |
| `sixm-common` | core | logging setup, config loading, shared ids | M0 |
| `sixm-telemetry` | core | metrics registry, crash record, position log, log paths ([ADR-0025](decisions/0025-telemetry-crate.md)) | M0 |
| `sixm-thread-time` | core | the processor time of a thread, the one system call under the clock | M6 |
| `sixm-proto` | core | wire messages, protocol version, bit-packing | M3 |
| `sixm-net` | core | transport (quinn), sessions, handshake | M3 |
| `sixm-sync` | core | ownership, interest, snapshots, deltas, interpolation | M4 |
| `sixm-world` | core | server world state, structure of arrays | M3/M4 |
| `sixm-game-api` | core | game traits in game terms | M2 |
| `sixm-client-core` | core | client logic on game-api, net, sync, proto, scripting | M3/M4 |
| `sixm-security` | core | tokens, event schemas, rate limits | M3 |
| `sixm-resources` | core | resource packages, manifest, signing | M6 |
| `sixm-scripting` | core | mlua host, generated glue, capabilities, profiler | M6 |
| `sixm-ui` | core | UI trait, script-UI bridge | M7 |
| `sixm-spec` | core | the tests of a resource without the game: `sixm test` | M7 |
| `sixm-central` | core | central services logic: accounts, sessions, licenses, listing ([ADR-0024](decisions/0024-central-services-crate.md)) | M8 |
| `sixm-host` | adapter | DllMain, discovery, detours, tick, present and input hooks, crash handler | M1/M2 |
| `sixm-gta6` | adapter | game-api on GTA VI natives: scan, invoker, spawning, build data | M2 |
| `sixm-ui-cef` | adapter | CEF off-screen rendering, shared textures | M7 |
| `sixm-layers` | adapter | layer filesystem facts from `data/layers/*.toml`, shared by host and launcher ([ADR-0026](decisions/0026-layer-data.md)) | M2/M5 |

Subsystem detail: [game-adapter.md](game-adapter.md), [networking.md](networking.md),
[scripting.md](scripting.md), [ui.md](ui.md), [launcher.md](launcher.md), [services.md](services.md),
[security.md](security.md), [observability.md](observability.md).

### Dependency graph

```mermaid
flowchart BT
  telemetry[sixm-telemetry] --> threadtime[sixm-thread-time]
  common[sixm-common] --> telemetry
  proto[sixm-proto] --> common
  net[sixm-net] --> proto
  net --> telemetry
  world[sixm-world] --> common
  sync[sixm-sync] --> proto
  sync --> world
  gameapi[sixm-game-api] --> common
  gameapi -. "fake feature" .-> telemetry
  security[sixm-security] --> proto
  resources[sixm-resources] --> security
  scripting[sixm-scripting] --> resources
  scripting --> gameapi
  ui[sixm-ui] --> common
  clientcore[sixm-client-core] --> net
  clientcore --> sync
  clientcore --> gameapi
  clientcore --> scripting
  clientcore --> resources
  clientcore --> ui
  clientcore --> proto
  spec[sixm-spec] --> clientcore
  spec --> scripting
  central[sixm-central] --> security
  layers[sixm-layers] --> security
  host[sixm-host] --> common
  host --> layers
  host --> telemetry
  gta6[sixm-gta6] --> gameapi
  uicef[sixm-ui-cef] --> ui
  client[app: sixm-client] --> host
  client --> gta6
  client --> uicef
  client --> clientcore
  launcher[app: sixm-launcher] --> layers
  launcher --> net
  launcher --> proto
  launcher --> common
  launcher --> security
  launcher --> telemetry
  server[app: sixm-server] --> net
  server --> sync
  server --> scripting
  server --> security
  server --> world
  cli[app: sixm-cli] --> resources
  cli --> scripting
  cli --> spec
  uihelper[app: sixm-ui-helper] --> uicef
  services[app: sixm-services] --> central
  bot[app: sixm-bot] --> clientcore
```

Not crates, although names for them appear in subsystem docs: `sixm-fake-game` (rejected in
[networking.md](networking.md); `FakeGame` lives behind a feature of `sixm-game-api`),
`sixm-crash-writer` (a separate process only if M1 spike 1 forces it, see
[observability.md](observability.md)), and the `.d.luau` files / `sixm-report-<date>.zip` (generated
files, not packages). `sixm-server` also exposes a thin library target so `sixm-cli dev` can start
a developer-mode server ([scripting.md](scripting.md)); the logic stays in the crates above.

The exact edges are set by the issues; the graph must stay acyclic and obey the rules below.

## Conventions inside every crate

From `docs/bootstrap/00-context.md` §5.3, with the reason for each.

| # | Rule | Why |
|---|---|---|
| 1 | `lib.rs` starts with a `//!` doc: *Owns*, *Must not*, *Depends on*, *Entry points* | one README per crate that lives with the code and is reviewed with it |
| 2 | Everything `pub(crate)` unless another crate needs it; public API re-exported from `lib.rs` | small surfaces keep crates replaceable (`sixm-net` behind its interface, D16) |
| 3 | Module names are glossary nouns; no `utils`/`helpers`/`manager`/`misc`/`common` | a name says what it owns; junk-drawer modules grow without bound |
| 4 | Core: `#![forbid(unsafe_code)]`; adapters: `// SAFETY:` on every block, raw FFI in `ffi`/`raw` | unsafe code is where game memory is touched; confining it keeps review focused |
| 5 | Windows-only crates `#![cfg(windows)]`; platform code in `platform/windows.rs`, `platform/linux.rs` | Linux CI still builds and lints the whole workspace (D13) |
| 6 | Apps hold no logic | everything worth a test lives in a crate the bot and tests can reuse |
| 7 | Every dependency in `[workspace.dependencies]`; no heavy default features | one version per crate; build time and binary size stay visible |
| 8 | Generated code committed; CI runs `cargo xtask codegen --check` | reviewers see generated API changes; no build-time codegen surprises |
| 9 | Split files over ~500 lines, functions over ~60 | review cost grows faster than size |
| 10 | Unit tests at the end of the file; cross-crate tests in `tests/`; every bug fix adds a regression test | tests document behaviour at the level they check |

### The `error.rs` template

Every crate that has fallible operations puts one `Error` enum and one `Result<T>` alias in
`src/error.rs`; `lib.rs` re-exports both. `thiserror` derives `Display` and `std::error::Error`, so
the template needs no hand-written impls:

```rust
//! The one error type of `sixm-<crate>`.

use thiserror::Error;

/// Errors returned by fallible `sixm-<crate>` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The result type used by fallible `sixm-<crate>` operations.
pub type Result<T> = std::result::Result<T, Error>;
```

- One `Error` enum per crate, with one `pub type Result<T> = std::result::Result<T, Error>`.
- Variants carry context: the path, name or value that failed goes in the variant fields and in the
  `#[error("...")]` message. A bare `Other(String)` makes callers parse strings.
- `#[from]` only for errors this crate re-wraps. An unwrapped dependency error in the public API
  forces every caller to match on that dependency; a crate variant keeps the surface small.
- No `Box<dyn Error>` in a public signature: it erases the type, so callers cannot match on what
  failed and the error cannot implement `std::error::Error` itself.
- `unwrap` and `expect` only in tests. Libraries return `Error`; a panic in a library takes the
  process down instead of letting the binary decide what to do.
- Box only the variant that trips clippy's `result_large_err`; do not box the whole enum.

**`anyhow` rule.** Only apps (`apps/`) and `xtask` may depend on `anyhow`; crates under
`crates/core/` and `crates/adapters/` may not. `anyhow::Error` erases the error type and is built
for error reporting at the top of a binary; a library that returns it cannot offer typed error
handling to its callers (D16). `cargo xtask layering` enforces the dependency mechanically because
no clippy lint forbids it.

## Layering rules

Enforced by `cargo xtask layering` (rule 1 and the `anyhow` rule above) and review (rules 2-6).

| # | Rule | Why |
|---|---|---|
| 1 | Nothing in `crates/core/` depends on `crates/adapters/` or `apps/`; every crate lives in a known folder | the folder is the layer, so the tree shows the architecture and the check needs no hand list |
| 2 | Only `sixm-gta6` knows native ids, hashes, offsets or the cell layout | a new build or a native PC build touches one crate plus data (R8) |
| 3 | Only `sixm-layers` knows where a layer keeps its files; only `sixm-host` knows how a layer loads and runs us ([ADR-0026](decisions/0026-layer-data.md)) | layers churn; their quirks stay in one place, and the launcher and the host read the same folder facts |
| 4 | A new layer is a host profile; a new build is a data file; a native PC build is a host profile plus build data | none of these changes core crates |
| 5 | The server binary has no game-specific code | servers run on Linux without the game; validation uses game-agnostic limits from data |
| 6 | No crate depends on a path under `third_party/` | submodules are reference material (D3, D4) |

## Runtime view

```mermaid
flowchart LR
  subgraph game[Game process, started by the layer]
    st[Game script thread<br/>carrier tick]
    pt[Present thread<br/>layer or FG pacer]
    nt[SixM net thread<br/>quinn]
    cef[CEF browser in process]
  end
  helper[sixm-ui-helper<br/>renderer processes]
  subgraph srv[sixm-server]
    io[tokio I/O<br/>quinn]
    sim[Simulation thread<br/>30 Hz]
  end
  services[sixm-services]
  launcher[sixm-launcher]
  st <-- SPSC --> nt
  st -- SPSC --> pt
  cef <-- SPSC --> st
  cef --- helper
  nt <-- QUIC --> io
  io <-- queues --> sim
  io -- HTTPS --> services
  launcher -- HTTPS --> services
  launcher -- installs --> game
```

## One client frame

Numbers are the initial split of the D15 1 ms game-thread budget; tuned in M4 and M6.

1. The game's script thread calls the tick carrier's handler. The detour compares the frame count;
   if this frame has already ticked, it calls the original and returns (fast path <= 1 µs,
   [ADR-0021](decisions/0021-tick-without-fibers.md)).
2. **Inbound** (0.05 ms): drain the net-to-game SPSC queue, control messages first, and decode the
   snapshots into the interpolation buffer. The net thread does not decode: the buffers would then
   need a lock, and a whole snapshot of 80 entities with its echo takes 7 µs. A game that stood
   still loses the oldest datagrams, and never a control message.
3. **Local state** (0.10 ms): move the own ped if the server has it more than 0.1 m from where the
   update said it was, once per disagreement. Then, in the frames that simulate a tick, read the
   local player ped and vehicle (position, heading, velocity, movement and animation state, seat)
   through `sixm-game-api` and push the state update to the game-to-net queue. The time of day and
   the weather of the server are applied here too, when they change.
4. **Remote entities** (0.40 ms): advance spawn state machines (at most a few spawns per frame),
   then move each remote entity to its interpolated state. Cost scales with the number of
   remote entities, capped by the per-build entity limit (R4).
5. **Scripts** (0.30 ms): resume due Lua coroutines and dispatch events and UI callbacks, each
   resource within its time budget ([scripting.md](scripting.md)). The scripting slice may
   grow to 0.40 ms by spending the reserve in step 7; 0.40 ms is the number
   [scripting.md](scripting.md) budgets against.
6. **Outbound UI** (0.05 ms): queue UI messages for the browser.
7. Call the original handler. Reserve: 0.10 ms.

Steps 2 to 4 are `ClientFrame::advance` (`crates/core/client/src/frame.rs`), which says how long each
took. `Play::frame` (`play.rs`) calls it from the tick of the game, for the session that `visit` has on
the net thread, and removes what a session leaves behind. Off the game thread: the net thread moves datagrams and messages between the queues and the
connection; the present hook composites dirty UI textures on every displayed frame
([ADR-0019](decisions/0019-present-hook.md), <= 0.05 ms CPU per present initial).

## One server tick

At 30 Hz the tick period is 33 333 µs. Initial CPU budget: 16 600 µs (50% of the period, so a 2x
spike still fits), on one core; tuned in M9.

```mermaid
sequenceDiagram
  participant IO as tokio I/O
  participant Sim as Simulation thread
  IO->>Sim: inbound queue (decoded client updates, events)
  Sim->>Sim: 1. validate updates (speed, teleport, owner) and apply to world
  Sim->>Sim: 2. dispatch net events (schema-checked, rate-limited)
  Sim->>Sim: 3. run scripts: timers, coroutines, handlers
  Sim->>Sim: 4. creation/spawn dispatch: queued creates validated (caps, allowlist) and spawned, EntitySpawned queued for interest entry (networking.md §7.6)
  Sim->>Sim: 5. ownership decisions (assign, transfer, take back)
  Sim->>Sim: 6. interest management per client
  Sim->>Sim: 7. build per-client deltas against acked baselines
  Sim->>IO: outbound queue (encoded snapshots, reliable messages)
  Sim->>Sim: 8. sleep until next tick deadline
```

No step allocates in steady state: buffers are pooled per session (D15).

## Threading model

| Process | Thread | Runs | Talks through |
|---|---|---|---|
| Game | layer main thread | `DllMain` only: spawns the SixM worker | - |
| Game | SixM worker | discovery, build data load, detour install; exits after init | - |
| Game | game script thread | client tick (carrier) | SPSC queues |
| Game | present thread(s) | compositor in the present hook | single-slot handoff, mutex per swap chain |
| Game | SixM net thread | tokio current-thread runtime: quinn, control messages | SPSC queues |
| Game | SixM log writer | non-blocking `tracing` appender | channel |
| Game | CEF threads | browser, OSR paint callbacks | SPSC queues |
| Server | tokio pool | quinn, services HTTPS, console | bounded queues to the sim thread |
| Server | simulation | fixed tick, world, scripts | queues |

Never: native calls outside the script thread; simulation work in async tasks (D16); blocking
I/O on the game, present or simulation thread.

## Where each D15 budget is spent

| Budget | Value | Spent on | Measured by |
|---|---|---|---|
| Client CPU on game thread | <= 1 ms per frame | steps 1-7 of the client frame above | in-game counter, [performance.md](performance.md) |
| Client RAM without UI | <= 150 MB | code and build data (initial 20 MB), net buffers (10 MB), world mirror and interpolation (20 MB), Lua states (initial 32 MB total), logs and reserve (68 MB) | private bytes delta |
| CEF processes | <= 250 MB initial | browser + renderer + GPU processes | spike 8, M7 |
| Server tick CPU | 16 600 µs initial at 30 Hz | steps 1-7 of the tick | per-tick histogram |
| Bandwidth per client | see [networking.md](networking.md) | snapshots, reliable messages | `sixm-bot` load test |

All splits are initial and are tuned in the milestone that implements the part.
