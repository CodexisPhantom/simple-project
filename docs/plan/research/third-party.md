# Third-party digest

Sessions B and C read this file instead of `third_party/`. Every claim cites
`third_party/<submodule>/<path>:<line>` at these commits (from `git submodule status`):

| Submodule | Commit | Describe |
|---|---|---|
| larp | `9b3d8db` | v1.1.11-489 |
| larp-amd | `6b5c936` | amd-4.6.1-53 |
| ReVictory-RDNA3 | `24435d7` | v3.7 |
| victory-bogdy | `8fa5d40` | v0.1.0-alpha.1-86 |
| vicehook | `10d4c35` | v0.3.2 |
| Kerosene | `2e42fa0` | v0.9.2-alpha-2 |

Nothing here was built or run. All statements come from reading source and in-repo docs. Where
a fact needs a running game, it is listed under Open questions.

## larp

### Crates

Workspace members are `crates/*` and `apps/*` (`third_party/larp/Cargo.toml:3`).

| Crate | Purpose |
|---|---|
| `apps/larp` | CLI front end: `run`, `config`, `zip-logs`, `nv-profile`, `translate`, `census`, `inspect`, `shader-info` (`apps/larp/Cargo.toml:4`) |
| `larp-core` | paths, source-tree guard, logging (`crates/larp-core/Cargo.toml:4`) |
| `larp-pe` | read-only PE32+ and COFF import-library analysis (`crates/larp-pe/Cargo.toml:4`) |
| `larp-loader` | maps the Xbox title image into larp's own process, binds imports, owns title-code detours (`crates/larp-loader/Cargo.toml:4`, `src/detour.rs:1`) |
| `larp-hle` | larp's implementation of the Xbox system API the title imports (`crates/larp-hle/Cargo.toml:4`) |
| `larp-gpu` | D3D12.X command streams translated onto host D3D12 (`crates/larp-gpu/Cargo.toml:4`) |
| `larp-shader` | Xbox shader containers to host shaders (`crates/larp-shader/Cargo.toml:4`) |
| `larp-formats` | texture layouts, compressed textures, audio codecs (`crates/larp-formats/Cargo.toml:4`) |
| `larp-pipeline` | offline conversion of game data, content-addressed cache (`crates/larp-pipeline/Cargo.toml:4`) |
| `larp-game` | title-specific containers, build identities, patches (`crates/larp-game/Cargo.toml:4`) |
| `larp-tracy` | Tracy profiler instrumentation (`crates/larp-tracy/Cargo.toml:4`) |

In this document, paths in the larp section are relative to `third_party/larp/`.

### Mods loader (`apps/larp/src/mods.rs`)

- Folders, in this order: `<exe-dir>\..\mods` (the larp root), `<exe-dir>\mods`,
  `%LOCALAPPDATA%\larp\mods` (`apps/larp/src/mods.rs:370-382`). A folder that can't be read is
  skipped (`:386`).
- Only `.dll` and `.asi` regular files, compared case-insensitively (`:299-301`, `:391`).
- Order: every file of an earlier folder loads before any file of a later one (`:333-362`). Within a
  folder, `files.sort()` sorts the full `PathBuf` by bytes, so upper case sorts before lower case
  (`:334`, test `:588-596`).
- Duplicates are detected by lowercased file name across all folders. The first copy wins and
  later copies are skipped silently (`:319-320`, `:343-345`, test `:636-642`).
- Each file is loaded with `LoadLibraryW` on its full path. A failure is logged and loading
  continues (`:29-44`, `:396-407`).
- `LARP_NO_MODS` disables the loader only when its trimmed value is exactly `1`; `true` and `on`
  don't work (`:368`).
