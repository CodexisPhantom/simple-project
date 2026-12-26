# Game adapter: `sixm-host` and `sixm-gta6`

Two crates carry all game-facing risk: `sixm-host` enters the game process and owns the hooks,
`sixm-gta6` turns GTA VI natives into the `sixm-game-api` traits. This document defines their
boundary, their build data, and the flows that fail. Decisions live in ADRs and are linked, not
repeated: [ADR-0003](decisions/0003-rust-only.md) (Rust only), [ADR-0012](decisions/0012-game-builds.md)
(per-build data), [ADR-0019](decisions/0019-present-hook.md) (present hook),
[ADR-0020](decisions/0020-fault-policy.md) (faults), [ADR-0021](decisions/0021-tick-without-fibers.md)
(tick, no fibers), [ADR-0022](decisions/0022-build-identity.md) (discovery and identity),
[ADR-0023](decisions/0023-detours.md) (detours).

Every number below is either derived in place, marked *initial, tune in Mx*, or listed as an open
question. Values sourced from third-party code are not SixM measurements; the
M1 spike 2 results (§5, §6, §8) were measured in game on 2026-12-22. The source of each offline value is the digest
[research/third-party.md](research/third-party.md) or the `third_party/` file it cites.

## 1. Ownership

| Crate | Owns | Must not |
|---|---|---|
| `sixm-host` | `DllMain` plumbing, the worker thread, host profiles per layer, image discovery, the detour engine, the tick carrier and thread election, the present hook, the input hook, the vectored exception handler | Know a native id, offset or cell layout (rule 2); be depended on by core |
| `sixm-gta6` | The image view, build identity, build data loading, the native table scan, the invoker, script-program lookup, the spawn state machines, the `sixm-game-api` implementations | Install a hook (rule 3); leak an id or cell to another crate; guess a build (D12) |
| `sixm-game-api` | The traits `Game`, `World`, `Entity`, `Ped`, `Vehicle`, `Player`, `Camera`, `Input`, `Tick`, `Frame` and the plain data they exchange | Contain an id, address, offset or third-party type |

The two adapters meet at exactly two places: a `Carrier` value (code addresses plus two probes)
that `sixm-gta6` hands `sixm-host`, and the `Game` object the client builds after discovery. Both
are described in §2 and §11.

## 2. The boundary that makes rules 2 and 3 hold at once

The tick carrier is a game native, so its id is `sixm-gta6`'s knowledge, and the detour engine is
`sixm-host`'s. `sixm-gta6` therefore passes the *resolved handler address* (`Natives::carrier`) and the
answers to three questions (`sixm_gta6::Carrier`), never an id:

```rust
// sixm-host::tick — what host needs, all facts already resolved by the adapter
pub trait Carrier: Send {
    unsafe fn is_id_probe(&self, context: *mut ()) -> bool; // reads argc; layout stays in gta6
    unsafe fn frame(&self) -> i64;                          // GET_FRAME_COUNT, one native call
    unsafe fn thread(&self) -> i64;                         // GET_ID_OF_THIS_THREAD
}
```

`sixm-host` never dereferences the context pointer, never knows a cell offset, and never holds a
native id. `sixm-gta6` never calls `retour`, never enumerates modules, never touches `dxgi.dll`.
The same split applies to every number in `[tick]` of the build data: `sixm-gta6` reads it and
passes it as `ElectionConfig`.

## 3. Entering the process

**Spike 1 result (local Windows harness, 2026-12-16; in-game larp run pending):** the DLL loads
and its worker logs the full path and version, the status file reaches `in_game`, and a renamed
second copy stays inert with one appended log line and no second log file. A deliberate
`EXCEPTION_ACCESS_VIOLATION` in our code produced a crash record and a **663,924-byte (0.63 MiB)**
minidump written by the pre-created crash thread through `MiniDumpWriteDump` (which completed
without deadlock in the hosted process; open question 1 of observability.md answered for the
harness, game process pending). A fault inside the `DllMain` loader-lock window produced
`loader_lock_window=1` and `dump=skipped_loader_lock` with no `.dmp`. `retour::RawDetour` built
and fired on the pinned stable toolchain (the detour half of Q14; carrier under larp and Proton
are spikes 3 and 12). WinDbg symbolication and the game-process dump size are pending (no game or
WinDbg in this environment).

Three facts fix the whole entry sequence (`research/third-party.md`, gotchas 1 and 5):

- the layer loads every `.dll` in its mods folders with `LoadLibraryW`
  (`third_party/larp/apps/larp/src/mods.rs:29-44`), so `DllMain` runs **on the process main
  thread, under the loader lock**;
- mods load **before the game image is mapped** and before any D3D12 device exists
  (`third_party/larp/apps/larp/src/main.rs:270-283`), so discovery must poll;
- a duplicate copy can load (a renamed file defeats de-duplication by name), so the second copy
  must go inert (`third_party/Kerosene/src/instance.cpp:10-14`).

Kelvaroq loads mods later, after it has mapped, bound and hooked the image (§4). The same sequence holds: the
worker's first scan finds the image.

```mermaid
sequenceDiagram
    participant L as Layer main thread
    participant D as sixm-client DllMain
    participant W as Worker thread
    participant G as Game process state

    L->>D: LoadLibraryW under the loader lock
    D->>W: CreateThread, store HINSTANCE, return TRUE
    D-->>L: return
    W->>W: named mutex Local\SixM.client, else log and stay inert
    W->>W: tracing to LOCALAPPDATA SixM logs, VEH handler
    W->>W: consume the launch file through sixm-layers::handoff, keep ConnectTarget
    W->>W: detour dxgi.dll swap-chain creation, before any device exists
    loop every 100 ms, up to 600 s
        W->>G: EnumProcessModules, CodeView RSDS match
    end
    G-->>W: game image base, SizeOfImage
    W->>W: build identity, build data lookup
    W->>W: native scan, carrier detour, input hook
    W->>W: write status file, log ready
    W->>W: sixm-client-core::connect with the ConnectTarget
```

`DllMain` does nothing but `CreateThread` and return `TRUE`
(`third_party/vicehook/src/core.cpp:759-771`). Everything else happens on the worker, including
the `dxgi.dll` detour that [ADR-0019](decisions/0019-present-hook.md) requires before the layer
creates a device.

**Where the target server comes from.** The launcher writes the launch file
(`%LOCALAPPDATA%\SixM\launch\pending.json`, [launcher.md](launcher.md) §9.2) before it starts the
layer. The consumer is the host, not the client crate: once the log writer is up and still on the
worker thread, `sixm-host` calls `sixm-layers::handoff` (`crates/adapters/layers/src/handoff.rs`,
not behind the `install` feature), which checks freshness, returns the payload with its
`ConnectTarget`, and renames the file to `pending.used.json`. The target then goes to
`sixm-client-core::connect` (`crates/core/client/src/connect.rs`) as the first connection state, so
"which server" is decided before any handshake exists. The host reads no file itself: the path and
the format stay in `sixm-layers` (layering rule 3), and the game process never calls the services —
the join ticket in the payload is the only credential the process holds
([security.md](security.md) §7.2). Issue M5-019 implements the consume step.

## 4. Host profiles

Folder and executable facts in the table below come from `data/layers/<layer>.toml` through `sixm-layers`
([ADR-0026](decisions/0026-layer-data.md)); the host profile adds only the loading contract (timing, module-name
hints, present-path quirks).

A host profile is a compile-time constant in `sixm-host::profile`, one per layer (layering rule 4).
It holds only what differs between layers: where DLLs load from, the DLL name, optional module-name
hints, and which swap chain the present hook targets.

| Profile | Mods folders, first wins | Layer specifics | Present | Status |
|---|---|---|---|---|
| `larp` | `<larp-root>\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\larp\mods` (`mods.rs:370-382`); argv `run <game_exe> --execute` observed | Mods load on the main thread before `run::run`; may stack Streamline or larp FG on the swap chain; `.asi` handover irrelevant to us | innermost | MVP |
| `larp-amd` | same three (`larp-amd/apps/larp/src/mods.rs:91-149`); argv `run <game_exe> --execute` observed | Loader runs only for `run --execute`; no `LARP_HOST_NAME` (observed ignored), no shipped `winmm.dll` proxy in the inspected release; swap chain may be the XeSS-FG or FSR-FG proxy (`larp-amd/crates/larp-gpu/src/host.rs:13764-13781`) | innermost, fallback outermost per backend | MVP |
| `revictory` | `<exe-dir>\..\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\larp\mods` (observed; source `ReVictory-RDNA3/apps/larp/src/mods.rs:286-293`); argv `run <game_exe> --execute` observed | Its own state is under `%LOCALAPPDATA%\revictory`, mods and cache under `%LOCALAPPDATA%\larp`; overlay already in the back buffer when `Present` runs (`overlay.rs:1-15`); D3D12 from its bundled Agility SDK | innermost | MVP |
| `clancy` | `<clancy-root>\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\clancy\mods`; argv `run <game_exe> --execute --console <c>` | Mods load before the image is mapped. With `CLANCY_HOST_NAME` the main module goes by another file name, in the same folder, while they do; detection goes by the folder. Swap chain from `CreateSwapChainForHwnd` on the graphics queue, possibly a Streamline, XeSS or FSR proxy (`clancy-larp/crates/clancy-gpu/src/host.rs:18983-19004`) | innermost | Supported; game not run |
| `victory-bogdy` | `BOGDY_MODS_DIR` or `%LOCALAPPDATA%\SixM\mods\victory-bogdy`, `<exe-dir>\mods`; argv `run <game_exe> --execute --console series-x` | Mods load before the image is mapped (`victory-bogdy-engine/apps/bogdy/src/main.rs:459-464`). Swap chain from `CreateSwapChainForHwnd` on the graphics queue, possibly XeSS or an FSR proxy (`victory-bogdy-engine/crates/bogdy-gpu/src/host.rs:19575-19595`) | innermost | Supported; game not run |
| `kelvaroq` | `%LOCALAPPDATA%\Kelvaroq\mods`, only the files `KELVAROQ_MODS` names; argv `play --console <c> -- <game_exe>` | Mods load after the image is mapped, bound and hooked (`kelvaroq/engine/apps/kelvaroq-engine/src/run.rs:164-260`). Swap chain from `CreateSwapChainForHwnd` on a present queue of its own (`kelvaroq/engine/crates/kelvaroq-gpu/src/host/present_queue/mod.rs:43`); the splash screen has a composition swap chain, which is not ours. Pads may be read with `XInputGetStateEx` | innermost | Supported; game not run |
| `larp-more-better` | `<exe-dir>\..\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\larp\mods`; no argv | Since 0.9.0 the game is the main program, converted on the computer of the player (§6). Mods load on the main thread, right before the code of the game runs. The swap chain may be the XeSS-FG or FSR-FG proxy, or be on a present queue of its own | innermost, fallback outermost per backend | Supported; game not run |
| `victory` | none in the inspected release (`victory.exe`, `victory 0.6.0` / ReVIctory v0.6.0): no mods loader and no `mods` path; V1.3/V1.4 (`victory-amd.exe`) not inspected (`to measure`); source also refuses host DLLs outside System32 (`victory-hle/src/host.rs:103`, `:133`) | Not on the MVP path; detected, unsupported for the inspected release | innermost | Unsupported for the inspected release (spike 11: no loader in `victory 0.6.0`; V1.3/V1.4 `to measure`; R12 carried to M10-004) |

Rules the profile encodes:

- The DLL file name is fixed: `sixm-client.dll` (Q15 in
  [answers-A.md](../bootstrap/answers-A.md)). `sixm-host` logs its full path and version and writes
  the status file the launcher reads.
- The profile's module-name prefixes are **hints only**; selection is by CodeView record (§5).
- A profile never installs anything into the layer's own folders; it only knows where they are.

### Spike 11 result

