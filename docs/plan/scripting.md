# Scripting

How a SixM resource's scripts run. The API is defined once in WIT
([ADR-0005](decisions/0005-scripting.md)); `cargo xtask codegen` turns that definition into the mlua
glue, the Luau stubs and the API docs, so the Lua backend and the later wasmtime backend are two
implementations of one contract. The names and concepts come from FiveM
([ADR-0017](decisions/0017-fivem-spirit.md)); the differences exist for safety or developer
experience and are listed in §6 and §7 ([ADR-0018](decisions/0018-scripting-experience.md)).

Sources: `docs/bootstrap/00-context.md` (D5, D7, D15, D17, D18, R9), `docs/bootstrap/answers-A.md`
(Q10, no OS fibers), `docs/plan/research/third-party.md` (gotchas 11, 15, 16).

## 1. Scope

In scope, all of it M6 unless marked:

- the WIT package under `wit/` and the generator that consumes it (§2, §3);
- the mlua host: one Lua state per resource per side, sandbox, memory cap, CPU budget (§4);
- the capability model (§5);
- the FiveM concepts of D17: resources and their lifecycle, `resource.toml`, net events, exports,
  commands, state bags, routing buckets, convars and `server.toml`, `CreateThread`/`Wait`, the server
  console, and the typed game API on the client (§6);
- sending verified client packages from server to client at join (§4.6, [ADR-0032](decisions/0032-resource-transfer-and-client-cache.md));
- server-side per-resource persistence (KVP, §10.7) and who may run a restricted command (§10.8, [ADR-0033](decisions/0033-player-permissions-ace.md));
- the eight D18 developer-experience features (§7);
- the seam the later wasmtime host plugs into (§11).

Out of scope: the game API itself (`game-adapter.md`), the wire messages (`networking.md`), the UI
backend (`ui.md`), `sixm-bot`'s netcode (`networking.md`), account identity (`services.md`).

Two things this document must never do: speak a raw native id outside a capability-gated call, and
let a resource see another resource's Lua state. Both are reviewed.

## 2. The API, defined once

### 2.1 `wit/` layout

One WIT package, one directory, one file per interface. The brief's "packages/interfaces per domain"
is implemented as: one package (`sixm:api`), one interface per domain, one world per side.

```
wit/
  api/                     one WIT package: package sixm:api@0.1.0;
    world.wit              world server, world client (the only file with `package`)
    types.wit              interface types     shared value types, ids, errors
    resources.wit          interface resources  resource state, files, ensure/start/stop/restart
    events.wit             interface events     local and net events, handler registration
    exports.wit            interface exports    register and call a resource export
    commands.wit           interface commands   register and execute console/chat commands
    players.wit            interface players    the player list, names, routing buckets
    entities.wit           interface entities   the typed game API (client) and entity state
    server-entities.wit    interface server-entities  server-only replicated creation (§2.2, §7.7 rule in networking.md)
    timers.wit             interface timers     threads, waits, timeouts
    state-bags.wit         interface state-bags entity, player and global state
    kvp.wit                interface kvp        server-side per-resource persistent key-value store (§10.7)
    convars.wit            interface convars    read and (server) write convars
    ui.wit                 interface ui         the script <-> UI bridge (client, M7)
    log.wit                interface log        `print` and structured logging
  lua-names.toml           WIT name -> Lua name mapping; input of the generator, hand-edited
  capabilities.toml        WIT function -> required capability; input of the generator, and of the Capability enum
  schema-version           the WIT package version the generated code was built from
```

Notes that decide the shape:

- **One package, not one package per domain.** A package per domain would need `wit/deps/` links or a
  registry, and every cross-domain function would take a package-qualified type. One package keeps
  `use types.{entity-id}` local and the generator trivial. Split only if a domain is ever published
  separately.
- **A domain gets its own interface** because the generator emits one Rust module and one Lua
  namespace per interface, and because `capabilities.toml` is keyed by interface. A single `api.wit`
  would generate one 2,000-line file and one flat namespace.
- **`log.wit` is the one addition to the brief's list.** D18 item 4 needs a logging entry point that
  is not `print` (level, structured fields) and the server console needs it too; folding it into
  `resources.wit` would mix resource management with a logger.
- `wit/deps/` is empty in v1 and stays absent. It appears only if we ever import a `wasi:` package;
  the moment a domain needs one, the dependency is vendored there, never fetched at build time.
- No WIT file mentions Lua. A codegen lint rejects an interface, type or function name containing
  `lua` or `mlua`, and rejects the WIT `resource` handle type where a plain integer would do.

### 2.2 Worlds, and which side is the guest

A resource is the guest; the SixM host is the host. Everything a script calls is an **import**;
everything the host calls is an **export** of the guest. In Lua terms a handler is a closure, so the
glue keeps the closure in a registry table and the host dispatches through it; a WebAssembly guest
implements the same entry points as component exports. Two worlds, because the client and the server
have different host functions:

```wit
// wit/api/world.wit
package sixm:api@0.1.0;

/// The API a server-side script sees.
world server {
  import types;
  import log;
  import resources;
  import events;
  import exports;
  import commands;
  import players;
  import entities;
  import server-entities;
  import timers;
  import state-bags;
  import kvp;
  import convars;
  export handlers;
}

/// The API a client-side script sees.
world client {
  import types;
  import log;
  import resources;
  import events;
  import exports;
  import commands;
  import players;
  import entities;
  import timers;
  import state-bags;
  import convars;
  import ui;
  export handlers;
}
```

`handlers` is the only exported interface and the only host-to-guest entry point. It exposes the
lifecycle/event/command/export entry points and `on-callback`, which dispatches an opaque registered
handler id with a payload. Callback registration passes that id instead of a function value; this
keeps the WIT surface valid while Lua's host glue retains the closure in its registry. The full
bodies are in the Implementation plan, part 2.

### 2.3 Interfaces at a glance