- The whole sequence runs in this order: MFG Unlocker, then the `winmm.dll` proxy beside the exe
  (delay-loaded, `apps/larp/build.rs:41-43`), then `mods\` (`apps/larp/src/mods.rs:425-430`).
- ViceHook handover: `ASI_HOSTS = ["vicehook.dll"]` (`:283`). In a folder that contains
  ViceHook, larp holds back every `.asi` file and loads ViceHook first. If ViceHook loads, the
  `.asi` files are left to it; if it fails, larp loads them itself (`:280-283`, `:336-361`, tests
  `:550-583`).
- `LARP_HOST_NAME` renames the main module's PEB entry only while the loads run, so a mod's
  `DllMain` sees that name through `GetModuleFileNameW(NULL)`. The name is restored right after
  (`apps/larp/src/host_name.rs:1-12`, `:88`; `apps/larp/src/mods.rs:425-430`).

**Timing and thread.** The call chain is `main()` → `host_name::apply` → `mods::load_all` →
`run::run` → `larp_loader::load` maps the game image (`apps/larp/src/main.rs:270-283`,
`apps/larp/src/run.rs:53`). Title code then starts on its own thread (`run.rs:289-291`). The host
D3D12 device is created lazily on the first `host()` call, which comes from title code
(`crates/larp-gpu/src/host.rs:2534-2546`). So mods load:

- on the process main thread;
- **before** the game image is mapped;
- **before** any D3D12 device or swap chain exists;
- under the ordinary Windows loader lock, because their `DllMain` runs inside a plain
  `LoadLibraryW` (`apps/larp/src/mods.rs:36`).

### Environment variables (`docs/environment-variables.md`)

| Variable | Effect | Cite |
|---|---|---|
| `LARP_NO_MODS` | `1` skips `mods\` | `:110` |
| `LARP_HOST_NAME` | main module name seen during the mod loads | `:113` |
| `LARP_MFG_UNLOCKER`, `LARP_MFG_UNLOCKER_DLL` | NVIDIA MFG unlocker, built-in or external DLL | `:62`, `:64` |
| `LARP_FG_BACKEND` | `ngx` (default) or `streamline`; `streamline` creates the queue and swap chain through `sl.interposer` proxies | `:77` |
| `LARP_STREAMLINE_DIR`, `LARP_DLSS_PATH` | Streamline / NGX search paths | `:78`, `:82` |
| `LARP_NO_TEARING` | turns off `ALLOW_TEARING` on the swap chain and on Present | `:58` |
| `LARP_LOG` | `play.log` filter, falls back to `RUST_LOG` | `:135` |
| `LARP_WINE_NO_SPARSE`, `LARP_PIPELINE_BLOBS`, `LARP_REFLEX_SLEEP` | Wine/Proton workarounds | `:124`, `:126`, `:85` |

### Network sandbox (R3)

- Policy, from the module header (`crates/larp-hle/src/modules/net.rs:1-19`):
  - Connects and datagram sends to anything other than 127.0.0.0/8 or `::1` fail with
    `WSAENETUNREACH`.
  - Forward lookups other than `localhost` and IP literals fail with `WSAHOST_NOT_FOUND`.
  - `WinHttpConnect` to a non-loopback host fails with `ERROR_WINHTTP_CANNOT_CONNECT`.
  - Proxies are off, and WPAD/PAC fails.
  - A wildcard `bind` is narrowed to loopback.
- Enforcement points: `connect`/`WSAConnect*` (`:223-350`), the `ConnectEx` pointer returned by
  `WSAIoctl` (`:354-437`), `sendto`/`WSASendTo`/`WSASendMsg` (`:440-508`), `bind` (`:516-537`),
  the lookup functions (`:540-712`), and WinHTTP (`:721-829`).
- **How it is applied.** It is an `HleModule` that claims the `ws2_32.dll` and `winhttp.dll`
  imports (`:834-838`). It is consulted only while larp binds **the title's** import and
  delay-import slots (`crates/larp-loader/src/windows.rs:238-250`). The host's system DLLs are
  not patched. No inline detour targets any networking DLL; the only detour engine patches title
  code (`crates/larp-loader/src/detour.rs:1-26`).
- **What this means for a mod DLL (R3).** A DLL loaded by `LoadLibraryW` resolves its imports
  against the real system `ws2_32`/`winhttp`, so the code suggests the sandbox does not affect
  it. This is likely but not proven; a spike on a running game must confirm it.
- `xnetworking.rs` is not a filter. It is an offline Xbox provider: security-info calls return
  `ERROR_NETWORK_UNREACHABLE`, certificate checks always fail, and the UDP port is fixed at 3074
  (`crates/larp-hle/src/modules/xnetworking.rs:40`, `:66`, `:83-121`).

### Present path and frame generation (R1)

- The title never calls DXGI. larp replaces slot 30 (`0xf0`) of the title's command-queue vtable
  with its own `present` (`crates/larp-gpu/src/queue.rs:1354-1374`). That function renames its
  thread "title: presents" (`:1172-1178`) and calls `Host::present` (`:1262-1279`).
- `Host::present` (`crates/larp-gpu/src/host.rs:16960`) owns one real DXGI swap chain per
  presenter:
  - made with `CreateDXGIFactory2` and `CreateSwapChainForHwnd`, then cast to `IDXGISwapChain3`;
  - flip-discard swap effect, 2 buffers by default (`:17226-17312`, `:14407-14413`);
  - presented with `Present(0, present_flags())`, where the flags are `ALLOW_TEARING` or 0
    (`:17210`, `:14532-14535`);
  - Alt+Enter suppressed with `MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)`
    (`:17337-17345`).
- **Present is called from two threads.** Normally it is the title's presenting thread. When
  larp's own DLSS/FSR frame generation is on, a `larp-frame-pacer` thread presents both
  generated and real frames (`crates/larp-gpu/src/dlssfg.rs:1455-1463`, spawned at `:1995`). In
  that case `Host::present` returns early without presenting (`host.rs:17085-17090`).
- With `LARP_FG_BACKEND=streamline`, the queue and the DXGI factory are Streamline interposer
  proxies, so the swap chain is Streamline's object with Streamline's vtable
  (`crates/larp-gpu/src/slfg.rs:737-752`, `host.rs:17313-17330`). Each present is bracketed by
  `slfg::before_present`/`after_present` (`host.rs:17207-17213`).
- The built-in MFG unlocker patches the loaded `nvngx_dlssg*.dll` in memory at runtime
  (`crates/larp-gpu/src/mfg.rs:1-15`, `:56-70`).
- The swap chain is destroyed and re-created when its window dies (`host.rs:17019-17044`).
  `ResizeBuffers` runs on any size or format change (`:17046-17086`), and presents may be sent
  ahead of GPU completion (`:14542-14545`, `:17102-17112`).

### Proton (R6)

- One release ships both `larp-vX.Y.Z-windows-nvidia-FULL.zip` and
  `larp-vX.Y.Z-linux-proton-FULL.zip`/`-UPDATE.zip`. There is also a separate "Linux test"
  pre-release channel (`docs/releases.md:9-11`, `:23-27`).
- Users must use the zip's `linux/` scripts and `README-LINUX.txt`
  (`docs/troubleshooting-and-crashes.md:138`). Neither is tracked in this checkout.
- Wine is detected at runtime through `ntdll!wine_get_version`, and detection flips several
  defaults (`crates/larp-gpu/src/host.rs:14185-14195`, `:3154`).
- Known limits:
  - NVAPI and driver-version paths work on Windows only (`host.rs:17637-17644`).
  - Ray tracing depends on vkd3d-proton; without DXR, larp exits with code 78
    (`docs/troubleshooting-and-crashes.md:15`, `:136`).
  - RADV needs `LARP_PIPELINE_BLOBS=0` (`:141`).
  - Wine's stub `d3dcompiler_47.dll` gives a black world (`:139`).
- Streamline frame generation is "the path that shows generated frames under Proton"
  (`crates/larp-gpu/src/slfg.rs:1-5`).

## larp-amd, ReVictory-RDNA3, victory-bogdy

**Do they load DLLs from a mods folder, and from where?**

| Layer | Mods loader | Folders | Process | Evidence |
|---|---|---|---|---|
| larp | yes | `<root>\mods`, `<exe>\mods`, `%LOCALAPPDATA%\larp\mods` | `larp.exe` | `third_party/larp/apps/larp/src/mods.rs:370-382` |
| larp-amd | yes, the same folders and rules | same as larp | `larp.exe` | `third_party/larp-amd/apps/larp/src/mods.rs:91-149` |
| ReVictory-RDNA3 | yes, larp's loader | same as larp; the subfolder is still `larp`, not `revictory` | `ReVictory-RDNA3.exe` | `third_party/ReVictory-RDNA3/apps/larp/src/mods.rs:278-315` |
| victory-bogdy | **none in this source** | none | `victory-amd.exe` | the research agent's grep for `mods` and `.asi` in `*.rs`/`*.ps1`/`*.toml` found nothing |

### larp-amd

- It is forked from **gamingwithhomie/larp** v1.0.10, not from larpcity/larp
  (`third_party/larp-amd/CHANGELOG.md:3`, `:34-39`). Its crate list matches larp's
  (`Cargo.toml:1-12`), but the code is older: `host.rs` is about 15k lines against larp's 19.5k.
- Its mods loader runs only for `run --execute` (`apps/larp/src/main.rs:216-220`). It honours
  `LARP_NO_MODS` (`apps/larp/src/mods.rs:92-94`). It has **no `LARP_HOST_NAME`, no `winmm.dll`
  proxy and no ViceHook `.asi` handover**.
- 31 of the 102 `LARP_*` variables documented in its `docs/environment-variables.md` do not
  appear in its code. `LARP_HOST_NAME` is one of them (documented at `:107`).
- Settings are `settings.ini` under `<data>\<title>\` (`crates/larp-hle/src/runtime.rs:107-118`).
  Data defaults to `%LOCALAPPDATA%\larp\{cache,data}` (`crates/larp-core/src/config.rs:47-56`).
  The release's `options.ini` is read by `launcher.cmd`, which is not in the repository
  (`docs/setup-and-quickstart.md:11`).
- **Present path.** It uses the same structure as larp
  (`crates/larp-gpu/src/host.rs:12897-12907`, `Present` at `:13675-13680`). The swap chain may
  instead be one of these frame-generation wrappers:
  - Intel's XeSS-FG proxy (`crates/larp-gpu/src/xefg.rs:1-15`, `host.rs:13764-13781`);
  - AMD's FSR-FG swap chain, used only with `LARP_FSR_FG_PROXY=1` (`fsrfg.rs:29`, `:295-298`).

  It does not use Streamline. AMD Anti-Lag 2 is opt-in (`crates/larp-gpu/src/antilag.rs:1-30`).
- Its network sandbox is byte-identical to larp's (`cmp` of both copies of
  `crates/larp-hle/src/modules/net.rs` and `xnetworking.rs` showed no difference).

### ReVictory-RDNA3

- It is larp v1.1.6-amd (gamingwithhomie `b7ab1fd`) plus ReVictory additions. Its own older
  engine was not carried over (`third_party/ReVictory-RDNA3/docs/MIGRATION.md:3-25`,
  `THIRD_PARTY_NOTICES.md:10-15`). HEAD merges larp v1.2.4-amd, so a diff against our vendored
  larp measures version drift as well as ReVictory's changes.
- It ships one executable, `ReVictory-RDNA3.exe`, containing a launcher plus larp's runtime
  (`README.md:9-14`). The launcher starts the game through `self run <game> --execute`
  (`apps/larp/src/launcher.rs:488-496`).
- Mods loader: larp's, unchanged, with the same three folders (`apps/larp/src/mods.rs:286-293`).
  It also has `LARP_HOST_NAME` (`host_name.rs:17`) and the `winmm.dll` proxy (`mods.rs:344-346`).
  Mods load before `run::run` (`apps/larp/src/main.rs:302-311`).
- ReVictory's own state lives under `%LOCALAPPDATA%\revictory\`: `launcher.txt`, `overlay.txt`,
  `controls.ini`, `logs\` (`apps/larp/src/launcher/choices.rs:512-542`,
  `crates/larp-gpu/src/rv.rs:47-52`). Data defaults to `%LOCALAPPDATA%\revictory\data`
  (`apps/larp/src/launcher.rs:238-258`). Mods and cache stay under `%LOCALAPPDATA%\larp\`.
- **Present path.**
  - It uses larp's design: the title presents through queue vtable slot 30
    (`crates/larp-gpu/src/queue.rs:1359`), and the host owns a real swap chain
    (`crates/larp-gpu/src/host.rs:15108-15181`).
  - larp's own F1/F3 overlay panels are drawn into the back buffer **before** `Present`
    (`crates/larp-gpu/src/overlay.rs:1-15`, `host.rs:15031-15055`).
  - D3D12 comes from the bundled Agility SDK 1.620; DXGI comes from the OS
    (`apps/larp/src/agility.rs:1-60`).
- Its `net.rs` has the same SHA-256 as larp's (`crates/larp-hle/src/modules/net.rs`).

### victory-bogdy

- It derives from DexNom/VIctory, pinned at `4ad8692`
  (`third_party/victory-bogdy/docs/PROVENANCE.md:15`). It is a compatibility runtime, not larp:
  the Xbox title is mapped as a DLL inside `victory-amd.exe`
  (`runtime/crates/victory-loader/src/lib.rs:1-22`, `runtime/apps/victory/Cargo.toml:40-42`).
- **This checkout is the older runtime snapshot** (`docs/PROJECT_STATUS.md:107`). The V1.3/V1.4
  features (F1 menu, `settings.ini`, frame generation, a bundled `mods\` folder) appear only in
  `CHANGELOG.md:16-20`, `:61` and `:63`. The code for them is not in this checkout.
- Its loader only binds DLLs the title imports, from the title dir and the cache dir
  (`runtime/crates/victory-loader/src/windows.rs:97-127`). Host DLL pass-through comes from
  System32 only (`runtime/crates/victory-hle/src/host.rs:103`, `:133`). A test enforces "never
  from the current folder" (`runtime/crates/victory-hle/tests/no_dll_planting.rs:1-28`).
- Settings are TOML, read from `VICTORY_CONFIG` or `./victory.toml` relative to the working
  directory (`runtime/crates/victory-core/src/config.rs:62-77`). Data goes to
  `%LOCALAPPDATA%\victory\{cache,data}`, or `%LOCALAPPDATA%\VIctoryBogdy\` when started from the
  PowerShell launcher (`config.rs:150-157`, `scripts/PLAY_AMD.ps1:14-26`).
- **Present path.** One real swap chain, flip-discard, 2 buffers
  (`runtime/crates/victory-gpu/src/host.rs:9062-9107`). It presents with
  `Present(0, DXGI_PRESENT(0))`: no throttle, no tearing flag (`:9053`). This snapshot has no
  frame generation; FidelityFX refuses it (`runtime/crates/victory-hle/src/modules/fidelityfx.rs:1-16`).
- Its network sandbox follows the same policy as larp's (loopback only) and is applied in its
  own HLE layer (`runtime/crates/victory-hle/src/modules/net.rs:1-17`, `:147-157`, `:721-755`).

## vicehook

Reference only (D3). Paths are relative to `third_party/vicehook/`. Target build: 1.0.2.1, PE
timestamp `1794606036` (`README.md:22-23`, `src/core.cpp:28`).

### Game image discovery

- The layer maps the game as a module named `<layer>-image-<hash>.dll` (`src/core.cpp:105-108`).
  ViceHook walks `EnumProcessModules` (`:138-143`). A module is a candidate if either:
  - its CodeView `RSDS` record ends with `game_scarlett_master.pdb`, compared
    case-insensitively (`:112-133`);
  - its name starts with `victory-image-` or `darner-image-` (`:109`).
- The largest candidate by `SizeOfImage` wins, and it must be at least 64 MiB (`:149-151`). The
  search retries every 100 ms for up to 10 minutes (`:607-614`).
- The build is identified by `FileHeader.TimeDateStamp` only (`:615`). An unknown build just
  changes the log text (`:616-617`). Spawning is the only path that refuses an unknown build
  (`src/spawn.cpp:192-198`).

### Native scan and invocation

- **The image has no native table.** ViceHook iterates `.pdata` (`RUNTIME_FUNCTION`) and keeps
  functions that lie inside `.text` and are at least 0x10 bytes long (`src/core.cpp:167-178`).
  For each one, it:
  1. looks in the first 0x50 bytes for `83 79 10 00` (`cmp dword [rcx+10h], 0`, an `argc` test)
     (`:179-181`);
  2. follows the `js` branch that comes after it (`:184-185`);
  3. reads the `mov r64, imm64` within the first 14 bytes of the cold block; that immediate is
     the native's id (`:188-190`).
- A duplicate id un-binds the id (`:191-192`). Result on 1.0.2.1: 6,820 of 6,829 known ids bind
  (`:165-166`, `README.md:187-189`). The map is a plain `unordered_map<u64, void*>` (`:34`).
- Handler: `void(*)(NativeContext*)`, one pointer in RCX (`src/core.h:25`). The context is
  `{u64* args @0x00; u64* ret @0x08; i32 argc @0x10; i32 retc @0x14}` (`src/core.h:19-24`).
  `argc` counts cells. A negative `argc` is the "write your own id" probe path (`:435`).
- Calling sequence: `nativeInit` / `nativePush64` (at most 32 cells, silently capped) /
  `nativeCall` (`:708-738`). `nativeCall` refuses to run unless it is on the tick thread inside a
  script fiber (`:720-723`). `retc` is hard-coded to 4 (`:729`). Each handler call is wrapped in
  SEH (`:730-736`).

### Value cells (`sdk/inc/types.h`)

- Cells are **8 bytes** (`Any = uint64_t`, `:9`). The "16-byte cells" wording in the session
  brief is wrong: 16 bytes is the size of an `Entity` or a `Vector3`, each of which takes **two**
  cells (`:1-5`).
- `Entity { u64 a, b }`, packed. All zeros means "none" (`:18-26`). `Ped`, `Vehicle` and
  `Object` are aliases of it (`:27-29`).
- `Vector3 { f32 x, y, z, _w }`: x and y share one cell and z sits in the next (`:31-34`).
- `Hash` is a `u32` (`:10`), but model keys are 64-bit (`docs/SPAWNING.md:35`). `natives.h`
  types model parameters as `Hash` and so truncates them (`sdk/inc/natives.h:6026`, `:6058`).

### Script-thread election and tick

- Tick carrier: MinHook detours the **native handler of `PLAYER_PED_ID`**
  (`0x6471F11FF69D8A77`) (`src/core.cpp:629-634`, `:345-346`). The detour ticks only when
  `argc >= 0` and an atomic `g_ticking` flag can be set, then always calls the original
  (`:433-442`). The map entry is re-pointed to the trampoline, so plugin calls skip the detour
  (`:635`).
- It ticks at most once per distinct `GET_FRAME_COUNT` value (`:406-410`).
- Election (`src/core.cpp:378-399`):
  - It identifies callers with `GET_ID_OF_THIS_THREAD` (`0x9410969FAAADA3CB`).
  - It watches for 60 frames (`kElectFrames`) and picks the thread seen in the most frames,
    breaking ties toward the lowest id.
  - It re-elects after 90 frames without seeing the chosen thread (`kLostFrames`, `:347`).
  - Why: ped flags are keyed by script thread (`:332-344`, `README.md:236-243`).
- Scripts run as 1 MiB fibers that `scriptWait` switches between (`:315-325`, `:677-682`). Dead
  fibers are deleted without unwinding (`:295-307`).

### Plugin loading and ABI

- ViceHook loads `*.asi` from its own folder (`src/core.cpp:537-543`). Each file is copied to
  `%TEMP%\ViceHook\<pid>-<gen>\` and loaded from there (`:547-556`). `GetModuleFileName` is
  detoured in kernelbase so plugins still see the original path (`:465-517`).
- Its `DllMain` starts a worker thread for discovery, scan, hook and plugin loading
  (`:759-771`, `:606-651`).
- ABI (`sdk/inc/main.h`): `scriptRegister/Unregister/Wait` (`:19-24`),
  `nativeInit/Push64/Call/Exists` (`:29-33`), keyboard handlers and `blockGameInput` (`:41-51`),
  `drawRect/Text/Image`, `createTexture`, `showNotification` (`:58-69`),
  `spawnObject/Vehicle/Ped` (`:75-77`), `getGameVersion/HookVersion/GameBase`, `logLine`
  (`:81-87`).
- **There is no present hook.** The overlay is a separate layered, topmost, click-through window
  painted with D2D through `UpdateLayeredWindow` on its own thread
  (`src/overlay.cpp:173-272`).
- Input blocking detours `GetAsyncKeyState` and `XInputGetState` (`src/input.cpp:22-34`,
  `:109-115`).

### Spawning (R2, `docs/SPAWNING.md`, `src/spawn.cpp`)

- The create natives are async and return a **task object**, not an entity:
  - `VI_CREATE_PED_ASYNC 0x84FAC91ED5FE7B56`: 14 cells;
  - `VI_CREATE_VEHICLE_ASYNC 0xE964952958DEF7B3`: 14 cells;
  - `VI_CREATE_OBJECT_ASYNC 0xB5D931480F975EE7`: 11 cells

  (`docs/SPAWNING.md:14-23`).
- The last cell is a **task type token that belongs to the calling script program**. The task
  builder `0x192D3C0` reads the script thread from TLS `gs:[0x58]` and binary-searches the
  program's type table (count at program `+0x144`, array at `+0x148`, 24-byte entries, 136-byte
  records) (`docs/SPAWNING.md:33`, `:38-40`).
- Type identity is a u64 hash that is the same in every program; only the token differs per
  program. Ped `0x50C400F33D4A0D55`, vehicle `0xB160382E3F59FF92`, object `0x5A67CA801EB43EC7`
  (`src/spawn.cpp:18-20`). Built-in `Task` tokens crash the game (`docs/SPAWNING.md:33`).
- ViceHook finds the program by probing TLS slots 0..127 for a script context at `+0x1478`
  (`src/spawn.cpp:47-103`), then scans the type ranges for the type hash (`:108-133`).
- Completion steps (`src/spawn.cpp:161-190`):
  1. Pin the task with `0x381A110`, because it otherwise sits in a weak GC handle table
     (`docs/SPAWNING.md:34`).
  2. Each frame, resolve the moved task object and read its status at `+0x12` (5 means done).
  3. Read the 16-byte entity at `+0x28`, then unpin with `0x205D410`.
  4. Give up after 300 frames and deliberately leak the pin.
- Failure modes:
  - Unpinning early corrupts the script heap (`docs/SPAWNING.md:118-120`, `:140-141`).
  - A wrong token can crash later rather than immediately (`:147-150`).
  - Tokens differ per program (`:110-124`).
  - Heap 0 can't hold a task (`:36`).
  - Spawning outside a fiber turns into a busy loop (`src/core.cpp:679`).

### What can be ported to Rust

| Part | Portable | Depends on unknowns |
|---|---|---|
| Image discovery | all of it: PE debug directory, RSDS suffix match, largest-module pick, retry loop | 64 MiB threshold, layer module-name prefixes |
| Native scan | all of it; no offsets involved. Most valuable piece | window sizes (0x50, 14 bytes) are empirical; `retc = 4` is unexplained |
| Cells | 1:1 with `#[repr(C)]` types; type model keys as `u64` | whether any native reads `_w` |
| Election and tick | the logic as written | a pure-Rust detour (D3); fiber or alternative suspension |
| Plugins | not needed: SixM loads no `.asi` (D3) | none |
| Spawning | the algorithm | every address and offset is build data (D12): `0x381A110`, `0x205D410`, TLS and program offsets, type hashes |