**Recorded local Windows runs, 2026-12-19 (released binaries; probe DLLs only in temporary staging copies and `%LOCALAPPDATA%\larp\mods`, never in a layer install folder).** Each
released executable was run from a temporary staging copy with the title path
`D:\Games\Cracks\Grand Theft Auto VI\game\game_scarlett_master.exe`; the instrument was a probe
DLL placed in the candidate mods folders that logged its own full module path and returned `TRUE`,
and the M1-001 `sixm-client.dll` (built from #13) copied into the documented per-user install folder
`%LOCALAPPDATA%\larp\mods`. The staged runs stopped after mapping at a missing `bin\shader-replace`
folder, after mods had loaded, so the game did not run. Full fingerprint evidence is in
[launcher.md §4](launcher.md#4-detection).

| Layer / release | Exact argv that runs the mods loader | Mods folders observed, first wins | `sixm-client.dll` loaded from `%LOCALAPPDATA%\larp\mods` |
|---|---|---|---|
| larp — LarpCity v1.3.0-amd, `bin/larp.exe` SHA-256 `31DC46A7…D41E4B` | `larp.exe run "<game_scarlett_master.exe>" --execute` | `<root>\mods` → `<exe-dir>\mods` → `%LOCALAPPDATA%\larp\mods` | yes: layer log `mod loaded mod_name=sixm-client path=C:\Users\Codexis\AppData\Local\larp\mods\sixm-client.dll`; status `dll_path` the same, `loader_state=initialised`, phase `in_game` |
| larp-amd — amd-4.7.4, `bin/larp.exe` SHA-256 `BA15DC54…24501A` | `larp.exe run "<game_scarlett_master.exe>" --execute` | `<root>\mods` → `<exe-dir>\mods` → `%LOCALAPPDATA%\larp\mods` | yes: same layer log line and status `dll_path`, `loader_state=initialised`, phase `in_game` |
| ReVictory-RDNA3 — `ReVictory-RDNA3.exe` SHA-256 `E5819885…6B35A9E` | `ReVictory-RDNA3.exe run "<game_scarlett_master.exe>" --execute` | `<exe-dir>\..\mods` → `<exe-dir>\mods` → `%LOCALAPPDATA%\larp\mods` | yes: layer log line and status `dll_path` the same, `loader_state=initialised`, phase `in_game` |

With a copy of the probe DLL named `sixm-probe.dll` in each candidate folder, each loader logged
only the first folder's copy; after removing it, only the second's; the local copy loaded when
alone. ReVictory repeated this with the same name in `<exe-dir>\..\mods`, `<exe-dir>\mods` and
`%LOCALAPPDATA%\larp\mods`: the parent copy won, then the exe-dir copy, then local. Duplicate names
in later folders were skipped silently. `LARP_NO_MODS=1` skipped the loader on all three and
`LARP_NO_MODS=true` did not; `LARP_HOST_NAME=hosttest.exe` renamed the main module seen by the probe
on larp and ReVictory and was ignored by larp-amd. None of the three releases ships `winmm.dll` or
`README-LINUX.txt`; larp/larp-amd ship `options.ini` (not a separator); no uninstall registry key
was found.

**VIctory verdict for the inspected release (released `victory.exe`, CLI `victory 0.6.0` / ReVIctory
v0.6.0, SHA-256 `59D62E80…57C2A15`, 111,542,272 bytes, only icon resources and no PE version
resource): no loader in this build; it stays detected, unsupported.** Its file set beside the title
has no `victory.toml` and no `mods\` folder; the binary contains no `mods` loader or `mods` path,
`victory.exe config` reports no config file and resolves cache/data under
`%LOCALAPPDATA%\revictory`, and its `LoadLibrary*` imports bind known dependency/title DLLs with
host pass-through refused outside `System32` (policy-refusal string present). The empty
`%LOCALAPPDATA%\victory\mods` directory present on the machine is not referenced by this binary;
whether the uninspected V1.3/V1.4 build uses it is `to measure`. No installation was attempted. The
issue's released V1.3/V1.4 build (`victory-amd.exe`, CHANGELOG mentions `mods\`) was not
available/inspected: its executable, file set, config and loader/mods path remain `to measure`, and
R12 is carried to M10-004 rather than closed.

## 5. Image discovery

Selection is by content, not by name ([ADR-0022](decisions/0022-build-identity.md)):

1. `EnumProcessModules` on the current process.
2. A module is a candidate when its PE debug directory holds an `IMAGE_DEBUG_TYPE_CODEVIEW` entry
   whose `RSDS` record has a NUL-terminated PDB path whose suffix, ASCII-case-insensitively, is
   `game_scarlett_master.pdb`. The record layout used: `"RSDS"`, 16-byte GUID, `u32` age, then the
   path (`third_party/vicehook/src/core.cpp:112-133`).
3. Extra candidates: modules whose base name starts with a profile hint (`larp-image-` from the
   larp prepared-image name in `third_party/vodka/crates/larp-loader/src/prepare.rs:28-31`, plus
   `victory-image-`, `darner-image-`; the digest notes layers rename them, `core.cpp:105-108`).
   larp, larp-amd, ReVictory and vodka-rdna all use `larp-image-` (measured, below). A hint can
   only *add* a candidate, never win over the 64 MiB check.
4. The largest candidate by `OptionalHeader.SizeOfImage` wins and must be at least 64 MiB
   (`core.cpp:138-151`). 64 MiB is empirical, *initial, tune in M2*: it separates the title from
   the layer's own shipped DLLs.
5. Retry every 100 ms for up to 6000 attempts = 600 s = 10 minutes (`core.cpp:607-614`). On timeout
   the client logs and stays inert.

Derivation of the retry budget: 100 ms × 6000. larp loads mods before mapping the image, so the
first attempts always miss; 10 minutes covers a slow cold start under Proton.

The discovery function is pure over a module list, so it is unit-tested against fake PE images with
no game present (§6 tests). Reading PDB names and headers happens through `sixm-gta6::memory`'s
image-range check, because a candidate module's headers are attacker-adjacent memory as far as we
are concerned.

### Spike 2 result

Measured in game on 2026-12-22 against 1.0.2.1, one or more runs per layer with `sixm-client.dll` as
the only mod. Every run found one candidate and logged the same identity:

| Layer | Module name | `SizeOfImage` | Computed `BuildId` | Runs |
|---|---|---|---|---|
| larp (LarpCity build) | `larp-image-b99f876b74d4a77f.dll` | 184,995,840 | `1794606036-7e4cf638cd8febe3` | 3 |
| larp-amd | `larp-image-b99f876b74d4a77f.dll` | 184,995,840 | `1794606036-7e4cf638cd8febe3` | 3 |
| ReVictory (RDNA3) | `larp-image-b99f876b74d4a77f.dll` | 184,995,840 | `1794606036-7e4cf638cd8febe3` | 1 |
| vodka-rdna (extra layer) | `larp-image-b99f876b74d4a77f.dll` | 184,995,840 | `1794606036-7e4cf638cd8febe3` | 4 |

The image was already mapped at the first discovery attempt on every run, so the 100 ms retry never
ran. The module name is `larp-image-` plus the first 16 hex digits of the packaged file's BLAKE3
hash (`third_party/vodka/crates/larp-game/src/lib.rs:39`), as the prepare code predicts. All three
larp runs ended within 3 s of the DLL load when the layer reported a removed GPU device
(`0x887A0020`), after the identity and the scan were logged. Three control runs of larp without our
DLL ended the same way on the test machine (AMD RX 7900 XTX), so the failure does not need SixM.

## 6. Build identity and refusal

Build id = PE `TimeDateStamp` + `headers_sha256` + CodeView GUID and age
([ADR-0022](decisions/0022-build-identity.md), Q13). The mapped `.text` is patched by the layer
(`third_party/larp/crates/larp-loader/src/detour.rs:1-26`), so it is never hashed.

- Filename: `data/builds/<timestamp>-<first 16 hex of the headers SHA-256>.toml`.
- Byte range hashed: `e_lfanew .. OptionalHeader.SizeOfHeaders` (the whole header block, so a
  changed section table changes the id), with the layer/loader-owned fields below zeroed.
- The lookup is by the pair `(timestamp, headers_sha256)` plus the CodeView GUID and age; a
  timestamp match with a different hash is a different build and is refused, never "close enough".
- Refusal = no detours installed, no natives called, one error log line and a status file with the
  computed identity so the launcher can report `unknown build <id>`.

**M1 spike 2 amendment to ADR-0022 (verified in game):** the
mapped header block is not byte-identical to the file on disk. larp and its forks
prepare a DLL copy (`third_party/vodka/crates/larp-loader/src/prepare.rs:34-44`) and patch
`FileHeader.Characteristics` (lines 52-57), `OptionalHeader.AddressOfEntryPoint` (line 58),
`OptionalHeader.CheckSum` (line 59), `OptionalHeader.DllCharacteristics` (lines 60-65), the import
data directory (lines 70-81) and the bound-import data directory (lines 82-84) before
`LoadLibraryExW`; Windows then writes the relocated `OptionalHeader.ImageBase` into the mapped
header. The identity hash therefore zeroes those seven fields before hashing
`e_lfanew .. SizeOfHeaders`. With that normalization the mapped hash is designed to equal the
on-disk original's hash on every layer and across ASLR, and `cargo xtask build-id` (M2-016) can
reproduce it from the `.exe` file. `identity::tests::headers_hash_ignores_loader_and_prepare_patches` covers the masked fields and
`identity::tests::headers_hash_covers_the_section_table` keeps the rest of the header block
covered.

**A game made into a program (Larp More Better 0.9.0, #584; read in its sources, not run).** Its converter
(`tools/scarlett-gut/src/patcher.rs`, `pe.rs`) appends up to five sections with names in `.nv` behind those of the game,
adds them to `NumberOfSections` and `SizeOfImage`, and points the exception directory at a copy with more entries in
`.nvpd`. The other fields it changes are among the seven above. `undo_conversion` takes exactly that back before the
hash: the added section headers go, `SizeOfImage` is the end of the last section of the game, and the exception directory
is its `.pdata` section. So the rule stands: the hash is that of the original or the build is refused. To measure: that
the size of the original directory is the `VirtualSize` of `.pdata`. If it is not, the client refuses the build and does
nothing.

`cargo xtask build-id <path to game_scarlett_master.exe>` computes the same id offline on a
developer machine, so a new build file can be prepared before the game runs under a layer.

### Spike 2 result

Measured in game on 2026-12-22; all four layers of §5 logged the same values:

- `timestamp` = `1794606036`, `headers_sha256` =
  `7e4cf638cd8febe355ca959252b3f8eda48db1f7a30b4b98a60f9d2eb0e03f31`,
  `codeview_guid` = `ba12692a4feb7f424c4c44205044422e`, `codeview_age` = `1`.
- The original `.exe` and the prepared images cached by larp and ReVictory give the same `BuildId`
  offline (`crates/adapters/gta6/tests/real_image.rs`, ignored by default, run with
  `SIXM_GAME_IMAGE` set to a local file). The normalization of the amendment therefore holds on disk
  and in memory. The raw, not normalized, hashes were not logged.

**Unknown build refusal:** a client built with the build file's timestamp changed to `1794606037`
ran under vodka-rdna on 2026-12-22. It logged one error line —
`unknown build 1794606036-7e4cf638cd8febe3; known builds: 1794606037-7e4cf638cd8febe3` — and wrote
`phase = image_found`, `loader_state = unsupported_build` and the computed `game_build` to the
status file. The game kept running. That run also showed a defect: the swap-chain creation detour
was installed before the build check. It now goes in after the last refusal point. The layers create
their D3D12 device 0.58 to 1.48 s after they load the DLL, so the detour is still in place first.
A second run of the same case with the corrected order logged the same error line and status, and no
detour was installed.

## 7. Build data

Format: TOML, embedded in `sixm-gta6` with `include_str!` and additionally overridable at runtime
from a directory in the client config (developer mode only). Embedded by default because the DLL
ships as one file and must not depend on the working directory.

### 7.1 Confidence

Every value carries or inherits one of:

| Value | Meaning | Loader rule |
|---|---|---|
| `verified` | Confirmed in game by a named spike | Accepted |
| `reference` | Copied from a cited third-party source, not yet run in game | Accepted, logged once at start as a count |
| `to measure` | Must be obtained by a spike or a tool | Allowed in `[limits]`, `[models]`, `[identity]`, `[suppression]` and `[environment]`; **rejected anywhere a native call depends on it** |

A file whose `[identity]` is still `to measure` cannot load, which is what keeps an invented hash
out of the repository. The committed 1.0.2.1 file carries the identity
measured in game (§6); the schema below keeps placeholders.

### 7.2 Schema

```toml
schema = 1                            # integer, bumped on breaking change
id = "<timestamp>-<16 hex>"           # must equal the filename stem
label = "1.0.2.1"                     # human name, log only
confidence = "reference"

[identity]                            # ADR-0022, D12
timestamp = 1794606036                # PE FileHeader.TimeDateStamp
headers_sha256 = "<64 hex>"           # SHA-256 of the PE headers
codeview_guid = "<32 hex>"            # CodeView GUID, little-endian as stored
codeview_age = 1                      # u32
pdb_name = "game_scarlett_master.pdb" # suffix match, case-insensitive
image_size_min = 67108864             # 64 MiB sanity check

[limits]                              # R4; consumed by interest management, not by natives
max_remote_peds = "to measure"
max_remote_vehicles = "to measure"
max_remote_objects = "to measure"

[scan]                                # §8; empirical constants of the .pdata scan
min_function_len = 16                 # 0x10 bytes, functions shorter than this are skipped
argc_probe = "83791000"               # cmp dword [rcx+10h], 0
argc_probe_window = 80                # 0x50 bytes searched for the probe
branch_window = 16                    # offset from the probe start; the jump sits in bytes 4..16
id_window = 14                        # bytes inside the cold block searched for mov r64, imm64
cold_block_min = 24                   # id_window + 8 immediate + 2 opcode, must stay inside .text
min_bound_natives = 6800              # refuse to start below this (6,800 initial, tune in M2)
expected_natives = 6820               # 1.0.2.1 reference count, log only
pdata_entries = 299257                # measured in game (§8), log only
scan_time_ms = 15                     # median of nine in-game runs (§8), log only

[invoker]
max_arg_cells = 32                    # nativePush64 caps at 32 cells, silently
ret_cells = 32                        # return buffer, zeroed per call
retc = 4                              # reproduced from ViceHook, see Q8
call_budget_us = 500                  # per-frame budget for the batch, of the D15 1 ms

[tick]
carrier = "PLAYER_PED_ID"             # native name, resolved through [natives]
frame_gate = "GET_FRAME_COUNT"
thread_probe = "GET_ID_OF_THIS_THREAD"
elect_frames = 60                     # election window, 1 s at 60 fps
lost_frames = 90                      # re-elect after 1.5 s without the elected thread
late_poll_frames = 30                 # late list poll, 0.5 s at 60 fps

[spawn]
pin_rva = "0x381A110"                 # strong handle helper, (holder, object)
unpin_rva = "0x205D410"               # (holder)
timeout_frames = 300                  # 5 s at 60 fps
status_offset = 18                    # task +0x12, status byte, 5 = done
error_offset = 32                     # task +0x20, error object, 0 = none
entity_offset = 40                    # task +0x28, 16-byte entity reference

[spawn.ped]
native = "VI_CREATE_PED_ASYNC"
task_type = "0x50C400F33D4A0D55"      # record hash, same in every program
template = ["@model", "@position", "@position_z", "@heading", 1, 0, 1, 0, 0, "0xFF0F0403", 1, 0, 0, "@task_token"]

[spawn.vehicle]
native = "VI_CREATE_VEHICLE_ASYNC"
task_type = "0xB160382E3F59FF92"
template = ["@model", 0, 0, "0xFFFFFFFF00000000", "@position", "@position_z", "@heading", "0x10100", 0, 0, "0xBF80000000000000", 0, 0, "@task_token"]

[program]                             # script program discovery, spawn tokens
context_offset = 5240                 # thread block +0x1478, script context
getter_offset = 32                    # vtable of the context +0x20, returns the program
strong_table_offset = 5232            # block +0x1470
strong_slots_offset = 5648            # script context +0x1610
strong_stride_offset = 5660           # script context +0x161C
type_count_offset = 324               # program +0x144
type_table_offset = 328               # program +0x148
type_entry_size = 24                  # {module, ?, first token, end}
type_module_records = 48              # module +0x30
type_record_size = 136                # one record
type_hash_offset = 16                 # record +0x10
tls_slot_max = 128                    # slots probed 0..127

[models]                              # 64-bit model keys, never truncated (gotcha 12); in the real tree
sultan = "0x17E47FD641C94862"         # a file of its own, <build-id>.models.toml, with every vehicle and person:
brigade = "0x813B4B530E463889"        # low half of MurmurHash3 x64_128, seed 0, of the lowercase name
player_ped = "0x6B13B6B43F959856"     # default remote-ped model named by EntitySpawned: player_story000_00

[seats]                               # metres right, forward, up from the vehicle origin, e.g. [-0.4, 0.2, 0.3];
driver = "to measure"                 # used by server and client alike, all zero until all four are measured
front_right = "to measure"
rear_left = "to measure"
rear_right = "to measure"

[suppression]                         # §14.1; each call says how often it is made
ambient_peds = [{ native = "SET_PED_DENSITY_MULTIPLIER_THIS_FRAME", args = [0], every_frames = 1 }]
wanted_level = [{ native = "CLEAR_PLAYER_WANTED_LEVEL", args = ["@player"], every_frames = 1 }]
story_triggers = "to measure"         # shortened: the file has more calls per slot
autosave = "to measure"

[environment]                         # §14.1; server sets these, client applies them
set_time_of_day = [{ native = "SET_CLOCK_TIME", args = ["@hour", "@minute", 0, 0] }]
set_weather = [{ native = "SET_WEATHER_TYPE", args = ["@weather", 1, 1, 1, 0, 1, 0], every_frames = 30 }]

[weather]                             # index on the wire (networking.md §4.1) = what the native takes
0 = "0x614A1F91"                      # sunny, and ten more

[natives.PLAYER_PED_ID]
id = "0x6471F11FF69D8A77"
args_cells = 0
returns_cells = 2                     # Entity is two cells
confidence = "reference"
source = "third_party/vicehook/sdk/inc/natives.h:4902"
```

`[natives.<NAME>]` holds one table per native the client may call. `args_cells` and
`returns_cells` are **cell** counts, derived with the rule: pointer-sized scalar, `f32`, `i32`,
`BOOL` and `u32` `Hash` = 1 cell; `Entity` = 2; `Vector3` = 2. The invoker compares the staged
cell count against `args_cells` before every call and returns `Error::ArgCells` on a mismatch, which
turns a wrong argument list into a logged error instead of a crash in game code
([ADR-0020](decisions/0020-fault-policy.md)).

The keys of `[suppression]` and `[environment]` are *capability slots*: each names what SixM needs to
control. Its value is `"to measure"` until somebody knows how, and else the list of calls that do it, in
their order. A call names a `[natives]` entry and gives every argument cell: a number (`0x` and digits for
bits, so `0` is also `false` and `0.0`), `@player` (the local ped, two cells), or a value of the slot:
`@hour` and `@minute` in `set_time_of_day`, `@weather` in `set_weather`, `@max_wanted` (the wanted cap the
game had before) in `wanted_level`. `every_frames` says how often the
call is made while the world is held (§14.1), and `at_end = true` makes it once when it is let go instead,
and at no other time. Every `[suppression]` call has one of the two; an `[environment]` call with neither is
made only when the server asks. The cells must be as many as the native takes, and a slot
of which one native is not in the image is not there at all. `[weather]` has 32-bit hashes of the game's
names. `[limits]` values are ceilings
measured in game; the server's interest N (`n_ped`/`n_vehicle`) is chosen at or below them by the
operator in server config ([networking.md §8](networking.md#8-interest-management-r4)).

### 7.3 Filled example for 1.0.2.1

The `[identity]` values are measured in game (§6). Every other value is `reference`: they are copied from cited third-party
sources. The `[natives]` block is shown as
inline tables for brevity; the file itself uses one table per native.

```toml
schema = 1
id = "1794606036-7e4cf638cd8febe3"
label = "1.0.2.1"
confidence = "reference"

[identity]
timestamp = 1794606036
headers_sha256 = "7e4cf638cd8febe355ca959252b3f8eda48db1f7a30b4b98a60f9d2eb0e03f31"
codeview_guid = "ba12692a4feb7f424c4c44205044422e"
codeview_age = 1
pdb_name = "game_scarlett_master.pdb"
image_size_min = 67108864

[limits]
max_remote_peds = "to measure"
max_remote_vehicles = "to measure"
max_remote_objects = "to measure"

[natives]
# carrier and tick, third_party/vicehook/src/core.cpp:345-346 and natives.h
PLAYER_PED_ID           = { id = "0x6471F11FF69D8A77", args_cells = 0,  returns_cells = 2, confidence = "reference", source = "natives.h:4902" }
GET_FRAME_COUNT         = { id = "0x030EFF3E882056A7", args_cells = 0,  returns_cells = 1, confidence = "reference", source = "natives.h:2468" }
GET_ID_OF_THIS_THREAD   = { id = "0x9410969FAAADA3CB", args_cells = 0,  returns_cells = 1, confidence = "reference", source = "natives.h:5859" }
# entities
DOES_ENTITY_EXIST       = { id = "0xD1F0E9882BD42914", args_cells = 2,  returns_cells = 1, confidence = "reference", source = "natives.h:966" }
DELETE_ENTITY           = { id = "0x42E65B68B32C7387", args_cells = 1,  returns_cells = 0, confidence = "reference", source = "natives.h:960" }
IS_ENTITY_DEAD          = { id = "0x18AFB44582A4E077", args_cells = 2,  returns_cells = 1, confidence = "reference", source = "natives.h:1082" }
GET_ENTITY_HEALTH       = { id = "0x158C3F087DC97878", args_cells = 2,  returns_cells = 1, confidence = "reference", source = "natives.h:996" }
SET_ENTITY_HEALTH       = { id = "0x742054EA53D89812", args_cells = 7,  returns_cells = 0, confidence = "reference", source = "natives.h:1160" }
GET_ENTITY_COORDS       = { id = "0x6C660BB25792A0F9", args_cells = 3,  returns_cells = 2, confidence = "reference", source = "natives.h:990" }
GET_ENTITY_HEADING      = { id = "0x91D0AAF83DCF226A", args_cells = 2,  returns_cells = 1, confidence = "reference", source = "natives.h:994" }
GET_ENTITY_SPEED        = { id = "0x5ACC207E04945AEF", args_cells = 2,  returns_cells = 1, confidence = "reference", source = "natives.h:1020" }
GET_ENTITY_FORWARD_VECTOR = { id = "0xA44F6468DBED263F", args_cells = 2, returns_cells = 2, confidence = "reference", source = "natives.h:992" }
SET_ENTITY_COORDS_NO_OFFSET = { id = "0x53E25C7ADC65CCAE", args_cells = 8, returns_cells = 0, confidence = "reference", source = "natives.h:1152" }
SET_ENTITY_HEADING      = { id = "0xBA3B9AE430D463F9", args_cells = 3,  returns_cells = 0, confidence = "reference", source = "natives.h:1158" }
# vehicles and seats
GET_VEHICLE_PED_IS_USING = { id = "0xE5D157829F6B52FE", args_cells = 3, returns_cells = 2, confidence = "reference", source = "natives.h:3505" }
GET_VEHICLE_PED_IS_ENTERING = { id = "0x27C85A0306D96E51", args_cells = 3, returns_cells = 2, confidence = "reference", source = "natives.h:3503" }
IS_PED_IN_ANY_VEHICLE   = { id = "0xE2DA35F466854298", args_cells = 5,  returns_cells = 1, confidence = "reference", source = "natives.h:3571" }
GET_PED_IN_VEHICLE_SEAT = { id = "0x8F49AC9944BF22DD", args_cells = 3,  returns_cells = 2, confidence = "reference", source = "natives.h:7056" }
SET_PED_INTO_VEHICLE    = { id = "0x61E3F9C208A4F29D", args_cells = 5,  returns_cells = 0, confidence = "reference", source = "natives.h:3775" }
GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS = { id = "0xEA19D1F9563AA0E3", args_cells = 2, returns_cells = 1, confidence = "reference", source = "natives.h:7084" }
# movement and animation state
GET_PED_DESIRED_MOVE_BLEND_RATIO = { id = "0x357AEC127AE82B59", args_cells = 2, returns_cells = 1, confidence = "reference", source = "natives.h:6202" }
IS_ENTITY_PLAYING_ANIM  = { id = "0x593B6EB7211B62A3", args_cells = 5,  returns_cells = 1, confidence = "reference", source = "natives.h:1094" }
GET_ENTITY_ANIM_CURRENT_TIME = { id = "0x61D7758C9D8ADFC7", args_cells = 4, returns_cells = 1, confidence = "reference", source = "natives.h:980" }
# camera
GET_FINAL_RENDERED_CAM_COORD = { id = "0x13D4BE90ACAD1FDA", args_cells = 0, returns_cells = 2, confidence = "reference", source = "natives.h:538" }
GET_FINAL_RENDERED_CAM_ROT = { id = "0x7A22D9359FD97A42", args_cells = 1, returns_cells = 2, confidence = "reference", source = "natives.h:542" }
# models
REQUEST_MODEL           = { id = "0x9DB903CF05D701C5", args_cells = 2,  returns_cells = 0, confidence = "reference", source = "natives.h:6058" }
HAS_MODEL_LOADED        = { id = "0x622A2E49ED7C4747", args_cells = 1,  returns_cells = 1, confidence = "reference", source = "natives.h:6008" }
SET_MODEL_AS_NO_LONGER_NEEDED = { id = "0xD742B065B5269106", args_cells = 1, returns_cells = 0, confidence = "reference", source = "natives.h:6068" }
# async create, 14 cells each (docs/SPAWNING.md:14-23)
VI_CREATE_PED_ASYNC     = { id = "0x84FAC91ED5FE7B56", args_cells = 14, returns_cells = 1, confidence = "reference", source = "natives.h:3863" }
VI_CREATE_VEHICLE_ASYNC = { id = "0xE964952958DEF7B3", args_cells = 14, returns_cells = 1, confidence = "reference", source = "natives.h:7406" }
```

Where the `[natives]` values come from, and how far to trust them:

- Carrier, frame gate and thread probe ids: `third_party/vicehook/src/core.cpp:345-346`. The
  carrier is proven on 1.0.2.1 only as *a* carrier
  (`third_party/vicehook/README.md:236-243`); its per-frame call rate is M1 spike 3.
- Entity, vehicle, model and create ids: `third_party/vicehook/sdk/inc/natives.h`, tier comment
  above each line (`verified-medium` for `PLAYER_PED_ID` and `GET_ENTITY_COORDS`, `corroborated`
  for the rest, `inferred-medium` for the three create natives). The digest's confidence tiers map
  onto ours: only `verified-*` becomes `verified`, everything else is `reference`.
- Create natives and their 14 cells: `third_party/vicehook/docs/SPAWNING.md:14-23` plus the
  template arrays in `third_party/vicehook/src/spawn.cpp:221-222`, `:231-235`.
- Task type hashes: `spawn.cpp:18-20`. The ped's cell 9 constant is the `i32 -15793149`
  (`0xFF0F0403`) of `spawn.cpp:222`; the vehicle's `0x10100` flag word and `-1.0f` at `+0x54` are
  `spawn.cpp:233-235`. Meaning unknown: recorded verbatim, see open question 5.
- Scan constants: `third_party/vicehook/src/core.cpp:167-192`.
- Program and TLS offsets: `third_party/vicehook/src/spawn.cpp:47-133`, `:143-158`.
- Pin and unpin RVAs: `spawn.cpp:16`.
- Invoker constants: `core.cpp:708-738` (32-cell cap), `:729` (`retc = 4`).
- Tick constants: `core.cpp:347` (`kElectFrames = 60`, `kLostFrames = 90`).

Not in the file, on purpose: no model key, no entity limit, no `retc` alternative, no header hash.
Each is an open question with a spike.

## 8. Native table scan

The image has no native table: natives are found by reading the code
(`third_party/vicehook/src/core.cpp:167-192`). The Rust port keeps the algorithm and moves its
constants into `[scan]`.

1. Take the exception directory (`IMAGE_DIRECTORY_ENTRY_EXCEPTION`) as `RUNTIME_FUNCTION[]`
   (`begin`, `end`, `unwind` RVAs), and the `.text` section range.
2. Skip entries outside `.text` or shorter than `min_function_len` (16 bytes).
3. Search the first `argc_probe_window` bytes (80) for `83 79 10 00`
   (`cmp dword [rcx+10h], 0`, the `argc` test).
4. From `probe + 4` up to `probe + branch_window` (16), take the first branch out of line:
   `78 rel8` (`js`) or `0F 88 rel32` (`js near`), and compute the cold-block target.
5. The target must be inside `.text` with `cold_block_min` (24) bytes to spare.
6. In the first `id_window` bytes (14) of the cold block, find `REX.W` + `B8..BF`
   (`48`/`49` then `B8`-`BF`): `mov r64, imm64`. Its immediate is the native id.
7. Bind `id -> handler`. A second sighting of the same id **unbinds** it; ambiguity is never
   resolved by preference.

ViceHook's reference result on 1.0.2.1 is 6,820 of 6,829 ids bound, every id unique
(`core.cpp:165-166`, `third_party/vicehook/tests/selftest.cpp:131`). We require `min_bound_natives`
(6,800) and the presence of the carrier, frame gate and thread probe; below
that the client refuses to start rather than run with a partial map.

Cost: one linear pass over the `.pdata` entries, roughly `entries × 80` bytes scanned. Measured
in game on 2026-12-22 over nine runs on four layers: 299,257 `.pdata` entries, 6,820 ids bound and the
three required natives present every time. Scan times, worker thread: larp 66.5, 11.7 and 13.4 ms,
larp-amd 15.4, 15.3 and 34.9 ms, ReVictory 14.1 ms, vodka-rdna 19.9 and 33.0 ms; median 15.4 ms. The
66.5 ms run missed the `< 50 ms` target. It was the first start of that layer in the session; the
cause was not measured.
The scan runs once, on the worker thread, before the first detour, so it is not in a frame budget.
`cargo bench -p sixm-gta6 --bench scan_cold` runs it on a made-up 40 MB image with the same number of
functions and natives: 10.3 ms on an Apple M3, budget 50 ms (`benches/budgets.toml`).

`min_bound_natives` stays at 6,800. The bound count did not vary between runs or layers, so any
shortfall means the scan constants no longer fit; the 20 spare ids (0.3 %) only leave room for a
native that a layer patches.

Verified offline: the scan is pure over a byte slice plus section ranges, so the whole algorithm
is unit-tested on synthetic images (`scan::tests`, one test
per rule): it never needs the game to run.

## 9. Invoker

The native calling convention, `#[repr(C)]`, 24 bytes
(`third_party/vicehook/src/core.h:19-24`):

```rust
#[repr(C)]
pub struct NativeContext {
    pub args: *mut u64,   // offset 0x00, array of cells
    pub ret: *mut u64,    // offset 0x08, array of cells
    pub argc: i32,        // offset 0x10, cell count; negative = id probe
    pub retc: i32,        // offset 0x14
}
```

Rules, all enforced by `sixm-gta6::invoker`:

- A cell is 8 bytes. `EntityHandle` is two cells (16 bytes, all-zero means none). `Vector3` is two
  cells: `x` and `y` in the first, `z` in the second. Nothing else in the workspace knows this.
- Model keys are 64-bit and stay 64-bit. The reference SDK types them as `Hash` (`u32`) and
  truncates them (`docs/SPAWNING.md:35`, digest gotcha 12); our cell type keeps `u64`.
- Argument staging is a fixed 32-cell buffer (256 bytes), the reference cap; exceeding it is an
  error, never a silent truncation.
- The return buffer is 32 zeroed cells (256 bytes), zeroed per call.
- `retc = 4` is passed exactly as the reference does (`core.cpp:729`). Why 4, and whether any native
  returns more than the cells we read, is M1 spike 4.
- Calls happen only on the elected game script thread inside the carrier detour. Anywhere else the
  invoker returns `Error::NotOnScriptThread`; the reference refuses the same way
  (`core.cpp:720-723`) and its refusal is a bug we turn into a typed error.
- No SEH, no fault recovery: see §13.
- TLS is re-read per call (`gs:[0x58]` through the program module); nothing is cached across ticks
  (`docs/SPAWNING.md:33`, digest gotcha 15).

`DELETE_ENTITY` takes one cell where an entity has two. SixM passes the address of the entity, as the
earlier games want it; whether that is right shows in the first delete in the game.

Cost of our side of a call: 8 ns on an Apple M3 (`single_call`, with a handler that copies two cells).
What the game needs for its own side: *to measure in [#553](https://github.com/CodexisPhantom/simple-project/issues/553)*; the D15 budget assumes ≤ 20 µs per call including
argument staging, which budgets 25 calls per frame inside the 500 µs batch (*initial, tune in M2*).

## 10. Script thread and tick

The carrier is a native whose handler nearly every game script calls every frame. `sixm-host::tick`
detours its **code** with `retour::RawDetour` ([ADR-0023](decisions/0023-detours.md)) and drives a
per-frame batch.

Fast path, in the detour, on the game's script thread:

1. If the context is the negative-`argc` id probe, do nothing and call the original: that path is
   how the game answers "which native are you" and breaking it breaks the map (digest gotcha 13,
   `core.cpp:435`). The `argc` read stays in `sixm-gta6` behind `Carrier::is_id_probe`.
2. Claim the tick with one atomic compare-exchange; a nested or concurrent call falls through.
3. Read `GET_FRAME_COUNT`; if unchanged since the last tick, release and call the original. At most
   one SixM tick per game frame (`core.cpp:406-410`).
4. Read `GET_ID_OF_THIS_THREAD`; run election (§10.1); if this thread is not the elected one,
   release and call the original.
5. Run the batch under a time budget, then release and call the original.

After installing the detour the native map entry for the carrier is **re-pointed to the trampoline**,
so SixM's own calls to that native skip the detour (`core.cpp:635`).

Budget: the fast path is one atomic plus one original call, target ≤ 1 µs per call
([ADR-0021](decisions/0021-tick-without-fibers.md), *initial, measured in [#553](https://github.com/CodexisPhantom/simple-project/issues/553)*). The batch gets
`call_budget_us` = 500 µs of the 1 ms frame budget, and the remaining ~500 µs are left to the game
because the carrier runs *on* the game's script thread: our time is its time. Items that do not fit
wait one frame. Order inside a frame is fixed: state reads, then spawn/delete polls, then deletes
(critical), so a busy spawn never starves snapshot reads. The first poll holds the single-player world
off (§14.1), when it was asked for in this tick.

`sixm-host::tick::Batch` keeps to this: it looks at the clock before each item, never stops one that has
begun, and warns once when a queue was not finished for 60 ticks in a row. The items stay with
`sixm-gta6`, so what did not fit is simply still there.

### 10.1 Election

Why: many ped and entity flags are keyed by the script thread id, so a flag set from one script
thread can only be cleared from the same one (`core.cpp:332-344`,
`third_party/vicehook/README.md:236-243`). SixM therefore picks one thread and never moves.

```mermaid
stateDiagram-v2
    [*] --> Electing
    Electing --> Elected: 60 frames elapsed, most frames wins, tie to the lowest id
    Elected --> Elected: this call is from the elected thread
    Elected --> Electing: 90 frames without seeing the elected thread
    Electing --> Electing: count this thread for this frame
```

- Election window 60 frames ≈ 1 s at 60 fps; lost threshold 90 frames ≈ 1.5 s. Both from
  `core.cpp:347`, both passed in from build data (`ElectionConfig`).
- A tie goes to the lowest thread id (deterministic, `core.cpp:391-395`).
- Nothing but counting happens during an election, so SixM work is suspended for ~1 s at start and
  ~1.5 s after a loss. The client core must not treat that as a stall: the host publishes
  `TickStats.elected = false`, which travels to the client logic and to the in-game counters.
- Re-election logs the previous and new thread ids and both frame counts.
- Contentious entry: the atomic claim means a second game script thread calling the carrier while a
  tick runs is skipped for that frame, not queued.

## 11. `sixm-game-api` in game terms

No native ids, no addresses, no third-party types. Every method is fallible where game code can
refuse, and no method takes a native id.

`Gta6Game` is the whole `Game`. What no native tells comes from `sixm-host` as a `Host`: the input
(`HookedInput`), the tick (`TickReader`) and the frame (`FrameCost`, whose budget is the 1 ms of B1).

| Trait | Game concept | Shape |
|---|---|---|
| `Game` | The running game: entry to everything else | `world()`, `player()`, `input()`, `camera()`, `tick()`, `frame()` |
| `World` | The world around the local player: entity lookup, model availability, entity creation, single-player suppression, environment | `entity(handle)`, `ped(handle)`, `vehicle(handle)`, `request_model`, `spawn_ped`, `spawn_vehicle`, `delete`, `suppress_single_player_state`, `set_time_of_day`, `set_weather`, `restore_single_player_state` |
| `Entity` | Anything with a position and a handle | `handle`, `exists`, `position`, `heading`, `set_position`, `set_heading`, `speed`, `velocity`, `health`, `set_health`, `is_dead` |
| `Ped` | A character | `is_in_vehicle`, `vehicle`, `seat`, `movement`, `animation`, `put_in_vehicle` |
| `Vehicle` | A drivable entity | `driver`, `occupant(seat)`, `seat_count` |
| `Player` | The local player | `ped()`, `state()`, `in_vehicle()` |
| `Camera` | Where the local view looks | `position()`, `forward()` |
| `Input` | Keyboard and mouse as the game sees them | `capture()`, `release()`, `captured()`, `drain(events)` |
| `Tick` | The game's own frame counter and script thread | `frame()`, `thread()`, `elected()` |
| `Frame` | A presented frame, which is not a tick | `presented()`, `budget_left()` |

Why `Tick` and `Frame` are separate: with frame generation on, `Present` runs 2-4× per tick
([ADR-0019](decisions/0019-present-hook.md)), so anything counting displayed frames (UI, profiler)
must not count ticks, and anything doing game work must not run per present.

Implementation map in `sixm-gta6`:

| Trait | Backed by |
|---|---|
| `Game` | the discovered image plus the loaded build data |
| `World` | `world.rs` (lookup, existence), `spawn.rs` (creation, deletion), `models.rs` (model keys) |
| `Entity`, `Ped`, `Vehicle` | thin wrappers over an `EntityHandle`, one native call per accessor |
| `Player` | `player.rs`, reads the player ped and its vehicle and seat |
| `Camera` | `camera.rs`, the game camera's position and forward vector |
| `Input` | `sixm-host::input` counts, read by `sixm-gta6` behind a small queue; core never sees the host |
| `Tick`, `Frame` | `sixm-host::tick` counters, re-exported through `sixm-gta6`'s `Game` |

A trait method that the current build cannot serve returns `Error::NotInBuild { native: &'static str }`
with the *name*, never the id.

## 12. Reading player state for sync

One call per field, all through the invoker, all inside the batch, none per present:

| Field | How | Cells |
|---|---|---|
| position | `GET_ENTITY_COORDS(ped, false)` | 3 in, 2 out |
| heading | `GET_ENTITY_HEADING(ped)` | 2 in, 1 out |
| velocity | derived: `GET_ENTITY_SPEED(ped)` × `GET_ENTITY_FORWARD_VECTOR(ped)` | 2+2 in, 1+2 out |
| movement state | `GET_PED_DESIRED_MOVE_BLEND_RATIO(ped)` | 2 in, 1 out |
| animation state | `IS_ENTITY_PLAYING_ANIM(ped, dict, clip, 3)` and `GET_ENTITY_ANIM_CURRENT_TIME` | 5+4 in, 1+1 out |
| vehicle | `GET_VEHICLE_PED_IS_USING(ped, false)` | 3 in, 2 out |
| seat | `GET_PED_IN_VEHICLE_SEAT(vehicle, seat)` | 3 in, 2 out |

Deriving velocity from speed and the forward vector is a choice: the reference table has no
`GET_ENTITY_VELOCITY` for 1.0.2.1 (grepping `natives.h` for `VELOCITY` finds only the rotation
getter, the setter and angular variants). It costs one extra call and is exact only along the
forward axis; M1 spike 4 records the true per-frame cost, and open question 3 asks for a real
velocity native.

`sixm-gta6::player` does this. That is seven calls on foot and eleven at most in a vehicle, whose seats
are tried from the driver on. Someone who is still getting in counts as on foot, and so does a seat that
has no name in `sixm_game_api::Seat`. The animation stays empty until open question 4 is answered. Our
side of the eleven calls costs 72 ns on an Apple M3 (`player_state_11_calls`); what the game takes for
them is not measured yet. With the log level at `debug` the client writes one line for each read.

The camera is the one the player looks through: `GET_FINAL_RENDERED_CAM_COORD()` and
`GET_FINAL_RENDERED_CAM_ROT(2)`, whose pitch and heading give the direction (`camera.rs`). That 2 means
the same order of turns as in the earlier games was not seen in the game yet.

The snapshot struct is 64 bytes (`Vec3` = 12, `f32` = 4, `AnimationState` = 8, entity = 16, seat and
flags = 8): 16 + 16 + 8 + 16 + 8. At 30 Hz × 2 players × 64 bytes the read side is not the cost
driver; the ~10 native calls per player ped are, which is why state reads are throttled to the
snapshot rate, not the frame rate: at 60 fps a 30 Hz snapshot read runs every other frame.

Reading the *animation* state at 30 Hz is a compromise: it is what makes remote characters look
right without streaming clip names every frame. Clip names and hashes to use are open question 4.

## 13. Faults

[ADR-0020](decisions/0020-fault-policy.md). `sixm-gta6::memory` is the only reader of game memory
and offers `read_u64`, `read_array`, `read_bytes`, `region_readable`. Every read:

1. checks the address range lies inside the game image, or inside a region that `VirtualQuery`
   reports `MEM_COMMIT` and readable, with the answer cached per 64 KiB region until the next tick;
2. rejects guard, `PAGE_NOACCESS` and write-only regions;
3. returns `Err(Error::BadRead { at, len })`, which is logged once per place in the code.

Measured on an Apple M3 with made-up memory and no question to Windows (`program_resolve_strong`): one
poll of a spawn, which finds the script program and resolves a strong handle, takes 0.13 µs. Finding
the token of a type as the last of 4,096 takes 14 µs, once per spawn.

A native call is guarded by argument cell counts from build data and by `DOES_ENTITY_EXIST` before
any entity-native call. A vectored exception handler in `sixm-host` writes a minidump plus one
`tracing` error for a fault in SixM's own module and then lets the process die; faults elsewhere it
passes on, and an unhandled-exception filter records those that nobody handled
([observability.md §3.2](observability.md#32-the-vectored-handler)). SixM never resumes execution
after an access violation in game code. There is no SEH shim, no `IsBadReadPtr`, and no `catch_unwind` around game
calls pretending to be a fault barrier (unwinding through foreign frames is undefined behaviour).

## 14. Spawn, delete and move: polled state machines

GTA VI has no `CREATE_PED`. The create natives are async, return a **task object**, and need a
**task type token bound to the calling script program** (R2,
`third_party/vicehook/docs/SPAWNING.md:14-40`). The task must be pinned until it finishes, or the
script runtime reclaims it (`docs/SPAWNING.md:34`). No fibers: the machine advances once per tick
([ADR-0021](decisions/0021-tick-without-fibers.md)).

```mermaid
stateDiagram-v2
    [*] --> Requested
    Requested --> ModelWaited: REQUEST_MODEL
    ModelWaited --> TokenResolved: HAS_MODEL_LOADED true
    ModelWaited --> Failed: timeout or refused
    TokenResolved --> Created: token found in this program
    TokenResolved --> Failed: no token, never guessed
    Created --> Polled: pin returned a handle
    Created --> Failed: pin returned zero
    Polled --> Polled: status byte 3, one poll per tick
    Polled --> Read: status byte 5 and no error object
    Polled --> Failed: status byte 5 with an error object
    Polled --> Late: 300 frames passed
    Late --> Read: completes while on the late list
    Late --> Failed: never completes
    Read --> Done: entity read, unpin called
    Done --> [*]
    Failed --> [*]
```

Rules:

- **Token.** Found each time it is needed by walking the calling program's type table, TLS slot
  re-read every tick (`spawn.cpp:47-133`). A program without the task type hash is an error; the
  create native is never called with 0 or a guessed token, because a wrong token crashes later
  rather than at once (`docs/SPAWNING.md:147-150`, digest gotcha 14).
- **Pin** immediately after the create call (`pin_rva`). Early unpin corrupts the script heap
  (`docs/SPAWNING.md:118-120`), so unpin happens exactly once, after the status says done or the
  entity is being deleted.
- **Poll.** Resolve the moved object through the strong handle table each frame
  (`spawn.cpp:143-158`), then read the status byte at `status_offset`, the error object at
  `error_offset`, and on success the 16-byte entity at `entity_offset`.
- **Timeout and late list.** After `timeout_frames` = 300 (5 s at 60 fps) the task moves to the
  **late** list, still pinned, polled every `late_poll_frames` = 30 (0.5 s). It still holds the pin
  because releasing a running task corrupts the heap. If it completes, it is read, unpinned, and
  then deleted if the caller no longer wants it. If it never completes, the pin is leaked and
  counted. Leaked pins are a first-class metric: **zero over the 30-minute D1 exit test**
  (Q12 in [answers-A.md](../bootstrap/answers-A.md)).
- **Rate limit.** At most N spawns in flight per tick (*initial 4, tune in M2*), so a burst of
  remote players cannot fill the pin table.
- **As built** (`spawn.rs`). Finding the token, the create call and the pin are one step, because they
  must happen in one tick. A tick without a script program is waited out, up to the timeout. A late task
  counts as leaked after ten times the timeout (3,000 ticks) and is still looked at. A model is released
  when no other spawn needs it. There is room for 128 spawns, with those that wait. A step of a running
  task costs 157 ns on our side on an Apple M3 (`spawn_step`, and `vehicle_poll` for a vehicle), against a budget of 10 µs.
- **Model keys** have 64 bits. A spawn whose key has an empty upper half is refused, because that is what
  a key looks like that went through a 32-bit `Hash` of the reference.
- **Move.** Remote peds are repositioned with `SET_ENTITY_COORDS_NO_OFFSET` +
  `SET_ENTITY_HEADING`; a ped inside a vehicle is not moved at all, the vehicle is. A ped boarding
  as driver or passenger is placed once with `SET_PED_INTO_VEHICLE(ped, vehicle, seat)` (`-1` is
  the driver seat in the reference signature) and thereafter tracked by seat, not by position.
  Position and heading are written when they change, and every 8th frame whether they did or not,
  because the game may move an entity by itself (*initial, tune in the game*).
- **Delete.** Stop moving, wait out any in-flight create for that entity, `DELETE_ENTITY`, then
  confirm with `DOES_ENTITY_EXIST` for up to 60 frames (*initial, tune in M2*); an entity that
  survives that is logged and left alone, never deleted twice.
- **What SixM knows** (`entity.rs`). Only the local ped and what a spawn handed out can be named. A
  handle nobody handed out is `UnknownEntity`, so there is no create in flight a delete could meet. An
  entity is looked for with `DOES_ENTITY_EXIST` once in every tick in which it is used, because a native
  that gets the handle of one that is gone may crash the game.
- **A seated ped** is left alone by `sixm-client-core`, which does not call `set_position` while the
  server has it in a vehicle. `set_position` itself takes a ped out of its vehicle: that is how it gets
  out.
- **A look at it in the game.** `SIXM_TOUR=<ped model>,<vehicle model>` (64-bit keys, `0x...`) makes the
  client create both before the player, move them, seat the ped, take it out and delete both, with two
  seconds and a line in the log for each step (`sixm-host::tour`).

A spawned entity is not usable by other systems until the machine reaches `Done` and
`DOES_ENTITY_EXIST` agrees; handles are assumed valid for the life of the entity, which is
unverified (open question 1).

Which spawns replicate is not this layer's call: the rule is server-created spawns replicate,
client-created spawns are local-only, and replicated objects are Later
([networking.md §7.6–§7.7](networking.md#76-entity-creation-server-authoritative-spawn),
[ADR-0031](decisions/0031-server-authoritative-entity-creation.md)). This layer only executes spawns
it is asked for, with the model the `EntitySpawned` message named; an unknown model is a
`SpawnFailed` report, never a substitute model.

### 14.1 Single-player state suppression, and environment application

A connected client still runs the whole single-player world underneath SixM: ambient peds and
traffic spawn, the wanted level reacts to crimes, story missions and phone triggers fire, and the
game autosaves. Without countermeasures every client shows a different single-player world around
the shared one. The server world is the only world; single-player population and story systems are
suppressed, and the in-game clock and weather are set from the server's `Environment` message
([networking.md §4.1](networking.md#41-environment-clock-and-weather)).

**What must hold (the requirement), and the build-data slot that will satisfy it:**

| System | Required effect while connected | `[suppression]` / `[environment]` slot | Confidence |
|---|---|---|---|
| Ambient peds | none spawn within the streamed area; existing ones are removed | `ambient_peds` | `reference`; nothing removes the existing ones |
| Ambient traffic | no ambient vehicles spawn; parked vehicles are the server's (§7.6 networking) | `ambient_traffic` | `reference`; nothing removes the existing ones |
| Wanted level | level is 0 and cannot rise from local simulation | `wanted_level` | `reference` |
| Story / mission triggers | no story mission, cutscene trigger or phone mission starts from local state | `story_triggers` | `to measure` |
| Autosave | the game writes no single-player save while connected | `[patterns.pause_menu_save]` and two natives, detoured | `reference`, not run in the game; not on PengVIn. A blocked save is not made later |
| Time of day | server `minute_of_day` applied, then local advancement by the server rate | `set_time_of_day` | `reference` |
| Weather | server weather index applied | `set_weather` + `[weather]` | `reference` |

The calls of the slots that are not `to measure` are copied from ViceHook at f1c765b7 (§7.3's rules:
`[natives]` entries with their source); none was run by us. The other two stay out of any native call:

- `story_triggers`: no native is known to do it. ViceHook's `SET_MISSION_FLAG` had no visible effect
  (`docs/research/peds-blips-mission-flag.md`), and its `flow stop` calls a function of a script program,
  which the invoker cannot do.
- `autosave`: no call holds it. The client detours what the game saves with: the two natives of its scripts
  and the function behind the pause menu's Save (ViceHook, `src/trace.cpp`). None of it was run in the game,
  and PengVIn has no detours yet, so there the game may write its autosave with what the server set in it.
  SixM writes no save and calls no save native.

**Directions of the owner (2026-12-26).**

- *People and traffic:* the streets stay empty, with no setting to turn the game's own ones on: every player
  would see different ones. Later the server makes them, so that everybody sees the same.
- *Autosave:* two protections. The client blocks the game's saves while connected, and the launcher copies the
  saves before each start, in case the block misses one. A blocked save is dropped, not made later: right
  after leaving, the player still stands at the server's place.
- *Story missions:* if one starts and cannot be held back, the client ends it, puts the player back where they
  were and says why. The player stays on the server. How to notice and end one is not known yet (open
  question 14).

**Ordering and failure behaviour.**

- `suppress_single_player_state` is called in every frame while connected, from admission on and
  **before** the first remote entity is spawned into the area, so ambient entities are never mistaken
  for (or counted with) remote ones (`ClientFrame::advance`). The calls are then made in the tick's polls.
  A call that lasts is made again every `every_frames`, so a loading screen that resets it is caught up.
- When a session ends, also by a lost connection, `restore_single_player_state` is called once
  (`Play::frame`). The `at_end` calls then set what lasts as it was: the wanted cap and the clock are read
  before they are first set, and set again with that value (a cap of 0 is taken for none and becomes 5
  stars, as ViceMenu does it); the weather cycle is released. What cannot be read back is not set at all.
  The densities are the game's again by themselves. The calls need a tick: a game that ends before the
  next one keeps nothing of them, and they are not part of a save that SixM writes.
- `set_time_of_day` is called again each time the client's clock moves to another minute, so the game's
  clock is not stopped. `set_weather` is called when the server's weather changes, and the game keeps what
  it was given (ViceHook `docs/cookbook.md`, at f1c765b7). Its scripts may take it back, so it is also
  given again every `every_frames` while the world is held; whether that is needed is for the first run in
  the game.
- While a slot is `to measure`, the call holds the others and returns `NotInBuild` with the first such
  slot, which the client logs once per session and keeps as `ClientFrame::suppression_unavailable`.
  `TickStats` is to carry that flag and the dev overlay is to show it (neither does yet). A silent mixed
  world is the failure this avoids: degraded is visible. Whether a session may *start* with suppression unmeasured is the spike's decision to
  recommend (open question 14).
- Cost is unmeasured by construction: the spike records native-call count and per-call cost for each
  row, and §10's frame budget (`call_budget_us` = 500 µs) is re-derived from that number.

**Measurement (M2-022, M2-023; proposed as an M1 spike for the discovery half).** The integrator
numbers the M1 spike; the M2 issues own the findings. For each slot: find the candidate native(s) in
the reference table, call them in game, and record name, id, args/returns cells, how often each must
be called to hold the effect, and whether the effect survives loading screens. Environment rows
additionally record whether weather is settable by a small integer index (the wire type of
networking.md §4.1) or only by a hashed name. Unmeasured rows stay `to measure`; a measured row is
committed with its source, per §7.3.

## 15. Input hook

The UI needs the keyboard and the mouse, and the game must keep them when the UI does not (D10,
spike 9). Placement: `sixm-host::input`, function detours through the same detour module
([ADR-0023](decisions/0023-detours.md)).

- The reference detours `GetAsyncKeyState` and `XInputGetState` to block game input
  (`third_party/vicehook/src/input.cpp:22-34`, `:109-115`). We do the same and add `GetKeyState`
  and raw-input reads if spike 9 shows the game polls them.
- `capture()` sets one atomic: while captured, the detours return "up" for game polls, and our own
  polling of the same functions returns the real state. `release()` clears it. Neither blocks: the
  detour never waits on the UI thread.
- Events are pushed to a bounded SPSC queue drained by the UI backend on its own thread; UI focus is
  the only owner of that queue (routing detail in [ui.md](ui.md)).
  A full queue drops its oldest event and counts it, so that a key that was let go still arrives.
- `sixm-host::input::HookedInput` is the `Input` of the core. It is the UI sink from `capture()` to
  `release()`, and refuses to capture when the detours are not in. The events come from the messages
  of the game's window (below).
- On release, keys we swallowed are not replayed: the game reads current hardware state, so nothing
  has to be un-swallowed. Releasing on UI close, on resource stop, and on connection loss is
  mandatory; a captured input with no UI is a bug we assert against in the in-game checks.
- Spike 9 decides: whether `GetAsyncKeyState` and `XInputGetState` are enough or a low-level hook is
  required, and whether the game uses raw input (`WM_INPUT`), which no detour of these functions can
  suppress.

### Spike 9 result

Implemented in `sixm-host::input` (`crates/adapters/host/src/input.rs`) and
`sixm-host::input::capture` (`crates/adapters/host/src/input/capture.rs`). Local Windows harness,
2026-12-20; the in-game run is pending (no playable game/UI harness in this environment).

- **Capture list (API detours):** `GetAsyncKeyState`, `GetKeyState`, `GetKeyboardState`
  (`user32.dll`) and `XInputGetState` (`xinput1_4.dll`), with `XInputGetStateEx` (export number 100
  of that DLL, added for Kelvaroq, #504). While captured they return "up" to the
  game: `0` for the key-state calls, a zeroed 256-byte array for `GetKeyboardState`, and for the pads
  `ERROR_SUCCESS` with a neutral `XINPUT_STATE` where the game's last uncaptured read of that index
  found one, else `ERROR_DEVICE_NOT_CONNECTED`, so that no pad appears or vanishes with a page. The
  game sees no input and the captured path never calls the original or takes a lock. Our own polling uses
  `poll_real_async_key_state`, `poll_real_key_state`, `poll_real_keyboard_state` and
  `poll_real_xinput_state`, which call the trampolines and return the real state. Detours go
  through `detour::Detour` (ADR-0023).
- **Past the polls** (`sixm-host::input::window`, #504). By their sources Clancy, VIctory Bogdy and
  Kelvaroq take the movement of the mouse from raw input, its buttons and wheel from the messages of
  their window, and lock the system's pointer. While captured:
  - `GetRawInputData` and `GetRawInputBuffer`: movement, wheel and presses are taken out of the record
    that was read. Releases, other devices, size queries and errors stay.
  - `DispatchMessageW`, only for the window of the game's swap chain: button downs, double clicks, both
    wheels, `WM_KEYDOWN`, `WM_CHAR` and `WM_MOUSEMOVE` are dropped. What the UI needs is read first.
    Releases, system keys (Alt+F4, Alt+Tab), focus, size, close and `WM_INPUT` pass, and so does
    everything of other windows, such as a message box of the layer.
  - `ClipCursor` with a rectangle and `SetCursorPos` answer success and do nothing; `GetCursorPos`
    answers the held place, which a `SetCursorPos` moves. This goes to every caller in the process but
    us, a window of the layer included. The pointer is unlocked at the capture and put back at the held
    place before the capture ends, unless the player is in another program. VIctory Bogdy reads its
    look from the pointer when its raw look hook is not in (`bogdy-hle` `modules/gameinput/mnk.rs`,
    `recenter`); it then sees no movement. Kelvaroq uses `GetCursorInfo` only for whether the pointer
    shows, and none of the three uses `GetPhysicalCursorPos`, so neither is detoured.
  - The UI's pointer moves by the differences of `WM_MOUSEMOVE`. It starts in the middle, as the
    system's pointer does in a game that holds it there, and stops where that one meets the edge of the
    screen. Raw input is not fed to the UI.
  - If one of these detours, or one of the polls', cannot be put in, capture is unavailable as a whole.
- **Lost focus:** the present hook gives the input back once the game's window is not the one in front,
  and the page loses its focus (`ui:focus_lost`, `revoked`). The messages that tell of a lost focus are
  sent, not dispatched, so a game that presents no frame while in the background keeps the capture until
  its next one.
- **Raw-input verdict** (spike 9, before the above): `to measure` in-game. Diagnostic mode `SIXM_SPIKE_INPUT_DIAG=1` logs every
  distinct `(api, caller module, caller RVA)` once, using fixed-size lock-free seen sets, for the
  poll APIs, the two raw-input reads and a diagnostic-only detour on `RegisterRawInputDevices`.
  Release logs `input api enumeration summary` with `apis_seen`, `raw_input_sites` and
  `raw_input_seen`. The local harness logged the calling exe and RVAs (for example
  `GetAsyncKeyState caller_rva=0x15af`), and a null `RegisterRawInputDevices` probe logged
  `raw_input=true`; no game process was run.
- **Release triggers:** `ui_close` (including a dropped UI `Subscription`, the killed-UI fault
  path), `resource_stop`, `connection_loss`, `focus_lost` and `process_shutdown`
  (`DllMain(DLL_PROCESS_DETACH)` clears the capture atomic lock-free). `release(trigger)` is
  idempotent and logs `input capture released trigger="<name>"`; the `DllMain` detach path cannot
  log under the loader lock. Releasing does not replay swallowed keys; the game reads current
  hardware state on its next poll (one frame at most).
- **Detour cost:** local Windows release harness (5,000,000 calls each, diagnostic off) measured
  the captured `GetAsyncKeyState` path at **2.82 ns/call**, the real trampoline read at
  507.30 ns/call (the original API cost), and `forward` plus the bounded SPSC queue push at
  4.22 ns/call. Against B1 (≤1 ms per frame) a press/release storm is negligible, so no new §5.2
  counter is material.
- **Tests:** `cargo test -p sixm-host` includes `input::tests::capture_release_round_trip` (100
  capture/release rounds against a fake polling table; the game sees up and our real poll keeps the
  pressed state while captured) and `input::tests::release_is_idempotent`, plus forced UI-loss
  release, process detach, forwarding decision, bounded queue and queue drain tests, and the
  diagnostic seen-set/module lookup tests.
- **Pending in-game checks:** 100 capture/release iterations with no key left swallowed, the in-game
  enumeration (`SIXM_SPIKE_INPUT_DIAG=1`) with caller module/RVA and the `WM_INPUT` verdict, and
  the forced UI-kill log on the game process; with no pad plugged in, no pad prompt and no pause when a
  page opens or closes. The local fault-path check exercised the same state
  transition and `ui_close` log line without the game.

## 16. Present hook placement

Placement and threading are [ADR-0019](decisions/0019-present-hook.md): detour the code of
`dxgi.dll`'s swap-chain creation and `Present`/`Present1`/`ResizeBuffers`/`ResizeBuffers1`, keep
per-swap-chain state behind a mutex, composite on every displayed frame at the innermost real
`Present`, always call the original.

What this document adds is only the adapter-side split; the drawing itself stays in
[ui.md](ui.md).

- The creation detour is installed by the worker before any device exists, so a swap chain the
  layer creates later is seen. The worker never creates a D3D12 device or a dummy swap chain, which
  would risk fixing the runtime before ReVictory's Agility SDK is selected
  (`third_party/ReVictory-RDNA3/apps/larp/src/agility.rs:1-60`).
- On creation we record `(swap chain, command queue, hwnd)` and ignore swap chains whose window is
  not the game window. The window predicate per profile is part of the host profile.
- A composition swap chain is not made by that call: it is never recorded, and its presents are
  only passed on.
- `Present` detours are installed once, from the first real swap chain; they are code detours, so
  every swap chain of that class is covered, including Streamline's and the XeSS/FSR proxies.
- Our draw takes a lock-free single slot holding the last UI frame; a miss draws nothing and still
  calls the original. A failing composite never drops the present.

## 17. Build-diff tool (R8)

`cargo xtask build-diff <old.toml> <new.toml> [--dump <dir>] [--allow-missing]` in
`xtask/src/build_diff.rs`.

Purpose: when a new game build appears, produce the diff an engineer needs and a skeleton data file
to fill, without redesigning anything.

- Inputs: two build data files, and optionally two native dumps produced in game by
  `sixm_gta6::natives::dump` as `natives-<build-id>.txt`: a line per bound native with its name or `-`,
  its id and its RVA. The client writes it into the folder of `SIXM_BUILD_DATA`, which only a
  developer sets, and without that variable writes nothing.
- Output: for each native name, one of `same`, `id changed`, `missing`, `new in dump` (not in the new
  file, but the new game still has its id); then the
  changed `[scan]` numbers, changed RVAs, changed task type hashes, changed offsets; then a
  skeleton of the new file, in which everything it does not say yet is `"to measure"`. It starts from
  what `cargo xtask build-id` prints.
- Exit code 1 if a native the client calls disappeared or its id changed, unless `--allow-missing`.
- No game needed for the TOML-against-TOML path, so it runs in CI; the dump path is a developer tool.

This is the mechanism that turns "a new build moved offsets" from a debugging session into a diff
review, which is the whole of R8's mitigation.

## 18. Ported logic and notices

Ported from ViceHook (MIT) and therefore owed a row in `THIRD_PARTY_NOTICES.md` (D4,
[ADR-0003](decisions/0003-rust-only.md), [ADR-0004](decisions/0004-license.md)), by module:

| SixM module | Ported from `third_party/vicehook` |
|---|---|
| `sixm-host::image`, `sixm-gta6::identity` | `src/core.cpp` image discovery and CodeView match (`:105-151`) |
| `sixm-gta6::scan` | `src/core.cpp` `.pdata` native scan (`:167-192`) |
| `sixm-gta6::invoker`, `sixm-gta6::cell` | `src/core.h`, `src/core.cpp` invoker (`:708-738`), `sdk/inc/types.h` |
| `sixm-host::tick` | `src/core.cpp` carrier detour, frame gate, election (`:378-442`, `:629-635`) |
| `sixm-gta6::program`, `sixm-gta6::spawn` | `src/spawn.cpp`, `docs/SPAWNING.md` |
| `sixm-host::input` | `src/input.cpp` (`:22-34`, `:109-115`) |
| native names and ids in the build files | GTA VI NativeDB via `sdk/inc/natives.h`, CC BY 4.0 |

Kerosene (MIT) contributes no code: the lessons used here are architectural (per-build data,
layering, single-instance election) and are cited in the ADRs. A row is added by the issue that
lands each module, not before it exists.

## Implementation plan

### 1. Crates and modules

`crates/adapters/host` (`sixm-host`; only `tick` works without Windows):

```
src/
  lib.rs          crate doc, mod lines, pub use
  error.rs        Error + Result
  config.rs       HostConfig: profile override, build data dir, developer mode, dump dir
  attach.rs       DllMain entry, single-instance mutex, status file, worker start
  profile.rs      HostProfile constants per layer, matcher for the detected layer
  image.rs        module enumeration, CodeView match, discovery retry loop
  detour.rs       RawDetour install and remove, trampoline storage (ADR-0023)
  tick.rs         carrier detour, frame gate, election, budgeted batch, TickStats
  present.rs      DXGI creation and Present detours, swap-chain registry (ADR-0019)
  input.rs        keyboard and mouse capture detours, event queue (spike 9)
  crash.rs        arm policy: arm() -> ArmGuard, crash thread wiring (ADR-0020)
  crash/vectored.rs  VEH for faults in our module, unhandled filter for the rest; minidump and log (ADR-0020)
  crash/dump.rs      MiniDumpWriteDump binding, dump type, free-space guard
  crash/loader_window.rs  enter()/exit() around DllMain; the atomic the handler reads
  ffi/mod.rs      raw Win32 declarations and thin safe wrappers
benches/
  tick_fast_path.rs
```

`crates/adapters/gta6` (`sixm-gta6`; only `raw` needs Windows, so its tests run everywhere):

```
src/
  lib.rs          crate doc, mod lines, pub use
  error.rs        Error + Result
  config.rs       Gta6Config: embedded build data plus the developer override dir
  image.rs        Image: base, size, sections, headers, CodeView record
  identity.rs     BuildId: timestamp, headers SHA-256, CodeView GUID and age
  build_data.rs   schema, loader, validation, confidence rules
  scan.rs         .pdata native scan, Bindings map
  natives.rs      name to handler resolution, build checks
  carrier.rs      what a visit of the carrier has to know: frame, script thread, id probe
  cell.rs         Cell, the encoding of entities, vectors and numbers
  invoker.rs      NativeContext, Invoker, call path, cell-count checks; calls.rs: one method per native
  memory.rs       bounds-checked game memory reads, region cache (ADR-0020)
  program.rs      TLS slot scan, script program, type-token lookup, strong handles
  spawn.rs        spawn state machine, late list, pin ledger
  models.rs       64-bit model keys, request and release
  entity.rs       Entity, Ped, Vehicle implementations
  world.rs        World implementation
  player.rs       Player implementation and PlayerState
  camera.rs       Camera implementation
  raw/mod.rs      raw FFI: VirtualQuery, thread id, dump writer
benches/
  invoker_call.rs
  scan_cold.rs
  spawn_step.rs
```

`crates/core/game-api` (`sixm-game-api`, `#![forbid(unsafe_code)]`):

```
src/
  lib.rs        crate doc, re-exports
  error.rs      Error + Result
  game.rs       Game trait
  world.rs      World trait, ModelKey, SpawnId, SpawnStatus, requests
  entity.rs     Entity trait, EntityHandle, EntityKind
  ped.rs        Ped trait, MovementState, AnimationState, Seat
  vehicle.rs    Vehicle trait
  player.rs     Player trait, PlayerState
  camera.rs     Camera trait
  input.rs      Input trait, Key, MouseButton, InputEvent
  tick.rs       Tick trait, FrameId
  frame.rs      Frame trait
  geometry.rs   Vec3, Heading
```

`apps/client` (`sixm-client`, cdylib, `#![cfg(windows)]`): `src/lib.rs` only, holding `DllMain`,
the config read and the `GameFactory` closure. No logic (rule 6).

### 2. Public interfaces

`sixm-host`:

```rust
// attach.rs
pub fn on_process_attach(module: HINSTANCE) -> bool;                  // DllMain body, spawns and returns
pub fn run(config: HostConfig, open_game: GameFactory) -> Result<()>; // worker thread body
pub type GameFactory = fn(&GameImage) -> Result<Box<dyn Game>>;

// profile.rs
pub struct HostProfile {
    pub name: &'static str,
    pub mods_dirs: &'static [ModsDir],       // ordered, first wins
    pub image_name_hints: &'static [&'static str],
    pub present: PresentTarget,              // Innermost | InnermostWithOutermostFallback
    pub dll_name: &'static str,              // "sixm-client.dll"
}
pub fn detect(modules: &[ModuleInfo]) -> Option<&'static HostProfile>;
pub fn profile(name: &str) -> Option<&'static HostProfile>;

// image.rs
pub struct GameImage { pub base: *mut u8, pub size: usize, pub module_name: String }
pub fn discover(poll: Duration, attempts: u32) -> Result<GameImage>;

// detour.rs
pub struct Detour { /* trampoline */ }
impl Detour { pub fn original(&self) -> usize; }
/// `original` is written before the hook gets its first call. One detour per target.
pub unsafe fn install(target: *const (), hook: *const (), original: &AtomicUsize) -> Result<&'static Detour>;
pub unsafe fn remove(detour: &'static Detour) -> Result<()>;

// tick.rs
pub trait Carrier: Send { /* §2 */ }
pub struct ElectionConfig { pub elect_frames: u64, pub lost_frames: u64 }
pub struct TickStats { pub frame: i64, pub thread: i64, pub elected: bool, pub ticks: u64, pub spent: Duration }
pub trait TickSink: Send {
    /// Called at most once per game frame, on the game's script thread.
    unsafe fn on_tick(&mut self, tick: TickStats);
}
pub enum Queue { StateReads, Polls, Deletes }   // the order of a tick
pub trait Work: Send {                          // whoever has the items keeps them
    unsafe fn begin(&mut self, tick: TickStats);
    fn waiting(&self, queue: Queue) -> usize;
    fn run_next(&mut self, queue: Queue);
    fn end(&mut self);
}
impl<W: Work> Batch<W> { pub fn new(work: W, budget: Duration, clock: Arc<dyn Clock>) -> Self; } // a TickSink
impl Ticker { pub fn new(Box<dyn Carrier>, ElectionConfig, Box<dyn TickSink>, Arc<dyn Clock>) -> Self; }
/// Detours the carrier and returns where it can be called without a visit. No ticks before `start`,
/// because what runs in them needs that address.
pub unsafe fn install(address: usize) -> Result<usize>;
pub fn start(ticker: Ticker) -> Result<()>;
/// `Error::CarrierSilent` while the game shows no new frame for 2 s; called from the worker thread.
impl Watch { pub fn check(&mut self, now: MonotonicUs) -> Result<()>; }

// present.rs
pub trait FrameSource: Send + Sync {
    fn latest(&self) -> Option<FrameHandle>;   // lock-free single slot
}
pub fn install_swapchain_hooks(game_window: WindowPredicate) -> Result<()>;

// input.rs
pub fn capture() -> Result<()>;
pub fn release() -> Result<()>;
pub fn captured() -> bool;
pub fn subscribe(events: Sender<InputEvent>) -> Subscription;
```

`sixm-gta6`:

```rust
// lib.rs
pub fn open(image: GameImage, config: &Gta6Config) -> Result<Gta6Game>;

// identity.rs
pub struct BuildId { pub timestamp: u32, pub headers_sha256: [u8; 32], pub guid: [u8; 16], pub age: u32 }
impl BuildId { pub fn compute(image: &Image) -> Result<Self>; pub fn stem(&self) -> String; }

// build_data.rs
pub struct BuildData { /* identity, limits, scan, invoker, tick, spawn, program, models, natives */ }
impl BuildData {
    pub fn load_embedded(id: &BuildId) -> Result<&'static BuildData>;
    pub fn parse(raw: &str) -> Result<BuildData>;
}

// scan.rs
pub struct ScanParams {
    pub min_function_len: usize, pub argc_probe: [u8; 4], pub argc_probe_window: usize,
    pub branch_window: usize, pub id_window: usize, pub cold_block_min: usize,
}
pub struct Bindings { /* id to handler */ }
impl Bindings {
    pub fn get(&self, id: u64) -> Option<*const ()>;
    pub fn bind(&mut self, id: u64, handler: *const ()) -> bool;
    pub fn len(&self) -> usize;
}
pub fn scan(image: &Image, params: &ScanParams) -> Bindings;

// cell.rs
pub type Cell = u64;
pub const CELL_BYTES: usize = 8;
pub fn vector(value: Vec3) -> [Cell; 2];              // and as_vector, float, as_float, int, as_bool
pub fn as_entity(cells: [Cell; 2]) -> Option<EntityHandle>;

// invoker.rs
#[repr(C)] pub struct NativeContext { pub args: *mut u64, pub ret: *mut u64, pub argc: i32, pub retc: i32 } // 24 bytes
pub struct Invoker<P> { /* process, natives, buffers, thread guard */ }
impl<P: Process> Invoker<P> {
    /// SAFETY: only from the detour of the carrier, on the elected thread. Calls work until `leave`.
    pub unsafe fn enter(&mut self);
    pub fn leave(&mut self);
    /// SAFETY: the cells must be what the native takes. One safe method per native is on top of it.
    pub unsafe fn call(&mut self, native: Native, args: &[Cell]) -> Result<&[Cell]>;
}

// memory.rs
pub fn read_u64(at: usize) -> Result<u64>;
pub fn read_array<const N: usize>(at: usize) -> Result<[u8; N]>;
pub fn region_readable(at: usize, len: usize) -> bool;

// program.rs
pub struct Program { /* pointer to the script program */ }
impl Program {
    pub fn current() -> Result<Program>;
    pub fn task_token(&self, type_hash: u64) -> Option<u32>;
    pub fn resolve_strong(&self, handle: u32) -> Option<usize>;
}

// spawn.rs
pub struct SpawnRequest { pub kind: EntityKind, pub model: ModelKey, pub position: Vec3, pub heading: Heading }
pub struct Spawner { /* every spawn with its state, the results, the memory reader */ }
impl Spawner {
    pub fn spawn(&mut self, request: SpawnRequest) -> Option<SpawnId>;  // None: no room
    pub fn status(&self, id: SpawnId) -> SpawnStatus;
    pub fn pins(&self) -> PinLedger;
    pub fn next_tick(&mut self);
    pub fn waiting(&self) -> usize;                                     // steps left in this tick
    pub fn step_next<P: Process>(&mut self, invoker: &mut Invoker<P>);
}
pub struct PinLedger { pub in_flight: usize, pub late: usize, pub leaked: u64 }
```

`sixm-game-api`:

```rust
pub trait Game: Send + Sync {
    fn world(&self) -> &dyn World;
    fn player(&self) -> Result<&dyn Player>;
    fn input(&self) -> &dyn Input;
    fn camera(&self) -> &dyn Camera;
    fn tick(&self) -> &dyn Tick;
    fn frame(&self) -> &dyn Frame;
}

pub trait World: Send + Sync {
    fn entity(&self, handle: EntityHandle) -> Option<EntityKind>;
    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped>;
    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle>;
    fn request_model(&self, model: ModelKey) -> Result<()>;
    fn spawn_ped(&self, request: PedRequest) -> Result<SpawnId>;
    fn spawn_vehicle(&self, request: VehicleRequest) -> Result<SpawnId>;
    fn spawn_status(&self, id: SpawnId) -> SpawnStatus;
    fn delete(&self, handle: EntityHandle) -> Result<()>;
    /// §14.1: ambient population/traffic, wanted level, story triggers, autosave.
    /// `Error::NotInBuild` until the [suppression] slots are measured (M2-022).
    fn suppress_single_player_state(&self) -> Result<()>;
    /// §14.1: apply the server's Environment message (networking.md §4.1).
    /// `Error::NotInBuild` until the [environment] slots are measured (M2-023).
    fn set_time_of_day(&self, minute_of_day: u16) -> Result<()>;
    fn set_weather(&self, weather_index: u16) -> Result<()>;
    /// §14.1: at the end of a session, gives back what the three above took.
    fn restore_single_player_state(&self);
}

pub trait Entity: Send + Sync {
    fn handle(&self) -> EntityHandle;
    fn exists(&self) -> bool;
    fn position(&self) -> Result<Vec3>;
    fn heading(&self) -> Result<Heading>;
    fn set_position(&self, position: Vec3) -> Result<()>;
    fn set_heading(&self, heading: Heading) -> Result<()>;
    fn speed(&self) -> Result<f32>;
    fn velocity(&self) -> Result<Vec3>;
    fn health(&self) -> Result<f32>;
    fn set_health(&self, health: f32) -> Result<()>;
    fn is_dead(&self) -> Result<bool>;
}

pub trait Ped: Entity {
    fn is_in_vehicle(&self) -> Result<bool>;
    fn vehicle(&self) -> Result<Option<EntityHandle>>;
    fn seat(&self) -> Result<Option<Seat>>;
    fn movement(&self) -> Result<MovementState>;
    fn animation(&self) -> Result<AnimationState>;
    fn put_in_vehicle(&self, vehicle: EntityHandle, seat: Seat) -> Result<()>;
}

pub trait Vehicle: Entity {
    fn driver(&self) -> Result<Option<EntityHandle>>;
    fn occupant(&self, seat: Seat) -> Result<Option<EntityHandle>>;
    fn seat_count(&self) -> Result<u8>;
}

pub trait Player: Send + Sync {
    fn ped(&self) -> Result<EntityHandle>;
    fn state(&self) -> Result<PlayerState>;                    // 64 bytes, §12
    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>>;
}

pub trait Camera: Send + Sync {
    fn position(&self) -> Result<Vec3>;
    fn forward(&self) -> Result<Vec3>;
}

pub trait Input: Send + Sync {
    fn capture(&self) -> Result<()>;
    fn release(&self) -> Result<()>;
    fn captured(&self) -> bool;
    fn is_down(&self, key: Key) -> bool; // read from the keyboard, also while captured
    fn drain(&self, out: &mut Vec<InputEvent>) -> usize;
}

pub trait Tick: Send + Sync {
    fn frame(&self) -> u64;
    fn thread(&self) -> i64;
    fn elected(&self) -> bool;
}

pub trait Frame: Send + Sync {
    fn presented(&self) -> u64;
    fn budget_left(&self) -> Duration;
}
```

### 3. Data

Byte sizes that matter:

| Type | Size | Derivation |
|---|---|---|
| `Cell` | 8 | `Any = u64` (`sdk/inc/types.h:9`) |
| `NativeContext` | 24 | two pointers (16) + `i32 argc` + `i32 retc` |
| argument buffer | 256 | 32 cells, the reference cap |
| return buffer | 256 | 32 cells, zeroed per call |
| `EntityHandle` | 16 | two cells |
| `NativeVector3` | 16 | `f32` × 4, x and y share the first cell |
| `PlayerState` | 64 | 16 position and heading, 16 velocity, 8 animation, 16 vehicle, 8 seat and flags |
| build data file | ~8 KiB | 30 natives, ~40 scalars, comments; estimate, no file written yet |

Build data schema and the filled 1.0.2.1 example: §7.2 and §7.3. Files live at
`data/builds/<build-id>.toml`; the committed 1.0.2.1 file carries the
`[identity]` and `[scan]` values measured in game (§6, §8).

### 4. Flows

**4.1 Attach and discover** — §3 sequence. Failure cases: no game image after 600 s (log, inert);
duplicate DLL (log, inert, no hooks); `retour` init failure (log, inert); no build data for the
computed id (log identity, inert); scan under `min_bound_natives` or a required name missing (log
count, inert); present detour failure (keep running without UI, log once).

**4.2 Unknown build refusal** — compute `BuildId`; look for `data/builds/<timestamp>-<hash16>.toml`;
nothing there, or the file's `[identity]` disagrees, or a native the client calls is `to measure`:
write `unknown build <timestamp>/<hash16>` to the status file, log one error line with the computed
identity and the builds we do have, then stay inert. No detour is installed and no native is
called. Never "try the newest build".

**4.3 Call a native** — resolve name to handler through build data and `Bindings` (missing gives
`Error::NotInBuild { name }`); check the tick guard says we are inside an elected tick
(`Error::NotOnScriptThread`); stage cells and compare to `args_cells` (`Error::ArgCells`); zero the
return buffer; call through `NativeContext { args, ret, argc, retc }`; copy `returns_cells` cells
into the typed result. The carrier's own map entry points at the trampoline, so this path never
re-enters the detour.

**4.4 Tick election and re-election** — §10.1. Failure cases: `GET_ID_OF_THIS_THREAD` returns ≤ 0
(treat as not elected, keep counting); the elected thread not seen for `lost_frames` (log, re-elect);
the carrier never fires (no new frame for 2 s ≈ 120 frames: the worker thread logs it once,
`Error::CarrierSilent`); the carrier stops firing in menus or loading screens — spike 3 decides
whether a second carrier is needed and which name goes into `[tick] carrier`.

**4.5 Spawn a ped** — §14. Failure cases: model never loads (`Error::ModelTimeout`); no task token
in this program (`Error::NoTaskToken`, nothing called); create native returns 0
(`Error::CreateRefused`); pin returns a zero handle (`Error::PinFailed`); the task reports an error
object (`Error::TaskRejected`); not done in 300 frames (late list); late task never completes
(leaked pin counted, `Error::SpawnLate`). The handle reaches the caller only after unpin and
`DOES_ENTITY_EXIST`.

**4.6 Spawn a vehicle** — the same machine, different native, template and task type hash, and a
model key that must stay 64-bit: the reference's `Hash` truncation would spawn the wrong vehicle
(digest gotcha 12).

**4.7 Delete** — stop moving; if the entity has a create in flight, wait for it or move it to the
late list; `DELETE_ENTITY`; poll `DOES_ENTITY_EXIST` up to 60 frames; unpin once when the entity's
task is known done. Failure: still present after the poll: log and do not retry in a loop.

**4.8 Enter a vehicle as driver or passenger** — observer side: the owner reports
`(vehicle, seat)` in its snapshot; on the first frame the ped is reported in a vehicle, the observer
issues `SET_PED_INTO_VEHICLE(ped, vehicle, seat)` once and stops repositioning the ped; seat `-1` is
the driver seat per the reference signature. Leaving: the ped is repositioned again from the next
snapshot. Failure: the vehicle handle is unknown to the observer (its spawn is still in flight):
keep the ped on foot and retry for up to 60 frames, then drop the ped and request a respawn.

**4.9 Swap-chain hook install** — §16. Failure cases: `dxgi.dll` not loaded yet (retry on the next
present-side attempt, log once); a swap chain for a non-game window (ignored); `ResizeBuffers` fires
(drop and rebuild our per-swap-chain resources); a backend that breaks with the innermost hook
(profile switches to the outermost swap chain, ADR-0019 update). A composite failure never skips
the original `Present`.

### 5. Work order

Each step is one or two issues of size S or M.

| # | Step | Milestone | Size |
|---|---|---|---|
| 1 | DLL skeleton: `DllMain` spawns a worker, single-instance mutex, `tracing`, VEH minidump (spike 1) | M1 | S |
| 2 | Image discovery, `BuildId`, unknown-build refusal, run on larp, larp-amd, ReVictory (spike 2) | M1 | S |
| 3 | `.pdata` native scan in Rust, count against 6,820, timing (spike 2) | M1 | M |
| 4 | Invoker plus carrier detour: call `PLAYER_PED_ID` and `GET_ENTITY_COORDS`, vary `retc` (spike 4) | M1 | S |
| 5 | Carrier detour with frame gate and election, fast-path cost, menu and loading behaviour (spike 3) | M1 | M |
| 6 | Spawn and delete a ped and a vehicle, pin ledger, late list (spike 5, R2) | M1 | M |
| 7 | Input capture and release, detour targets confirmed (spike 9) | M1 | S |
| 8 | VIctory loader inspection: a profile with folders, or a "detected, unsupported" verdict (spike 11) | M1 | S |
| 9 | Repeat the detour and discovery spikes under the larp Proton release (spike 12) | M1 | S |
| 10 | `sixm-game-api` trait skeleton and error type, no adapter | M2 | S |
| 11 | Build data schema, loader, validation, confidence rules, 1.0.2.1 file from spike 2's identity | M2 | S |
| 12 | Host profile registry and layer detection feeding it | M2 | M |
| 13 | `memory` module, region cache, fault paths exercised in game | M2 | M |
| 14 | Tick module in final shape: budget, ordered queues, `TickStats`, in-game counters | M2 | M |
| 15 | Player state read path: position, heading, velocity, movement, animation, vehicle, seat | M2 | S |
| 16 | Ped spawn state machine against `sixm-game-api`, with rate limit and metrics | M2 | M |
| 17 | Vehicle spawn on the same machine, 64-bit model keys | M2 | S |
| 18 | Move, put-in-vehicle and delete for remote peds and vehicles | M2 | S |
| 19 | Input hook wired to the `Input` trait, capture invariants | M2 | S |
| 20 | `cargo xtask build-diff`, `cargo xtask build-id`, native dump mode in the client | M2 | S |
| 21 | Notices rows for every ported module (§18) | M2 | S |
| 22 | Spike findings folded back into this document and the ADRs | M1 exit | S |
| 23 | Single-player suppression: measure the `[suppression]` natives, implement `suppress_single_player_state` ([M2-022](issues/M2-022-single-player-state-suppression.md)) | M2 | M |
| 24 | Environment application: measure `[environment]`/`[weather]` natives, implement `set_time_of_day`/`set_weather` ([M2-023](issues/M2-023-environment-natives-time-and-weather.md)) | M2 | M |

### 6. Tests

- **Unit, discovery and identity** on synthetic byte buffers: a fake PE with DOS and NT headers, a
  debug directory with an `RSDS` record naming `game_scarlett_master.pdb` (plus a wrong-suffix and a
  case variant), several modules with different sizes. Cases: correct pick, below-64 MiB rejection,
  hint-only candidate, truncated header, `RSDS` outside the image, path without a NUL.
- **Unit, scan** on a synthetic image: a `.pdata` array with short, out-of-`.text` and valid
  entries; handlers containing the probe with `js` rel8 and `js` rel32 branches; a cold block with
  `48 B8 imm64` and one with `49 BF imm64`; a duplicated id that must end up unbound; a cold block
  too close to the end of `.text`.
- **Unit, build data**: parse the 1.0.2.1 example; reject `to measure` in a required field; reject a
  mismatched timestamp and hash pair; reject an unknown `schema`; reject a missing carrier name.
- **Unit, election**: a scripted sequence of `(frame, thread)` pairs reproduces the 60 and 90 frame
  rules, the tie-break by lowest id, and re-election after a loss. No game needed.
- **Criterion benches** with D15 budgets: `tick_fast_path` ≤ 1 µs per carrier call;
  `invoker_call` ≤ 20 µs per call (*initial*); `scan_cold` on a 40 MB synthetic image against the
  50 ms target (*initial*); `spawn_step` ≤ 10 µs per poll iteration (*initial, tune in M2*).
- **In game**, recorded in this document as spike results: 1 image found on three layers with the
  same `BuildId`; 2 scan binds at least 6,800 natives and the three required names; 3 tick at about
  60 Hz with a fast path under budget and predictable behaviour in menus and loading screens; 4 four
  natives with 0, 1 and 2 return cells and varied `retc`; 5 ped and vehicle spawn, delete, and one
  forced timeout with the pin leaked and counted; 9 keyboard and mouse captured and released with no
  capture left behind.
- **Host profile (M2-004), in game:** one client run per MVP layer logs `host_profile = <layer>`
  and the status file carries the same value. The host profile registry, typed views over
  `data/layers/*.toml`, `detect` and the worker selection are implemented and unit-tested
  (`profile::tests::detect_picks_the_profile_for_each_mvp_layer`,
  `profile::tests::unknown_layer_yields_none`). The in-game run is pending: no game or layer
  install is available in this environment.
- **Long run** for the D1 gate: 30 minutes, 2 clients and 6 bots, zero leaked pins, zero un-released
  input captures, no crash dump.
- **Suppression and environment, in game** (M2-022/M2-023): with suppression applied, a 2-minute
  observation around the local player shows no ambient ped or traffic spawn, wanted level 0 after a
  simulated crime, no story trigger, and no save write; after an `Environment` change both clients
  show the new minute of day and weather within one heartbeat (30 s, networking.md §4.1). Measured
  call counts and costs are recorded against the §10 batch budget.

### 7. Spike dependencies

| Part | Depends on | If the result is X, change Y |
|---|---|---|
| Carrier choice (§10) | M1 spike 3 | Carrier rarely called or silent in menus: a different carrier name in `[tick]`, no code change |
| `retc = 4` (§9) | M1 spike 4 | More than 4 useful return cells: `[invoker] retc` per native, and `returns_cells` grows |
| Velocity derivation (§12) | M1 spike 4 | A velocity native exists: replace the two-call derivation and drop a row from §12 |
| Animation state (§12) | M1 spike 4 | No usable anim native: ship movement blend only, remote animation becomes interpolation, and the snapshot in [networking.md](networking.md) grows |
| No fibers (§14) | M1 spike 5 | Create natives need a fiber: the fiber lives in `sixm-gta6`, resumed only on the carrier thread, ADR-0021 updated |
| Pin timeout and late list (§14) | M1 spike 5 | The timeout is unsafe: the timeout becomes a hard error and the spawn is retried after the entity is proven absent |
| Model request (§14) | M1 spike 5 | `REQUEST_MODEL` is required and slow: the model wait gets its own budget and the D1 join budget is re-derived |
| Discovery and `BuildId` (§5, §6) | M1 spike 2 | The PDB suffix is not present under a layer: that profile adds a name hint, ADR-0022 updated |
| Scan constants (§8) | M1 spikes 2, 4 | 1.0.2.1 needs different windows: `[scan]` values change, no code change |
| Present detour targets (§16) | M1 spike 7 ([ui.md](ui.md)) | A backend breaks: that profile switches to the outermost swap chain, ADR-0019 updated |
| Input detour targets (§15) | M1 spike 9 | The game reads raw input: a low-level hook or `RIDEV` handling is added to `input.rs` |
| `retour` (§10, §16) | M1 spikes 1, 3, 12 | `retour` fails on stable or under Proton: an in-house detour on `iced-x86` behind `detour.rs`, ADR-0023 updated |
| VIctory profile (§4) | M1 spike 11 | Partially resolved: no loader in the inspected `victory 0.6.0` / ReVIctory v0.6.0 release; V1.3/V1.4 (`victory-amd.exe`) not inspected (`to measure`), R12 carried to M10-004 |
| Entity limits (§7.2 `[limits]`) | M2 measurement, R4 | Limits are lower than assumed: interest management in [networking.md](networking.md) changes its N per client |
| Suppression slots (§14.1) | [M1-014](issues/M1-014-suppression-and-environment-natives-discovery.md), then M2-022 | A slot has no usable native, or needs per-frame calls beyond the batch budget: suppression stays flagged unavailable for that row, and the M2 exit criteria are argued with the measurement attached |
| Environment slots (§14.1) | [M1-014](issues/M1-014-suppression-and-environment-natives-discovery.md), then M2-023 | Weather is not index-settable: the `[weather]` table maps the wire index to whatever the native takes; the wire does not change |

## Open questions

1. Is an `EntityHandle` valid for the whole life of the entity, or can the game move it? The
   reference resolves create-task handles through the strong table but never re-reads a live
   entity's handle. Depends on M1 spike 5; if it is not stable, every accessor re-resolves through
   `DOES_ENTITY_EXIST` plus a lookup, and the cost of §12 roughly doubles.
2. What does `retc = 4` mean, and can a native want a different value? The invoker reproduces 4
   (Q8). Depends on M1 spike 4.
3. Is there a velocity-returning native on 1.0.2.1? The reference table has none, so §12 derives
   velocity from speed and the forward vector, which loses lateral motion (drifts, slides). Depends
   on M1 spike 4.
4. Which animation dict and clip identifiers does the game use for walking, sprinting and driving,
   and can `IS_ENTITY_PLAYING_ANIM` be asked without knowing them? Unknown; M2 measurement.
5. What do the ped cell-9 constant `-15793149` (`0xFF0F0403`) and the vehicle `0x10100` flag word
   mean (`spawn.cpp:222`, `:233-235`)? They work as written and are recorded verbatim. If spike 5
   shows the game rejects them for some ped or vehicle types, they become per-kind templates in
   build data.
6. How many remote peds and vehicles can the client show before the game degrades (R4)? `[limits]`
   is `to measure`; measured in M2 and consumed by interest management.
7. Does the carrier fire in menus, pause and loading screens, and at what rate per frame? Depends on
   M1 spike 3.
8. Does the create path need a fiber after all? Depends on M1 spike 5.
9. Which functions does the game actually poll for input, and does it use raw input? Partially
   resolved by M1 spike 9 (2026-12-20): the capture list in §15 is `GetAsyncKeyState`, `GetKeyState`,
   `GetKeyboardState` and `XInputGetState`; `SIXM_SPIKE_INPUT_DIAG=1` logs each distinct poll API
   with caller module/RVA and whether raw-input APIs are used. The in-game enumeration and the
   `WM_INPUT` verdict are `to measure` (no game run in this environment).
10. What is the measured cost of one native call and of one scan on 1.0.2.1? The scan
    binds 6,820 ids in a median of 15.4 ms (§8). The native call cost is still open and depends on
    M1 spike 4; the budget in §9 is an initial figure.
11. What are 1.0.2.1's headers SHA-256 and CodeView GUID and age? Resolved by
    M1 spike 2: timestamp `1794606036`, `headers_sha256`
    `7e4cf638cd8febe355ca959252b3f8eda48db1f7a30b4b98a60f9d2eb0e03f31` (after zeroing the seven
    header fields of the §6 amendment), CodeView GUID `ba12692a4feb7f424c4c44205044422e`, age `1`.
12. Do larp, larp-amd and ReVictory name the mapped image with a prefix that `image_name_hints`
    should list? Resolved by M1 spike 2: all three map
    `larp-image-b99f876b74d4a77f.dll`, which `larp-image-` already covers. The CodeView `RSDS`
    suffix stays the selector per ADR-0022; the prefix is a hint only.
13. Partially resolved by M1 spike 11 (2026-12-19): the inspected released `victory.exe` (`victory
    0.6.0` / ReVIctory v0.6.0) has no mods loader and no `mods` path, so that build stays detected
    but unsupported. The issue's released V1.3/V1.4 build (`victory-amd.exe`) was not
    available/inspected; its loader and mods path are `to measure`. R12 is carried to M10-004, which
    records the inspected-release verdict and resolves the V1.3/V1.4 build rather than shipping a
    VIctory host profile now.
14. Suppression (§14.1): peds, traffic and the wanted level have calls from ViceHook f1c765b7, none run
    by us. Open: whether they hold, what they cost, whether they survive a loading screen, how to remove
    what was there before, and how to hold story triggers and the autosave, for which no native is known.
    [M1-014](issues/M1-014-suppression-and-environment-natives-discovery.md) and M2-022.
15. Time of day and weather: the natives are in the build data from ViceHook f1c765b7
    (`SET_CLOCK_TIME`, `SET_WEATHER_TYPE` with a hash of the weather's name, so `Environment.weather` is
    an index into `[weather]`), and none was run by us. Open: that the sky matches in the game, and
    whether the game's scripts change either back. M2-023.