| Interface | Functions (Lua name) | Side | Capability |
|---|---|---|---|
| `types` | value types only | both | none |
| `log` | `print`, plus `write` | both | none |
| `resources` | `GetCurrentResourceName`, `GetResourceState`, `ListResources`, `LoadResourceFile`, `Ensure`, `Start`, `Stop`, `Restart` | both; the mutating four server only | `resources.manage` for the mutating four |
| `events` | `AddEventHandler`, `RemoveEventHandler`, `TriggerEvent`, `RegisterNetEvent`, `TriggerServerEvent`, `TriggerClientEvent` | both | none for local events; net events must be declared in the manifest |
| `exports` | `exports("name", fn)`, `exports.res:fn(...)`, `CallExport` | both | none inside a resource; cross-resource calls are typed by the target's manifest |
| `commands` | `RegisterCommand`, `ExecuteCommand`, `AddCommandSuggestion` | both; a restricted command needs the resource grant `command.<name>` and, for a player source, the player ACE of §10.8 | none unrestricted; `command.<name>` restricted |
| `players` | `GetPlayers`, `GetPlayerName`, `GetPlayerPing`, `GetPlayerRoutingBucket`, `SetPlayerRoutingBucket`, `KickPlayer`, `IsPlayerAceAllowed`, `BanPlayer`, `UnbanPlayer` (M8) | server | `players.read`, `routing.bucket`, `players.admin`, `players.ban` |
| `entities` | `GetPlayerPosition`, `GetPlayerPed`, `GetEntityCoords`, `SetEntityCoords`, `GetEntityHeading`, `SetEntityHeading`, `GetEntityVelocity`, `GetEntityHealth`, `SetEntityHealth`, `GetPlayerVehicle`, `SetPedIntoVehicle`, `CreatePed`, `CreateVehicle`, `DeleteEntity`, `InvokeNative` (15 WIT functions: `CreatePed`/`CreateVehicle` are Lua wrappers over the one client `spawn`, §4.5 — **local-only**: a game-local entity, no `EntityId`, never replicated, [networking.md §7.7](networking.md#77-replication-rule-for-script-spawned-entities), [ADR-0031](decisions/0031-server-authoritative-entity-creation.md); client `SetEntityHealth` is local cosmetic only, no combat sync in v1, [ADR-0030](decisions/0030-no-combat-sync-v1.md)) | client | `game.read`, `game.write`, `game.spawn`, `game.native` |
| `server-entities` | `CreatePed`, `CreateVehicle`, `DeleteEntity`, `GetPlayerPed(player)`, `GetPlayerVehicle(player)` (server-side names; `create` takes the name of a model and answers with the server `EntityId`, no ticket, no yield; a resource removes only what it made, and that goes when the resource stops). A server also serves `GetEntityCoords`, `GetEntityHeading`, `GetEntityVelocity` and `GetEntityHealth` of `entities`, for every entity; nothing moves or heals one (networking.md §7.7) | server only | `game.spawn`, `game.read` |
| `timers` | `CreateThread`, `Wait`, `SetTimeout`, `ClearTimeout`, `GetGameTimer` | both | none |
| `state-bags` | `Entity(id).state`, `Player(id).state`, `GlobalState`, `GetStateBagValue`, `SetStateBagValue` | both | `statebag.read`, `statebag.write` |
| `kvp` | `GetResourceKvp`, `SetResourceKvp`, `DeleteResourceKvp` | server only (§10.7) | `kvp.read` get; `kvp.write` set/delete |
| `convars` | `GetConvar`, `GetConvarInt`, `SetConvar`, `SetConvarReplicated` | both; setters server only | `convar.read`, `convar.write` |
| `ui` | `SendNUIMessage`, `RegisterNUICallback`, `SetNuiFocus`, `SetNuiPageVisible` | client, M7 | `ui.page` |
| `handlers` | lifecycle/event/command/export entry points plus `on-callback` | guest exports | none |

### 2.4 WIT types to Lua values

WIT has no recursive types and no `any`. That decides the payload model: an event, export or command
payload is a **flat record of named scalars**, and nesting is expressed with dotted field names
(`"target.id"`). It covers the payloads FiveM resources actually send, validates in one pass, and
diffs cheaply on the wire.

| WIT | Lua | Conversion rule |
|---|---|---|
| `u8`, `u16`, `u32` | `integer` | range-checked; out of range is a host error, never a wrap |
| `u64`, `s64` | `number` | exact up to 2^53; beyond that the 64 bits as a string such as `"0x06843da7060a026b"`, in both directions ([ADR-0038](decisions/0038-luau.md)). Entity ids have 32 bits |
| `f32`, `f64` | `number` | never from a string; `f32` narrowed on the way in; `NaN` and `inf` allowed locally, rejected by a schema |
| `bool` | `boolean` | |
| `string` | `string` | must be valid UTF-8; invalid UTF-8 is a host error, Lua strings are bytes |
| `list<T>` | array table | indices `1..=n`, at most 2,048; a hole or any other key is a host error |
| `list<u8>` | `string` | the content of a file, whatever is in it |
| `list<tuple<string, T>>` | table with those names | `ListResources().chat` |
| `option<T>` | the value or `nil` | `nil` on the way in means `none` |
| `result<T, host-error>` | the value, or a raised Lua error | the message is `kind: message`; the coroutine keeps its trace (§7.4) |
| `record` | table with camelCase keys | `ped-type` becomes `pedType`; a name with a hyphen needs its line in a `[type.<name>]` table of `lua-names.toml`, never inferred |
| `vector3` | `vector` | the type of Luau; a table with `x`, `y` and `z` is taken too |
| `handler-id` | a function | or the number an earlier call answered for one; the host keeps the function in the state |
| `enum` | string literal | `"started"`; the error for another word lists them, and the stub is a union of the literals |
| `flags`, `char` | none | codegen refuses them until something needs them |
| `variant` | table `{ kind = "...", ... }` | one optional payload field per arm, named after the arm |
| `tuple<A, B>` | none | besides the pairs above, codegen refuses it |
| `scalar` variant (payloads) | plain Lua value | arms are `boolean` (carrying WIT `bool`), `int`, `float`, `text`, `position`, `entity`, `player`, `texts`, `ints`, `entities` |
| `payload` record | table of named values | `{ fields: list<tuple<string, scalar>> }` in WIT, a key/value table in Lua, sorted by name; `nil` is an empty one, and a nested table is refused with the dotted name to write instead |
| a WIT `resource` handle | table with a locked metatable | only for state bags (`Entity(id).state`), dropped with the state |

A call with more arguments than the function takes is an error. A script for FiveM passes the values of
an event one after the other, and all but the first would be lost without a word.

Luau has one type of number, so `integer` in a stub is a name for `number` that tells the reader what
to pass. The generator takes it from the WIT type, never from a heuristic, and the check at the call
refuses the rest.

## 3. The generator

### 3.1 Pipeline

`cargo xtask codegen`, and `cargo xtask codegen --check` in CI (rule 8 of `00-context.md` §5.3):

1. Parse `wit/api/` into an in-memory model. **Candidate crate:** `wit-parser` from wasm-tools
   (Apache-2.0 WITH LLVM-exception, allowed by `deny.toml`). It is
   a WIT parser and resolver with no wasm runtime pulled in; unverified in this repo, so it is a
   candidate, and the generator wraps it behind `xtask/src/codegen/wit_model.rs` so its internals
   never leak. Alternative if it drags in too much: `wit-bindgen-core` (internal, unstable API).
2. Validate, failing with a file and line per finding: every world imports only interfaces of the
   package; every function has a `///` doc; every function appears in `capabilities.toml` (a function
   without a capability tag is a hard error, so a new function cannot be added without deciding its
   permission); every name appears in `lua-names.toml`; no name mentions Lua; `handlers` covers
   exactly the documented entry points; no generated file would exceed its size budget.
3. Render the outputs of §3.2 into an in-memory tree.
4. Write, or with `--check` compare byte for byte and exit non-zero printing the first differing file
   with a unified diff of the first 40 lines.
5. Every generated file starts with fixed text:
   `//! generated by cargo xtask codegen from wit/api — do not edit`.

Determinism: interfaces sorted by name, functions sorted by name inside an interface, no timestamp,
no absolute path, LF line endings. A test renders twice and compares.

### 3.2 Outputs

| Output | Path | Consumer |
|---|---|---|
| Rust glue, one module per interface | `crates/core/scripting/src/generated/<domain>.rs` | `sixm-scripting` |
| API traits, one per interface, and one per world that needs them all | `crates/core/scripting/src/generated/api.rs` | `sixm-server`, `sixm-client-core`, `sixm-bot` |
| Global installation | `crates/core/scripting/src/generated/globals.rs` | `sixm-scripting` |
| Value conversions | `crates/core/scripting/src/generated/types.rs` | `sixm-scripting` |
| API version constant | `crates/core/scripting/src/generated/version.rs` | both hosts, protocol handshake |
| Capability enum | `crates/core/security/src/generated/capability.rs` | `sixm-security::capability` re-exports it; `sixm-resources` and `sixm-scripting` read it |
| Luau definitions | `types/luau/sixm-server.d.luau`, `types/luau/sixm-client.d.luau` | `luau-lsp` in an editor inside a resource, `sixm types` |
| Page message types (`.d.ts`) | `types/ui/<resource>.d.ts` | editors inside a resource's UI page source; one declaration per declared `ui_callbacks` message and callback ([ui.md](ui.md) §6) |
| API markdown | `docs/api/<domain>.md`, `docs/api/README.md` | developers; generated so it never drifts |

The capability enum is the only generated file outside `sixm-scripting`. It exists because
[security.md](security.md) expects `sixm-security::capability` to be generated from `wit/`: one
spelling of every capability name, checked once.

The glue modules are thin on purpose. Per function they emit one Rust function with three parts: the
capability check, before anything of the script is read, the arguments as their WIT types, and the call
with its answer. Nothing else, so a reviewer reading one generated function knows all the others. The
functions of a side are made once per host; a state gets one Rust function that finds them by number,
and a Luau wrapper per name that raises an error as text with the line that called.

A trait has a default body for each function that answers `not-found: this host does not serve …`, so
a host implements what it has. The host itself serves what needs nothing from outside, such as `log`,
`timers`, `events` and `state-bags`; `print` is the one of the
sandbox (§4.2), which takes any number of values.

There is one definition file per side, because `CreatePed` answers a ticket on a client and an entity
on a server. A second, per-resource stub file types the events, exports and commands that resource
declared, which is what makes D18 item 2 visible in the editor (§7.1).

### 3.3 Name mapping is data

WIT identifiers are kebab-case; Lua names are FiveM's. The mapping is hand-curated, reviewed once,
and read by the generator, because inferring `TriggerServerEvent` from `trigger-server-event` is
exactly the kind of guess this project refuses.

```toml
# wit/lua-names.toml
[interface.events]
add-handler = "AddEventHandler"
trigger-server-event = "TriggerServerEvent"
trigger-client-event = "TriggerClientEvent"

[interface.state-bags]
get = "GetStateBagValue"        # Entity(id).state[key] calls it

[interface.ui]
send = "SendNUIMessage"
register-callback = "RegisterNUICallback"
set-focus = "SetNuiFocus"
set-page-visible = "SetNuiPageVisible"

[type.error-kind]
# Members of a type, too. One word is what it is; a name with a hyphen needs a line.
not-found = "not-found"
```

```toml
# wit/capabilities.toml — one line per function, so no generated method can skip its check
[interface.entities]
coords = "game.read"
set-coords = "game.write"
spawn = "game.spawn"
invoke-native = "game.native"

[interface.server-entities]
create = "game.spawn"   # server-only, distinct generated function; returns EntityId (networking.md §7.6/§7.7)
delete = "game.spawn"
player-ped = "game.read"
player-vehicle = "game.read"
```

## 4. The Lua host

### 4.1 One state per resource, per side

D5 fixes one Lua state per resource. Concretely, `sixm-scripting` owns a `Lua` per started
`(resource, side)` pair: a client resource has a client state, the same resource on the server has a
separate server state, and `shared_scripts` load into both. Consequences, accepted on purpose:

- A resource cannot see or corrupt another resource's globals. Two resources that both define
  `function helper()` do not collide, which diverges from FiveM's per-side global table and is a
  documented difference (§6).
- Cross-resource calls are impossible by construction; the only door is `exports` (§10.2), which is
  typed and validated.
- A broken state is a broken resource, never a broken server: a Lua error that escapes a chunk stops
  that resource only. ([ADR-0020](decisions/0020-fault-policy.md) is the game-memory counterpart:
  never resume after a fault.)
- Cost: memory per state. An empty resource holds about 0.6 MiB. Only
  70 KB of it are objects; the rest are the pages Luau keeps per size of object, which fill first.

`#![forbid(unsafe_code)]` in `sixm-scripting` (rule 4 of `00-context.md` §5.3). mlua is a prebuilt
third-party library allowed by [ADR-0003](decisions/0003-rust-only.md); the FFI stays inside it.

### 4.2 Sandbox: the exact list

The state is [Luau](decisions/0038-luau.md) with a few guards in front (`sandbox.lua`). Everything that
is not on the list below is then taken away, also what a later Luau adds.

| Library | State | Detail |
|---|---|---|
| base | partial | `_G`, `_VERSION`, `assert`, `error`, `getmetatable`, `ipairs`, `next`, `pairs`, `pcall`, `rawequal`, `rawget`, `rawlen`, `rawset`, `select`, `setmetatable`, `tonumber`, `tostring`, `type`, `typeof`, `unpack`, `xpcall`, and the replaced ones below |
| `string` | kept, two functions wrapped | `find` and `split` look for at most 256 bytes: they compare all of it at each position, and nothing can stop them |
| `coroutine` | kept | at most 4,096 are alive per state on a server and 64 on a client (§4.4), however they are made; the one a script runs in counts. One that has ended makes room, and one that nobody holds from the next tick on at the latest |
| `bit32`, `buffer`, `math`, `table`, `utf8`, `vector` | kept, whole | |
| `os` | whole | Luau only has `time`, `date`, `clock`, `difftime` |
| `debug` | kept | Luau only has `info` and `traceback`. `getinfo` is added for scripts that come from Lua: a level or a function in, and `currentline`, `source`, `short_src`, `what`, `name`, `nups` out |
| `io`, `package`, `ffi` | absent | a resource reads its declared files with `LoadResourceFile` |

- **Removed from base:** `require` (scripts are declared in the manifest), `getfenv`, `setfenv`,
  `newproxy`, `gcinfo`.
- **Replaced:**
  - `load(chunk, name?)`, also as `loadstring`: a string of at most 64 KiB, text only, always with the
    globals of the resource. Bytecode is refused with `bytecode chunks are refused`. The compiler is
    one step that nothing can stop, which sets the size; the host loads declared files itself.
  - `collectgarbage("count")`: nothing else. A stopped collector turns the memory cap into a wall, and
    a full collection is one step, too.
  - `print(...)`: joined with tabs, one line of the resource's log at info level.

A refusal is an error at the calling line. It is counted as a sandbox violation and logged, at most
once per second.

The libraries can be written to, because FiveM scripts add their helpers to `string` and `table`. That
is no way out: each resource has a state of its own, and the host never calls what a script can reach.
The sandbox mode of Luau stays off, since it caches what a file read of the globals.

**No guard is needed** where Luau has one: a size that does not fit the memory cap fails before
anything is allocated (`string.rep`, `table.create`, `buffer.create`), the width in `string.format` has
two digits, table functions go by what a table holds and not by its `__len`, and coroutines nest at
most 200 deep.

**What one call can still take.** The interrupt (§4.4) fires in loops, calls and each step of a
pattern, but not inside another library function. The worst that fit into a client's state, from
`benches/lua_call.rs`: sorting 131,072 numbers takes 17 ms, finding 256
bytes in 1 MiB 11 ms, `load` of 64 KiB 7 ms and `string.rep` to 1 MiB 0.3 ms. The interrupt looks at the clock every
8 times, so a script gets away with up to 8 of these, and is stopped after 5 such ticks.

Payload conversion at every host boundary (§10.1, §10.2): the Lua-to-`Payload` walker is iterative and
stops after 2,048 visited values (initial; derivation: 32 fields × a 64-element list is the largest
legal payload, so a conversion that visits more is oversized by construction and must fail before it
walks a million-entry table).

**Metatables.** A script may set metatables on its own tables. What the host hands out as a state bag carries
a locked metatable (`__metatable` set): `setmetatable` on it fails and `getmetatable` returns the lock
marker. Luau has no `__gc`, so no script runs while the state is torn down.

### 4.3 Memory cap

Enforced by mlua's memory limit, which installs a Lua allocator that returns `NULL` past the cap, so
Lua raises `not enough memory` at the allocation site and the current coroutine dies. Lua has no trace
of that error, so the report shows where the script last was when its memory had grown by a good part.
Per resource, per state:

| Limit | Value | Derivation | Status |
|---|---|---|---|
| per resource, server | 16 MiB | room for a route table or a 100k-row lookup without special handling; the operator may raise it per resource | initial, tune in M6 |
| all resources, server | 256 MiB, warned about | 16 × 16 MiB, the default cap times the number of resources a small server runs; 100 empty resources hold about 60 MiB of it | initial; the whole server took 40 MiB with 128 players and five resources ([scaling.md](scaling.md)) |
| per resource, client | 4 MiB | client scripting gets 32 MiB of B3 (150 MB extra RAM, [performance.md](performance.md)), and 8 concurrent client resources is the M6 target | initial, tune in M6 |
| all resources, client | 32 MiB, warned about | 8 × 4 MiB ≈ 21% of 150 MB, leaving 118 MB for sync, net, world state and the rest; about 50 empty resources fill it | initial, tune in M6 |
| baseline of one empty resource | 0.6 MiB | 59.4 MiB for 100 of them, with the generated globals, after the collection that follows a start | measured |

A resource asks for a different cap in `[limits] memory_mb` (§8); the operator's `server.toml` bounds
that of each resource, and a request above it fails at start rather than at the first allocation. The
totals refuse nothing: when the states together hold more, the log says so once, and what runs stays
for the operator to decide. A state is collected once after its scripts ran, which gives back about a
fifth of what an idle one holds.
Exceeding the cap: the coroutine errors, the report is `memory limit exceeded (4 MiB)` with a trace,
`memory_limit_exceeded` rises, and the resource is stopped after 3 occurrences in 60 s (initial: one
hit is usually a spike, repeats are a leak).

### 4.4 CPU budget

The measure is time. Luau calls an interrupt at each turn of a loop, each call and return and each step
of a pattern, in coroutines as well; every eighth time it compares the clock with the time the resource
has left. A count of instructions would not bound the time, since a host call or a string operation costs
far more than one of them, and Luau does not count them.

The clock also runs while the system gives the processor to something else, and that is not the time of
the script. So when the clock says that a run is over, the interrupt asks for the processor time of the
thread, and the run goes on for as long as it has not used its own. This holds for a server as for a
client, and such a pause is no overrun. On Linux the processor time has steps of a microsecond or less
(`CLOCK_THREAD_CPUTIME_ID`). On Windows it is the cycles of the thread (`QueryThreadCycleTime`) by the
rate of the time stamp counter, in steps below a microsecond, for 0.3 µs a call; `GetThreadTimes` has
steps of 15.6 ms and is of no use here.

| Quantity | Server | Client | Derivation | Status |
|---|---|---|---|---|
| script tick rate | 30 Hz (D15) | one script tick per game frame, gated on `GET_FRAME_COUNT` ([ADR-0021](decisions/0021-tick-without-fibers.md)), ≈ 60 Hz at 60 fps | locked decisions | locked |
| wall time per tick | 33.3 ms | 16.7 ms at 60 fps | reciprocal of the rate | locked |
| scripting slice, all resources | 4 ms | 0.4 ms | 25% of B5 (16.6 ms of CPU per tick, [performance.md](performance.md)), the other 75% covering netcode, world and I/O. Client: 40% of B1 (1 ms of added frame cost), the rest covering sync, interpolation and net decode | server: kept, five resources take 0.26 ms with 1 024 players ([scaling.md](scaling.md)). Client: initial, measured in [#553](https://github.com/CodexisPhantom/simple-project/issues/553) |
| default per resource | 0.5 ms | 0.05 ms | server: 4 ms ÷ 8 default resources. Client: 0.4 ms ÷ 8 concurrent resources | initial |
| clock check | every 8 interrupts | every 8 | 1,000,000 turns of a loop take 5 ms without an interrupt, 12 ms with this one and 24 ms with a check each time | measured, tune on Windows |
| threads per resource | 4,096 (`[resources] max_threads`) | 64 | server: a waiting handler holds about 1.9 KiB, so 4,096 fill half of the 16 MiB a state may hold, and the one look through them in a tick at the limit takes about 1 ms; client: 64 × the 2 µs resume cost is 128 µs, 3% of the 4 ms slice | measured, initial |
| host call round trip | ≤ 1 µs | ≤ 1 µs | the client has 1 ms per frame; 100 host calls would take 100 µs, 10% of it. Measured: 44 ns on an Apple silicon machine | measured; Windows in M1 spike 10 |

Overrun handling, in order:

1. the interrupt finds `now > deadline`, and the thread has used that time. From here on it raises each time, so no `pcall` gets further
   than the next loop, call or return;
2. the resource's current coroutine is failed with a `ScriptError` of kind `budget-exceeded` carrying
   the trace and the `resource:file:line` of the running chunk;
3. the host records `budget_exceeded` and does not reschedule that coroutine for the rest of the tick;
   the resource's other threads still run while the slice has room, so one bad loop does not starve
   its timers;
4. when the slice is spent, the tick stops scheduling scripts and returns
   `TickReport { shortfall }`. What was still due is first in the next tick. A script that starts has
   the whole time of its resource, so a tick can go over the slice by that much (0.05 ms on a client):
   with the rest of the slice only, the last script of a tick would be killed for what others used;
5. 5 overruns in 30 ticks stops the resource, right after the diagnostic naming the chunk and the line
   (initial: a single spike is normal, a loop that recurs within a second is a bug).

The compiler's time for a declared file counts for the tick, but not for the time of the resource:
a long file could never start. A file that runs for the first time has the whole slice, 4 ms or 0.4 ms:
eight `CreateThread` calls and an `AddEventHandler` take more than the 0.05 ms of a client tick.

A script cannot raise its own budget. `[limits] cpu_ms_per_tick` may lower it; raising it needs a
`server.toml` grant (`[resources] max_cpu_ms_per_tick`), so a resource author cannot smuggle a spin loop past the
operator. On a server a granted time may be longer than the slice: that resource then has it, and what
else was due waits for the next tick.

### 4.5 The scheduler

`CreateThread(f)` creates a coroutine; `Wait(ms)` yields it with an earliest resume time. No OS
fibers anywhere ([ADR-0021](decisions/0021-tick-without-fibers.md), answers-A Q10), which is why this
section exists: a thread is a queue entry, not a kernel stack.

| Rule | Value | Why |
|---|---|---|
| `Wait(0)` | resumes on the next tick, never in the same tick | FiveM semantics; a `Wait(0)` loop becomes 30 iterations/s instead of a spin |
| `Wait(ms)` | earliest resume is `start + ms`, rounded up to a tick boundary | a 100 ms wait at 30 Hz resumes between 100 and 133 ms later |
| tick order | deadline order over all resources, ties broken by creation order | deterministic, so a recorded session replays, and nobody starves when a tick ends early |
| per-tick work | each due coroutine is resumed at most once, up to the thread cap, inside the slice | bounded worst case per tick |
| client tick | driven by the game frame, not a timer, so scripting costs nothing while the game is not running | [ADR-0021](decisions/0021-tick-without-fibers.md) |
| `Wait` outside a thread | a host error naming that fact, not a crash | also in a coroutine a thread made, whose yield would go to that thread |
| `coroutine.yield()` in a thread | like `Wait(0)` | |
| `SetTimeout` | becomes a thread when it is due, so it may wait; at most 1,024 are open per resource | they are kept outside the memory of the state |
| time | a wait counts from the start of the tick it is called in | all of a tick is one moment, so a replay does the same |
| a thread that errors | reported, dropped, never resumed | a dead thread leaves the queue |
| teardown | resource stop closes every coroutine, the state drops | |

`Wait` is also how the client hides the async spawn (R2): the Lua `CreatePed` wrapper yields the
calling coroutine until the spawn ticket reports ready or failed. The author writes the FiveM idiom,
the host keeps its polled state machine, and only the coroutine is suspended, never a frame. That is a
deliberate difference from FiveM, where the modder polls too, and it is listed in §6. The client
spawn is **local-only**: the ticket resolves to a game-local handle, never an `EntityId`, and the
entity is never replicated and cannot be promoted ([networking.md §7.7](networking.md#77-replication-rule-for-script-spawned-entities),
[ADR-0031](decisions/0031-server-authoritative-entity-creation.md)). Replicated creation is the
server-side `server-entities.create` (§2.3): a distinct generated server function needing
`game.spawn`, returning the server `EntityId` synchronously, with no ticket and no yield.

`ClientScripts` in `sixm-client-core` implements the client half over `sixm-game-api`:

- A game-local handle is an id like any other for `GetEntityCoords` and the rest. Its index has the top
  bit of the 20 set, and the server's world has 2,048 places, so no id of the server is the same.
- The game works on two spawns of scripts at a time; the others wait in line, up to 64 per resource. A
  resource has at most 256 entities in the game (both initial).
- What a resource made, or is waiting for, goes when it stops. `DeleteEntity` deletes only what a script
  of this client made: not the player's ped, a car of the game or an entity of the server.
- A build whose game has no health or velocity yet answers with `unknown-native`. `InvokeNative` is not
  served yet.
- Whatever calls the script tick more than once in a frame of the game gets nothing the second time.
- With `run_packages_of` it runs what the server runs. `package_feed` has one end for the network runtime,
  which runs `fetch` (§4.6) and then reads and compiles the scripts of each complete package, and one for the
  script tick, which starts them in order: for 500 µs per frame and at least one, the rest in later frames.
  What the server sends for scripts waits while a resource is still to start, so that nothing misses it.
  Only bytecode this client compiled itself is loaded: none comes from the server, and a script cannot load any.

### 4.6 Sending client packages to the client at join

A server-side resource starts from the server's local store. A client-side resource cannot: the
client receives the package over the wire at join, before any client script of that resource runs.
This is M6 work ([ADR-0032](decisions/0032-resource-transfer-and-client-cache.md), issue M6-027);
`sixm-resources::fetch` downloads over `sixm-net` reliable streams, as [security.md](security.md)
names the module. The server never starts a client resource from bytes the client has not verified,
and never sends `server_scripts` to a client.

**Advertisement.** After admission (security.md flow A step 8), the server sends one resource
list message on the reliable control stream. Per started resource it carries: name, version,
package digest (§3 Data), key-id and signature when the package is signed (M6-026) with the
operator's statement for that key (below), the effective client capability set the operator granted
(§5), and the client file list: the manifest, every `shared_scripts` and `client_scripts` entry, every
`files` entry and the `ui_page`, each with its size and `sha256`. `server_scripts` are absent by
construction — the list is built from the client side of the manifest only, so a server bug cannot
leak server code through it. The manifest is sent whole, so a client can read the *names* of the
server scripts, the declared events and the limits. For every file the client does not get, the
advertisement has the hash of its entry (`withheld`). With these the client computes the package digest
itself: a list of files that does not belong to the signed digest is refused before anything moves.

A resource with nothing for a client — no shared or client script, no file, no page — is not
advertised. The advertisements go in start order, so a package comes after what it depends on, and a
dependency the client never heard of is one that has nothing for it. When a resource starts or stops
later, the server advertises what is new.

**Fetch.** The client checks its cache index (§4.6, Cache). For each advertised package whose
digest is not cached-and-verified it sends a want list of missing or changed files, then receives
each file on a reliable `sixm-net` stream: a header (resource, digest, path, size, file sha256)
followed by chunks in offset order. At most 4 package streams run at once (initial, tune in M6
with M3 transport; enough to fill a round trip, few enough that one server cannot force the client
to hold 100 half-written files). Streams carry no code execution: bytes land in a staging directory
`cache/staging/<package-digest>.<session-id>/`, never in a runnable location.

**Verify, then promote.** A file is complete only when its received length equals the advertised
size and its recomputed `sha256` equals the advertised hash. The package is promoted — staged
directory renamed to `cache/packages/<package-digest>/` in one atomic rename — only when every
file verified, the manifest re-validates (§8 path rules), and the signature check passes at its
tier. A publisher key is trusted for this join when it comes from either: the client's local trust
store (`%LOCALAPPDATA%\SixM\trust\publishers.toml`, written by the user or the launcher, never by
the server), or the operator's statement in the advertisement: the server signs, with its identity key
(the same key the QUIC handshake pinned, security.md flow A), that this publisher key is accepted for
this name, version and digest. The client then verifies the statement and the publisher's signature
separately, trusting neither alone
(security.md §10). An advertised key-id trusted by neither source fails the package in licensed
mode; a package with no signature at all fails in licensed mode when a trust source exists for
that resource name, and otherwise is accepted on the authenticated server channel (the operator's
server-side trust check of M6-026 ran before advertisement) with the accepted tier logged.
Developer mode accepts unsigned packages with one warning, matching M6-026. A partially verified
package is never promoted and never run; staging bytes are deleted on failure. The capabilities of the
advertisement have to be declared by the manifest that arrived: the operator can grant less than a
package asks for, never more.

The player's own list has the form of the operator's `trust.toml`. A `resources` list says that nobody
else may sign these names, and that they have to be signed:

```toml
[[publisher]]
key_id = "0d1f3a9c7b2e4418"
public_key = "base64:32 bytes"
name = "example team"
resources = ["bank"]          # optional
```

**Caps** (protocol constants enforced by the client before allocating, not manifest fields — a
resource cannot raise its own download cap; all initial, tune in M6):

| Cap | Value | Derivation |
|---|---|---|
| per file | 32 MiB | covers a UI bundle or a data file; past this the resource splits the file |
| files per package | 512 | the §3 Data manifest cap for one script section; the same order of magnitude |
| per package | 64 MiB | 512 files × a small average, and it bounds join time at low bandwidth |
| advertised total per server | 256 MiB | a server whose client payload exceeds this is told to trim or split resources; the client refuses the excess resources, last in list order first |
| client cache, all servers | 512 MiB | two full servers' payloads on disk; eviction below |

A stream that makes no progress for 30 s is abandoned and its file restarts (below). Caps are
checked on the advertisement, before any byte moves: an over-cap advertisement fails that package
without a transfer.

**Resume and restart.** A dropped stream resumes at file granularity with a byte offset: the
staging file keeps its received length beside a header naming the expected size and sha256, and on
reconnect the client reports `have = length` for that file; the server seeks and continues. A
staging header whose digest or size no longer matches the advertisement discards the file and
restarts it from zero. A *completed* file whose hash mismatches is never resumed — a size-matching
but wrong file is corruption or tampering, so it is deleted and the package fails (below); a
truncated transfer (short length, dropped stream) is the only case that retries, once per file.

**Mismatch.** On any completed-file hash mismatch, signature failure, or over-cap advertisement:
the staged package is deleted, the resource and its dependents do not start on that client, the
reason (resource, file, expected and actual digest) is shown in the launcher's server profile and
the client log, and other resources continue ([security.md](security.md) §4 flow D). No retry loop:
the same digest would fail the same way.

**Cache.** Content-addressed by package digest, so two servers running the same package share one
copy. The index (`cache/index.toml`) records digest → resource name, size, last-used time. Before
a cached package's client scripts start, every file's `sha256` is recomputed against the index;
a mismatch deletes the package and treats it as a mismatch above (one refetch of the *hostile or
corrupt cache* case is allowed, because the server did nothing wrong — the refetch either
verifies and promotes, or fails as a completed-file mismatch). When the cache exceeds 512 MiB,
whole packages are evicted least-recently-used first, never one named in the current session's
advertisement; the sweep runs at join and at client start.

### 4.7 Local events

`TriggerEvent(name, payload)` runs the handlers `AddEventHandler` gave for `name` in the same resource.
Between resources there are exports (§10.2), and the two events of the host below.

| Rule | Value | Why |
|---|---|---|
| when a handler runs | in the tick of the event, once the thread that fired it waits or ends; an event a file fires while it loads runs in the next tick | unlike FiveM, `TriggerEvent` returns first. A handler in the same state would have to run inside the call of the script, and a WebAssembly guest ([ADR-0038](decisions/0038-luau.md)) cannot be entered there |
| what a handler is | a thread of its own (§4.5), one of the 64 while it lives | it may `Wait`, and its error is reported without stopping the next handler |
| payload | a `Payload` (§2.4), a new table for each handler | no handler changes what the next one sees |
| `RemoveEventHandler` | from the next event on; events fired before still reach it | |
| caps | 1,024 handlers per resource, and as many runs waiting for their turn as it may have coroutines, at least 1,024; a name has at most 64 bytes | a loop that fires events gets an error instead of filling the host |
| an event that fires itself | takes what is left of each slice, and no turn of another thread | it is queued behind what is due already |
| `onResourceStart`, `onResourceStop` | the host fires them in every other resource, with `{ resource = <name> }` | a resource learns of the others; its own start is its files |

## 5. Capabilities

Deny by default; declared in the manifest, granted by the operator
([ADR-0007](decisions/0007-security.md)). The check sits inside every generated host function, so it
cannot be skipped by adding a function.

| Capability | Grants | Server default | Client default |
|---|---|---|---|
| `game.read` | position, heading, velocity, health, vehicle, input through the typed API | granted | dev-mode grant when declared |
| `game.write` | move entities, set health, put a ped in a vehicle | not applicable | dev-mode grant when declared |
| `game.spawn` | client `CreatePed`, `CreateVehicle`, `DeleteEntity` (local-only, R2); **server** `server-entities.create`/`delete` (replicated, returns `EntityId`) | **denied**; explicit grant needed | dev-mode grant when declared |
| `game.native` | `InvokeNative(id, cells)`; the id must exist in build data | not applicable | **denied**, needs an explicit grant |
| `statebag.read`, `statebag.write` | bags of entities and players the resource does not own, and `GlobalState` | granted | granted |
| `players.read` | the player list and names | granted | not applicable |
| `players.admin` | kick, and the routing bucket of another player | denied | not applicable |
| `players.ban` | add or remove an entry in the server's ban list ([services.md §4.1](services.md), [ADR-0034](decisions/0034-per-server-bans.md)); arrives with M8-020 | denied | not applicable |
| `routing.bucket` | move any player to another bucket | denied | not applicable |
| `convar.read`, `convar.write` | read every convar; write a replicated one | partial without the grant (§10.6) | never |
| `resources.manage` | `Ensure`, `Start`, `Stop`, `Restart` from a script | denied | denied |
| `kvp.read`, `kvp.write` | read / set or delete the resource's own server-side KVP store (§10.7) | granted when declared | not applicable: no client KVP in v1 |
| `ui.page` | implied by `ui_page` in the manifest | not applicable | granted |
| `command.<name>` | run one restricted command | per command in `server.toml` | per command |
| `net.trigger` | emit this resource's own declared net events | not requested: it follows from declaring the event | not requested |

Grant sources, in priority order: `server.toml` (`grant` and `revoke` of
`[capabilities.<resource>]`; `revoke` wins), a developer-mode auto-grant of the capabilities a manifest
declares (D9 dev mode, logged loudly at start), then the built-in defaults above. On the client
the effective set is what the server advertised for that resource at join (§4.6) intersected with
what the manifest declares: a client script never self-grants a capability the server did not
advertise, and in a licensed session the developer-mode auto-grant does not apply on the client at
all. A requested
capability with no grant fails the start with the missing list, and the console prints the exact
`grant` line to paste, so the fix is a copy-paste rather than a hunt. `game.native` additionally
requires the native id to exist in `data/builds/<build-id>.toml`
([ADR-0012](decisions/0012-game-builds.md)): an unknown id is a hard error, never a guess (D12), and
every call is logged at debug level with the id and the cell count, which is what lets an operator
grant it with confidence.

## 6. FiveM concepts kept

Every row is `FiveM name -> SixM name -> difference and why`. An empty difference means the name, the
shape and the semantics are identical.

| FiveM | SixM | Difference and why |
|---|---|---|
| `fxmanifest.lua` | `resource.toml` | Declarative TOML instead of executable Lua: the manifest is data, so the server validates it before running anything and a downloaded package cannot execute code at load time. Field names mirror FiveM's (§8) |
| `client_scripts`, `server_scripts`, `shared_scripts`, `ui_page`, `files`, `dependencies` | same names | Same meaning, same load order; `shared_scripts` load into both states |
| `resource_manifest_version` | `manifest_version` | Required and versioned; an unknown version is refused, not guessed |
| `RegisterNetEvent(name, handler?)` | `RegisterNetEvent` | The event must be declared in the manifest with a schema; an undeclared event is refused at start, not at the first trigger |
| `AddEventHandler`, `RemoveEventHandler`, `TriggerEvent` | same | A local event is unrestricted and stays in its resource; its handlers run once the thread that fired it waits or ends, and get one table (§4.7) |
| `TriggerServerEvent`, `TriggerClientEvent` | same | The handler gets the sender as its second argument, not as a global `source`. The payload is schema-validated on both ends, rate limited per client, and the event must be declared. A violation is dropped and counted, never delivered (§10.1) |
| `exports("name", fn)`, `exports.res:fn(...)` | same | Cross-resource calls are validated against the target's declared export signature, and the callee must not yield (§10.2) |
| `RegisterCommand(name, cb, restricted)` | `RegisterCommand(name, cb)` | `restricted = true` is in the manifest and needs a `command.<name>` grant; arguments are declared with types, so the console completes and the handler gets typed values by name (§10.3) |
| `CreateThread(fn)`, `Wait(ms)`, `SetTimeout` | same | Lua coroutines driven by the server tick or the game frame; no OS fibers ([ADR-0021](decisions/0021-tick-without-fibers.md)). `Wait` inside an export handler is an error |
| `CreatePed`, `CreateVehicle` | `CreatePed`, `CreateVehicle` | Client side: the host answers with a ticket at once, and the Lua wrapper yields the coroutine until the async game spawn finishes (R2) and returns the handle, so the script reads like a blocking call without blocking a frame. The client result is **local-only** — a game-local handle, no `EntityId`, never replicated, no promotion path ([networking.md §7.7](networking.md#77-replication-rule-for-script-spawned-entities), [ADR-0031](decisions/0031-server-authoritative-entity-creation.md)). Server side: the same Lua names call the distinct generated `server-entities.create` (§2.3), which needs `game.spawn` and returns the server `EntityId` synchronously; only that entity replicates |
| `SetEntityHealth` | `SetEntityHealth` | Client side: local cosmetic only — v1 has no combat sync ([ADR-0030](decisions/0030-no-combat-sync-v1.md)), so a client-set health value is never damage authority and no other player's damage is applied locally |
| `CreateObject` | absent in v1 | No `object` arm in the v1 WIT `entity-kind`, and no `CreateObject` Lua wrapper: replicated objects/props are Later (L12, [ADR-0014](decisions/0014-later-scope.md), [ADR-0031](decisions/0031-server-authoritative-entity-creation.md)) |
| `Entity(id).state`, `Player(id).state`, `GlobalState` | same | Same access syntax; a replicated bag is capped at 8 KiB per entity (§10.4), so one resource cannot push a megabyte through a delta |
| `SetPlayerRoutingBucket` | same | Same meaning, `u32` bucket id; buckets are enforced in interest management, so two buckets never see each other |
| `GetConvar`, `SetConvar`, `SetConvarReplicated` | same | Reads are limited to public convars plus the resource's own `setr` values unless `convar.read` is granted; a convar marked secret is never replicated |
| `server.cfg` with `ensure`, `set`, `setr`, `add_ace` | tables of `server.toml` (§10.6, ADR-0043) | Plus grants and limits of resources; an unknown name fails the boot instead of being ignored |
| `ensure`, `restart`, `start`, `stop` console commands | same | The same words in the console and in the `sixm` CLI; `server.toml` lists what starts in `[resources] start` |
| server console | same, plus an in-game dev console (D18) | Same console on the server; the client gets a developer overlay showing its resources, errors and profiler |
| `resmon` | `sixm resmon`, and `resmon` in either console | Runs on the server and on the client, per resource, exportable as NDJSON (§7.5) |
| `SendNUIMessage(table)` | `SendNUIMessage(value)` | Same name and shape; `value` is typed, and must match the page's message schema in the manifest, generated from WIT ([ui.md](ui.md) §6) |
| `RegisterNUICallback(name, cb)` | `RegisterNUICallback(name, fn)` | Same name and shape; `name` must be declared in `ui_callbacks` (§8), so a typo is `unknown_callback` instead of a callback that silently never fires |
| `SetNuiFocus(hasFocus, hasCursor)` | `SetNuiFocus(has_focus, has_cursor)` | Same two booleans; the lease is renewed by the host page and force-released after 3 s, so a hung page cannot trap the player ([ui.md](ui.md) §7) |
| (none; the page is loaded for as long as the resource runs) | `SetNuiPageVisible(visible)` | SixM-only. A visible page costs one renderer, so a page exists only while visible and is destroyed after `idle_page_secs` ([ui.md](ui.md) §2) |
| natives called directly, `Citizen.InvokeNative` | typed game API; `InvokeNative(id, cells)` behind `game.native` | D17: client game access goes through a typed, game-agnostic API (`sixm-game-api`); raw natives are a declared capability checked against build data |
| `PerformHttpRequest`, `SetHttpHandler` | absent in v1 | No `http.request` capability: the client network path is unverified under a layer (R3) and a fetch primitive multiplies the R9 surface. Later (L10, [ADR-0014](decisions/0014-later-scope.md)), behind an `http.request` capability with an operator allowlist |
| (client download of the package is implicit in FiveM) | fetch at join (§4.6) | The server advertises name, digest and per-file sha256; the client fetches only missing/changed client files over a reliable stream, verifies, and promotes atomically. `server_scripts` are never sent |
| `LoadResourceFile` | `LoadResourceFile` | Reads only the files listed in the manifest `files`; a path outside the list is an error, not a `nil` |
| `SetResourceKvp`, `GetResourceKvp`, `DeleteResourceKvp` | same names, server only (§10.7) | The resource's own namespace only (no other resource's argument — FiveM's cross-resource form is not kept), quota-capped, behind `kvp.read`/`kvp.write` |
| one global table per side | one state per resource | Resources cannot see each other's globals. Buys isolation, costs the "put a helper in a shared script and read it everywhere" trick; the replacement is `exports` |
| Lua 5.4 | Luau | Most scripts run as they are. Not `goto`, `<const>`, `<close>`, the operators `& \| ~ << >>`, backtick hashes and `__gc` ([ADR-0038](decisions/0038-luau.md)) |
| `require` | absent | Scripts are declared in the manifest; a directory of files is a script list, not a module loader. Added later if it is missed (§Open questions) |
| `debug` library | small `debug` | `traceback`, `info` and a `getinfo` with fewer fields, so scripts keep their traces and cannot hook the VM |

The UI rows share one shape: no function takes a page argument, because a resource declares one
`ui_page` (§8) and so has exactly one page ([ui.md](ui.md) §2). The other difference a resource
author sees in the page's own code is the origin: `fetch('https://<resource>.sixm/__callback/<name>')`
instead of `https://cfx-nui-<resource>/<callback>`, with nothing new to learn
([ADR-0010](decisions/0010-in-game-ui.md)). And what a page stores in the browser (`localStorage` and
the like) is gone when the player leaves the server: a resource that needs it next time sends it to
its server script, which keeps it in the server's KVP ([ui.md](ui.md) §8).

## 7. Developer experience (D18)

### 7.1 Typed API: stubs from WIT

`types/luau/sixm-server.d.luau` and `sixm-client.d.luau` are definition files of `luau-lsp`, the
language server for Luau (LuaLS does not read its syntax): every function with its doc, real payload
table types, enum literals as unions. `sixm types` sets `luau-lsp.types.definitionFiles` in the
`.vscode/settings.json` of a resource when it is scaffolded, so autocomplete works on the first
keystroke; `luau-lsp analyze` checks the same without an editor. A second file per resource,
`types/luau/<resource>.d.luau`, has a type for each thing the manifest declares: `Event_said`,
`Command_say`, `Export_count`, `Message_show`, `Callback_close`. A handler names it,
`function(said: Event_said)`, since a definition file cannot tie a type to the name of an event. A
resource with a `ui_page` gets a third, `types/ui/<resource>.d.ts`, which declares the messages its page
receives and the callbacks it may call, so a page has the completion the Luau side has (§3.2). The files
are in the folder of the resource and not in its package; `sixm types` writes them again after a change
of the manifest.

### 7.2 Typed events

An event is declared in the manifest with a direction, a rate and a field schema (§8, §10.1). Three
benefits fall out of one declaration: the server validates the payload before a handler sees it, the
handler is typed in the editor, and the profiler can count per-event traffic. Triggering an
undeclared event is a start error, not a runtime surprise.

### 7.3 Hot reload

Developer mode only (the default until `server.toml` says `[resources] dev_mode = false`). A thread
(`sixm_resources::Watcher`) looks at the folder of each started resource twice a second. It compares
names, sizes and times instead of asking the system for events, which get lost on network folders and in
containers, and it needs no dependency. A change debounces 200 ms (a save that writes three files restarts
once), which in practice is until the next look finds nothing new, so a save is answered within about a
second. Then that resource restarts, at most once in 500 ms. The log says `phone reloaded in 41 ms`. Rules:

- the scripts are compiled, and the manifest, the trust and the grants checked, before anything stops. A
  mistake found there leaves the running instance alone, with its threads and its state. The log has the
  diagnostic and `reload of phone failed, previous version is running`;
- when a script fails as it starts, the package from before starts again. Its files on disk are the new
  ones already, so in developer mode a package keeps its contents in memory (`Config::keep_contents`);
- a restart takes along what depends on the resource, and gives it a new id, like `restart` does;
- state bags the resource set are dropped on reload, so no stale schema survives a reload;
- the watcher watches resource packages only, never the server's own config; a `server.toml` change
  needs a restart and says so.

### 7.4 Errors with `resource:file:line` and a trace

Every chunk is loaded with the chunk name `@<resource>/<path-inside-package>`, so Lua's own messages
already read `phone/server/main.lua:42`. Luau hands the host the traceback of a coroutine that failed, so
nothing has to be wrapped in `xpcall`. The host maps it to:

```rust
pub struct ScriptError {
    pub resource: ResourceName,
    pub side: Side,
    pub file: Arc<str>,      // "server/main.lua"
    pub line: u32,           // 42
    pub kind: ErrorKind,     // Runtime, Budget, MemoryLimit, Sandbox, CapabilityDenied, Schema
    pub message: String,     // "attempt to index nil with 'count'"
    pub trace: String,       // the Lua traceback, resource-relative lines only
}
```

`headline` renders the first line, `report` the block. The log of both sides, which is what the console
shows, gets the block:

```
[phone] error: server/main.lua:42: attempt to index nil with 'count'
  server/main.lua:42  in function 'loadContacts'
  server/main.lua:57  in function 'CreateThread body'
  server/main.lua:12  in main chunk
```

The word before the place says which rule it was: `error`, `budget error`, `memory error`,
`sandbox error`, `capability error` or `schema error`. The last one is the host error `schema-mismatch`,
raised where a script sends a net event or calls an export with values that do not fit the manifest.

A coroutine has a stack of its own, so its trace would end where it began. The host adds one line for
threads and timeouts: where the script made them. A function without a name that runs as the body of
something is called after it: `CreateThread body`, `SetTimeout body`, `event handler`, `command handler`,
`export body`. Lines of Lua's and the host's own functions are left out.

Absolute build paths never reach a log: the chunk name starts with `@` and the trace is rewritten to
resource-relative paths, because a path on the operator's machine is not the player's business.

`LuaHost::errors` has the latest 16 errors of each resource, oldest first, for the dev overlay (M7-016) and
the console of a client. A resource that has stopped keeps its own, also one that failed to start.

### 7.5 Per-resource profiler

Counters per resource per side, sampled every tick and aggregated with an EWMA over 300 ticks (10 s at
30 Hz): CPU milliseconds per tick, memory used against the cap, threads and timeouts that wait, events in
and out per second, export calls, errors, budget overruns. Surfaces: `resmon` in the server console as a
table, busiest first (`resmon watch [seconds]` repeats it, `resmon json` prints the records),
`sixm resmon --json` as NDJSON (one line per resource per second), and the client's dev overlay. The
record:

```json
{"t":1234567,"side":"server","resource":"phone","cpu_ms_per_tick":0.12,"memory_bytes":3145728,
 "memory_cap":16777216,"threads":6,"events_in":3,"events_out":5,"exports":0,"errors":0,"budget_exceeded":0}
```

- `t` is milliseconds on the monotonic clock of the process.
- `cpu_ms_per_tick` is the time of the resource itself: what an export of another resource used is in the
  row of that one. The average starts with the first tick after the start, and what the start took is not
  in it.
- `events_in` counts events that a handler of the resource got, `events_out` those it triggered, local
  ones included, both in the last whole second.
- `exports` (calls its exports answered), `errors` and `budget_exceeded` count from the start of the
  resource. A restart begins at zero.

`sixm resmon` reads them from a developer's server that runs with `--resmon <loopback address>`, as
`sixm dev` starts it: over TCP, each second a line per resource and an empty line at the end. Half a
second after a reload the log has what the resource costs since, in one line.

Only the CPU time and the rates are sampled in the tick. The rest is read when somebody asks. Spawn
tickets join the record when scripts can spawn on the server.

### 7.6 Debugger over the Debug Adapter Protocol

Developer mode only, loopback only, and honest about the trade-off: a Lua breakpoint suspends the
server tick thread, because there is nowhere else to suspend. While stopped the world does not
advance and clients see a frozen server; the console says so in one line. Implementation: a breakpoint
set (mlua has no line hook for Luau, so how to break is open, [ADR-0038](decisions/0038-luau.md)), and a DAP listener in `sixm-scripting` serving `initialize`,
`setBreakpoints`, `continue`, `next`, `stepIn`, `stepOut`, `stackTrace`, `scopes`, `variables`;
variables are read through mlua's stack introspection on the paused state. Rejected: a second
instrumented VM (needs a deterministic tick replay, which is Later), and yielding the stopped thread
to the scheduler (a Lua VM cannot be put down mid-frame without losing its frames).

### 7.7 Headless resource tests

`sixm test` runs a resource's `tests/` without the game and without a rendered frame. The logic is in
`sixm-spec` ([ADR-0039](decisions/0039-resource-tests-crate.md)).

- **Files.** Every `tests/*_spec.lua`, by name. One that starts with `server` runs on a server, one that
  starts with `client` on a client, and any other is an error. The manifest does not name them.
- **Sides.** Each file gets a new one, with the resource and what it depends on, and every capability the
  manifests ask for. The server is `LuaHost` at 30 ticks per second with one player and an empty KVP store.
  It is not the `sixm-server` program, so entities of the server are not there. The client is the
  `ClientScripts` of the game over `FakeGame`, with a `UiBackend` that only takes notes.
- **Functions**, which exist only in a state that runs a test: `Test(name, fn)`, `Expect(v):toBe(x)`, which
  compares tables by what is in them, `ExpectType(v, type)`, `After(ms, fn)` and `MockEvent(name, payload)`.
  Their types are in `types/luau/sixm-test.d.luau`.
- **`MockEvent`** is the other side: an event of the manifest in the direction of this side, or else a
  callback of the page. It goes through the checks a real one meets, and the test goes on once it was
  handled. It returns `true` or the answer to the page, or `nil` and the reason, which for a page is the
  `code` of [ui.md §6](ui.md#6-the-bridge-scripts-and-pages).
- **Time** skips ahead to the next tick, so a `Wait` costs nothing. What a script computes takes real time,
  and only a loop that never waits for a whole second is stopped: a busy machine is no failure.
- **A test fails** when it raises an error, when anything else in the resource does meanwhile, or after 60
  seconds of its own time.

The report is TAP 14 with the place and the trace of an error, and the exit code is 1 when a test failed.

### 7.8 The `sixm` CLI

`apps/cli`, thin per rule 6; the logic lives in `sixm-resources` and `sixm-scripting`, and `sixm dev`
runs the program `sixm-server` that is beside it.

| Command | Does | Logic in |
|---|---|---|
| `sixm new <name> [--template basic\|server\|ui]` | writes a resource skeleton: `resource.toml`, two scripts, the types of §7.1 with the settings of the editor, tests | `sixm_resources::scaffold` |
| `sixm dev [path] [--resmon <address>]` | runs a developer-mode server for one resource (`sixm-server --resource`), or for a folder with a `server.toml`; it hot reloads and says what a resource costs after each reload | `sixm-server` |
| `sixm lint [path]` | manifest validation, script syntax, and the scripts against the manifest: events, exports, commands and files it does not declare, capabilities that are missing, and what is declared and unused | `sixm_resources::lint`, `sixm_scripting::syntax` |
| `sixm pack [path] [-o out.sixm]` | canonical archive plus digest | `sixm_resources::bundle` |
| `sixm sign <path> -k key` | ed25519 signature over the digest, written into the folder or archive, and the lines an operator needs for it | `sixm_resources::signature` |
| `sixm types [path]` | installs the definitions of both sides and the resource stub into the editor config | `sixm_resources::scaffold` |
| `sixm test [path]` | headless resource tests (§7.7) | `sixm-spec` |
| `sixm resmon [--json] [--server <address>]` | attaches to a `sixm dev` and prints the profiler stream | `sixm_scripting::profiler` |
| `sixm kvp delete <resource> [--server <folder>]` | forgets what a resource stored (§10.7) | `sixm_resources::kvp` |

The exit code is 0, 1 when something is wrong, and 2 for a command line `sixm` does not understand.

Luau itself says whether a script is one, so lint needs no second parser and cannot disagree with the
host. For the rest it reads the words of a script, not its values: a name built at run time is out of
its sight, and so is a function of the host that the package has another meaning for. It says nothing
then. An error is what the host refuses whenever the line runs; a warning is what has no effect.

## 8. The manifest

`resource.toml` at the package root mirrors `fxmanifest.lua`
([ADR-0017](decisions/0017-fivem-spirit.md)). Parsed by `sixm-resources` with `serde` and
`deny_unknown_fields`: an unknown key is an error, never ignored, because a silently ignored `ui_page`
is a bug the author finds in production.

Schema, with the field types of the Rust structs listed in the Implementation plan part 3:

| Key | Type | Default | Rule |
|---|---|---|---|
| `manifest_version` | `u32` | required | must equal the supported version |
| `name` | `ResourceName` | required | `[a-z0-9][a-z0-9_-]{0,63}`, unique in the store |
| `version` | semver `String` | required | used for dependency resolution |
| `author`, `description`, `license` | `String` | empty | surfaced by `sixm lint` and the console |
| `shared_scripts`, `client_scripts`, `server_scripts` | `Vec<Utf8PathBuf>` | empty | must exist inside the package; load order is list order; `shared_scripts` load first |
| `files` | `Vec<Utf8PathBuf>` | empty | the only files `LoadResourceFile` may read |
| `ui_page` | `Utf8PathBuf` | absent | implies `ui.page`; starts the UI backend when the server hosts such a resource |
| `ui_callbacks` | `Vec<UiMessage>` | empty | one entry per message across the bridge: `name`, `direction` (`script_to_page` or `page_to_script`), `fields` and `returns` in the type grammar below. An undeclared callback name is `unknown_callback` ([ui.md](ui.md) §6) |
| `dependencies` | `Vec<DependencyReq>` | empty | `name@semver-req`; resolved to a total order at start |
| `capabilities` | `BTreeSet<Capability>` | empty | unknown names are errors; granted-but-unrequested is a lint warning |
| `[[events]]` | table array | empty | `name`, `direction`, `rate`, `burst`, `max_payload`, `fields`. The fields and their limits are [security.md](security.md) §3's and §5.1's; the value grammar is the type table below |
| `[[exports]]` | table array | empty | `name`, `side`, `params`, `returns` |
| `[[commands]]` | table array | empty | `name`, `args`, `restricted` |
| `[limits]` | table | §4 defaults | `memory_mb`, `cpu_ms_per_tick`, `threads` |

Full example:

```toml
manifest_version = 1
name = "phone"
version = "1.2.0"
author = "Example"
description = "In-game phone with typed events"
license = "MIT"

shared_scripts = ["shared/config.lua"]
client_scripts = ["client/main.lua", "client/ui.lua"]
server_scripts = ["server/main.lua"]

files   = ["data/contacts.json", "ui/index.html", "ui/app.js", "ui/style.css"]
ui_page = "ui/index.html"

dependencies = ["core@^0.3", "sixm-db@>=1.0,<2"]

capabilities = ["game.read", "game.write", "statebag.read"]

[limits]
# At or below the §4 defaults; a raise needs an operator grant in server.toml.
memory_mb       = 4
cpu_ms_per_tick = 0.5
threads         = 32

[[ui_callbacks]]
name      = "close"
direction = "page_to_script"
returns   = "bool"

[[ui_callbacks]]
name      = "contacts"
direction = "script_to_page"
fields    = { contacts = "list<string:1..64>" }

[[events]]
name        = "phone:send"
direction   = "client_to_server"
rate        = 8
burst       = 16
max_payload = 512
fields      = { to = "player", text = "string:1..280" }

[[events]]
name        = "phone:receive"
direction   = "server_to_client"
rate        = 16
burst       = 32
fields      = { from = "player", text = "string:1..280", at = "i64:0..9999999999" }

[[exports]]
name    = "getContactCount"
side    = "server"
params  = { player = "player" }
returns = "u32:0..100000"

[[commands]]
name       = "phone"
restricted = false
args       = { sub = "enum(dial,hangup)" }
```

The schema type language. The base names are [security.md](security.md) §3's (`u32`, `string`,
`vector3`, `player`); the `:min..max` refinement and the container forms are this document's, and the
decoder in `sixm-security::event` implements both:

| Declaration | Accepts | Size bound |
|---|---|---|
| `bool` | boolean | 1 byte |
| `u8`, `u16`, `u32`, `i64`, and the same with `:a..b` | an integer in the type's range | 2 to 9 bytes |
| `f32`, `f64`, `f32:a..b`, `f64:a..b` | a finite number in range | 5 or 9 bytes |
| `string`, `string:n..m` | UTF-8 string of n to m bytes, at most `max_payload` | the declared max |
| `player`, `entity` | an id, existence checked by the host | 5 bytes |
| `vector3` | `{x, y, z}` numbers | 13 bytes |
| `enum(a,b,c)` | one of the literals | 2 bytes, the second is the index |
| `list<u32>`, `list<string:n..m>`, `list<entity>` | an array of at most 64 elements | 64 × element |
| `optional<T>` | `T` or `nil` | T, or nothing when absent |

Whole-payload caps: 32 fields, 1 KiB serialized, field name ≤ 64 bytes, 64 elements per list. A
declaration that breaks a cap is a manifest error at start (initial; derivation: 64 inbound events/s
× 1 KiB = 64 KiB/s worst case per client, the share §10.1 allows). A protocol constant, not a
per-resource one: `sixm-proto` enforces the same numbers at decode, before any allocation
([security.md](security.md) §5.1).

## 9. Resource lifecycle

```mermaid
stateDiagram-v2
    [*] --> Absent
    Absent --> Starting: ensure or start
    Starting --> Started: scripts loaded and top level ran
    Starting --> Failed: manifest signature capability dependency or script error
    Started --> Stopping: stop or restart
    Stopping --> Stopped
    Stopped --> Starting: start
    Failed --> Starting: start after the fix
    Started --> Starting: restart with a new package
```

`ensure` starts a resource only if it is not already started; `start` of one that runs is a
`restart`, which is `stop` then `start` with a new resource id, so a handle a script held fails loudly
instead of pointing at a dead state. Stop order is the reverse of start order, and a resource with
dependents refuses to stop unless the operator passes `--force`, which stops the dependents first in
reverse dependency order.

What a resource depends on runs for as long as it does. That gives four more rules:

- A start that fails takes back what it started, and leaves alone what ran before.
- `restart` takes the dependents along: they stop before it and start after it. When it does not come
  back, they are `Failed` with its reason.
- A resource that ends by itself (§4.4) takes its dependents down with it.
- Of several installed versions, the newest that fits all requirements starts. One that runs is never
  replaced for the sake of another resource: that is a conflict, which names who wants what.

The console reads the store anew for each of the four commands, on its own thread, so a changed package
counts from its next start on. A script that calls `Ensure`, `Start`, `Stop` or `Restart` gives an
order: it is carried out after the tick, and how it went is in the log and in `GetResourceState`. At
most 64 orders wait. `Stop` from a script has no `--force`.

## 10. Events, exports, commands, state bags, routing buckets, convars

### 10.1 Net events

Three registrations exist and they are not the same thing:

- `RegisterNetEvent(name)` marks the resource as a receiver; the event must be declared with the
  direction that matches the side (a client registers `server_to_client`, a server registers
  `client_to_server`);
- `AddEventHandler(name, fn)` subscribes; subscribing to a net event without `RegisterNetEvent` is a
  start-time lint error, unlike FiveM where it silently never fires;
- `TriggerServerEvent` and `TriggerClientEvent` send.

On a server a handler gets the player that sent the event as its second argument:
`function(payload, source)`. FiveM has a global `source`, which is wrong after the first `Wait`.

An event travels as the id of its resource, its index in the manifest and its payload. The server
gives a resource its id each time it starts, and tells every client the id and the name
(`ResourceStarted`, `ResourceStopped`). A client that sends for an id nobody told it of breaks a rule;
one that sends for a resource that stopped a moment ago does not, and the event is dropped.

Because directions are declared, a spoofed direction is impossible: a client cannot send an event its
manifest declared `server_to_client`. Rate limits are token buckets: one per
`(session, resource, event)` and one per session for the aggregate on the server, and one per
`(resource, event)` on the client. The per-session aggregate is [security.md](security.md) §5.1's
`BucketKey::Connection`; the first key is its `BucketKey::Event` with the session added, which is the
one refinement this document makes to that key.

| Limit | Value | Derivation | Status |
|---|---|---|---|
| inbound per client, per declared event | the manifest `rate`, default 8/s, burst 2 × rate | a script that fires once per frame at 60 fps needs 60/s; the default covers chat-like events, and a resource that needs more declares it | initial, tune with the resources of real servers |
| inbound per client, all events | 64/s sustained, 128 burst | 8 default-rate events at 8/s; a client cannot exceed this whatever it declares | initial |
| payload | 1 KiB serialized, 32 fields | §8 | initial |
| outbound to one client | the manifest `rate` per event, and 64/s with 128 burst over all | a script in a loop cannot fill the control stream of a client; what is over the limit is in `refused` of the receipt | initial |
| per-client bandwidth share | at most 10% of the networking budget | 64/s at a 256 B average is 16 KiB/s = 128 kbit/s; the per-client budget (B6) is set in [networking.md](networking.md) and this must fit inside it | open question for M3 |
| server CPU per event | 5 µs validate plus dispatch | 512 events/s inbound at the 8-player dev cap is 17 per tick × 5 µs = 86 µs, 2% of the 4 ms scripting slice | benchmarked in part 6 |

Violations (D7): an over-rate trigger is dropped without a reply (a reply is an oracle), counted, and
logged at warn level once per second per client, never once per event. A schema violation is dropped,
counted, and logged with the event name and the offending field. 64 rate violations or 16 schema
violations from one client within 60 s disconnect that client with a reason (initial: room for a
legitimate burst, tight enough that a fuzzer trips it quickly).

### 10.2 Exports

```lua
-- resource "contacts"
exports("count", function(player) return #db.contacts(player) end)

-- resource "phone"
local n = exports["contacts"]:count(GetPlayerServerId())
```

A registered export is checked against the manifest's `[[exports]]` declaration: arity and types must
match, which is what makes the caller's stubs correct. A cross-resource call runs synchronously in the
caller's coroutine on the same thread; the callee's handler must not yield, and a `Wait` inside it is
an error (`export-yielded`) rather than a deadlock. An error in the handler is `export-failed`
for the caller, with the file and line of the handler. Calls nest at most 8 deep, so mutual recursion
errors instead of exhausting the stack; a call into a stopped resource is an error carrying its state.
Arguments and returns cross as `Payload`s under the §8 caps, converted by the bounded walker of
§4.2 — an oversized Lua table from the caller is `invalid-argument` at the call site, never a
partial conversion. The parameters keep the order of the manifest, so arguments go by position.

Budget accounting follows the executing state: while the callee runs, its time budget and memory
cap apply and its time is charged to it, but the caller's deadline still bounds the whole chain, so
A→B→A cannot spend more wall time than one deadline allows. When the chain is over its time, one
resource gets the overrun: the callee if it used at least half of its own deadline, and the caller
otherwise. A slow export therefore stops its own resource and not those that call it.

### 10.3 Commands

`RegisterCommand(name, handler)`. A command can be registered on the server, on the
client, or both; the console sends the server form. `restricted = true` requires the grant
`command.<name>`, given in `server.toml` with `grant = ["command.kick"]` under `[capabilities.<resource>]`. That grant is the
*resource's* permission to handle a restricted command. Whether the *player* who typed it may run
it is a separate, per-player decision: the ACE check of §10.8. For a player source both must pass;
for the console source the ACE check is bypassed (§10.8). Arguments are declared,
so the handler receives typed values (`sub = "enum(dial,hangup)"`) and the console and chat can
complete them. `AddCommandSuggestion` keeps the FiveM shape. The source player is attributed by
the server's session layer, never by the client's payload, so a client cannot type a command "as"
another player.

- Whether a command is restricted is in the manifest (`restricted = true`). The third argument of
  FiveM's `RegisterCommand` does not exist: what an operator reads before they grant is the manifest.
- The handler gets `source` (`nil` for the console), the declared arguments as a table by name, and
  the line as typed. It is a thread, like the handler of an event, and may wait.
- Words are split at blanks, and `"two words"` is one. The last argument, if it is a `string`, gets
  the rest of the line as typed. A line of more than 1,024 bytes is refused.
- A wrong argument answers with the usage: `phone <sub: dial|hangup> [number: u32]`.
- A name belongs to the first resource that registers it, until that resource stops.
- A script that calls `ExecuteCommand` for a restricted command needs the grant for it as well, so a
  resource cannot get through another what it was not given. The chat gets one line for each restricted
  command that players may type, such as `grant chat command.kick`: the operator trusts it to say who
  typed what. This grant needs nothing in the manifest of the chat.

### 10.4 State bags

Three scopes, three owners: `Entity(id).state`, `Player(id).state`, `GlobalState`. All resources of a
side share them. A write is local unless marked replicated:

```lua
local state = Entity(car).state
state.note = "mine"                                -- stays on this side
state.fuel = { value = 40, replicated = true }     -- goes to the other side
state.fuel = nil                                   -- cleared, wherever it is
SetStateBagValue({ kind = "entity", entity = car }, "fuel", 40, true)
```

What is replicated is carried as reliable `StateBag` control messages in `bitcode`
([ADR-0016](decisions/0016-base-stack.md)), never in the quantized snapshot path. It goes out at the end
of the tick, each key once, with the value it has then; writing what is there already sends nothing.
Caps, so one resource cannot push a megabyte into a delta. They hold for the whole bag, local values
included, and an error names the key and the limit:

| Limit | Value | Derivation | Status |
|---|---|---|---|
| bytes per bag, keys included | 8 KiB | 8× a full player snapshot; past that the resource wants its own message, not a bag | initial, tune with the resources of real servers |
| keys per bag | 64 | 64 × a 128 B average is the 8 KiB cap | initial |
| key length | 1 to 64 B | | |
| single value | 1 KiB | the same bound as a payload field | |
| bags per side | 4 096 | the 2 048 entities of a world twice, so that made-up ids cannot fill the memory. A bag without a value is none | initial |

The server owns replicated bag authority (D6, [ADR-0006](decisions/0006-netcode-authority.md)). A client
replicates only for an entity it simulates; a write for a foreign one is dropped and counted, and the
client hears the value that holds, because it may have lost the entity a moment ago. `GlobalState` and
`Player(id).state` are replicated by the server alone. What a client sends counts with its net events
against the 64/s of security.md §5.1. The client host keeps to that itself: a key that has no permit
goes out in a later frame, with its newest value. The server also counts the bytes that such a write
sends to those who see the entity, and drops one that is over the share of §5.1; the client cannot
know how many see it, so this is no violation.

Who sees a bag: everyone sees `GlobalState`, the players in the same routing bucket see a player's, and
those that were told of an entity see the entity's. The bag of an entity or a player goes with it, on
both sides, and what a resource wrote goes when it stops.

### 10.5 Routing buckets

`SetPlayerRoutingBucket(player, bucket)` (server, `routing.bucket`). Bucket 0 is the default world, and
the last one is 65,535: the world has 16 bits for it, and a larger number is an error. Buckets partition
interest management: players in different buckets never receive each other's entities, and the state of an
entity or a player goes where they go. `GlobalState`, events, and the list of players are not partitioned
(a `GlobalState` is global by definition), which is documented because script authors assume otherwise.

A player moves at the end of the tick, with its ped and without a vehicle: what it simulated stays behind,
empty and still, for the players there. In the same tick everybody in both buckets is told who is there
and who is not, and the player gets the time and the weather of its new bucket. That is a full resync for
that client, so it is not a per-frame operation, and `sixm_server_bucket_moves_total` counts it. A player
who comes back within the rejoin window is in the bucket it left.

### 10.6 Convars and `server.toml`

The server reads one file, `server.toml`, at boot ([ADR-0043](decisions/0043-one-server-toml.md)). What is said of
resources and players is parsed by `sixm-resources::config`: `[resources]`, `[capabilities.<resource>]`,
`[convars.*]`, `[groups]`, `[rights."<principal>"]` and `[trusted_keys]`. An unknown name in any table fails the boot
with its line, because a typo in an operator's file is a startup error, not a silently ignored setting. An error never
quotes a value.

Convars: those of `[convars.server]` never leave the process; those of `[convars.shared]` are replicated, and
replicating one from a script needs `convar.write`; a convar of `[convars.secret]`, or whose name ends in `_secret`, is
readable by no client script and never printed. A number or a boolean is taken as its text. A name with a dot goes in
quotes. Every convar that is not secret is public: any server script reads it without a grant.

`GetConvar` and `GetConvarInt` read them on both sides; `SetConvar` and `SetConvarReplicated` are of the server, need
`convar.write`, and what they write lasts until the server stops. A client is told every replicated convar before the
first line of a script, and each change while it plays ([networking.md](networking.md)). It reads those and no other,
and writes none. There are at most 256 replicated convars, each value at most 1 KiB: the server refuses more, and a
client checks the same.

| Key of `[resources]` | Meaning |
|---|---|
| `start` | the resources to start, in order |
| `dev_mode` | developer mode for resources; `true` if the key is missing |
| `max_memory_mb`, `max_cpu_ms_per_tick`, `max_threads` | how far the `[limits]` of a resource may go; the §4 defaults without such a key. A resource that names no `threads` gets `max_threads` |

`[trusted_keys]` holds `<key-id> = "<base64>"`: a publisher whose signatures are accepted.

### 10.7 Per-resource persistence: KVP (server side only)

Resources need durable storage across restarts (a ban list, a user setting) and v1 gives them
exactly one: a server-side key-value store scoped to the calling resource. FiveM's names and shape,
with the cross-resource form dropped (§6).

```lua
SetResourceKvp("owner", "42")          -- string values only in v1
local owner = GetResourceKvp("owner")  -- string or nil
DeleteResourceKvp("owner")
```

- **Scope is implicit.** The namespace is the calling resource; there is no resource argument, so a
  script cannot read or write another resource's store. Sharing stays possible through `exports`
  (§10.2), which is typed and counted.
- **Capability.** Reads need `kvp.read`, writes and deletes `kvp.write` (§5; granted when declared,
  revocable by the operator). A denied call is a host error (security.md flow E), never a silent
  no-op.
- **Quotas** (initial, tune in M6; derivations in the M6-028 issue): key ≤ 128 bytes UTF-8;
  value ≤ 64 KiB; 1,024 keys per resource; 16 MiB total per resource; 256 MiB total across all
  resources on one server; 60 writes/s per resource (a write is a rename, §10.7 storage — the cap
  keeps a hot loop from turning into a rename storm). Over-quota and over-rate calls are host
  errors naming the cap.
- **Storage.** `<server-data-dir>/kvp/<resource>/`, one file per key named by the key's SHA-256 hex,
  so any key string is a safe filename. A write goes to a temporary file in the same directory and is
  renamed over the target: after a crash of the server the key holds the old or the new value, never a
  torn one. Nothing waits for the disk, which would hold up the tick for as long as it likes; a power
  cut may lose the last writes. The file starts with its own SHA-256, so one that a power cut tore is
  the host error `storage-failed` until the key is written again. The resource name is validated (§8) before it becomes a directory name, so no
  traversal out of the KVP root. The boot looks at the sizes only; a value is read when
  somebody asks for it and stays in memory. The files are written on a thread of their own, in the
  order of the calls: making one takes about as long as a script may run in a tick. A stop waits for
  that thread, and a crash loses what it had not reached yet. What the disk refuses is logged, and is
  the error `storage-failed` of the next write of that resource.
- **Lifetime.** Keyed by resource *name*, not digest: a resource update keeps its data (the new
  version is the same publisher's code — the trust decision of M6-026 already covers it). Uninstall
  leaves the directory in place; `sixm kvp delete <resource>` (M6-028) removes it on operator
  request. There is no TTL in v1.
- **No client KVP in v1.** Decided, not deferred by omission: a client-side store would be keyed by
  (server, resource) on the player's disk, would need its own cross-server quota and eviction story
  on top of §4.6's cache, and serves no M6 exit criterion. Server-side state that must reach a
  player travels as state bags or events, where the server is the authority. Revisit Later if a
  resource needs offline client settings.

### 10.8 Player permissions: a minimal ACE model

Capabilities (§5) are per *resource*. Nothing in §5 decides which *player* may run a restricted
command (§10.3). That decision is an ACE check, in FiveM's shape and deliberately smaller:

```toml
# server.toml
[groups]
admin = ["identifier:account:123456789012345678901234567890"]
mod = ["identifier:account:123456789012345678901234567890"]

[rights."group.mod"]
allow = ["command.kick"]

[rights."group.admin"]
allow = ["command.kick"]

[rights."identifier:account:999999999999999999999999999999"]
deny = ["command.kick"]
```

- **Principals** are `identifier:<type>:<value>` strings and `group:<name>` strings. An
  name in a list of `[groups]` makes it a member of that group, transitively (a group may be a
  member of another group). `allow` and `deny` of `[rights."<principal>"]` grant or refuse ACE
  strings. ACE strings are opaque (`command.kick`, or a resource's own
  `bank.withdraw`); the one namespace the platform reserves is `command.<name>`, read by §10.3.
- **Evaluation.** Default deny. A `deny` line for any principal the player holds wins over every
  `allow`, regardless of order (pinned before allowed, so a later broad allow cannot resurrect a
  refused player). Group membership is resolved once, at admission, into the session's effective
  ACE set; `server.toml` is read at boot, so changing them needs a restart in v1.
- **Identifiers.** In a licensed session the identifier is `identifier:account:<u128>` from the
  verified session token (security.md §3), so it cannot be forged by the client. In developer
  mode (D9) there is no account: the identifier is `identifier:dev:<name>` from dev auth, which
  any local client can claim — ACE lines for dev identifiers are a convenience for a local server,
  never a security boundary, and the boot log says so once. Offline mode uses `identifier:dev:`
  the same way. No automatic group membership exists in any mode: an operator who wants a dev-mode
  admin puts it into a group as above.
- **The check.** `IsPlayerAceAllowed(player, ace)` (server only, `players.read`) answers for any
  connected player from that player's effective set. A restricted command typed by a player runs
  only when the resource holds `command.<name>` (§10.3) **and** `IsPlayerAceAllowed(source, "command.<name>")`
  is true. A refusal is counted, logged at most once per second, and the error `capability-denied` for
  the script that called `ExecuteCommand(source, line)`: the chat is a resource, and it answers its
  player (who is the one asking, so this is no oracle). The **console always passes**: command source
  `none` (the operator at the server) skips the ACE check, because the console is already the
  trusted boundary — a resource still needs its `command.<name>` grant to have registered the
  handler at all.
- **Where it lives.** Grammar in `sixm-resources::config` (M6-010's file, extended by M6-029);
  evaluation in `sixm-security::ace`, beside `capability` (M6-029). Player ACEs are not
  capabilities and never enter `CapabilitySet` or `capabilities.toml`.

## 11. The later wasmtime host

The host is a `ScriptBackend` implementation. The resource, manifest, capability, event, command,
export and state-bag layers above it do not change, because they only speak the WIT types.

```mermaid
flowchart LR
    W["wit/api"] --> G["cargo xtask codegen"]
    G --> L["mlua glue and stubs"]
    G --> A["api traits"]
    G --> D["docs and wasm bindings later"]
    L --> M["LuaHost"]
    A --> M
    A --> B["WasmHost later"]
    D --> B
    M --> R["lifecycle events exports commands state bags"]
    B --> R
```

Four obligations in v1 keep the door open, all cheap:

1. **Every host-to-guest entry point is in `handlers`.** Codegen fails if a function in
   `capabilities.toml` has no counterpart there.
2. **No Lua type leaks into `wit/`.** The codegen lint of §2.1 rejects it.
3. **`wait` is a WIT operation** (`timers.wait`), implemented today by a Lua coroutine yield. In a
   WebAssembly guest it becomes an async component call; the scheduler's contract, "the host resumes
   this task at or after a deadline", is identical, so the scheduler is shared.
4. **Payloads are flat scalars.** No generated type needs recursive data, which the component model
   does not have.

What the wasmtime backend adds: memory limits through `StoreLimits`, CPU through epoch interruption or
fuel instead of an interrupt, no `debug` library and no bytecode question at all, and Rust,
JS/TS, C# and C++ guests that are memory-safe by construction. It also removes R9 for those languages,
which is why D14 lists it ([ADR-0014](decisions/0014-later-scope.md)). It is a placeholder milestone
with no issues; the only M6 work is the seam and the `RecordBackend` test of part 5 step 20. That is
`tests/backends`: one suite for the lifecycle, events, exports, commands and callbacks, run on `LuaHost`
and on a host whose resources are Rust. Two functions of `handlers` have no counterpart in Luau:
`on-stop` and `on-tick` are called in the second one only.

## Implementation plan

### 1. Crates and modules

Four core crates and one tool. Paths are under each crate's `src/`, following `00-context.md` §5.3:
no `mod.rs`, one module per concept, `generated/` committed, `lib.rs` with the four-heading doc block.

`crates/core/scripting` — `sixm-scripting`:

```
src/
  lib.rs                      crate doc, pub use of the public API, no logic
  error.rs                    Error (thiserror) and pub type Result
  config.rs                   Config: slices, caps, stride, documented defaults
  vm.rs                       one Lua state per resource: create, install, registry keys, drop
  sandbox.rs, sandbox.lua     the list and the guards of §4.2
  budget.rs                   interrupt, deadline check, per-resource accounting
  scheduler.rs                threads, due queue, deadlines, Wait, teardown
  calls.rs                    a call of the host into a script that may wait, and its result
  events.rs                   event handlers and local dispatch
  net.rs                      net events: receivers, checks, rate limits, what ends a session
  export.rs                   export registry, typed call, depth limit, yield rejection
  command.rs                  command registry, typed arguments, command grants
  resources.rs                states, files and orders for scripts; LuaHost as the backend of Lifecycle
  typed.rs                    what the manifest declares, checked against the values given
  running.rs                  the resources that run, and what went wrong in them
  page.rs                     what the page of a resource asks its script, as JSON (ui.md §6)
  test.rs, test.lua           the functions of a test (§7.7)
  state_bag.rs                entity, player and global bags, dirty tracking, caps, metatables
  kvp.rs                      what a script reads when the store of §10.7 refuses
  convar.rs                   the convar view a script sees, read rules, replicated writes
  profiler.rs                 counters, EWMA, snapshots, NDJSON export
  diagnostics.rs              ScriptError construction, chunk-name mapping, trace rewriting
  debugger.rs                 DAP listener and line-hook bridge (dev mode, later milestone)
  backend.rs                  ScriptBackend, which every host of scripts implements, and LuaHost as one
  host.rs                     LuaHost: owns the states, wires the api traits
  call.rs, glue.lua           one call into the host: caller, capability check, audit, errors as text
  convert.rs, payload.rs      the conversions of §2.4
  handlers.rs                 the functions a script gave to the host
  generated/
    api.rs                    generated: one trait per interface, ServerApi, ClientApi
    globals.rs                generated: the functions of each side
    types.rs                  generated: the WIT types, and the spelling of their members
    events.rs, entities.rs, … generated: one module per interface
    version.rs                generated: API version constant
tests/                        through the public API only
benches/                      lua_call.rs, scheduler.rs, event.rs, state.rs, vm.rs, export.rs, tick.rs
fuzz/                         a workspace of its own: host_function, lua_chunk (security.md §8.1)
```

`crates/core/resources` — `sixm-resources`:

```
src/
  lib.rs
  error.rs
  manifest.rs                 Manifest model, serde, deny_unknown_fields, validation
  manifest/                   dependency.rs, event.rs, export.rs, command.rs, limits.rs, schema.rs
  package.rs                  ResourcePackage: root, manifest, file list, per-file hashes, digest
  package/loader.rs           load from a directory or an archive, resolve file lists
  store.rs                    the installed set, name to package, version selection
  order.rs                    dependency graph, topological order, cycle detection
  lifecycle.rs                ensure/start/stop/restart state machine and its events
  watch.rs                    which folders of running resources changed (§7.3)
  config.rs                   server.toml parsing: convars, grants, secrets, groups and rights (§10.8)
  kvp.rs                      server-side KVP store: per-resource dir, tmp+rename writes, quotas (§10.7)
  transfer.rs                 what both sides of §4.6 share: why a package fails
  transfer/advert.rs          the advertisement: its pages, and what a client accepts
  transfer/offer.rs           server side: what clients get, and the streams of files
  fetch.rs                    client side: want list, stream receive, verify, promote
  store/cache.rs              the client's cache: staging, promotion, index, eviction, last_error.json
  trust.rs                    the operator's trust.toml
  trust/client.rs             the player's publishers.toml and the operator's statement
  signature.rs                ed25519 sign and verify, trust store
  bundle.rs                   the .sixm archive: canonical layout, digest, read and write
  lint.rs                     manifest, package and capability findings
  scaffold.rs                 `sixm new` templates and editor stub installation
```

`crates/core/spec` — `sixm-spec`:

```
src/
  lib.rs                      Summary, Error
  files.rs                    which files are tests, and the packages they need
  clock.rs                    a clock that skips ahead
  server.rs, client.rs        the side a test runs in
  run.rs                      one test after the other, and what the other side says
  report.rs                   TAP
```

`apps/cli` — `sixm-cli`. Apps hold no logic (rule 6), so every command below calls a crate:

```
src/
  main.rs                     exit codes
  args.rs                     the command line, parsed by hand like that of the server
  command.rs                  the Command enum and its dispatch
  command/new.rs              scaffold
  command/dev.rs              runs the server
  command/lint.rs             findings rendering
  command/pack.rs             pack and sign
  command/kvp.rs              forget what a resource stored
  command/types.rs            editor stub installation
  command/test.rs             headless resource tests
  command/resmon.rs           attach and print the profiler stream
```

`xtask`, the generator part:

```
src/
  main.rs                     subcommand dispatch: `codegen`, `codegen --check`, `layering`
  codegen.rs                  orchestration: parse, validate, render, write or compare
  codegen/wit_model.rs        the only module that touches the WIT parser crate
  codegen/lua_names.rs        wit/lua-names.toml and wit/capabilities.toml models
  codegen/type_defs.rs        the types of all interfaces as one table, and its rules
  codegen/source.rs           what the renderers read: order, names, Rust spelling
  codegen/rust_api.rs         generated/api.rs, version.rs, and the capability enum for sixm-security
  codegen/rust_types.rs       generated/types.rs
  codegen/rust_glue.rs        generated/<domain>.rs and globals.rs
  codegen/luau_stub.rs        types/luau/sixm-server.d.luau and sixm-client.d.luau
  codegen/docs_md.rs          docs/api/<domain>.md
  codegen/golden.rs           write, compare and diff rendering for --check
```

### 2. Public interfaces

Rust, no bodies. `sixm-scripting`:

```rust
pub struct Config {
    pub max_memory_server: u64,          // 16 MiB
    pub max_memory_client: u64,          // 4 MiB
    pub cpu_deadline_server: Duration,   // 0.5 ms per resource
    pub cpu_deadline_client: Duration,   // 0.05 ms per resource
    pub slice_server: Duration,          // 4 ms, all resources
    pub slice_client: Duration,          // 0.4 ms, all resources
    pub check_stride: u32,               // 8
    pub max_threads_server: u32,         // 4_096
    pub max_threads_client: u32,         // 64
    pub max_export_depth: u8,            // 8
    pub dev_mode: bool,
}

/// What a program needs of the host of its scripts. `Backend` is of `sixm-resources`, which
/// may not know this crate: `check`, `start`, `stop`, `take_ended` and `note`, for a `Lifecycle`.
pub trait ScriptBackend: Backend {
    fn tick(&mut self) -> TickReport;
    fn dispatch_event(&mut self, resource: ResourceId, event: &str, payload: &Payload,
        source: Option<PlayerId>) -> HostResult<()>;
    fn call_export(&mut self, resource: ResourceId, name: &str, args: Payload)
        -> HostResult<Payload>;
    fn run_command(&mut self, source: Option<PlayerId>, line: &str) -> HostResult<()>;
    fn snapshot(&self) -> Vec<ResourceProfile>;
}

pub struct LuaHost { /* states, registries, budgets */ }

impl LuaHost {
    /// A host for one server side; the only `api` a server state can reach.
    pub fn server(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ServerApi>) -> Self;
    /// A host for one client side; the only `api` a client state can reach.
    pub fn client(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ClientApi>) -> Self;
    /// A state with the globals of the side and what the manifest declares, then the scripts in
    /// order.
    pub fn start(&mut self, manifest: &Manifest, capabilities: CapabilitySet,
        scripts: &[Script<'_>]) -> Result<ResourceId>;
    pub fn stop(&mut self, resource: ResourceId) -> bool;
    /// What is due goes on, each thread once, until the slice is over.
    pub fn tick(&mut self) -> TickReport;
    /// The latest errors of threads since the last call.
    pub fn take_errors(&mut self) -> Vec<ScriptError>;
    pub fn event_handlers(&self, resource: ResourceId) -> usize;
    /// A line of the console, or of a player. Its handler starts in the next tick.
    pub fn run_command(&self, source: Option<PlayerId>, line: &str) -> Result<(), HostError>;
    /// What a console can offer, by name.
    pub fn commands(&self) -> Vec<CommandInfo>;
    /// What scripts want done to resources.
    pub fn take_orders(&mut self) -> Vec<Order>;
    pub fn resource_state(&self, id: ResourceId) -> ResourceState;
}

pub struct TickReport {
    pub cpu: Duration,
    pub threads_resumed: u32,
    pub threads_killed: u32,
    pub shortfall: Option<Duration>,   // slice spent with scripts still due
}

/// The time the resources of one side share in one tick.
pub struct TickBudget { /* tick number, slice, report so far */ }
impl TickBudget {
    pub fn new(number: u64, slice: Duration) -> Self;
    pub fn has_room(&self) -> bool;
    pub fn finish(self) -> TickReport;
}

/// The state of one resource, with the sandbox and its limits. `LuaHost` owns one per resource.
pub struct Vm { /* state, meter */ }
pub enum Outcome { Finished, Deferred }
impl Vm {
    pub fn new(resource: &ResourceName, side: Side, config: &Config, clock: Arc<dyn Clock>)
        -> Result<Self>;
    pub fn run(&self, tick: &mut TickBudget, file: &str, source: &str)
        -> Result<Outcome, Box<ScriptError>>;
    pub fn is_hopeless(&self) -> bool;   // 5 overruns in 30 ticks, or 3 full states in 60 s
    pub fn violations(&self) -> u64;
    pub fn used_memory(&self) -> usize;
    pub fn lua(&self) -> &Lua;           // for the generated glue
}

pub struct ScriptError { /* the fields of §7.4 */ }
pub struct ResourceProfile { /* the fields of §7.5 */ }
```

`sixm-resources`:

```rust
pub struct Manifest {
    pub name: ResourceName, pub version: Version, pub scripts: ScriptSet,
    pub files: Vec<Utf8PathBuf>, pub ui_page: Option<Utf8PathBuf>,
    pub ui_callbacks: Vec<UiMessage>,
    pub dependencies: Vec<DependencyReq>, pub capabilities: BTreeSet<Capability>,
    pub events: Vec<EventDecl>, pub exports: Vec<ExportDecl>, pub commands: Vec<CommandDecl>,
    pub limits: Limits,
}

pub struct ResourcePackage {
    pub manifest: Manifest, pub root: PackageRoot,
    pub digest: [u8; 32], pub files: Vec<PackageFile>,
}

pub fn load_dir(root: &Path) -> Result<ResourcePackage>;
/// The package and its signature, checked against the digest of the archive before the manifest is
/// read. Whether it may start is for the trust policy of the lifecycle, as it is for a folder.
pub fn load_archive(path: &Path, bytes: &[u8], config: &Config) -> Result<Installed>;
pub fn pack(package: &ResourcePackage, signature: Option<&PackageSignature>) -> Result<Vec<u8>>;
pub fn validate(manifest: &Manifest, root: &PackageRoot) -> Result<()>;

pub struct Store { /* name and version to package and signature */ }
impl Store {
    /// Every folder of the store root that holds a package, and those that hold none.
    pub fn read(config: &Config) -> (Self, Vec<Unusable>);
    pub fn insert(&mut self, package: ResourcePackage, signature: Option<PackageSignature>)
        -> Result<()>;
}
/// The packages to start for `root`, each after all it depends on.
pub fn start_order(store: &Store, root: &ResourceName, running: &BTreeMap<ResourceName, Version>)
    -> Result<Vec<Installed>, OrderError>;

pub enum ResourceState { Absent, Starting, Started, Stopping, Stopped, Failed(String) }

/// What runs the scripts: `LuaHost`, or what a test wants. Defined here, so that this crate does not
/// depend on `sixm-scripting`.
pub trait Backend {
    fn start(&mut self, package: &Arc<ResourcePackage>, capabilities: CapabilitySet)
        -> Result<ResourceId, String>;
    fn stop(&mut self, id: ResourceId);
    fn take_ended(&mut self) -> Vec<(ResourceId, String)>;
    fn note(&mut self, name: &ResourceName, state: &ResourceState);
}

pub struct Lifecycle<B> { /* backend, policy, store, states */ }
impl<B: Backend> Lifecycle<B> {
    pub fn new(backend: B, policy: Policy) -> Self;
    pub fn install(&mut self, store: Store);
    pub fn ensure(&mut self, name: &ResourceName) -> Result<(), LifecycleError>;
    pub fn start(&mut self, name: &ResourceName) -> Result<(), LifecycleError>;
    pub fn stop(&mut self, name: &ResourceName, force: bool) -> Result<(), LifecycleError>;
    pub fn restart(&mut self, name: &ResourceName) -> Result<(), LifecycleError>;
    pub fn stop_all(&mut self);
    /// Takes note of the resources that ended by themselves.
    pub fn sweep(&mut self);
    pub fn order_for_stop(&self, name: &ResourceName) -> Result<Vec<ResourceName>, LifecycleError>;
    /// What started and stopped, one line each for the operator.
    pub fn take_changes(&mut self) -> Vec<Change>;
}

pub struct ServerConfig { pub convars: ConvarSet, pub resources: Vec<(Action, ResourceName)>,
    pub grants: Vec<(ResourceName, GrantRule)>, pub aces: Vec<AceRule>,
    pub memberships: Vec<Membership>, pub trusted_keys: Vec<TrustedKey>, pub limit_caps: LimitCaps,
    pub dev_mode: Option<bool> }
pub fn parse_server_cfg(text: &str) -> Result<ServerConfig, ConfigError>;

pub fn lint(package: &ResourcePackage) -> Vec<LintFinding>;
pub fn pack(package: &ResourcePackage, key: Option<&SigningKey>) -> Result<Vec<u8>>;
pub fn verify(archive: &[u8], trust: &TrustStore) -> Result<[u8; 32]>;
pub fn scaffold(template: Template, name: &ResourceName, dir: &Path) -> Result<()>;
```

`sixm-security` (created by M3 from `00-context.md` §5.2, with the layout in
[security.md](security.md) §2). M6 adds or fills three modules there if M3 left them out: `capability`,
`event` and `rate`. The scripting side owns no copy of a capability name, an event schema or a bucket:

```rust
// sixm-security::capability — the enum is generated from wit/capabilities.toml (see §3.2), so a
// capability cannot exist in one place and be missing in the other. Full shape in
// [security.md](security.md) §4; these members are what the scripting side reads.
pub enum Capability {
    GameRead, GameWrite, GameSpawn, GameNative, StateBagRead, StateBagWrite,
    PlayersRead, PlayersAdmin, PlayersBan, RoutingBucket, ConvarRead, ConvarWrite,
    ResourcesManage, KvpRead, KvpWrite, UiPage, NetTrigger,
}
impl Capability {
    pub fn parse(s: &str) -> Result<Self, UnknownCapability>;
    pub fn as_str(self) -> &'static str;
}

pub struct CapabilitySet { /* capability bits plus per-command grants */ }
impl CapabilitySet {
    /// What a resource actually gets: what it declared, intersected with what the operator granted.
    pub fn effective(declared: &CapabilitySet, granted: &CapabilitySet)
        -> Result<Self, CapabilityError>;
    pub fn grants(&self, capability: Capability) -> bool;
    pub fn check(&self, capability: Capability) -> Result<(), CapabilityError>;
    pub fn grants_command(&self, name: &str) -> bool;
}

// sixm-security::event — the schema and the rate limits are security's ([security.md](security.md)
// §5.1); `Payload` and `Scalar` are the decoded form the scripting side converts to Lua values.
pub struct EventSchema { /* name, direction, fields, max_payload, rate, burst */ }
impl EventSchema {
    /// Validates the wire bytes and decodes them. Runs before any Lua call, so a bad payload is a
    /// rejected message, never a host call with garbage.
    pub fn validate<'a>(&'a self, bytes: &'a [u8]) -> Result<Payload<'a>, SchemaViolation>;
    /// Encodes a payload built from Lua values, for the sending side of the same schema.
    pub fn encode(&self, values: &[(&str, Value)]) -> Result<EncodedPayload, SchemaViolation>;
}

/// Borrows from the wire bytes, so a refused or accepted payload allocates nothing.
pub struct Payload<'a> { /* `get(name)`, `iter()` over `(&str, Scalar)` */ }

pub enum Scalar<'a> {
    Bool(bool), Int(i64), Float(f64), Text(&'a str), Literal(&'a str), Position([f32; 3]),
    Entity(EntityId), Player(PlayerId), List(ListValue<'a>),
}

pub struct SchemaViolation { pub field: FieldName, pub kind: ViolationKind }   // name <= 64 bytes

// sixm-security::rate — one instance per side, swept; the buckets and their defaults are §10.1's.
pub struct RateLimiter { /* token buckets per BucketKey */ }
impl RateLimiter {
    pub fn take(&mut self, key: BucketKey, policy: &RatePolicy, now: Instant)
        -> Result<(), RateError>;
}
```

`sixm-cli` is this enum plus dispatch, with every body a call into a crate (rule 6):

```rust
pub enum Command {
    New { name: ResourceName, template: Template, dir: PathBuf },
    Dev { server: Option<SocketAddr>, path: PathBuf },
    Lint { path: PathBuf },
    Pack { path: PathBuf, out: PathBuf },
    Sign { archive: PathBuf, key: PathBuf },
    Types { path: PathBuf },
    Test { path: PathBuf },
    Resmon { server: SocketAddr, json: bool },
}
```

The generated traits, `crates/core/scripting/src/generated/api.rs`: one per interface, one method per
WIT function. Every method knows who calls, and may refuse; the rest follow the same shape:

```rust
pub trait Players: Send + Sync {
    fn get_all(&self, caller: &Caller) -> HostResult<Vec<PlayerId>> { missing("players.get-all") }
    fn kick(&self, caller: &Caller, player: PlayerId, reason: &str) -> HostResult<()> { … }
    /* one method per function of the interface */
}

/// The traits a server implements: all of `world server` but what the host serves itself.
pub trait ServerApi: Convars + Entities + Kvp + Players + ServerEntities {}
pub trait ClientApi: Convars + Entities + Players + Ui {}

/// The resource a call comes from: a script cannot claim to be another one.
pub struct Caller { /* id, resource, side, capabilities */ }

/// What a script sees as `kind: message`.
pub struct HostError { pub kind: ErrorKind, pub message: String }
```

The WIT interfaces, complete. Everything else in this document is generated from these files or runs
against them, so this is the contract:

```wit
// wit/api/types.wit
package sixm:api@0.1.0;

/// Shared value types. This interface has no function; the others `use` its items.
interface types {
    /// A player's server-assigned id, stable for the session.
    type player-id = u32;
    /// A generational entity handle owned by the server.
    type entity-id = u64;
    /// A resource's handle, stable while the resource is started.
    type resource-id = u32;

    /// A position or direction in world space, in metres.
    record vector3 { x: f32, y: f32, z: f32 }

    /// What kind of thing an entity is. No `object` arm in v1: replicated
    /// objects/props are Later (L12, ADR-0014; ADR-0031), so there is no
    /// `CreateObject` in the v1 WIT surface.
    enum entity-kind { ped, vehicle }

    /// The side a resource runs on.
    enum side { server, client }

    /// A resource's lifecycle state.
    enum resource-state { absent, starting, started, stopping, stopped, failed }

    /// How a host function failed.
    record host-error {
        /// The machine-readable kind.
        kind: error-kind,
        /// The message shown to the developer.
        message: string,
    }

    /// The kinds of host failure a script can see.
    enum error-kind {
        capability-denied,
        not-found,
        not-started,
        invalid-argument,
        budget-exceeded,
        memory-exceeded,
        game-unavailable,
        unknown-native,
        /// An export waited, and whoever called it needs the answer at once.
        export-yielded,
        /// An export ended with an error of its own.
        export-failed,
        rate-limited,
        /// The disk of the server refuses, or it damaged what was on it.
        storage-failed,
        /// What an event or an export was given does not fit what the manifest declares.
        schema-mismatch,
    }

    /// One value inside a payload.
    variant scalar {
        boolean(bool),
        int(s64),
        float(f64),
        text(string),
        position(vector3),
        entity(entity-id),
        player(player-id),
        texts(list<string>),
        ints(list<s64>),
        entities(list<entity-id>),
    }

    /// A flat record of named scalars. Nesting uses dotted names.
    record payload { fields: list<tuple<string, scalar>> }

    /// Which state bag a key belongs to.
    variant bag-key {
        entity(entity-id),
        player(player-id),
        global,
    }
}

// wit/api/log.wit
/// The resource log and the console.
interface log {
    /// Writes one message at info level, prefixed with the resource name.
    print: func(message: string);
    /// Writes one message at the given level.
    write: func(level: log-level, message: string);
    /// The levels a script may log at.
    enum log-level { trace, debug, info, warn, error }
}

// wit/api/resources.wit
/// The resource a script runs in, and the others on this side.
interface resources {
    use types.{resource-state, host-error};
    /// The running resource's own name.
    get-current-name: func() -> string;
    /// The state of a named resource on this side.
    get-state: func(name: string) -> result<resource-state, host-error>;
    /// Every resource known on this side with its state.
    get-all: func() -> list<tuple<string, resource-state>>;
    /// Reads one file listed in the manifest's files array.
    load-file: func(path: string) -> result<list<u8>, host-error>;
    /// Starts a resource that is not started. Needs resources.manage.
    ensure: func(name: string) -> result<(), host-error>;
    /// Starts or restarts a resource. Needs resources.manage.
    start: func(name: string) -> result<(), host-error>;
    /// Stops a resource. Needs resources.manage.
    stop: func(name: string) -> result<(), host-error>;
    /// Restarts a started resource. Needs resources.manage.
    restart: func(name: string) -> result<(), host-error>;
}

// wit/api/events.wit
/// Local events and network events.
interface events {
    use types.{payload, player-id, host-error};
    /// Registers this resource as a receiver of a declared network event.
    register-net-event: func(event: string) -> result<(), host-error>;
    /// Subscribes a handler to a local or registered event.
    add-handler: func(event: string, handler: handler-id) -> handler-id;
    /// Removes a handler.
    remove-handler: func(handler: handler-id);
    /// Fires an event inside this resource only.
    trigger-local: func(event: string, payload: payload);
    /// Sends an event to the server. Client side only.
    trigger-server-event: func(event: string, payload: payload) -> result<(), host-error>;
    /// Sends an event to one client, or to every client the sender's bucket holds.
    trigger-client-event: func(event: string, target: option<player-id>, payload: payload)
        -> result<receipt, host-error>;
    /// An opaque handler identifier.
    type handler-id = u32;
    /// Which clients accepted an event.
    record receipt { accepted: u32, refused: u32 }
}

// wit/api/exports.wit
/// Functions another resource can call.
interface exports {
    use types.{payload, host-error};
    /// Offers a function under a name declared in the manifest. It gets the declared parameters in
    /// their order, answers at once, and may not wait.
    register: func(name: string, handler: handler-id) -> export-id;
    /// Calls a function another resource on this side offers. The arguments go by the name of their
    /// parameter, or by position from `1`, and the answer is in `result`. In Luau,
    /// `exports.other:name(...)` is the short form and gives the answer itself.
    call: func(resource: string, name: string, args: payload) -> result<payload, host-error>;
    /// An opaque export identifier.
    type export-id = u32;
}

// wit/api/commands.wit
/// Console and chat commands.
interface commands {
    use types.{payload, player-id, host-error};
    /// Registers a command declared in the manifest. The handler gets the player who typed it, or
    /// nothing for the console, then the declared arguments by name, then the line. Each time it
    /// runs it is a thread of its own, so it may wait. A restricted command needs `command.<name>`.
    register: func(name: string, handler: handler-id)
        -> result<command-id, host-error>;
    /// Runs a command line as if the given source typed it. A restricted command needs
    /// `command.<name>` here too.
    execute: func(source: option<player-id>, line: string) -> result<(), host-error>;
    /// Adds completion suggestions to a command.
    suggest: func(name: string, values: list<string>);
    /// Where a command came from and what it was given.
    record command-context {
        /// The player who typed it, or none for the console.
        source: option<player-id>,
        /// The line as typed.
        raw: string,
        /// The declared arguments, already typed.
        args: payload,
    }
    /// An opaque command identifier.
    type command-id = u32;
}

// wit/api/players.wit
/// The players connected to this server.
interface players {
    use types.{player-id, host-error};
    /// Every connected player id.
    get-all: func() -> list<player-id>;
    /// A player's display name.
    name: func(player: player-id) -> result<string, host-error>;
    /// Round-trip time in milliseconds as the server measured it.
    ping: func(player: player-id) -> result<u32, host-error>;
    /// The routing bucket a player is in.
    routing-bucket: func(player: player-id) -> result<u32, host-error>;
    /// Moves a player to another bucket, forcing a resync. Needs routing.bucket.
    set-routing-bucket: func(player: player-id, bucket: u32) -> result<(), host-error>;
    /// Disconnects a player. Needs players.admin.
    kick: func(player: player-id, reason: string) -> result<(), host-error>;
    /// Ban durations are a closed set, never raw seconds from Lua (M8-020).
    enum ban-duration { hour, day, week, month, permanent }
    /// Adds a ban-list entry and kicks the player. Needs players.ban (M8).
    ban: func(player: player-id, duration: ban-duration, reason: string) -> result<(), host-error>;
    /// Removes a ban-list entry. Needs players.ban (M8).
    unban: func(player: player-id) -> result<(), host-error>;
    /// Whether a player holds an ACE (§10.8), from the session's effective set. Needs players.read.
    is-player-ace-allowed: func(player: player-id, ace: string) -> bool;
}

// wit/api/entities.wit
/// The typed game API, the only way a client script reaches the game.
interface entities {
    use types.{entity-id, entity-kind, vector3, host-error};
    /// The position of the ped the local player controls.
    player-position: func() -> result<vector3, host-error>;
    /// An entity's position.
    coords: func(entity: entity-id) -> result<vector3, host-error>;
    /// Moves an entity.
    set-coords: func(entity: entity-id, at: vector3) -> result<(), host-error>;
    /// An entity's heading in degrees.
    heading: func(entity: entity-id) -> result<f32, host-error>;
    /// Sets an entity's heading in degrees.
    set-heading: func(entity: entity-id, degrees: f32) -> result<(), host-error>;
    /// An entity's velocity in metres per second.
    velocity: func(entity: entity-id) -> result<vector3, host-error>;
    /// An entity's health.
    health: func(entity: entity-id) -> result<f32, host-error>;
    /// Sets an entity's health. Client side: local cosmetic only — v1 has no
    /// combat sync (ADR-0030), so this is never damage authority.
    set-health: func(entity: entity-id, health: f32) -> result<(), host-error>;
    /// The ped the local player controls.
    player-ped: func() -> result<entity-id, host-error>;
    /// The vehicle the local player is in, if any.
    player-vehicle: func() -> result<option<entity-id>, host-error>;
    /// Puts a ped into a vehicle seat. Needs game.write.
    put-in-vehicle: func(entity: entity-id, vehicle: entity-id, seat: u8)
        -> result<(), host-error>;
    /// Spawns something in this game only, which never replicates (networking.md
    /// §7.7, ADR-0031). The host answers with a ticket at once, and the script
    /// goes on once the game made it, so it has to be in a thread.
    spawn: func(request: spawn-request) -> result<spawn-ticket, host-error>;
    /// How far a spawn is. CreatePed and CreateVehicle ask for the script. A
    /// spawn that is over is told once.
    get-spawn-status: func(ticket: spawn-ticket) -> spawn-status;
    /// Deletes a local entity. Deleting a replicated entity is a server action.
    delete: func(entity: entity-id) -> result<(), host-error>;
    /// Calls a raw native by id. Needs game.native and a build-data entry.
    invoke-native: func(native: u64, cells: list<s64>) -> result<list<s64>, host-error>;
    /// What to spawn.
    record spawn-request {
        kind: entity-kind,
        model: u64,
        at: vector3,
        heading: f32,
    }
    /// A handle to a spawn in flight.
    type spawn-ticket = u32;
    /// The state of a spawn in flight. `ready` carries a game-local handle
    /// (u32), not an entity-id: a client spawn is local-only (§4.5). It fits
    /// where an entity-id does, and is never one of the server.
    variant spawn-status {
        pending,
        ready(u32),
        failed(string),
    }
}

// wit/api/server-entities.wit
/// Vehicles and people of the server, which every player near them sees (networking.md §7.6/§7.7,
/// ADR-0031). Not the client `spawn`: needs no ticket, the answer is there at once.
interface server-entities {
    use types.{entity-id, entity-kind, player-id, vector3, host-error};
    /// Makes a vehicle or a person, named as the build data names its model. It goes when the
    /// resource stops. Needs game.spawn.
    create: func(request: create-request) -> result<entity-id, host-error>;
    /// Removes one that this resource made. Needs game.spawn.
    delete: func(entity: entity-id) -> result<_, host-error>;
    /// The ped of a player.
    player-ped: func(player: player-id) -> result<entity-id, host-error>;
    /// The vehicle a player sits in, if any.
    player-vehicle: func(player: player-id) -> result<option<entity-id>, host-error>;
    /// What to make. The heading is in degrees; without a bucket it is bucket 0.
    record create-request {
        kind: entity-kind,
        model: string,
        at: vector3,
        heading: f32,
        bucket: option<u32>,
    }
}

// wit/api/timers.wit
/// Coroutine threads and wall-clock helpers.
interface timers {
    use types.{host-error};
    /// Starts a coroutine that first runs on the next tick.
    create-thread: func(handler: handler-id) -> thread-id;
    /// Suspends the calling coroutine for at least the given delay.
    wait: func(milliseconds: u32) -> result<(), host-error>;
    /// Runs a function once after a delay.
    set-timeout: func(milliseconds: u32, handler: handler-id) -> timer-id;
    /// Cancels a timeout.
    clear-timeout: func(timer: timer-id);
    /// Milliseconds since this side's process started.
    now: func() -> u64;
    /// An opaque thread identifier.
    type thread-id = u32;
    /// An opaque timeout identifier.
    type timer-id = u32;
}

// wit/api/state-bags.wit
/// Replicated key and value state on entities, players and the world.
interface state-bags {
    use types.{bag-key, scalar, host-error};
    /// Reads one key, if set.
    get: func(bag: bag-key, key: string) -> option<scalar>;
    /// Every key of one bag.
    keys: func(bag: bag-key) -> list<string>;
    /// Writes or clears one key. A replicated write is capped and authority-checked.
    set: func(bag: bag-key, key: string, value: option<scalar>, replicated: bool)
        -> result<(), host-error>;
}

// wit/api/kvp.wit
/// The calling resource's own server-side persistent key-value store (§10.7). Server only.
interface kvp {
    use types.{host-error};
    /// Reads one key of the calling resource's store. Needs kvp.read.
    get: func(key: string) -> result<option<string>, host-error>;
    /// Writes one key, atomically and quota-checked. Needs kvp.write.
    set: func(key: string, value: string) -> result<(), host-error>;
    /// Removes one key. Needs kvp.write.
    delete: func(key: string) -> result<(), host-error>;
}

// wit/api/convars.wit
/// Server settings a script may read or write.
interface convars {
    use types.{host-error};
    /// Reads a convar the resource may see.
    get: func(name: string) -> result<option<string>, host-error>;
    /// Reads a convar as an integer, or the default when absent.
    get-int: func(name: string, default: i64) -> result<i64, host-error>;
    /// Writes a server-only convar. Needs convar.write.
    set: func(name: string, value: string) -> result<(), host-error>;
    /// Writes a replicated convar. Needs convar.write.
    set-replicated: func(name: string, value: string) -> result<(), host-error>;
}

// wit/api/ui.wit
/// The script side of a resource's UI page. Client only, M7.
interface ui {
    use types.{payload, host-error};
    /// Posts a message to this resource's own UI page.
    send: func(message: payload) -> result<(), host-error>;
    /// Handles one callback the page calls, by declared name.
    register-callback: func(name: string, handler: handler-id) -> callback-id;
    /// Takes or releases keyboard focus and the cursor. Needs ui.page.
    set-focus: func(has-focus: bool, has-cursor: bool);
    /// Shows or hides this resource's page; showing materializes it. Needs ui.page.
    set-page-visible: func(visible: bool) -> result<(), host-error>;
    /// An opaque callback identifier.
    type callback-id = u32;
}

// wit/api/handlers.wit
/// What the guest implements. The host calls these; nothing else crosses the boundary inward.
interface handlers {
    use types.{payload, host-error};
    /// Called once, after the resource's chunks have run.
    on-start: func();
    /// Called once, before the state is dropped.
    on-stop: func();
    /// Called every script tick, before threads are resumed.
    on-tick: func(delta-milliseconds: u32);
    /// Called for a subscribed event.
    on-event: func(handler: u32, payload: payload);
    /// Called for a command this guest registered.
    on-command: func(handler: u32, ctx: payload);
    /// Called for an export this guest registered.
    on-export: func(handler: u32, args: payload) -> result<payload, host-error>;
}
```

### 3. Data

**Manifest.** Full example in §8. Caps that matter: 64 KiB per manifest, 512 script entries per
section, 256 declared events, 128 exports, 128 commands, 32 capabilities. Exceeding a cap is a
manifest error naming the section (initial; derivation: nobody hand-writes more, and a generated
10,000-event manifest would make the registry quadratic at start).

**Package on disk**, as it looks in development and on a local server:

```
phone/
  resource.toml
  shared/config.lua
  client/main.lua
  client/ui.lua
  server/main.lua
  data/contacts.json
  ui/index.html
  ui/app.js
  ui/style.css
  tests/server_spec.lua
```

**Packed archive `.sixm`** (`sixm pack`), for download and signing: a ZIP with `resource.toml` at the
root and the files stored, in one fixed order, with one fixed date, and the digest as its comment. The
same package gives the same bytes everywhere, and the reader takes only the bytes the writer gives, so
nothing can hide between the files. An archive in the `resources` folder of a server is installed like a
folder is. The digest covers one entry `(path, sha256, size)` per file, the manifest's raw bytes included:
it is SHA-256 over the SHA-256 of each entry, sorted. Somebody who has only the client files checks them
against it with the hashes of the other entries (§4.6). `sixm sign` signs that digest with ed25519 and
writes `resource.sig` (`version`, `key_id`, `signature`, TOML) beside the manifest, in the folder or in
the archive. The server verifies
against a trust store from `server.toml` (`[trusted_keys]`); an unsigned resource
starts only in developer mode, with a warning. Reference archive layout:

```
resource.toml
resource.sig            (optional, present only when signed)
shared/config.lua
client/main.lua
server/main.lua
data/contacts.json
ui/index.html
```

**Profiler record**: §7.5, NDJSON, one line per resource per second per side.

**Resource identity**: a `resource-id` is a `u32` from a generational pool, so a stale handle from a
stopped resource is rejected rather than aliased onto a restarted one.

**Generated code size**: one Rust module per interface, at most 400 lines by construction (`entities`
is the largest at 15 functions); `globals.rs` at most 200. Codegen fails if a file would exceed that,
which forces a domain to be split rather than a file to grow.

### 4. Flows

**4.1 Start a resource (`ensure phone`)**

1. The console, a name in `[resources] start`, or `resources.manage` from another script calls
   `Lifecycle::ensure("phone")`.
2. `Store::get` resolves the package: local directory in development, installed archive on a server.
   Missing gives `Failed(not-found)`. (The client side is §4.6: a client resource starts only from
   a promoted, verified cache package fetched at join — M6-027, `sixm-resources::fetch`. The server
   flow here never downloads.)
3. If signatures are required, `verify` checks the digest against the trust store. A bad or missing
   signature gives `Failed(signature)` with the expected and the actual digest in the message.
4. `validate` checks the manifest: `manifest_version`, name syntax, every script and file path
   existing inside the package, dependency requirements parseable, event names namespaced
   `^[a-z0-9_-]+:` and equal to the resource name or a prefix it declared, schema declarations within
   the caps. The first problem gives `Failed(manifest)`, naming the key and the reason.
5. Capability check: requested must be a subset of granted. A missing set gives `Failed(capability)`,
   and the console prints the `grant` lines to paste.
6. Dependency resolution: `order::start_order` returns a topological order of the
   not-yet-started dependencies. A cycle gives `Failed(dependency-cycle)` listing it; a version
   conflict gives `Failed(dependency-version)` naming both requirements.
7. Each dependency starts recursively from step 2. If a dependency fails, the dependent becomes
   `Failed(dependency-failed)` and never starts. A partially started chain is rolled back in reverse
   order, so a failed `ensure` leaves nothing running that this call started.
8. `ScriptBackend::start`: create the state (`vm::create`), install the kept stdlib, the sandbox
   wrappers, the memory cap and the budget hook, install the generated globals with the resource's
   `CapabilitySet`, register the declared events, exports and commands, then load `shared_scripts` in order
   followed by the side's scripts, each chunk named `@phone/server/main.lua`.
9. Each chunk's top level runs inside `xpcall`. A chunk error gives `Failed(script)`: the state is
   dropped, the registries are rolled back, and the console shows `phone/server/main.lua:12: …` with a
   trace. A syntax error produces the same shape at the parse stage, before anything runs.
10. `handlers.on-start` runs, then the side becomes `Started`, then any thread created at top level is
    queued for the next tick. Threads never run inside `start`, so start time is bounded and
    measurable.
11. `onResourceStart` reaches the other resources' handlers, one console line records the version and
    the digest prefix, and the resource appears in the profiler.

Handled failures: steps 2 to 7 and 9. Every one leaves no half-started state, because the rollback
covers registries, the state and the dependency chain, and `GetResourceState` reports `failed` with the
reason on the console. The names in `Failed(...)` above say which step it was; the code keeps the
text of the reason.

**4.2 Net event round trip with a schema violation**

```mermaid
sequenceDiagram
    participant CS as Client script
    participant CL as Client LuaHost
    participant SN as Server net layer
    participant SS as Server LuaHost
    participant SR as Server resource
    CS->>CL: TriggerServerEvent phone send
    CL->>CL: declared and registered check
    CL->>CL: per event bucket and payload cap
    CL->>SN: event frame resource event payload
    SN->>SS: dispatch event for resource
    SS->>SS: schema lookup and bucket refill
    alt schema valid and rate ok
        SS->>SR: handler invoked
    else rate exceeded
        SS->>SS: drop and count warn once per second
    else schema violation
        SS->>SS: drop and count and log field
        SS->>SS: strikes over threshold disconnect
    end
```

1. The client's generated `TriggerServerEvent` checks that the event is declared `client_to_server`,
   that the per-event bucket has a token, and that the payload is inside its caps, serializes it, and
   hands it to `sixm-net`. An undeclared event is a host error before a byte leaves.
2. The simulation thread hands the frame with its session to `LuaHost::receive`. A client may only
   send for resources it was told about.
3. The schema is looked up in the manifest, the bucket for `(resource, event, client)` refilled, and
   the payload validated field by field.
4. Valid: dispatched to every handler, each in its own `xpcall`, counted in the profiler.
5. Rate exceeded: dropped, counted, one warn per client per second, no reply.
6. Schema violation: dropped, counted, logged with the event name and the offending field; 16 in 60 s
   disconnects the client with `event schema violations`.
7. A handler error produces a `ScriptError` on the server side only; the client is not told, because a
   distinguishable error is an oracle.

**4.3 Hot reload**

1. In developer mode a watcher over the package reports a change.
2. Debounce 200 ms; further changes restart the timer.
3. Re-read and re-validate the manifest. An invalid manifest logs the manifest error and leaves the
   running instance untouched, so the dev server keeps working while the TOML is fixed.
4. `Lifecycle::restart`: `stop` (cancel threads, drop the state bags this resource set, close the
   state, call `on-stop`, remove the registries), then the start flow of 4.1 with the same resource id.
5. If the restart fails at any step, the previous package is started again: the console reports the
   failure and says `reload of phone failed, previous version is running`. The previous package's bytes
   are kept in memory for exactly this case, one version deep.
6. On success one console line: `phone reloaded in 41 ms`. Reloads are limited to one per resource per
   500 ms, so a `git checkout` that rewrites fifty files restarts twice, not fifty times.

**4.4 A script exceeding its CPU budget**

1. The hook fires at the stride or the deadline check trips.
2. `budget.rs` fails the running coroutine with `ScriptError` of kind `budget-exceeded` and message
   `CPU budget exceeded (500µs per tick)`, capturing the trace in the interrupt, so the
   reported line is inside the loop, not at the handler that called it.
3. The coroutine is dropped and not rescheduled this tick. The resource's other threads still run
   while the slice has room, so one bad loop does not starve its timers.
4. The profiler counts `budget_exceeded`; the console logs once per second per resource, never once
   per tick.
5. A fifth overrun within 30 ticks stops the resource with `Failed(budget)`, prints the offending chunk
   and line, and adds one line of advice.
6. If the whole slice is spent, `TickReport::shortfall` is set and the server logs a warn with the
   per-resource breakdown. D15 treats that as a budget regression in review.

**4.5 An export call between resources**

1. Script A evaluates `exports["contacts"]:count(id)`. The host checks arity and argument types
   against the declared signature before anything of B runs, so a mistake is a script error at A's
   own line.
2. `call_export` looks up the target `resource-id` and the export registry. A stopped or failed target
   gives a host error carrying its state; an unknown name gives `not-found` listing the names the
   target declares.
3. The depth check against `max_export_depth` (8) gives `invalid-argument` naming the depth, so mutual
   recursion is a clear error rather than a stack overflow.
4. The arguments become a `Payload` and the call re-enters B's state, running B's handler
   synchronously on the same thread, in a coroutine of B.
5. If B's handler waits, the host ends it and A gets `export-yielded`: a coroutine
   cannot be suspended across a resource boundary, because the resume would land on B's queue after
   A's stack is gone.
6. The return value is validated against the declared `returns` type and converted into A's Lua values.
   A mismatch is `schema-mismatch` on A naming the field, and is counted in A's profiler row.
7. An error in B is reported as B's `ScriptError` and returned to A as `export-failed`, whose message
   carries B's `resource:file:line`; A's own trace stays in A's own error.

### 5. Work order

Each step is one or two issues of size S (a day or less) or M (one to three days). M6 is the milestone
unless stated. Steps 1 to 4 unblock the rest.

Issue numbering: M6-016 and M6-017 do not exist and the gap is intentional. The M6 issue numbers were
frozen before those two were withdrawn, and renumbering M6-018 and later would break every cross-reference
to them in milestone and work-order tables. New issues continue at M6-027; treat the gap as reserved,
never as a missing file.

| # | Step | Size | Milestone | Depends on |
|---|---|---|---|---|
| 1 | `wit/api` package skeleton (every interface with docs, `lua-names.toml`, `capabilities.toml`) and `cargo xtask codegen` v1: parse, validate, emit `version.rs` and `api.rs`, `--check` in CI | M | M6 | — |
| 2 | `sixm-security::capability`: `Capability`, `CapabilitySet::effective`, `grant`/`revoke` parsing in `server.toml` | S | M6 (M3 creates the crate) | — |
| 3 | `sixm-resources::manifest`: model, `deny_unknown_fields`, validation with field-named errors, fixtures | S | M6 | 1 |
| 4 | `sixm-scripting::vm` + `sandbox` + `budget`: state creation, library list, guards, memory cap, interrupt, deadline, `ScriptError` mapping | M | M6 | 1, M1 spike 10 |
| 5 | codegen: Lua glue and `globals.rs` for `types`, `log`, `resources`, `timers`, plus the Luau definitions and `docs/api/*.md`; a hello-world resource runs on both sides | M | M6 | 4 |
| 6 | `scheduler`: `CreateThread`, `Wait`, `SetTimeout`, `ClearTimeout`, due queue, teardown, on the server tick | M | M6 | 5 |
| 7 | `events`, local: `AddEventHandler`, `RemoveEventHandler`, `TriggerEvent`, handler registry, per-handler error isolation | S | M6 | 6 |
| 8 | `sixm-security::event` and `::rate`: `EventSchema` validate and encode, `Payload`, `Scalar`, `SchemaViolation`, `RateLimiter` | M | M6 | 2 |
| 9 | net events end to end: proto event frames, `RegisterNetEvent`, `TriggerServerEvent`, `TriggerClientEvent`, validation, rate limits, disconnect policy, client shim | M | M6 | 7, 8, M3 transport |
| 10 | `export`: registry, typed signature check, synchronous cross-state call, depth limit, yield rejection | S | M6 | 7 |
| 11 | `command`: registry, typed arguments, `command.<name>` grants, `ExecuteCommand`, suggestions | S | M6 | 10 |
| 12 | `lifecycle` + `order`: the state machine of §9, dependency order, rollback, stop order, `--force` | M | M6 | 3, 5, 11 |
| 13 | state bags, local: entity, player and global scopes, `Entity(id).state` metatables, caps, authority | S | M6 | 12 |
| 14 | replicated state bags as `bitcode` control messages, dirty diffing, routing buckets in interest management | M | M6 | 13, M4 sync |
| 15 | client host: `ClientApi` over `sixm-game-api`, the `entities` functions, spawn tickets, the yielding `CreatePed` and `CreateVehicle` wrappers, client tick from the carrier | M | M6 | 5, M2 game API, M1 spikes 3 and 5 |
| 16 | diagnostics: chunk naming, trace rewriting, `resource:file:line` on both sides, console rendering, dev overlay list | S | M6 | 4 |
| 17 | profiler: counters, EWMA, `resmon` table, `sixm resmon --json` | M | M6 | 12, 14 |
| 18 | `sixm` CLI: `new`, `lint`, `pack`, `sign`, `types`, with the logic in `sixm-resources` | M | M6 | 3, 12 |
| 19 | hot reload: watcher, debounce, previous-package fallback, reload rate limit | S | M6 | 12 |
| 20 | wasmtime seam: `ScriptBackend` over `LuaHost`, plus a `RecordBackend` implementing `handlers` in Rust and a test driving both through the same lifecycle, event and export paths | S | M6 | 12 |
| 21 | headless resource tests: the functions of a test, `sixm-spec` with the fake game, `sixm test`, TAP output | M | M7 (moved from M6, [ADR-0018](decisions/0018-scripting-experience.md)) | 15, 18 |
| 22 | DAP debugger: a way to break in Luau, breakpoints, stepping, variables, loopback listener, world-pause warning | M | Later (moved; after M7) | 16 |
| 23 | Fuzz targets for the host boundary, as the R9 mitigation: Lua argument conversion, state-bag keys and values, event payload decode, `load` refusal | S | M6 | 4, 8 |
| 24 | Resource transfer at join (§4.6): advertisement, want list, reliable-stream fetch, per-file verify, content-addressed cache with LRU eviction; `fetch.rs` in `sixm-resources` | M | M6 (M6-027) | 3, 12; M3 transport |
| 25 | Server-side KVP store (§10.7): `kvp.rs` in `sixm-resources`, `kvp.wit` glue, `kvp.read`/`kvp.write`, quotas, tmp+rename writes | M | M6 (M6-028) | 2, 5, 12 |
| 26 | Player ACE (§10.8): the `[groups]` and `[rights]` tables, `sixm-security::ace`, `IsPlayerAceAllowed`, restricted-command player check | M | M6 (M6-029) | 2, 11, 12 |
| 27 | Resource developer guide in `docs/guide/` (§7.8 commands as the spine; generated `docs/api/` linked, not copied) | M | M6 (M6-030) | 18, 24, 25, 26 |

### 6. Tests and benchmarks

The narrowest test that can fail, per step, plus a criterion benchmark where the code is hot.
Benchmarks live in `benches/` and assert their budget inside the test body (`assert!(d < budget)`), so
a regression fails a test instead of sitting unread in a report
([ADR-0015](decisions/0015-performance-budgets.md)).

| Step | Unit | Integration | `sixm-bot` | Benchmark and D15 budget |
|---|---|---|---|---|
| 1 | the model over fixture WIT; a missing doc, a missing capability tag and a missing Lua name each fail with file and line | `codegen --check` fails after a hand edit; two renders are byte-identical | — | codegen ≤ 2 s for the package (developer loop) |
| 2 | `Capability::parse` round trip, deny by default, unknown name | a `grant` line applies to a started resource | — | — |
| 3 | one test per validation rule, each asserting the error names the key | fixtures: minimal, full, and ten invalid manifests | — | `manifest/parse` ≤ 1 ms for the full example |
| 4 | every removed global is absent; `load` refuses bytecode and `b` mode; `collectgarbage("stop")` refused; the cap errors at the cap; the interrupt ends a `while true` loop and a slow pattern, and no `pcall` keeps them; a size past the cap fails before allocation; `find` and `split` over 256 bytes refused; the 65th live coroutine refused; `setmetatable` on host userdata refused | a state that allocates past its cap reports `memory-exceeded` and the host survives | — | `lua/host_call` ≤ 1 µs; `lua/state_create` ≤ 1 ms; idle state memory measured and recorded; the slowest calls that nothing can stop timed and recorded (§4.2) |
| 5 | a `types` coercion per row of the §2.4 table, including integer range and UTF-8 refusal | hello-world resource prints and returns values on both sides | — | `lua/globals_install` ≤ 200 µs per state |
| 6 | due-queue order, ties by creation, `Wait(0)` is the next tick, teardown closes threads | 100 threads at 30 Hz for one second keep their order and deadlines | — | `scheduler/resume_wait` ≤ 2 µs per switch; 64 threads resumed ≤ 128 µs |
| 7 | add and remove, two handlers both fire, a failing handler does not stop the next | 1,000 local events do not leak handlers | — | `event/dispatch_local` ≤ 5 µs |
| 8 | every schema rule accepts and rejects; the caps; refill and burst | — | — | `event/validate` ≤ 5 µs for an eight-field payload |
| 9 | a declared direction is enforced; an undeclared event is refused at start | a client-to-server round trip; an over-rate trigger dropped and counted; a schema violation dropped, logged, and disconnected at the threshold | two bots exchange events at the limit for 60 s | `event/net_round_trip` ≤ 5 µs server side; 512 events/s inside 2% of the slice |
| 10 | signature arity and types, depth limit, `Wait` in a handler is `export-yielded` | A calls B across two states; a stopped target errors with its state | — | `export/call` ≤ 5 µs |
| 11 | typed arguments, enum literals, a restricted command without its grant | a console command executes; a chat command arrives from a bot | — | `command/parse` ≤ 5 µs |
| 12 | diamond dependencies, cycle, version conflict, rollback leaves no registry entry | a three-resource `ensure` chain; stop order reversed; `--force` stops dependents first | — | `lifecycle/start` ≤ 5 ms for a three-script resource, excluding chunk time |
| 13 | caps, key length, authority rejection, clearing with `nil` | two resources write `Entity(id).state` and each sees the other's key | — | `state/read_write` ≤ 1 µs |
| 14 | diff coalescing, per-entity cap error | a replicated bag reaches a bot client; a foreign-entity write is dropped | two bots in different buckets never see each other's bags | `state/replicate_diff` ≤ 2 µs per entity per tick |
| 15 | the spawn ticket state machine against a fake game; yield-until-ready | a client resource spawns a ped and moves it; the input read path | the bot's fake game serves `entities` to a client script | `lua/host_call` reused; `tick/idle` ≤ 50 µs for 8 client resources |
| 16 | trace rewriting strips absolute paths; the syntax-error shape | an error on a known line yields the exact `file:line` and trace | — | — |
| 17 | EWMA math, counter reset, NDJSON shape | `resmon` output for two resources | — | sampling ≤ 10 µs per resource per tick |
| 18 | pack and verify round trip, a tampered archive fails, every template renders | `new` then `pack` then `sign` through the crate APIs | — | pack ≤ 50 ms for a 1 MB package |
| 19 | debounce window, rate limit, previous-package fallback | a good edit reloads; an edit with a syntax error keeps the previous version running | — | reload of a three-script resource ≤ 50 ms |
| 20 | `RecordBackend` passes the shared lifecycle, event and export suite | the same event and export integration tests run against both backends | — | — |
| 21 | the runner finds and orders spec files; a failing spec sets the exit code | a server spec asserts state; a client spec drives the fake game | `sixm test` for the example resource in CI | — |
| 22 | breakpoint set, hit, resume, step | a paused server resumes on `continue` and the tick catches up | — | — |
| 23 | the fuzz targets run clean for 4 minutes per PR and 20 minutes per week in CI | a fuzzed payload never produces a Lua call, and a fuzzed chunk name never escapes the resource prefix | — | — |
| 24 | caps checked on the advertisement before any byte; hash mismatch deletes staging and starts nothing; tampered cache rehashes and refetches once | server advertises, bot client fetches only missing files, promotes, starts its client script; second join fetches nothing | bot joins twice: first join transfers, second transfers zero bytes | fetch of a 1 MiB package over loopback inside the join timeout; no allocation on the tick thread (transfer runs off-tick) |
| 25 | quota boundaries per key, per resource and total; write survives a simulated crash (tmp+rename); another resource cannot name this store | script sets a key, server restarts, script reads it back | — | — |
| 26 | deny wins over allow regardless of order; transitive groups; cycle in `[groups]` resolves without hanging; console source bypasses ACE, player source does not | bot with `identifier:dev:` principal + `command.kick` allow runs the restricted command; without it, refused and counted | bot scenario for both halves | `ace/check` is set membership over the resolved set; asserted ≤ 1 µs alongside `lua/host_call` |

**In-game checks.** Four steps cannot be closed without a real game session, and each is recorded in
the M6 exit report with the build id and the layer:

- step 15: a client resource spawns a ped, moves it 10 m and deletes it, three runs in a row, with no
  leaked spawn pin (answers-A Q12 counts leaked pins as a metric);
- step 16: an error raised deliberately at a known line appears in the in-game dev overlay with the
  same `resource:file:line` and trace the server console shows;
- step 17: the client's `resmon` row for a busy resource stays under the 0.4 ms script slice over a
  60 s session, and the profiler's CPU figure agrees with an external profile to within 20%;
- step 19: edit, watch the reload line, and confirm the world does not stutter, measured as a
  frame-time histogram compared with the no-reload baseline.

The client-side idle budget (`tick/idle` ≤ 50 µs for 8 resources) is also asserted in game, because
the bot's fake game cannot show the real carrier's jitter.

**Exit report of M6 (M6-025).** The sample is [tour](../guide/examples/tour/resource.toml), beside the other
examples of the guide, where `sixm test` and the tests of the server use it as an author has it. "Exit test"
is `cargo test -p sixm-server --test exit_sample`: the real server, and two players with the real client
frame, script host, download and cache, over QUIC. Only the game is a fake.

| Criterion | Without the game | In game |
|---|---|---|
| server and client scripts, a shared script, events with schemas, an export, a command, a state bag, a timer | exit test; the timer in `sixm test docs/guide/examples/tour` | open |
| packages transfer at join, verify, cache | exit test: downloaded at the first join; nothing after a restart of the resource, nor at a second join | open, with the byte count |
| a schema violation is reported | exit test: the server's log names the event and the field | open: dev console |
| a CPU overrun is reported with its place | exit test: the server's log has the resource, the file and the line | open: dev console, same text |
| profiler output is exported | exit test: `resmon json` has a record for both resources | open: under 0.4 ms for 60 s |
| hot reload works | `hot_reload` in `sixm-server` | open: frame times |
| the KVP store works | exit test: the value outlives a server that is killed | not needed |
| ACEs gate restricted commands | exit test: refused for one player, run for the other | not needed |
| client script cost within B1 | the `tick/idle` benchmark, not on Windows | open: p99 of a whole run |

The rows marked open need a build of the client that implements `sixm-game-api` for the game. M6 is not over
before they are filled in, with the build id and the layer.

### 7. Spike dependencies

| Part of this document | Spike or milestone | If the result is X, change Y |
|---|---|---|
| §4.3 caps, §4.4 stride and deadlines, §7.5 sampling, every per-call number | **M1 spike 10** (mlua in the client DLL: a state with the D5 sandbox, the memory cap and the interrupt, ticking on the script thread, cost per call measured) | cost per call above 1 µs: raise the per-frame share or batch the generated getters; vendored Luau not building on the pinned toolchain: pin another `mlua`, and if that fails the backend choice reopens as an ADR |
| §4.5 client tick rate | M1 spike 3 (code on a game script thread every tick) | if the carrier fires more than once per frame, the client budgets are per frame as written and the profiler reports per tick; if it fires less than once per frame, client budgets double and this table changes |
| client `CreatePed` and `CreateVehicle` yielding wrappers (§6, step 15) | M1 spike 5 (spawn a ped and a vehicle) | if the async create needs a fiber (answers-A Q10), the wrappers become a polling idiom, §6's row changes, and the WIT ticket API is unaffected |
| `wait` as a WIT operation (§11) | component-model async in the pinned wasmtime, later spike | if an async import is unusable, a guest returns a yield status and the scheduler resumes it, and `handlers` gains one entry point |
| event bandwidth share (§10.1) and replicated bag caps (§10.4) | M3 transport, M9 bandwidth budget | if the per-client budget cannot hold 128 kbit/s of events, the default rates drop or events move to the reliable stream with the snapshots |
| event CPU per tick (§10.1) | M9 scale | at 64 players, 64 × 64 = 4,096 events/s is 137 per tick × 5 µs = 683 µs, 17% of the slice: the validator needs a fast path or the default rate drops |
| `ui.wit` shape (§2.3) | M1 spikes 7 and 8, then M7 | typed UI messages may need a per-message size cap like `files`; the interface stays, the caps change |
| the generator's parser (§3.1) | candidate `wit-parser`, no spike | if it drags in too much, swap for `wit-bindgen-core` behind `codegen/wit_model.rs` |
| resource signing (§8) | candidate `ed25519-dalek`, no spike | a different crate changes `signature.rs` only |

## Open questions

1. What does a host call, a loop and an empty state cost on Windows, inside the game? The numbers in §4
   come from an Apple silicon machine. M1 spike 10.
2. Is 8 the right number of interrupts between two looks at the clock on Windows, where the clock
   itself may cost more? M1 spike 10.
3. Answered: after the memory cap is hit, the coroutine can be closed and the state goes on
   (`tests/memory_cap.rs`). Luau has no `__gc`.
4. Answered: the interrupt fires in every coroutine, also one of `coroutine.wrap`
   (`tests/cpu_budget.rs`).
5. Answered in part: an empty resource holds 0.6 MiB, so 8 client resources
   start with 5 of their 32 MiB.
6. Does the candidate `wit-parser` accept one package spread over a directory with a single `package`
   declaration, function types as parameters (`func(payload) -> ()`), and the `use types.{…}` form used
   in part 2? Unverified; settled by the first codegen commit.
7. Can the wasmtime host express `timers.wait` as an async component call, and does the pinned wasmtime
   support function-typed imports for handler closures? Later milestone; if not, `handlers` gains a
   yield-status entry point (§11).
8. Is the flat `payload` model (named scalars, dotted keys, 32 fields, 1 KiB) enough for real FiveM
   resources, or do resources commonly need nested tables? Answered by porting two real FiveM resources
   during M6 and recording every payload that does not fit.
9. Is one bucket per (session, resource, event) plus one aggregate per session enough, or does a
   resource need its own share of the aggregate to stop it starving the others? Settled in the step 9
   implementation and revisited with the M9 load numbers.
10. What is the per-client scripting bandwidth share in [networking.md](networking.md), and does 64
    events/s at 1 KiB fit inside it? M3 sets the budget; if not, the §10.1 caps change.
11. Does blocking the tick thread for the DAP debugger (§7.6) hold up in practice, or does the game
    client disconnect a frozen server first? Needs a real client, so it is answered when step 22 is
    built; the fallback is a per-resource pause, which needs a way to suspend a Lua state mid-frame.
12. ~~Can `full_moon` parse the Luau constructs resources use, for `sixm lint`?~~ Not needed: Luau
    reads the scripts for lint too (§7.8).
13. Do FiveM resources depend on `require` enough that removing the `package` library breaks the
    porting story? Answered by the same exercise as question 8; if yes, a per-resource module loader is
    added to `resources.wit` instead of the whole `package` library.
14. Which ed25519 crate and key format for resource signing, and does the launcher also verify
    resources? Candidate `ed25519-dalek`; the trust-store format is settled with `services.md` in M8.