All ported logic needs a `THIRD_PARTY_NOTICES.md` row (MIT). The native metadata table comes
from the GTA VI NativeDB, which is CC BY 4.0 (`src/core.cpp:36-38`).

## Kerosene

Reference only (D3). Paths are relative to `third_party/Kerosene/`.

- **Layering** (`src/ENGINE.md:3-11`): features → `engine.h` (interface) → `engine_vicehook.cpp`
  (the only file that calls natives) → `builds/` (per-build numbers). Features include only
  `core.h` and `engine.h`, so the compiler stops them from calling natives (`ENGINE.md:19-21`).
  `engine::Handle` is two opaque u64s (`src/engine.h:19-29`).
- **What actually holds.** `tools/check_layers.py` reports 3 files on the engine, 32 still
  calling the hook directly, and 564 native calls outside the adapter. Those 32 files are marked
  as still to migrate (`src/ENGINE.md:13-15`, `src/kerosene.h:1-2`).
- **Per-build data** is compiled C++ headers (`src/builds/b1794606036.h`, `builds.h:10-27`)
  keyed by PE timestamp only (`src/engine_vicehook.cpp:19`). Ids default to `-1`, meaning "skip,
  never guess" (`src/builds/build_data.h:33-40`, `src/engine.h:179`). However, **an unknown
  build falls back to the newest table** (`src/builds/builds.h:17-27`). RVAs (`0x381A110`,
  `0x205D410`, call sites) are hard-coded constants in feature files, gated by timestamp and
  `SizeOfImage` (`src/spawn.cpp:23-26`, `src/firstperson.cpp:32-38`).
- **Entry.** Kerosene is an `.asi` plugin on ViceHook (`README.md:28-29`). Its `DllMain` only
  registers two script fibers and a keyboard handler (`src/main.cpp:134-151`). It does no present
  hooking; drawing uses ViceHook's overlay window (`sdk/vicehook/inc/main.h:67-71`). It
  deliberately has one detour, for first person (`src/firstperson.cpp:14-28`).
- **Mapping onto our crates.**

| Kerosene | SixM |
|---|---|
| features | `sixm-client-core`, `sixm-world` (game terms only) |
| `engine.h` | `sixm-game-api` |
| `core.h` (strings, files, logging, jobs) | `sixm-common` |
| `engine_vicehook.cpp`, `game.cpp` | `sixm-gta6` |
| `builds/*.h` + hard-coded RVAs | `data/builds/<build-id>.toml` + loader in `sixm-gta6` |
| ViceHook (`DllMain`, tick, overlay, input) | `sixm-host` |

- **Where we depart from it, on purpose.**
  - We enforce layering in CI from day one (`cargo xtask layering`).
  - An unknown build refuses to start (D12) rather than using the newest table.
  - Build data is loaded at runtime from TOML, not compiled in.
  - Every RVA and token lives in build data.
  - Builds are identified by timestamp plus an image hash, not timestamp plus size.
- Kerosene's build data carries per-native overrides (`src/builds/build_data.h:28-31`). Native
  names carry confidence tiers, and only `verified-*` was checked in game
  (`sdk/vicehook/inc/natives.h:1-15`). Our build data should carry both.

## Gotchas

1. **Mods load before the game image exists and under the loader lock**
   (`third_party/larp/apps/larp/src/main.rs:281-283`, `apps/larp/src/mods.rs:36`). `sixm-client`'s
   `DllMain` must start a thread and poll for the image, as ViceHook does
   (`third_party/vicehook/src/core.cpp:759-771`, `:607-614`).
2. **larp loads every `.dll` in every mods folder** (`third_party/larp/apps/larp/src/mods.rs:391`),
   so any helper DLL we ship (CEF, R7) must live outside them.
3. **Files with the same name shadow each other silently across the three folders**
   (`third_party/larp/apps/larp/src/mods.rs:343-345`). `<root>\mods\sixm-client.dll` beats our D2
   path `%LOCALAPPDATA%\larp\mods\sixm-client.dll`, so a stale copy there wins with no warning.
4. **`LARP_NO_MODS` only recognises `1`** (`third_party/larp/apps/larp/src/mods.rs:368`).
5. **`LARP_HOST_NAME` applies only during the load window, and larp-amd does not implement it**
   (`third_party/larp/apps/larp/src/host_name.rs:1-12`; absent from larp-amd's code). A mod that
   reads its host name later sees `larp.exe` or `ReVictory-RDNA3.exe`.
6. **The title never touches DXGI.** "The game's swap chain" is larp's own object, made lazily on
   the first present (`third_party/larp/crates/larp-gpu/src/queue.rs:1371`,
   `crates/larp-gpu/src/host.rs:17226-17340`). A present hook must target DXGI's vtable, not a
   swap chain the game holds.
7. **Present runs on two threads, and the vtable can be Streamline's**
   (`third_party/larp/crates/larp-gpu/src/dlssfg.rs:1995`, `crates/larp-gpu/src/slfg.rs:737-752`).
   On larp-amd it can instead be the XeSS-FG or FSR-FG proxy
   (`third_party/larp-amd/crates/larp-gpu/src/host.rs:13764-13781`).
8. **With frame generation on, Present fires once per displayed frame, generated frames
   included**, and those frames carry no game draw calls
   (`third_party/ReVictory-RDNA3/crates/larp-gpu/src/dlssfg.rs:1477-1483`).
9. **ReVictory has already drawn its overlay into the back buffer when Present runs**
   (`third_party/ReVictory-RDNA3/crates/larp-gpu/src/overlay.rs:1-15`).
10. **The network sandbox filters only the title's import table**
    (`third_party/larp/crates/larp-loader/src/windows.rs:238-250`). A wildcard `bind` is rewritten
    from `[::]` to `[::1]`, so a dual-stack listener stops hearing `127.0.0.1`
    (`third_party/larp/crates/larp-hle/src/modules/net.rs:511-521`).
11. **Cells are 8 bytes; entities and vectors take two** (`third_party/vicehook/sdk/inc/types.h:1-9`).
12. **Model keys are 64-bit, and the ViceHook SDK truncates them to 32**
    (`third_party/vicehook/docs/SPAWNING.md:35`, `third_party/Kerosene/docs/DEVELOPING.md:54-55`).
13. **The tick detour must pass the negative-`argc` probe path through, and must re-point the map
    entry** (`third_party/vicehook/src/core.cpp:435`, `:635`).
14. **Spawn tokens are per script program; a wrong one crashes later, not at once**
    (`third_party/vicehook/docs/SPAWNING.md:110-124`, `:147-150`).
15. **ViceHook's comment says fibers move between OS threads at `WAIT`**
    (`third_party/vicehook/src/core.cpp:336-337`, `third_party/Kerosene/src/spawn.cpp:59-65`).
    Anything that reads TLS must re-read it after every yield.
16. **ViceHook and Kerosene rely on SEH to survive faults**
    (`third_party/vicehook/src/core.cpp:730-736`, `third_party/Kerosene/src/wallet.cpp:13-15`).
    Stable Rust has no SEH, so `sixm-gta6` pointer work needs a different strategy.
17. **Duplicate plugin copies caused doubled actions.** Kerosene runs a shared-memory
    single-instance election (`third_party/Kerosene/src/instance.cpp:10-14`).
18. **victory-bogdy refuses DLLs from outside System32 for host pass-through and has no mods
    loader in this source** (`third_party/victory-bogdy/runtime/crates/victory-hle/src/host.rs:103`,
    `:133`).
19. **larp-amd's docs describe a newer larp than its code** (31 of 102 documented switches are
    missing). Cite code, never docs, for the forks.

## Conflicts with `00-context.md`

These are recorded for session B; the locked decisions are not edited here.

- §2 says ViceHook's SDK uses "16-byte cells" (also A-setup §3). The source says cells are 8
  bytes and entities and vectors take two (`third_party/vicehook/sdk/inc/types.h:1-9`).
- §2 says "`LARP_HOST_NAME` changes the main module name that mods see". It does so only while
  the mods load (`third_party/larp/apps/larp/src/host_name.rs:1-12`), and larp-amd doesn't
  implement it.
- §2 "Unverified: whether larp-amd, ReVictory-RDNA3 and victory-bogdy load DLLs from `mods\` the
  same way" is now settled from source for two of the three. larp-amd and ReVictory do; this
  checkout of victory-bogdy does not.

## Open questions

| # | Question | Answered by |
|---|---|---|
| Q1 | Does a mod DLL's own Winsock/QUIC traffic reach a non-loopback server under larp? The code suggests yes (imports bind to the system DLLs). | R3 spike |
| Q2 | Which `IDXGISwapChain` vtable do we hook so the hook works with DXGI, the Streamline proxy, the XeSS-FG proxy and the FSR-FG proxy alike? Is the hook thread-safe when the frame pacer presents? | R1 spike |
| Q3 | Should our UI be drawn on every displayed frame, including generated ones, or only on real ones? Does drawing into a frame-generated back buffer break frame pacing? | R1 spike |
| Q4 | Can our present hook be installed from `DllMain` time (before any device exists), or must it wait for the first swap chain? | R1 spike |
| Q5 | Where does the released victory-bogdy (V1.3/V1.4, or the `bogdy-menu` launcher) load mods from? This source has no loader. | D2 install-path spike (VIctory) |
| Q6 | Do larp's `-linux-proton` mods loader, our DLL, quinn and the present hook work under Wine? The packaging scripts are not in the repo. | R6 spike |
| Q7 | Is the `PLAYER_PED_ID` handler still a good tick carrier for SixM's budget (≤ 1 ms per frame, D15)? How often is it called per frame? | M1 tick spike |
| Q8 | What does the game do with `retc`, and are more than 4 result cells usable? | M1 invoker spike |
| Q9 | How do we replace SEH-guarded pointer reads in Rust: `VirtualQuery` pre-checks, a vectored exception handler, or `IsBadReadPtr`-style probes? | M1 invoker/spike, R2 |
| Q10 | Can a Rust tick run script work without Win32 fibers that migrate between OS threads? If fibers stay, is the cross-thread migration ViceHook relies on safe? | M1 tick spike, R2 |
| Q11 | Which async-create cell layouts and constants (`-15793149`, vehicle block `+0x08`) are stable, and is `REQUEST_MODEL` needed per model? | R2 spawning spike |
| Q12 | Is leaking the pin after the 300-frame spawn timeout harmless at MVP scale (D1: 2 clients + 6 bots, rejoin cycles)? | R2 spawning spike |
| Q13 | Does the 64 MiB / PDB-suffix image discovery work under every layer we support, given that module names differ per layer? | M1 image-discovery spike, R8 |
| Q14 | Is retour (D3) able to detour the `PLAYER_PED_ID` handler and kernelbase exports on the stable toolchain under larp and Proton? | M1 detour spike, R6 |
| Q15 | How does a stale `sixm` DLL in `<root>\mods` shadowing `%LOCALAPPDATA%\larp\mods` get detected? Should the launcher scan all three folders? | M5 launcher (D11) |
