# Launcher

Scope (session B §1): layer detection (the layers of §3), installing the SixM client DLL
into the layer's mods folder (D2), version checks, the update channel, direct connect, and log and
crash-dump export. The launcher is package `sixm-launcher`, app `apps/launcher/`, milestone M5; the
server browser is M8, Linux is M10.

The launcher is what a player installs ([ADR-0011](decisions/0011-delivery-launcher.md)). It does
not run SixM code itself: it puts `sixm-client.dll` where the layer's mods loader will find it, then
starts the layer's executable. SixM code runs only inside the game process (D11).

Terms used here: *layer*, *mods folder*, *status file*, *launch file*, *channel*, *shadowing
copy*. Definitions in [`README.md`](README.md) § Glossary.

## 1. Constraints the design obeys

| Constraint | Source | Effect on the launcher |
|---|---|---|
| Support larp and its forks first, VIctory second; install for larp into `%LOCALAPPDATA%\larp\mods` | D2, [ADR-0002](decisions/0002-runtime-layers.md) | install folder is per user, outside the layer's install |
| VIctory unsupported until spike 11; never plant a proxy DLL or inject | answers-A Q5 | VIctory is detected but not installable |
| Never redistribute game files or a layer | R5 | the launcher downloads only SixM artifacts and links to the layer's own source |
| Windows and Linux; client DLL always a Windows target | D13, [ADR-0013](decisions/0013-platforms.md) | one launcher binary per platform, one DLL artifact |
| CEF lives outside the mods folder | R7 | `%LOCALAPPDATA%\SixM\cef\`, see [`ui.md`](ui.md) |
| Never guess at runtime | D12 | an unknown layer, build or manifest signature refuses, with a reason |
| Slint UI, native, no webview | D11, [ADR-0011](decisions/0011-delivery-launcher.md) | nothing in the launcher needs a browser engine |
| Clients are untrusted; secrets never reach the client | D7 | the diagnostics zip runs one privacy pass; the launcher logs no session token |

What the launcher never does: write into a layer's install without the user's confirmation, replace
a DLL while a layer process is running, terminate a process it did not start, or add anything to
`System32` or a game folder. It never runs elevated: no UAC prompt, no machine-wide install, and
every write is per user (§5). A folder another user can write to is refused as an install target,
because everything executed from it (the client DLL, CEF) would run with this user's rights.

## 2. Where layer knowledge lives

Layering rule 3 (`00-context.md` §5.4) says only `sixm-host` knows how a layer loads DLLs and where
its folders are. The launcher needs the folder part and must not depend on `sixm-host`: that crate
is in-game code (DLL entry, hooks, tick) and starts with `#![cfg(windows)]`, so a desktop app would
link the whole host adapter to compute a path.

**Decision: one adapter crate owns the layer profile, as data plus resolution, and both apps
consume it.**

- `data/layers/<layer-id>.toml` is the single declaration of a layer: executable names, mods
  folders in loader order, install folder, data folders, environment switches, fingerprint evidence,
  start arguments, capability flags (`mods_loader`, `host_name_window`, `asi_handover`,
  `frame_generation_backends`), and where the saves are (§9.5).
- `crates/adapters/layers/` (package `sixm-layers`) owns the schema, the resolution of those folders
  against a real environment, and the layer-facing operations the launcher needs (install, shadow
  scan, manifest verify, launch and status files, diagnostics zip). `sixm-host` depends on the same
  crate for its own `LayerProfile`, so the host still owns *how our DLL enters the process*, while
  the crate owns *where the layer keeps its files*.
- The launcher depends on `sixm-layers` (adapter) + `sixm-proto` (default port) + `sixm-common`
  (logging, paths) + `sixm-security` (signature verify, `JoinTicket`). Dependency direction stays
  `apps -> adapters -> core`; nothing in core gains third-party knowledge.

This narrows rule 3 rather than dropping it: "the facts about a layer's filesystem layout and
executables are data shared by both consumers; the loading contract stays in `sixm-host`." It needs a
one-paragraph amendment to `00-context.md` §5.4 recorded as [ADR-0026](decisions/0026-layer-data.md). It also needs two glossary entries in
[`README.md`](README.md) adjusted to match: *host profile* holds the layer specifics, not the folder
strings, and `sixm-layers` joins the adapter list.

Reconciliation with [`game-adapter.md`](game-adapter.md) §4, which describes one compile-time host
profile per layer in `sixm-host::profile`:

- The profile's *table* (mods folders, install folder, data folders, executable, start arguments) is
  what this document moves into `data/layers/*.toml`; that document's table stays correct as the
  description of the data, and its rules stay true ("a profile never installs anything; it only knows
  where the folders are").
- What remains code in `sixm-host::profile` is what cannot be data: module-name hints, the present
  target per backend, the DLL file name and the layer specifics in that document's third column.
  `sixm-host::profile::larp()` and friends become typed views over the parsed data instead of
  hand-written constants, so the two documents cannot drift.
- If the owner prefers constants after all, the launcher's side is unchanged: it still reads
  `data/layers/`, and the duplicate folder strings in `sixm-host` become the second source of truth
  that DRY rejects.

Rejected alternatives, one line each:

- Launcher depends on `sixm-host`: drags Windows in-game code and its hook stack into a desktop app.
- The profile schema in `sixm-common`: puts third-party layer knowledge in core, against the
  layering table in `00-context.md` §5.2.
- Two independent parsers (launcher and host): DRY violation on a schema that will change; a drift
  between the two is exactly the failure mode of D2's install path.

Profiles are data, not code, for the same reason as build data (D12): a new layer, or a fixed layer
fact, becomes a signed data update instead of a release. The launcher embeds
`data/layers/*.toml` with `include_str!` and reads an override from `%LOCALAPPDATA%\SixM\layers\`
first, so a profile patch ships through the update manifest (§7). An override is untrusted input:
it must pass the same strict schema as the embedded profiles, every path it names must be absolute
and inside the detected layer root or the per-user SixM folders, and a value that points the
executable or the install folder elsewhere is refused with a log line, never silently honoured.

## 3. The layers we support

The layer facts start from [`research/third-party.md`](research/third-party.md) and were checked
against released binaries in M1 spike 11 (result below). "Loader" means the layer's own mods loader,
which is the only mechanism SixM uses.

**Current layers (#504).** Read in their sources on 2026-12-25; nothing was run. The launcher lists them first. Their
profiles are `data/layers/{clancy,victory-bogdy,kelvaroq}.toml`.

| Layer | Program | Mods folders (loader order) | Install folder | Start |
|---|---|---|---|---|
| Clancy 2.1.0 | `bin\clancy.exe` | `<root>\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\clancy\mods` | `%LOCALAPPDATA%\clancy\mods` | `run <game> --execute --console <theirs>` |
| VIctory Bogdy 3.1.1 | `victory-amd.exe` | `BOGDY_MODS_DIR`, `<exe-dir>\mods` | `BOGDY_MODS_DIR`, the player's or `%LOCALAPPDATA%\SixM\mods\victory-bogdy` | `run <game> --execute --console series-x` |
| Kelvaroq 0.3.1 | `kelvaroq-cli.exe` (starts `native\kelvaroq-engine.exe`) | `%LOCALAPPDATA%\Kelvaroq\mods`, only what `KELVAROQ_MODS` names | the same | `play --console <theirs> -- <game>` |

**Larp More Better 0.9.0** (`data/layers/larp-more-better.toml`, #584), read in its sources on 2026-12-26; nothing was
run. It is GPL-3.0: facts only, no code. Its setup makes `larp.exe` out of the game, in the root of the install folder,
with `larp-manifest.json` beside it. That program is the game: it takes no arguments, and finds the original through
`larp-game-dir.txt`. Mods folders: `<root>\..\mods`, `<root>\mods`, `%LOCALAPPDATA%\larp\mods`; ours goes into the
last. Saves in `<root>\data`, settings in `<root>\lmb.toml`, which the program reads when `LARP_CONFIG` names it.
Releases before 0.9.0 (`bin\larp.exe`, `run <game> --execute`) are not supported.

To measure for all of them: that each loads the client from its folder, their load order relative to the game, the log
each writes on such a start, what a start without their own launcher or scripts costs, and whether a cancel of a
Kelvaroq start ends the engine too: `kelvaroq-cli.exe` puts it in no job object.

**On Linux: PengVIn 0.3.2** (`data/layers/pengvin.toml`, #510), read in its sources on 2026-12-25; nothing was run.
It is a Linux program, so it loads another client: a package in a folder of its own, not a DLL.

| | |
|---|---|
| Program | `$XDG_DATA_HOME/PengVIn/current/pengvin` (else `~/.local/share/…`) |
| Mods folder | `title.mods` of `$XDG_CONFIG_HOME/PengVIn/config.toml`, else `$XDG_DATA_HOME/PengVIn/mods` |
| Install folder | `<mods folder>/sixm/`: `mod.toml`, `libsixm_client_pengvin.so`, `sixm-net-helper` |
| Start | `run --game <game folder>` |
| Switched on | `[enabled] sixm` of `<mods folder>/.pengvin/state.toml` wins over `enabled` of `mod.toml` |

To measure: that it loads the mod on such a start, and that a cancel ends the game too (§12).

**Older layers**, measured in spike 11:

| Layer | Executable | Mods folders (loader order) | Install folder (D2) | Loader evidence |
|---|---|---|---|---|
| larp | `larp.exe` (`bin\larp.exe`) | `<root>\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\larp\mods` | `%LOCALAPPDATA%\larp\mods` | `third_party/larp/apps/larp/src/mods.rs:370-382`; observed in spike 11 on LarpCity v1.3.0-amd |
| larp-amd | `larp.exe` (`bin\larp.exe`) | same three | `%LOCALAPPDATA%\larp\mods` | `third_party/larp-amd/apps/larp/src/mods.rs:91-149`; observed in spike 11 on amd-4.7.4 |
| ReVictory-RDNA3 | `ReVictory-RDNA3.exe` (at the release root) | `<exe-dir>\..\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\larp\mods`; the local suffix is still `larp` | `%LOCALAPPDATA%\larp\mods` | `third_party/ReVictory-RDNA3/apps/larp/src/mods.rs:278-315`; observed in spike 11 |
| victory-bogdy (VIctory) | `victory.exe` (inspected `victory 0.6.0` / ReVIctory v0.6.0 release; V1.3/V1.4 `victory-amd.exe` not inspected: `to measure`) | none in the inspected release; V1.3/V1.4 folders `to measure` | none: **unsupported** for the inspected release | spike 11 on the inspected `victory.exe` (`victory 0.6.0`): no mods loader/path; source `runtime/crates/victory-hle/src/host.rs:103`, `:133` also refuses host DLLs outside `System32` |

Consequences the launcher must encode:

- The three supported layers share the same loader rule and the same per-user install folder, but
  ReVictory's executable sits at the release root: its first folder is `<exe-dir>\..\mods` (the
  parent of the release folder for the installed layout), its second is `<exe-dir>\mods`, and the
  third is `%LOCALAPPDATA%\larp\mods`. The resolver encodes folder kinds per profile rather than
  assuming all three bases coincide.
- The loader skips duplicates by lowercased file name across folders and the first folder wins
  (`mods.rs:319-320`, `:343-345`). Same-name probe DLLs in two folders confirmed this on all three
  layers (spike 11). This is why a shadowing copy is a first-class case and not a rarity (§6).
- `LARP_NO_MODS` disables the loader only when its trimmed value is exactly `1`
  (`mods.rs:368`). Spike 11 observed `LARP_NO_MODS=1` skipping the loader on larp, larp-amd and
  ReVictory while `LARP_NO_MODS=true` did not skip it. The launcher treats a set `LARP_NO_MODS` as a
  diagnostic ("the layer will not load SixM"), never as something it unsets in a process it starts
  for the user's layer, and it never sets it for the user's own runs. It shows the variable, the
  value and the fix.
- larp-amd runs its mods loader only for `run --execute`
  (`third_party/larp-amd/apps/larp/src/main.rs:216-220`); the same argv requirement was observed on
  larp and ReVictory: `run <game_scarlett_master.exe> --execute`. Without `--execute` none of the
  three loads mods. ReVictory's own launcher window is not required — its CLI `run <game> --execute`
  suffices. The start arguments therefore matter for every supported profile (§9).
- victory-bogdy in this checkout refuses host DLLs outside `System32` and has a test enforcing
  "never from the current folder" (`runtime/crates/victory-hle/tests/no_dll_planting.rs:1-28`).
  Spike 11 inspected the released `victory.exe` (`victory 0.6.0` / ReVIctory v0.6.0) and found no
  mods loader and no `mods` path in that binary; that release stays *detected, unsupported*. The
  V1.3/V1.4 `victory-amd.exe` build was not available/inspected (`to measure`; R12 carried to
  M10-004). For the inspected release the launcher does not try the install, does not offer a
  manual "copy it here anyway" path, and does not use `CreateRemoteThread`.

### Spike 11 result

**Recorded local Windows runs, 2026-12-19 (released binaries; probe DLLs only in temporary staging copies and `%LOCALAPPDATA%\larp\mods`, never in a layer install folder).** Each
released executable was run from a temporary staging copy with the title path
`D:\Games\Cracks\Grand Theft Auto VI\game\game_scarlett_master.exe`; the instrument was a probe
DLL placed in the candidate mods folders that logged its own full module path and returned `TRUE`,
and the M1-001 `sixm-client.dll` (built from #13) copied into the documented per-user install folder
`%LOCALAPPDATA%\larp\mods`. The staged runs stopped after mapping at a missing `bin\shader-replace`
folder, after mods had loaded, so the game did not run.

| Layer / release | Exact argv that runs the mods loader | Mods folders observed, first wins | `sixm-client.dll` loaded from `%LOCALAPPDATA%\larp\mods` |
|---|---|---|---|
| larp — LarpCity v1.3.0-amd, `bin/larp.exe` SHA-256 `31DC46A7…D41E4B` | `larp.exe run "<game_scarlett_master.exe>" --execute` | `<root>\mods` → `<exe-dir>\mods` → `%LOCALAPPDATA%\larp\mods` | yes: layer log `mod loaded mod_name=sixm-client path=C:\Users\Codexis\AppData\Local\larp\mods\sixm-client.dll`; status `dll_path` the same, `loader_state=initialised`, phase `in_game` |
| larp-amd — amd-4.7.4, `bin/larp.exe` SHA-256 `BA15DC54…24501A` | `larp.exe run "<game_scarlett_master.exe>" --execute` | `<root>\mods` → `<exe-dir>\mods` → `%LOCALAPPDATA%\larp\mods` | yes: same layer log line and status `dll_path`, `loader_state=initialised`, phase `in_game` |
| ReVictory-RDNA3 — `ReVictory-RDNA3.exe` SHA-256 `E5819885…6B35A9E` | `ReVictory-RDNA3.exe run "<game_scarlett_master.exe>" --execute` | `<exe-dir>\..\mods` → `<exe-dir>\mods` → `%LOCALAPPDATA%\larp\mods` | yes: layer log line and status `dll_path` the same, `loader_state=initialised`, phase `in_game` |

With a copy of the probe DLL named `sixm-probe.dll` in each candidate folder, each loader logged
only the first folder's copy; after removing it, only the second's; the local copy loaded when
alone. ReVictory repeated this with the same name in `<exe-dir>\..\mods`, `<exe-dir>\mods` and
`%LOCALAPPDATA%\larp\mods`: the parent copy won, then the exe-dir copy, then local. Duplicate names
in later folders were skipped silently. `LARP_NO_MODS=1` skipped the loader on all three,
`LARP_NO_MODS=true` did not; `LARP_HOST_NAME=hosttest.exe` renamed the main module seen by the probe
on larp and ReVictory and was ignored by larp-amd. None of the three releases ships `winmm.dll` or
`README-LINUX.txt`; larp/larp-amd releases ship `options.ini` (not a separator), and no uninstall
registry key was found (see §4).

**VIctory verdict for the inspected release (released `victory.exe`, CLI `victory 0.6.0` /
ReVIctory v0.6.0, SHA-256 `59D62E80…57C2A15`, 111,542,272 bytes, only icon resources and no PE
version resource): no loader in this build; it stays detected, unsupported.** Its file set beside
the title has no `victory.toml` and no `mods\` folder; the binary contains no `mods` loader or `mods`
path, `victory.exe config` reports no config file and resolves cache/data under
`%LOCALAPPDATA%\revictory`, and its `LoadLibrary*` imports bind known dependency/title DLLs with
host pass-through refused outside `System32` (policy-refusal string present). The empty
`%LOCALAPPDATA%\victory\mods` directory present on the machine is not referenced by this binary;
whether the uninspected V1.3/V1.4 build uses it is `to measure`. No installation was attempted. The
issue's released V1.3/V1.4 build (`victory-amd.exe`, CHANGELOG mentions `mods\`) was not
available/inspected: its executable, file set, config and loader/mods path remain `to measure`, and
R12 is carried to M10-004 rather than closed.

## 4. Detection

Two inputs, in this order: the folder the user picks, and a fingerprint of what is in it. There is
no registry lookup: spike 11 checked the HKCU/HKLM Uninstall trees for larp, victory/revictory and
SixM names and found no uninstall key, so reading the registry for detection stays out (open question
9 resolved).

```mermaid
flowchart TD
    A["User picks a folder"] --> B{"Profile executable found?"}
    B -- no --> U["Unknown layer: explain, ask again"]
    B -- yes --> C{"Fingerprint matches one profile?"}
    C -- exactly one --> D["Layer identified and stored in config"]
    C -- several --> E["Ask which layer it is"]
    C -- none --> U
    D --> F["Resolve mods folders and install folder"]
    F --> G{"Install folder writable?"}
    G -- no --> H["Show the folder and the failing reason"]
    G -- yes --> I["Ready"]
```

- **Known locations.** A first-run scan offers a list of candidate roots instead of a file dialog:
  `<ProgramFiles>`, `<ProgramFiles(x86)>`, `%LOCALAPPDATA%\Programs`, the user profile's `Desktop`
  and `Downloads` folders, and any root remembered in config. Each candidate is fingerprinted; a
  candidate with no profile executable is dropped from the list. The scan is bounded (initial: 4
  directory levels, 2 s wall clock, tune in M5) so a large drive never stalls the window.
- **Fingerprint.** Fixed evidence per profile, all readable without running anything. Spike 11
  recorded the facts on the released binaries (2026-12-19):
  - **Version resource: absent on all four releases.** larp, larp-amd and ReVictory have no `.rsrc`
    section; `victory.exe` has a `.rsrc` section holding only RT_ICON (3) and RT_GROUP_ICON (14),
    no RT_VERSION (16). The profile field `version_resource = "absent"` is therefore a fact, not a
    separator.
  - **`winmm.dll` and `README-LINUX.txt`: absent beside the executable on all three supported
    Windows releases.** larp and ReVictory log `winmm.dll: C:\WINDOWS\SYSTEM32\winmm.dll
    (Windows' own, loaded now)`; larp-amd does not log a winmm line. `winmm.dll` does not separate
    larp from larp-amd in these releases.
  - **Marker files that do separate larp from larp-amd:** the larp release (LarpCity v1.3.0-amd) ships
    `controls.example.ini` and `LICENSE.txt` and no `launcher.cmd`; the larp-amd releases (amd-4.7.4
    and the older f6954fc build) ship `launcher.cmd` and `bindings.ini` and neither upstream marker.
    `options.ini` is present in both larp and larp-amd and is not a separator. ReVictory-RDNA3 ships
    `.revictory-bundle`; the inspected VIctory executable is `victory.exe`.
  - **State/data folders observed:** larp uses `%LOCALAPPDATA%\larp\{cache,data}`; larp-amd's
    launch scripts keep `cache\`, `data\` and `logs\` in the release root and `%LOCALAPPDATA%\larp`
    exists on the machine; ReVictory's own state is under `%LOCALAPPDATA%\revictory\` (`launcher.txt`,
    `overlay.txt`, `controls.ini`, `cache\`, `data\`, `logs\`). No uninstall registry key exists for
    any of them.
  - **Unique-match verdict.** On the real install folders `detect` returns `Identified(Larp)` for the
    larp release, `Identified(LarpAmd)` for both the current and older larp-amd releases,
    `Identified(Revictory)` for ReVictory and `Identified(Victory)` (unsupported) for the folder with
    `victory.exe`; the file set separates larp from larp-amd uniquely, so launcher open questions 1
    and 2 are resolved without an ambiguity rule change.
- **Fork versus upstream larp.** larp and larp-amd share the process name `larp.exe` and the install
  folders, so a name is not evidence. What separates them is the *file set*: `controls.example.ini` /
  `LICENSE.txt` for larp versus `launcher.cmd` / `bindings.ini` for larp-amd (spike 11). The launcher
  scores the profiles on their declared evidence and applies one rule: **exactly one profile matches,
  else ask the user.** Ties are never broken by a heuristic, because the wrong profile installs a DLL
  into a folder the other layer may not load and starts the wrong executable with the wrong arguments.
- **What is stored.** `layer.id`, `layer.root`, `layer.exe`, the fingerprint hash, and the resolved
  folders. On every start the fingerprint is recomputed; a mismatch (the user updated or switched
  the layer) re-runs detection and keeps the old install record visible until the new one is
  confirmed.
- **The user's choice wins.** A profile the user selected among several is stored as `layer.chosen`
  and reused while the fingerprint still matches, so the dialog never appears twice for the same
  install.

## 5. Installing the client DLL

The shipped file name is fixed: `sixm-client.dll` (answers-A Q15). One DLL, one version per
channel, installed into the profile's install folder.

**PengVIn takes a package** of three files (§3). All are downloaded and checked before any is written. Each is written
beside its target and renamed, so nothing writes into a library or program that a running game has mapped, and nothing
is replaced while the game runs. `sixm-net-helper` gets its execute bit. A link at one of our names is replaced, never
followed. In `mod.toml` the launcher owns `name`, `version`, `library`, `abi` and `network`; the player's other keys
stay, and a file that cannot be parsed is not overwritten and stops the install. An update leaves `enabled` alone; a
start through SixM sets it, and the `sixm` key of `state.toml`, back to true and says so. A `state.toml` that cannot be
parsed is not written. x86-64 only, said before anything is downloaded.

**Atomic replace.** The sequence, on Windows:

1. `create_new` the target's temp name `sixm-client.dll.part` in the same folder (same volume, so
   the later rename is atomic; not a `.dll` or `.asi` name, so a loader that runs mid-install
   cannot pick up a half-written file — `mods.rs:299-301`).
2. Write the bytes, flush, `sync_all`.
3. Hash the temp file and compare against the manifest's `sha256`; a mismatch aborts before the
   target is touched.
4. `ReplaceFileW(temp, target, target.old, ...)` when the target exists, `MoveFileExW` with
   `MOVEFILE_REPLACE_EXISTING` otherwise. `ReplaceFileW` is preferred because the previous file
   survives as `sixm-client.dll.old`, which is the rollback target.
5. Re-hash the target. On mismatch, rename `.old` back and report.

**File locked because the game is running.** The image section of a loaded DLL cannot be replaced;
the write fails with `ERROR_SHARING_VIOLATION` (32), `ERROR_ACCESS_DENIED` (5) or
`ERROR_USER_MAPPED_FILE` (1224). The launcher:

- checks for a running layer process before it starts, through the `ProcessProbe`
  (implementation plan part 2), and blocks the install with "close <exe> first" plus the process
  id;
- when a lock appears anyway (a process started after the probe, or an antivirus scan), retries
  three times, 250 ms apart, then reports the failing path and OS error code;
- never terminates the layer process. Only a process the launcher spawned in this session may be
  terminated, and only on the user's request (a stuck pre-game start).

**Single instance.** The launcher holds a lock on `%LOCALAPPDATA%\SixM\launcher.lock` for its
lifetime, which the system frees however the process ends. It is a file and not a named mutex: a
mutex holds for one session of Windows, and two sessions of a user share the folders that must not be
written twice. A second instance hands its `sixm://` link to the first through a file, or shows the existing
window. Rationale: two launchers installing at once produce the `.part`/`.old` dance twice (Kerosene's
duplicated-plugin lesson, `third_party/Kerosene/src/instance.cpp:10-14`, digest gotcha 17).

**Paths, ACLs and DLL planting.** Six rules, all fail closed:

- The launcher loads nothing by bare file name. Every executable it spawns (the layer, its own
  `--apply-update` helper) and every DLL the client loads (`libcef.dll`, `sixm-ui-helper.exe`,
  [ui.md](ui.md) §8) is addressed by absolute path, and the current folder is never added to a
  search path. A DLL planted in the layer root, the download folder or the working directory
  therefore cannot ride on a SixM launch.
- Folders the launcher creates (`%LOCALAPPDATA%\SixM\`, its `updates\`, `launch\` and `cef\`
  children, and a created mods folder) keep the default per-user ACL: owner full control, no
  entry for other users, never world-writable. An existing install folder that another user can
  write to is refused before install, with the path named.
- The staged `.part` write uses `create_new` and never follows a symlink or reparse point that
  appeared at the staged path; the same rule covers the update staging folder (§7.3), so a
  swapped staged file shows up as a hash mismatch, not as installed code.
- "Another user" is every account but this one, the administrators and the system. The owner of the
  folder counts, and so does a right that is only for files made in it later. On Linux it is the write
  bit for everybody.
- The launcher never requests elevation to fix a permission. Unwritable target, read-only
  folder, locked file: report the path and the OS error and stop (§5, §9.4).
- Replacement is verified twice: the hash checked before the rename (step 3 above) is checked
  again on the staged bytes immediately before the rename, from the same open handle, so a file
  swapped between download verification and install cannot pass (§7.3).

**Uninstall.** Remove `sixm-client.dll` and its `.old` from every mods folder of every profile the
user has used, but only files that are provably ours: name matches `sixm-client.dll` (case
insensitively) and the PE version resource's product name is SixM, or the file's SHA-256 is one the
launcher installed. Remove the `sixm://` handler key, and offer to delete `%LOCALAPPDATA%\SixM\`.
Layer files, layer settings and the game are never removed.

## 6. Shadowing copies

A copy of our DLL in `<root>\mods` or `<exe-dir>\mods` loads first and silently wins over the one
the launcher installed (`mods.rs:343-345`, digest gotcha 3). Detection therefore happens in two
places (answers-A Q15):

| Who | What it checks | What it reports |
|---|---|---|
| Launcher, before start | every mods folder of the profile: any file whose lowercased name equals `sixm-client.dll`, plus any DLL whose PE version resource names SixM | path, version, folder order, which one the loader will pick |
| DLL, at start | its own full path and version into the status file | the launcher compares with what it installed and shows a mismatch |

- The scan predicts the loader: folders in order, files of a folder by name, a name seen in an earlier
  folder skipped. A renamed copy has a name of its own, so it is loaded too, and `sixm-client (1).dll`
  before `sixm-client.dll`. Whichever comes first is the one that runs.
- The client DLL has a version resource (`apps/client/build.rs`) with the product `SixM` and its version.
  A file with the name of the client and neither that product nor a digest the launcher installed blocks
  Play like any other, but the launcher does not remove it.
- The scan and start are one operation: the scan runs again immediately before the spawn, so a
  copy dropped between the UI render and the click cannot slip through.
- Blocking: a shadowing copy in an earlier folder blocks Play with a dialog naming the path and the
  version and offering to remove it. Removal is a write into the layer's install, which D2 keeps us
  out of, so it happens only on explicit confirmation in that dialog and only for a file the scan
  proved to be a SixM DLL. That is the single documented exception to "do not touch the layer's
  install"; it is recorded as such in [`risks.md`](risks.md) under R5.
- A copy the loader skips (same name, later folder) is reported as a warning, not a block.
- A second copy inside one folder (a renamed file) is invisible to the by-name dedup. The DLL
  handles it: a per-process named mutex `Local\sixm-client-<pid>` lets only the first instance
  initialise; the second logs and stays inert. The mutex name includes the process id because the
  launcher may run two game processes; the name is owned by `sixm-host` (see
  [`game-adapter.md`](game-adapter.md)).
- A stale DLL also fails loudly at connect: the server rejects a mismatched protocol version
  ([`networking.md`](networking.md)). The launcher's job is to make that the second line of
  defence, not the first.

## 7. Versions, update manifest, channels, self-update

Five versions matter and each has one source:

| Version | Source of truth | Consequence of a mismatch |
|---|---|---|
| Launcher | its own build, `--version` | self-update (§7.4) |
| SixM client DLL | manifest `[client].version` | update or reinstall the DLL |
| SixM client for PengVIn | manifest `[pengvin].version` | update or reinstall the package |
| Layer | fingerprint / version resource, advisory | warn only: the layer is the user's install |
| Game build | the DLL, D12 | the DLL refuses to start and reports `loader_state = unsupported_build` |
| Protocol | `sixm-proto`, checked at handshake | server rejects; the launcher shows the server's reason |

Home shows the five side by side (`screens/home.rs`). A row without a comparison says only its value: the
launcher and the client have none before a manifest was accepted. The game build and the protocol come
from the last status file and read "Not started yet" without one, and a client that is not the one which
wrote that file marks the state as stale. A layer with other files than when it was chosen is "changed since
last time", and Play stays enabled; another layer in the same folder asks for a new choice (§4).

### 7.1 Manifest and signature

The channel manifest is TOML, published as two files: `channels/<channel>/manifest.toml` and
`channels/<channel>/manifest.toml.sig`. The signature is detached Ed25519 over the **exact bytes**
of `manifest.toml`; the `.sig` file holds it in base64, after the certificate of the key that made it.
No canonicalisation step exists, so there is no
canonicalisation bug: what is hashed is what was served, and the launcher hashes the same bytes it
parses only after the signature verifies.

Trust follows [ADR-0027](decisions/0027-release-signing.md), in four steps, each one failing
closed before the next runs:

1. **Root.** The launcher pins only the offline root public key (or keys, during a planned root
   rotation) in `sixm-layers::manifest::TRUST_ANCHORS`. An unknown root `key_id` is a hard
   failure, not a fallback to another key.
2. **Release-key certificate.** The `.sig` file starts with it: the root `key_id`, the release public
   key, `not_before`/`not_after`, and the root's signature over those fields. It has fixed widths and
   is not in the manifest, so no TOML is parsed before its signature was checked. The layout is in
   [ADR-0027](decisions/0027-release-signing.md#signature-file).
   The launcher checks the root signature, then that `not_before <= now <= not_after`. No release
   key is ever pinned in the binary, so rotating one needs no launcher release (ADR-0027).
   A key that a root key took back is refused too: `revoked.sig` beside the manifest names them, and the
   launcher keeps them for good in `revoked-release-keys` in its data folder
   ([ADR-0027](decisions/0027-release-signing.md#revocation-file)).
3. **Manifest.** The manifest signature must verify under the certified release key.
4. **Files.** Each artifact's `sha256` and `size` are checked against the downloaded bytes before
   anything is installed (§7.3).

**When the release-key certificate expires** (`now > not_after`): the manifest is refused, no
download and no install starts, and the installed DLL and launcher keep running unchanged. The
error names the expiry date and the remedy (update the launcher — a launcher release ships a
manifest with a fresh certificate — or wait for a re-signed manifest). Expiry is a refusal, not a
silent extension: refusing an expired certificate is what makes a leaked release key self-limiting
(ADR-0027), and a launcher that has been offline past `not_after` must not accept the old chain
just because the signature still verifies mathematically.

**Anti-rollback.** Signature validity alone does not stop replay: an old, correctly signed
manifest would re-install an old DLL with a known bug. Two fields close that, and both are checked
in step 3 of §7.3:

- `sequence` (integer, per channel): the launcher records the highest accepted `sequence` and its
  manifest hash in config (`[updates] last_sequence`, §3 data). A manifest with a lower
  `sequence` is refused. Equal `sequence` with a different hash is also refused — that is a
  re-signed rewrite of history, not an update. A higher `sequence` is accepted and recorded.
  Sequences are independent per channel, so switching `stable` to `beta` starts from that
  channel's own recorded value, never below it.
- `expires_at` (UTC timestamp): a manifest past its expiry is refused for every new download and
  install (initial: 30 days after `published`, tune in M5/M8 — long enough that a stalled release
  train does not brick updates mid-cycle, short enough that a served old manifest dies on its
  own). Play with an already installed DLL is unaffected. Clock skew: the launcher trusts its
  system clock; a clock wrong by more than the manifest tolerance window refuses with that stated
  as the likely cause, never by accepting the manifest anyway.

The one-step `.old` rollback (§5) is a local file restore, not a manifest: it is offered only when
the `.old` file's hash equals the hash recorded when that version was installed, and it never
lowers the recorded `sequence`.

**Parts a launcher does not know.** A key or table at the top of a manifest that the launcher does not know is
skipped, and its name is logged. Inside a table an unknown key still refuses the manifest, so a typo does not pass.
**Something that an old launcher must not ignore gets a new `schema` number.**

**`[pengvin]`** is the client for PengVIn: `version`, `min_layer`, `tested_layers`, and the tables `library`, `helper`
and `mod`, each with `file`, `sha256` and `size`. It is complete or absent. The release files are
`sixm-pengvin-<version>.so`, `.helper` and `.toml`; `cargo xtask release manifest` takes all three or none.

Verification lives in `sixm-security` (crypto is game-agnostic and the resource signing in M6 needs
the same primitive); the pinned root keys and the certificate and manifest schemas live in
`sixm-layers`. Example manifest in part 3 of the implementation plan.

### 7.2 Channels

- `stable` and `beta`. A build is published to `stable` only after its exit test; `beta` carries
  releases and pre-releases tagged in `docs/releases` style. The launcher defaults to `stable`.
- Switching channel is a settings action with a confirmation; the launcher never switches silently,
  including on a manifest whose `channel` field disagrees with the one requested.
- Anti-rollback: the per-channel `sequence` and `expires_at` rules of §7.1. A lower artifact
  version than the installed one is refused as a consequence of the sequence check; switching
  channel is the only way to move to a channel whose current version is older, and that channel's
  own sequence still applies. Rollback stays possible for one step through
  `sixm-client.dll.old` (§5), hash-checked as §7.1 states.
- Checks happen on start and on a manual "check for updates". No background polling: a launch is the
  only moment a new version can be used.

### 7.3 What an update decision looks like

1. Fetch `revoked.sig` (it may be missing), `manifest.toml` and `manifest.toml.sig` (timeout 10 s initial, tune in M5; two attempts).
2. Verify the chain of §7.1 (root -> release-key certificate -> manifest), then `schema`,
   `channel`, `sequence` against the recorded value for this channel, and `expires_at`.
3. Compare `[launcher].min_version` with our own version: if we are older, the launcher offers
   self-update and refuses to install a client the launcher cannot talk to.
4. Compare `[client].version` with the installed one and with the installed file's hash.
5. Download `[client].file` into `%LOCALAPPDATA%\SixM\updates\` (per-user ACL, §5; `create_new`,
   no symlink follow), check `sha256` and `size`. The installer re-hashes the staged file from
   the same handle immediately before the rename (§5), so a swap between this check and the
   install is a refusal, not an install.
6. `[cef]`, when the plan includes it, is downloaded, verified and unpacked by the launcher
   itself (§8, M5-012); never by the client DLL.
7. As soon as a manifest is accepted: record `updates.last_check`, its hash and its `sequence` for
   this channel, whether or not the download that follows works. Waiting for the install would leave
   room for an older manifest in between. A refused manifest never moves the recorded sequence.

**When.** At the start (if the user wants it) and on "Look for updates now" the launcher only asks.
Installing happens on "Install" or "Update" in the client row of Home, or on the way to a server: the
first stop of the trip gets a missing client, a newer one that the launcher knows of, and the browser
bundle when none that is whole is there (§8), with a percentage and a way back. Without an answer from
the update server a client that is there is started as it is. Without a client the user is told to try
again or to install later; everything but a start keeps working.

**Where from.** `<address>/channels/<channel>/<file>`, over HTTPS, with the certificates the system
trusts. The address is fixed when the launcher is built, in the variable `SIXM_UPDATE_URL`. A build
without it has no update server and says so in Settings; on the way to a server it installs the client
that is in its own folder (`sixm_client.dll` as cargo names it, or `sixm-client.dll`) when the installed one differs. Every wait of the client for the server ends
after 10 s, and nothing limits the whole file: a slow line gets there too.

A failed signature, a truncated download, or an implausible `size` leaves the installed DLL in
place and reports; the launcher never installs from a partial or unverified artifact.

### 7.4 Launcher self-update

A running Windows image cannot be overwritten by its own process, so the launcher updates itself
through a hidden subcommand of the same binary:

0. The user agrees: the launcher ends for it. It is offered when `[launcher].min_version` is newer than
   this launcher, in the first row of Home and when a client could not be installed because of it.
1. Download the platform artifact for this target triple, verify `sha256` against the manifest.
2. Stage it at `%LOCALAPPDATA%\SixM\updates\<file>.part` and pass the expected
   `sha256` and the validated restart arguments to the helper; both travel as separate arguments,
   never inside a path string.
3. Copy the running launcher to `updates\sixm-launcher-helper<ext>` and spawn the copy by absolute
   path (§5) with `--apply-update --wait-pid <our pid> --replace <staged> --sha256 <expected>
   --target <our exe> [sixm://<host>]`, always in this order. It has to be a copy, because the program
   the helper runs from cannot be replaced either, and it is not the staged file, because that one has
   to be checked by code that is already trusted.
4. The old process exits; the helper waits for the pid to disappear (initial timeout 30 s, tune in
   M5), re-hashes the staged file and refuses to copy on a mismatch, replaces the target in one step
   as §5 does with the DLL, and starts the new launcher. One that does not start is taken back. Restart arguments come from the allowlist the launcher passed —
   none, or one already validated `sixm://` URL — never arbitrary inherited command-line text, so
   a URL or a stray flag cannot be smuggled through the helper into the new process.
5. On any failure the helper leaves the staged file in place, writes
   `%LOCALAPPDATA%\SixM\updates\last-error.txt`, and starts the old launcher again, which shows the
   reason once and removes that file. Without one, a start clears the folder. If the target
   sits in a folder this user cannot write to, the copy fails and is reported; the helper never
   asks for elevation (§5).

No separate updater binary and no assumption about renaming a running image. Linux has no such
constraint and no helper: once the window is closed, the launcher checks the staged file, replaces its
own, and `exec`s it; one that does not start is taken back the same way. The staged file is in
`$XDG_STATE_HOME/sixm/updates` (`~/.local/state/sixm/updates`). Where the folder of the program is not
this user's to write to, nothing is downloaded, and the launcher names the package manager's command
if one owns the file.

## 8. CEF bundle

CEF's DLLs and resources must never sit in a mods folder: the loader loads **every** `.dll` there
(digest gotcha 2, R7). The launcher installs the bundle into `%LOCALAPPDATA%\SixM\cef\<version>\` and
the client loads it by full path; layout, process model and the texture path are
[`ui.md`](ui.md)'s, and this document only owns the download and the placement.

- **Got before the first join** (owner, 2026-12-26), not at first launcher run. On the way to a server,
  when no bundle that is whole is there, the launcher asks `/info.json` of the game server and downloads
  the bundle, unless the answer clearly says `pages: false`. No answer, or an answer without the field,
  counts as "may have pages". The answer decides only whether the bundle is fetched: what is fetched
  comes from the signed manifest. The server is asked once on the way. A download that fails, or that
  the player turns back from, is followed by "Start anyway", which goes on without pages. A channel
  without `[cef]` changes nothing. There is no bundle for PengVIn yet, nor under Proton: nothing is
  asked or fetched there. The bundle is the single largest artifact,
  about 140 MB to download and 390 MB unpacked.
- One versioned directory per CEF version, as [`ui.md`](ui.md) defines it. An update stages the new
  version beside the running one and switches on the next start; the old version is removed on the
  start after that, so a game process that already loaded the old files keeps working.
- **Owner: the launcher, in M5-012.** The download, verification, unpacking and placement code
  path lives in `sixm-layers::update` (the `Step::Cef` step), not in M7. M7-002 owns only the
  layout the bundle must satisfy — directory shape and `version.txt` contents, as
  [`ui.md`](ui.md) §8 fixes them — and the client-side check that reads it. **The repair handshake
  is the `cef-status.toml` file contract of [`ui.md`](ui.md) §8, and this section only links it:**
  on a failed check the client writes `cef-status.toml` atomically (`state`, `expected`, `found`,
  and `bad_file` for a hash failure) in the install root; there is no IPC and no polling. The
  launcher reads that file at startup and again before Play is enabled. While it reports a repair
  pending (`missing`, `mismatch` or `corrupt`) a start repairs the bundle first (the `Step::Cef`
  download, verify and install above), visibly, as the first stop of the trip. When that fails the
  start ends, the reason is named, and "Start anyway" is the one way past it: UI stays *Dormant* for
  that session until the bundle is repaired and the client rejoins. A repair removes the status file. A successful
  client check writes no status file, which clears the gate.
- Verified against `[cef].sha256` and `[cef].size` before unpacking, unpacked to a temp directory,
  renamed into place. Each file in the zip is packed with xz (139 MB for CEF 158.0.7, 182 MB with deflate;
  unpacking took 7 s on an Apple M3, and the trip says "unpacking"), and its decoder takes at most 128 MiB,
  whatever the file says. Unpacking is defensive: entry paths must stay under the temp directory (no
  absolute paths, no `..`, no symlink or reparse-point entries), the unpacked total is checked
  against the archive size, and a hostile archive aborts with the installed bundle untouched.
  `version.txt` is written last, with the contents `ui.md` §8 fixes (CEF version, SHA-256 of each
  file, SixM build id), which is the same rule that document uses when the client decides the
  bundle is complete: a missing or mismatched `version.txt` means *Dormant*, and the launcher's
  repair action reinstalls the bundle.
- Chromium's own disk cache (`%LOCALAPPDATA%\SixM\cache\cef\<version>\`) is created by CEF at
  runtime; the launcher never writes into it, and uninstall offers to delete it.
- **Failed client packages at join** ([scripting.md §4.6](scripting.md#46-sending-client-packages-to-the-client-at-join),
  [ADR-0032](decisions/0032-resource-transfer-and-client-cache.md)): when a package fails to verify
  on the client (completed-file hash mismatch, signature failure, over-cap advertisement, truncated
  transfer), the client records the reason — resource name, file, expected and actual digest where
  applicable, and the cap or tier that failed — in its status file `last_error`
  (`{ code, message, resource }`, Implementation plan, status file) and in the client log. The code of
  the transfer writes the same record to `cache/last_error.json`. The launcher shows that reason on the
  Home screen for the server profile it launched and in Diagnostics, verbatim with the resource
  named; it never retries the transfer itself and never hides the failure behind a generic
  "connection failed". The resource and its dependents do not start; other resources continue.
- Under Proton the paths differ and are unverified (R7, spike 12) — M10, open question.

## 9. Starting the game and direct connect

### 9.1 What the launcher starts

The layer's own executable, in its own root, with the profile's arguments, and nothing else. The
launcher never passes the game path or overrides a layer setting unless the profile says the layer
requires it; the layer's own configuration stays the user's business.

- cwd: the profile's `cwd` (usually the layer root). victory-bogdy reads `victory.toml` relative to
  the working directory (`runtime/crates/victory-core/src/config.rs:62-77`), which is why cwd is a
  profile field and not "wherever the launcher happens to be".
- arguments: `start.args` in the profile. Spike 11 observed the same exact argv on larp, larp-amd and
  ReVictory: `run <game_scarlett_master.exe> --execute` (the profile writes
  `["run", "{game_exe}", "--execute"]`, with `{game_exe}` replaced by the title executable path).
  Without `--execute` none of the three loads mods. ReVictory's own launcher window is not required;
  its CLI `run <game> --execute` suffices (`third_party/ReVictory-RDNA3/apps/larp/src/launcher.rs:488-496`).
- environment: inherited, plus the launch variable below. The launcher does not set `LARP_*`
  variables, except the documented disable switch never being set by us. A profile may name variables for the start
  (`start.env`, `mods.folder_env`, `mods.list_env`): folders with saves and caches, the mods folder of VIctory Bogdy and
  the mod list of Kelvaroq (§3). A variable the player has set stays; only the list gets our DLL added. What a layer's
  own launcher stores (`launcher.ini` of Clancy, the `settings` of Kelvaroq, VIctory Bogdy's cache note) is read, never
  written. Env behaviour that matters:
  `LARP_NO_MODS=1` disables the loader (spike 11 observed it on all three supported layers;
  `LARP_NO_MODS=true` does not disable), `LARP_HOST_NAME` renames the main module only during the
  load window on larp and ReVictory and is ignored by larp-amd, and `LARP_LOG` filters `play.log`,
  which is the log the diagnostics zip collects if it exists.

- The layer runs without a console window: larp, larp-amd and ReVictory are console programs, and what
  they print is in their log.
- A cancel ends the process as long as the client has not reported the game image. After that the way
  to stop is the game itself, or going to another server, which asks first and never leaves two games.

### 9.2 Handing the target server to the DLL

Two mechanisms, one payload:

- **Launch file** at `%LOCALAPPDATA%\SixM\launch\pending.json` (with PengVIn
  `$XDG_STATE_HOME/sixm/launch/pending.json`, else `~/.local/state/sixm/…`), written by the launcher before the
  spawn: a nonce, the target address, the join ticket, the launcher version, the channel, and where
  the address came from. The game process consumes it through `sixm-layers::handoff`, which renames
  it to `pending.used.json` (single use, and the record survives for a report); the client writes the
  nonce into the status file so the launcher can prove the two belong together.
- **Environment variable** `SIXM_LAUNCH` holding the same path. It exists so a user who starts the
  layer by hand can point at a launch the launcher prepared, and because it costs nothing. The
  launcher does **not** put the payload itself in the environment: a file is structured, has a
  nonce, and cannot be truncated by a command line.
- Fallback without the variable: the DLL reads the fixed path and accepts it only if
  `created_at` is within the freshness window (initial 120 s, tune in M5) and the file is not yet
  consumed. The window is short because a layer loads mods *before* it maps the game image
  (`third_party/larp/apps/larp/src/main.rs:270-283`), so the read happens seconds after the spawn on
  Windows. A stale file therefore cannot hijack a manual start hours later.
- **The payload is the address and the join ticket, nothing else.** The launcher asks the services
  for the ticket, bound to the target server's identity key, and the game process presents it in the
  `Hello` ([`security.md`](security.md) §7.2). Neither an account token nor a session token ever
  reaches the game process: that process runs remote code and never calls the services itself. The
  file is written with an owner-only ACL because it now carries a credential: written to a temp
  name in the same folder and renamed into place, the `launch\` folder itself per-user only (§5).
  The consumed copy (`pending.used.json`) keeps the ticket until the next launch overwrites it —
  it is single-use and expired by then, and the diagnostics export redacts the field regardless
  (§10).
- If the ticket expires before the DLL connects (a slow layer start), the DLL reports
  `ticket_expired` in `last_error` and waits; the launcher mints a fresh ticket and rewrites the
  launch file, once per start and with the same nonce. The client calls a ticket too old 50 s after
  `created_at`, which both read from the clock of this computer, so the long-lived credentials stay in the launcher process
  ([`security.md`](security.md) §7.2).
- Whether environment variables survive the layer's Proton wrapper scripts is **unknown** (spike 12);
  the fixed-path fallback exists so a Proton build without env pass-through still connects.
- The directory comes from `sixm-telemetry::paths`, like every other SixM path, so the launcher adds
  one `launch_dir()` next to `status_dir()` in [`observability.md`](observability.md)'s path module
  rather than hard-coding a second convention. Name: `%LOCALAPPDATA%\SixM\launch\pending.json`.
- **The read side already exists and is `sixm-layers::handoff`**
  (`crates/adapters/layers/src/handoff.rs`, not behind the `install` feature, so the DLL links no
  install code). In the game process `sixm-host` consumes the launch file at start-up — after
  logging is up, on the worker thread, never in `DllMain` — and passes the resulting `ConnectTarget`
  to `sixm-client-core::connect` (`crates/core/client/src/connect.rs`). Issue M5-019 implements that
  step; [`game-adapter.md`](game-adapter.md) §3 places it in the process.

### 9.3 Direct connect

Two entry points into one path:

- **URI**: `sixm://<host>:<port>`, registered per user under `Software\Classes\sixm` in `HKCU` (no
  admin rights, nothing machine-wide). The launcher registers it on first run and unregisters it on
  uninstall. On Linux it writes `sixm-launcher.desktop` with `MimeType=x-scheme-handler/sixm` into
  `$XDG_DATA_HOME/applications` and makes it the default with `xdg-mime`; uninstalling removes the
  entry and its line in `mimeapps.list`.
- **Address field**: accepts `host`, `host:port`, `ip:port` and `[v6]:port`. With no port it uses
  the default port constant from `sixm-proto` ([`networking.md`](networking.md) owns the value); the
  launcher never hard-codes a port number.
- Also accepted, M8: a server row chosen in the server browser, which produces the same
  `ConnectTarget`.

**`sixm://` is untrusted input.** A web page controls the whole URI, so the handler applies three
rules before a ticket is requested or a process is spawned:

- Strict shape: exactly one `sixm://host[:port]` authority (the shapes of §9.3), length-capped,
  port in range. Userinfo, query, fragment, percent-escapes in the host, credentials, extra
  arguments and control characters are refused. The URI never carries options: nothing in it can
  reach `--apply-update`, a channel switch or a file path.
- Confirmation in the launcher: a URI fills the Connect screen and shows the target host and port
  (and the server fingerprint when already known) with a Connect button. The browser's own
  external-protocol prompt does not count as this confirmation, and no join ticket is requested
  until the user presses Connect. A malicious page can therefore pre-fill an attacker server, but
  the user sees exactly where Play would go before anything starts.
- The forwarded copy is re-validated: a URL handed to a running launcher goes through the same parser and the same
  confirmation as a fresh argument. The sending process is never trusted to have parsed it.

The hand-over is the file `%LOCALAPPDATA%\SixM\link.txt`, written under another name and renamed, 300
bytes at most, taken and deleted by the running launcher within half a second. The folder is of the
user alone, which is all that the ACL of a named pipe would add, and a file needs no Windows call and
works the same on Linux. While a question is open the link waits, so that a page cannot put its own
question under the pointer. The registry key is `HKCU\Software\Classes\sixm`; removing SixM deletes it
when it still leads to this launcher.

Rejected: a Steam-style join token in place of the direct connection, and a launcher-owned relay
between client and server. The client DLL speaks QUIC to the server directly (M1 spike 6) and
carries only the 60 s join ticket of §9.2; a relay exists only as Q1's fallback, in which case the
launch payload's target becomes the launcher's loopback relay and the relay address comes from the
launcher — a change confined to `handoff.rs`.

### 9.4 Start to connected

```mermaid
sequenceDiagram
    participant U as User
    participant L as sixm-launcher
    participant F as "Mods folder"
    participant G as "larp.exe"
    participant D as "sixm-client.dll"
    Note over D,L: every D to L arrow is a write to the status file, never a socket
    U->>L: Press Play
    L->>F: Shadow scan, then install or verify sixm-client.dll
    L->>L: Delete old status file, request join ticket, write pending.json, set SIXM_LAUNCH
    L->>G: Spawn with profile args and cwd
    G->>D: LoadLibraryW from the mods folder
    D->>D: Take Local mutex, start worker thread
    D->>L: status phase=image_found, then game_api_ready, with path and build
    L->>U: Show phase, installed version, build id
    D->>D: sixm-layers::handoff consume, then sixm-client-core::connect
    D->>L: status server_state=connecting, then connected or refused
    L->>U: Show server, last_error text, export button
```

`sixm_layers::outcome` turns the status file and what the launcher knows of its start into one of these
rows. A file of another process, neither with the id of the started one nor with the nonce of its launch
file, counts as none. Another copy of the DLL comes before everything else it reports: an old copy may
not know this build or this server.

Failure cases and what the user sees:

| Failure | Launcher behaviour |
|---|---|
| Layer process exits before any status file | "SixM did not load", with the three mods folder paths, the value of `LARP_NO_MODS`, and the layer's `play.log` tail if present |
| Layer process ends after a status file and before the server | "The game closed on the way", with the export button |
| `loader_state = unsupported_build` (D12) | show the build identity the DLL found and the supported build list; no retry |
| `loader_state = image_not_found` | show the retry budget the DLL used and the export button |
| `loader_state = inert_second_instance` | two SixM DLLs initialised; point at the shadow scan (§6) |
| `dll_path` differs from the installed path | shadowing copy (§6), with both paths |
| `dll_version` differs from the manifest | offer the update, mark the shown state as stale |
| `phase` stops moving but the process lives | stay at that phase — a cold start maps the game image and compiles pipelines, so there is no honest timeout; the UI offers "export diagnostics" |
| No account, or the session is over | "Sign in to go there", before anything starts |
| The services give no ticket | their reason; the game does not start |
| `ticket_expired` | a second ticket without a word; the second time in one start ends it and says so |
| Another key than the list has for the server | end the game, show both keys |
| Server refuses the protocol version | show the server's reason and the two versions; link the channel setting |
| URI with a malformed address | refuse before spawning, keep the window open |

### 9.5 Copies of the saves

Owner, 2026-12-26: the client holds the saves of a player on a server, and the launcher copies them before each
start, in case the hold misses one (on PengVIn the client holds none yet, so there the copy is all there is).

- **Only this game.** The saves are in `<data folder>/<title id>/saves`; the title id is `Game/TitleId` of
  `MicrosoftGame.config` in the game folder. Saves of other games beside them are never read or written.
- **The data folder** is what `[saves]` of the layer profile names: the variable that the start hands to the layer
  (so also a folder the player moved), for a script under Proton what its `--print-env` says, for PengVIn `paths.saves`
  of its `config.toml`. A config that cannot be read means "not known". A layer without `saves` has no copies and
  Settings says so: nothing is guessed. Read in the sources of Clancy, VIctory Bogdy, Kelvaroq and PengVIn on
  2026-12-26; nothing was run.
- **A copy** goes to `saves/<layer>/<number>/` in the data folder of the launcher, with `copy.json` (layer, folder,
  title id, time, digest), written under another name and renamed when whole. None when the newest one of that folder
  has the same files. Files that change meanwhile: once more, then the player is told. Links inside the folder are not
  followed. Ten stay.
- **Putting back** asks first, goes to the folder the copy came from (and says so if the layer keeps its saves
  elsewhere now), copies the present saves, and swaps the folder in one rename. Not while the game runs, and not over a
  folder that holds a link.
- For a layer without `saves` no question comes at a start. The screen where the layer is chosen and the steps of a
  start say in one line that its saves are not copied.
- A missing or empty folder is a new player: no question. Anything that keeps a copy from being made is said before the
  start, with **Start anyway**.

## 10. Log and crash-dump export

One action, one artifact: `exports\sixm-report-<UTC>.zip`. [`observability.md`](observability.md) §8
owns the artifact: its contents, the 100 MB cap and its derivation, the drop order, the privacy pass
and `--no-dumps`. This document owns only the launcher's share of it.

- The launcher contributes the entries observability §8 does not produce: the launcher's own log,
  what the layer printed in the last starts and the logs it writes itself (observability §8), the used launch file, and the machine summary (OS build, GPU and driver, layer id and
  version, launcher version, client DLL version and its hash, game build as reported in the status
  file, and the resolved mods folders with any shadowing copy marked).
- Written into the `exports\` folder next to the launcher binary, falling back to
  `%LOCALAPPDATA%\SixM\exports\` when that directory is not writable, which is the normal case for a
  machine-wide install. The window shows the contents and the size before writing anything, as §8
  requires, and reveals the file afterwards.
- The launcher never redacts on its own terms: it hands the text entries to §8's privacy pass and
  reports the per-file redaction count, so there is one redaction policy, not two. Two entries are
  named here because they carry secrets by construction: the used launch file's `ticket` field
  (§9.2) is replaced with `<redacted>` before zipping, and the config entry passes the same
  field-by-field pass (§8) so a future secret-shaped key cannot ride along. A minidump is the one
  entry that cannot be redacted; the screen says so before writing (§10 above).
- A minidump warning is shown on the same screen: a dump contains process memory, which is why §8
  offers `--no-dumps` and why the checkbox defaults to on only after a crash.
- Upload (M8, [M8-021](issues/M8-021-diagnostics-report-upload.md)): a separate **Send it to SixM** button on the
  same screen, there once the zip is written and only when logged in. It shows the consent text (what the zip holds, that a
  minidump holds process memory, the 30-day retention, who can read it) and uploads only after the
  user confirms, through `ServicesClient::upload_diagnostics`. Nothing is ever sent automatically.
  The answer has the number of the report, which the screen shows for a question to somebody who helps.

## 11. UI screens (Slint)

| Screen | Shows | Actions | Milestone |
|---|---|---|---|
| Home | layer id and version, DLL installed version vs manifest version, channel, last server | Play, Connect, Check for updates, Export diagnostics | M5 |
| Layer setup | candidate roots, fingerprint result, ambiguity question, install folder and writability | pick root, confirm the layer, forget the layer | M5 |
| Settings | channel, install folder (read-only, resolved), CEF installed version, auto-check on start, report contents | change channel, reinstall client, remove CEF | M5 |
| Connect | address field, direct-connect URI handling, recent servers | connect, cancel | M5 (browser rows M8) |
| Progress | download or install step, bytes, current file | cancel | M5 |
| Diagnostics | status file contents, mods folder listing with shadow markers, log tail, dump list | copy paths, export | M5 |
| Error dialog | one failure, one cause, one next step, paths and OS error codes | retry, copy, export | M5 |
| Server browser | master list rows, filters, player counts | join, report | M8 |

**The look: signs in front of a place.** A server is a destination, so it stands on a green guide sign,
and a port that is not the usual one on a tab above it, like the number of an exit. A start is a
route with stops. Three pictures (`ui/art/`) take turns behind every screen; Home and Progress stand at
the bottom in front of them, the others on a dark sheet. The rules:

- Colour has one meaning each: green is a place or a yes, amber warns, red stops. No screen uses one of
  them as decoration, and each state also has a shape and a word (§14).
- The window has no bar of the system. Its three buttons stand in the corner of the screen itself, the
  strip beside them moves it, and its edges resize it.
- The picture changes every 25 seconds, and never during a trip: the game needs the processor more.
- A narrow rail on the left leads to every screen. It is not there where there is one way on: during a
  trip, during the setup, and before the first one.
- The setup has two steps, the layer and the game, and goes back to Home by itself when both are done.
- One main action per screen, in green; on a sign it is white.
- The way to the servers leads to the list of the services, and one press further to the own ones and the
  address field. The list grows while it is scrolled, asks again 300 ms after the last letter of a filter,
  and shows only servers for this protocol until the user wants all of them. When the services do not
  answer, the window says so and the own servers work as before. A launcher that knows no services has
  only the own ones.
- The account is a question over the screen, not a place: signing in, a new account, the code of a mail and
  a new password. The rail has the way to it when the launcher knows services. Nothing else needs an
  account, so nothing else asks for one. When the services do not answer at the start, the player stays
  signed in; only their refusal ends a session.
  A signed-in player deletes the account from the same question. The first press only asks, and the safe
  button has the focus. The question stays until the services have answered, and without a good answer
  the launcher says that it does not know and keeps the player signed in.
- A server of the list of the services can be reported there, by a small flag beside its star: reports
  are rare. The dialog names the server, says that the report is about the entry in the list and closes
  no server, and asks for one of the four reasons of [`services.md`](services.md) §6.4, with up to 512
  bytes of text. Who is not signed in is led to signing in. Addresses that are only typed or kept are on
  no list, so they have no flag.
- Nobody types a path. The launcher shows the folders itself (`browse.slint`), says at once whether the
  layer or the game is in the open one, and takes a pasted path too.
- What comes up moves into its place in 200 ms, what is pressed gives way at once, and nothing moves
  without a reason: a still window costs no processor time.
- What the player did last is the first thing on Home, one press away from the game. There is no news,
  no advertising, and no server in a better place than another.
- The type is Overpass (SIL OFL 1.1), drawn after the letters of road signs, and part of the program.
- `apps/launcher/ui/theme.slint` has every colour and size, `parts.slint` every part, `texts.slint`
  every sentence that depends on a state.
- Ctrl+1 to Ctrl+4 go to the screens, Ctrl+K to the address field, Escape closes a question. Among the
  folders the arrows, Enter and Backspace do what the mouse does, and in the list of servers the arrows
  and Enter.

Slint is used under its royalty-free license, which asks for the mark at the end of the settings, and draws with the CPU: the window changes rarely, and the
graphics card belongs to the game.

Screen state lives in `apps/launcher/src/screens/` as thin bindings; every decision worth a test
(detection, config migration, install, verify, launch, report) lives in `sixm-layers`, per the app
rule in `00-context.md` §5.3 rule 6.

## 12. Linux (M10)

The launcher is native on Linux and starts three layers: PengVIn, a Linux program that it installs into and starts
(§3), and Clancy and VIctory Bogdy through their **Proton release** ([ADR-0013](decisions/0013-platforms.md), R6). The
screens and steps are those of Windows. What differs by layer is its profile
([ADR-0026](decisions/0026-layer-data.md)), for the two under Proton `[linux]` in it; what differs by system is in
`sixm-layers` (`platform`, `proton`). The facts about the three were read in their sources on 2026-12-25 (#510).
**Nobody has tried any of the three with the game**, nor the last two with a real Proton, and the programs and start
scripts in the tests are stand-ins. The table and the first points below are about Clancy and VIctory Bogdy.

| | Clancy | VIctory Bogdy |
|---|---|---|
| Start | `bash linux/run.sh --no-tail <game exe>` | `bash linux/play.sh <game folder>` |
| Client DLL | `mods` in the layer's folder | `mods` beside `victory-amd.exe`, or `BOGDY_MODS_DIR` |
| Proton prefix, asked of the script | `~/.local/share/clancy/pfx` | `~/.local/share/VIctoryBogdy/proton` |
| Its own log | `~/.local/share/clancy/play.log` | `~/.local/share/VIctoryBogdy/logs` |

- The client is the Windows DLL, and installing it needs no prefix. `bash` runs the script, so one that lost its execute
  bits starts too.
- Before a start the launcher runs the script with `--print-env`, which starts nothing, and takes `WINEPREFIX` from it.
  It stops when `umu-run` is not on `PATH` (and no `flake.nix` brings one), when the script fails or says `Missing:`,
  when it names no folder with a `proton` in it, when the prefix has no Windows user yet, and when a link in SixM's
  folder there leads out of the prefix's `C:` drive.
- In the prefix, `AppData/Local/SixM` of the Windows user holds what `%LOCALAPPDATA%\SixM` holds on Windows: the launch
  file, the status file, the client's logs, `servers.txt`, and a copy of `config.toml` written at each start.
  `SIXM_LAUNCH` is left unset, so that no Linux path goes into the game. `BOGDY_MODS_DIR` stays as the player set it.
- The browser bundle stays in the launcher's own folder, where no client reads it: there are no in-game pages under
  Wine in v1.
- **Cancel:** every start gets `SIXM_STARTED`. Proton and Wine hand it on, also to `wineserver`, which leaves the
  script's process group, and `pengvin run` hands it on to `pengvin title`, which has a group of its own. The launcher
  ends the processes of this user that have it, with TERM and after about 3 s with KILL. It does that off the window's
  thread; the next start, and closing the launcher, wait until it is done.
- PengVIn is given `SIXM_LAUNCH`, and its launch and status files stay in the launcher's own folder.
- A layer that runs is told by the program in its command line in `/proc`.
- Kelvaroq has no Linux version, and the launcher says so.
- larp and its forks have no `[linux]` script: their sources are gone, and which script, prefix and variables their
  release uses is spike 12 (#24). The launcher finds them, tells a Linux release (`linux/` and `README-LINUX.txt`) from
  any other, and installs nothing. `Environment::in_prefix` is for when the spike says which prefix that is.
- To measure with the game: that each layer loads the DLL from that folder, what the client reports as its own path,
  that the variables of a start reach every process, and what Cancel leaves behind.

## 13. Numbers in this document

| Number | Derivation | Status |
|---|---|---|
| Candidate scan: 4 levels, 2 s | one bounded pass over five roots; a stalled scan is worse than a missed candidate | initial, tune in M5 |
| Status poll 250 ms | one quarter of D1's 2 s "join visible to others" budget, so the launcher's feedback never dominates that number | initial, tune in M5 |
| Lock retry: 3 × 250 ms | covers a transient antivirus handle; a running game never releases | initial, tune in M5 |
| Launch file freshness 120 s | launcher write to the in-process read is a few seconds on Windows (mods load before the image map) plus cold-start slack | initial, tune in M5 |
| Manifest fetch: 10 s, 2 attempts | one retry on a transient failure; longer blocks the first window | initial, tune in M5 |
| `--apply-update` wait 30 s | a launcher exits in well under a second; 30 s keeps a hung old process from blocking forever | initial, tune in M5 |
| Manifest `expires_at` 30 days after `published` | a stalled release train must not brick updates; a served old manifest must still die (§7.1) | initial, tune in M5/M8 |
| Release-key certificate 90 days, renewed after 60 | a manifest of 30 days never ends early because of it; longer extends a leaked key's life (ADR-0027) | decided in M8-018 |
| Launcher RSS ≤ 80 MB | Slint with no webview, against the 250 MB CEF budget the design avoids (D15, ADR-0011) | initial, measured in step 14 |
| Window interactive ≤ 1 s | the launcher's only user-facing latency budget | initial, measured in step 14 |

Both budgets sit outside D15, and [`performance.md`](performance.md) holds them as the single
source, in its "Launcher (outside D15)" table; the derivations stay in this table and step 14 is the
measurement.

## 14. First install, uninstall, language and accessibility

**Getting the launcher the first time.** The bootstrap problem is real: the signed-manifest chain
of §7.1 trusts only a launcher the user already has. The first download therefore carries two
independent statements of identity, and the download page (the project release page, the same one
`notes_url` in the manifest points back to) shows both:

- the portable per-user executable (Windows `.exe`; on Linux a tarball, ADR-0011), signed with Authenticode
  ([ADR-0036](decisions/0036-windows-code-signing.md)) — the publisher name is the bootstrap trust
  signal, before any SixM signature exists on the machine;
- its SHA-256, printed on the release page next to the download.

SHA-256 on the same page as the file only catches a corrupted or substituted download in transit;
it is not independent trust, and the page must not claim otherwise. v1 ships no machine-wide
installer: a per-user portable executable matches the per-user install folders (D2), needs no
elevation (§1, §5), and registers `sixm://` under HKCU on first run (§9.3). Whether a signed
installer is added later is an ADR-0036 question, not a launcher change. From the first run on,
updates come only through the §7.1 chain, and the portable executable is replaced in place by
self-update (§7.4) or by re-downloading from the release page.

**Uninstall.** Removing the executable is not uninstalling. The launcher's uninstall path (in the
launcher itself, and documented on the release page for a deleted executable): remove
`sixm-client.dll` and `.old` from every mods folder the install record names, files provably ours
only (§5); remove the `sixm://` handler key (M5-016); revoke the session and delete the stored
refresh token (M8-008, M10-009 on Linux); then offer to delete `%LOCALAPPDATA%\SixM\` whole
(config, CEF bundle, cache, logs, exports, launch files). Layer files, layer settings and the game
are never removed. If the executable is already gone, the release page lists the same steps by
hand, folder by folder.

**Language and accessibility (v1 basics).** One language ships in v1 (English); every user-visible
string lives in the Slint sources behind one catalog, so a translation is a `.slint` change, not a
code change. The basics that are requirements, not polish: full keyboard operation (every action
reachable without a pointer, visible focus, no keyboard trap), status never carried by colour
alone (each state also has text and, where Slint allows, an accessibility label), text that
survives the OS text-scaling setting without clipping, and error text that states one cause and
one next step (§11). Localization beyond English and full screen-reader testing are open questions
for the milestone that first ships a second language.

## Implementation plan

### 1. Crates and modules

`apps/launcher/` — package `sixm-launcher`, thin: parse arguments, build the crates' types, run the
Slint event loop. Slint sources sit in `ui/` (compiled by `build.rs` into `OUT_DIR`), the only
non-Rust asset folder in the crate.

```
apps/launcher/
  Cargo.toml
  build.rs                 slint_build: compiles ui/*.slint
  ui/
    app.slint              window, screen router
    types.slint  theme.slint  parts.slint  texts.slint  dialog.slint  scene.slint
    home.slint  setup.slint  settings.slint  connect.slint  browse.slint
    progress.slint  diagnostics.slint  browser.slint  account.slint  server-report.slint
    fonts/                 Overpass and its licence
  src/
    main.rs                //! crate doc; start of the window
    args.rs                normal | --apply-update | sixm:// URL
    error.rs               one Error enum, anyhow at the boundary
    config.rs              the config serde struct and load/save; migration lives in sixm-layers
    wiring.rs              builds the real UpdateSource, ProcessProbe, and the Slint callbacks
    wiring/
      jobs.rs              work on another thread, its result between two frames
      layer.rs  diagnostics.rs  links.rs
      trip.rs              checks, start, and a look at the game until it is over
      servers.rs           pages of the list of the services
      account.rs           signing in and out, and the session of the last time
      update.rs            the HTTPS UpdateSource, and what an update does to window and settings
    update_apply.rs        the --apply-update helper command
    scenery.rs             the pictures behind the window, scaled on a thread of their own
    screens.rs             screen enum and transitions; no policy
    screens/
      home.rs  setup.rs  settings.rs  connect.rs  progress.rs  diagnostics.rs  browser.rs  account.rs
```

`crates/adapters/layers/` — package `sixm-layers`, layer layout and launcher operations. The
`install` feature (default off) holds everything that writes files or spawns processes, so
`sixm-host` links only the profile and identity code into the client DLL.

```
crates/adapters/layers/
  Cargo.toml
  src/
    lib.rs                 //! Owns / Must not / Depends on / Entry points; pub use
    error.rs
    layer.rs               LayerId, LayerProfile, LayerCapabilities
    profile.rs             embedded + override loading of data/layers/*.toml
    detect.rs              fingerprint scoring of one root, ambiguity rule, digest revalidation
    config.rs              launcher config schema version and migration to the current one
    locate.rs              Environment -> ModsFolders, data folders, exe candidates
    install.rs             InstallPlan, atomic install, rollback, uninstall      [install]
    shadow.rs              stale-copy scan across the three folders
    pe.rs                  product and version in the version resource of an image
    digest.rs              SHA-256 of a file
    manifest.rs            manifest schema, TRUST_ANCHORS, verify + channel rules
    update.rs              UpdateSource trait, download, hash and size checks     [install]
    cef.rs                 the browser bundle: unpack, receipt, old versions     [install]
    process.rs             ProcessProbe trait, layer-running gate                [install]
    credentials.rs         the refresh token in the credential store of Windows           [install]
    links.rs               the program of sixm:// links, the hand-over to a running launcher [install]
    start.rs               program, arguments, folder and environment of a start [install]
    handoff.rs             launch file write/read/consume, freshness
    status.rs              the launcher's view of observability.md §4 status file, read and watch
    outcome.rs             what a start came to: the rows of §9.4
    report.rs              diagnostics zip: entries, §8 caps, drop order           [install]
    privacy.rs             §8's privacy pass                                       [install]
    platform/windows.rs    ReplaceFileW/MoveFileExW, Toolhelp process probe, ACL
    platform/unix.rs       the same functions for Linux; prefix path mapping and XDG handler later
  tests/
    detect.rs  pe.rs  shadow.rs  config.rs  install.rs  manifest.rs  update.rs  handoff.rs  status.rs  report.rs
```

`data/layers/` at the repo root holds the profile files (`larp.toml`, `larp-amd.toml`,
`revictory.toml`, `victory.toml`), matching D12's precedent of data files next to `data/builds/`.

`sixm-security` gains `signature.rs` (Ed25519 verify with `ed25519-dalek`), shared with M6 resource
signing. `sixm-common` gains nothing; the launcher uses its existing logging setup and path helpers.

### 2. Public interfaces

```rust
// sixm-layers::layer
pub enum LayerId { Larp, LarpAmd, Revictory, Victory }
pub struct LayerProfile {
    pub id: LayerId,
    pub display_name: &'static str,
    pub executables: &'static [&'static str],
    pub process_names: &'static [&'static str],
    pub fingerprint: Fingerprint,
    pub mods: ModsSpec,
    pub start: StartSpec,
    pub capabilities: LayerCapabilities,
}
pub struct LayerCapabilities {
    pub mods_loader: bool,
    pub host_name_window: bool,
    pub asi_handover: bool,
    pub frame_generation: &'static [FrameGen],   // Ngx, Streamline, XessFg, FsrFg
}

// sixm-layers::profile
pub fn profile(id: LayerId) -> &'static LayerProfile;
pub fn all_profiles() -> &'static [LayerProfile];

// sixm-layers::locate
pub struct Environment {                        // all paths injected, never read from std::env inside
    pub local_appdata: PathBuf,
    pub program_files: Vec<PathBuf>,
    pub sep: char,
    pub variables: BTreeMap<String, String>,
}
pub struct ModsFolders { pub folders: Vec<PathBuf>, pub install: PathBuf }
pub fn resolve_folders(profile: &LayerProfile, root: &Path, env: &Environment)
    -> Result<ModsFolders, LocateError>;

// sixm-layers::detect
pub enum Detection {
    Identified { id: LayerId, root: PathBuf, fingerprint: FingerprintDigest },
    Ambiguous { candidates: Vec<LayerId>, root: PathBuf },
    Unknown { root: PathBuf, reason: UnknownReason },
}
pub fn detect(root: &Path, env: &Environment) -> Detection;
pub struct LayerRecord { pub id: LayerId, pub chosen: bool, pub root: PathBuf, pub exe: PathBuf,
                         pub fingerprint: String, pub mods_folder: Option<PathBuf> }
pub enum Revalidation { Unchanged, Changed { before: LayerRecord, now: Detection } }
pub fn revalidate(record: &LayerRecord, env: &Environment) -> Revalidation;
pub fn candidate_roots(env: &Environment, remembered: &[PathBuf]) -> Vec<PathBuf>;
pub fn digest(root: &Path) -> Result<FingerprintDigest, DetectError>;

// sixm-layers::config
pub const SCHEMA: u32 = 1;
pub fn migrate(text: &str) -> Result<Cow<'_, str>>;

// sixm-layers::install           (feature = "install")
pub struct Download { pub path: PathBuf, pub version: Version, pub sha256: FileDigest }
pub struct Installed { pub path: PathBuf, pub version: Version, pub sha256: FileDigest }
pub struct InstallPlan { pub target: PathBuf, pub staged: PathBuf, pub backup: PathBuf }
impl InstallPlan { pub fn new(folders: &ModsFolders) -> Self; }
pub fn install(plan: &InstallPlan, download: &Download) -> Result<Installed, Error>;
pub fn revert(plan: &InstallPlan) -> Result<(), Error>;
pub fn uninstall(plan: &InstallPlan, installed: &[FileDigest]) -> Result<Removed, Error>;

// sixm-layers::shadow
pub struct Shadowing { pub path: PathBuf, pub version: Option<Version>, pub wins: bool, pub is_ours: bool }
pub fn scan(folders: &ModsFolders, installed: &[FileDigest]) -> Result<Vec<Shadowing>, Error>;
pub fn blocking<'a>(copies: &'a [Shadowing], folders: &ModsFolders) -> Option<&'a Shadowing>;

// sixm-layers::manifest
pub struct Manifest { pub schema: u32, pub channel: Channel, pub sequence: u64,
                      pub published: OffsetDateTime, pub expires_at: OffsetDateTime,
                      pub notes_url: Option<String>, pub client: Artifact,
                      pub cef: Option<Artifact>, pub launcher: LauncherRelease }
pub struct ReleaseKeyCert { pub root: KeyId, pub key: [u8; 32], pub validity: Validity }
pub struct ManifestSignature { pub certificate: ReleaseKeyCert, pub by_root: [u8; 64],
                               pub by_release_key: [u8; 64] }   // the `.sig` file
pub struct Artifact { pub version: Version, pub file: String, pub sha256: Digest, pub size: u64,
                      pub min_layer: Option<String> }
pub enum Channel { Stable, Beta }
// TRUST_ANCHORS pins ROOT keys only (ADR-0027); release keys arrive by certificate, never pinned.
pub struct TrustAnchor { pub key: [u8; 32], pub retires_after: Option<Version> }
pub struct Request<'a> { pub channel: Channel, pub own: &'a Version, pub now: SystemTime,
                         pub last: Option<Accepted> }          // sequence and hash
pub fn verify(bytes: &[u8], signature: &[u8], anchors: &[TrustAnchor], revoked: &[[u8; 32]],
              request: &Request<'_>) -> Result<Manifest, ManifestError>;

// sixm-layers::revocation
pub struct Revocations { pub root: KeyId, pub keys: Vec<[u8; 32]> }    // `revoked.sig`
impl Revocations {
    pub fn verify(file: &[u8], anchors: &[TrustAnchor], own: &Version) -> Result<Self, ManifestError>;
}

// sixm-layers::update            (feature = "install")
pub trait UpdateSource {                        // injected: http in the app, files in tests
    fn open(&self, channel: Channel, name: &str) -> io::Result<Body>;   // a length and a reader
}
pub fn fetch_manifest(source: &dyn UpdateSource, anchors: &[TrustAnchor], revoked: &Path,
                      request: &Request<'_>) -> Result<(Manifest, Accepted), Error>;
pub enum Step { Launcher, Client, Cef }
pub struct Present { pub client: Option<FileDigest>, pub cef: Option<Version>, pub needs_cef: bool }
pub fn plan_update(present: &Present, manifest: &Manifest, own: &Version) -> Vec<Step>;
pub fn download(source: &dyn UpdateSource, channel: Channel, remote: Remote<'_>, into: &Path,
                progress: &mut dyn FnMut(u64) -> bool) -> Result<PathBuf, Error>;

// sixm-layers::cef               (feature = "install")
pub fn install(archive: &Path, artifact: &Artifact, build: &Version, root: &Path)
    -> Result<PathBuf, Error>;
pub fn is_whole(root: &Path, version: &Version) -> bool;
pub fn remove_others(root: &Path, keep: Option<&Version>);
impl CefStatus { pub fn read(data: &Path) -> Option<Self>; }

// sixm-layers::process           (feature = "install")
pub trait ProcessProbe { fn running(&self, exe_name: &str, root: &Path) -> io::Result<Option<u32>>; }
pub fn require_closed(probe: &dyn ProcessProbe, profile: &LayerProfile, root: &Path) -> Result<(), Error>;
impl Instance { pub fn acquire(folder: &Path) -> io::Result<Option<Instance>>; }

// sixm-layers::handoff
pub struct LaunchRequest { pub nonce: Uuid, pub created_at: SystemTime, pub target: ConnectTarget,
                           pub ticket: Option<JoinTicket>,   // None for a guest; never a token
                           pub channel: Channel, pub launcher: Version, pub origin: ConnectOrigin }
pub fn write_pending(request: &LaunchRequest, dir: &Path) -> Result<PathBuf, HandoffError>;
pub fn consume(dir: &Path, now: SystemTime) -> Result<Option<LaunchRequest>, HandoffError>;

// sixm-layers::status            observability.md §4 owns the file; this is the launcher's view
pub struct Status { pub schema: u32, pub phase: Phase, pub loader_state: LoaderState, pub pid: u32,
                    pub written_unix_ms: u64, pub dll_path: PathBuf, pub dll_version: Version,
                    pub commit: String, pub host_profile: String,
                    pub game_build: Option<GameBuild>, pub protocol_version: u16,
                    pub launch_nonce: Option<Uuid>, pub server_address: Option<String>,
                    pub server_state: ServerState, pub last_error: Option<ClientError> }
pub fn read(path: &Path) -> Result<Option<Status>, ReadError>;
pub fn watch(path: &Path, sink: impl Fn(Status)) -> WatchHandle;

// sixm-layers::outcome
pub fn outcome(launch: &Launch<'_>, status: Option<&Status>) -> Outcome;

// sixm-layers::report            (feature = "install")
pub struct ReportRequest { pub data_dir: PathBuf, pub launch: Option<PathBuf>, pub layer_logs: Vec<PathBuf>,
                           pub machine: String, pub include_dumps: bool, pub include_recording: bool }
pub struct Caps { pub total_bytes: u64, pub per_text_bytes: u64 }
pub const CAPS: Caps;                    // 100 MB total and its drop order: observability.md §8
pub fn collect(request: &ReportRequest, now: SystemTime, caps: Caps) -> Report;
impl Report { pub fn entries(&self) -> &[Entry]; pub fn size(&self) -> u64;
              pub fn write(&self, folders: &[PathBuf]) -> Result<PathBuf, Error>; }

// sixm-security::signature
pub fn verify_detached(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool;
```

### 3. Data

Update manifest, `channels/stable/manifest.toml` (signature in `manifest.toml.sig`, detached over
these exact bytes):

```toml
schema = 1
channel = "stable"
sequence = 42
published = "2026-02-14T09:00:00Z"
expires_at = "2026-03-16T09:00:00Z"
notes_url = "https://github.com/CodexisPhantom/sixm/releases/tag/v0.1.0"

[client]
version = "0.1.0"
file = "sixm-client-0.1.0.dll"
sha256 = "b1c0e3f0f5f4a1d2c3b4a5968778695a4b3c2d1e0f9a8b7c6d5e4f3a2b1c0d9e"
size = 4812800
min_layer = "larp/1.1.0"
tested_layers = ["larp/1.1.11", "larp-amd/4.6.1", "revictory/3.7"]

[cef]
version = "158.0.7+3"
file = "sixm-cef-158.0.7+3.zip"
sha256 = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0"
size = 139289798

[pengvin]
version = "0.1.0"
min_layer = "pengvin/0.3.2"
tested_layers = ["pengvin/0.3.2"]
library = { file = "sixm-pengvin-0.1.0.so", sha256 = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f809", size = 4915200 }
helper = { file = "sixm-pengvin-0.1.0.helper", sha256 = "2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8091a", size = 2097152 }
mod = { file = "sixm-pengvin-0.1.0.toml", sha256 = "3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8091a2b", size = 128 }

[launcher]
min_version = "0.1.0"

[[launcher.platform]]
target = "x86_64-pc-windows-msvc"
file = "sixm-launcher-0.1.0-windows-x64.exe"
sha256 = "9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b"
size = 9437184

[[launcher.platform]]
target = "x86_64-unknown-linux-gnu"
file = "sixm-launcher-0.1.0-linux-x64"
sha256 = "5f4e3d2c1b0a99887766554433221100ffeeddccbbaa99887766554433221100"
size = 11010048
```

Launcher config: `%LOCALAPPDATA%\SixM\config.toml`, the install-root config file that
[`ui.md`](ui.md) also uses for its `[ui]` section (TOML per D16, user-editable). Sections below belong
to the launcher; the launcher rewrites only the keys it owns and preserves every other section and
unknown key, because the client's settings live in the same file. A file it cannot read stays as it is:
the launcher then runs with the defaults and saves nothing.

```toml
schema = 1
channel = "stable"

[game]
exe = 'D:\Games\GTA VI\game_scarlett_master.exe'    # {game_exe} of the start arguments (§9.1)

[layer]
id = "larp"
chosen = false                  # true once the user resolved an ambiguous detection
root = 'C:\Games\larp'
exe = 'larp.exe'
fingerprint = "sha256:0d1f3a…"  # digest taken when the layer was picked
data_dir = 'C:\Users\ana\AppData\Local\larp'

[install]
mods_folder = 'C:\Users\ana\AppData\Local\larp\mods'
client_version = "0.1.0"
client_sha256 = "b1c0e3f0…"

[cef]
installed = false
version = ""

[connect]
last = "play.example.net:30120"
recent = ["play.example.net:30120"]    # the newest first, 12 at most
# Public keys from the list of the services, for a ticket when the player goes there from Home. Only for
# servers in `recent` and `favorites`.
keys = { "play.example.net:30120" = "<32 B, base64url>" }

[favorites]
servers = ["play.example.net:30120", "192.0.2.10:30120"]

[updates]
auto_check_on_start = true
last_check = "2026-02-14T09:03:11Z"
last_sequence_stable = 42       # per channel; the anti-rollback floor of §7.1
last_sequence_beta = 0
manifest_sha256_stable = "4be1…"  # of that manifest: a second one with the same number is refused
manifest_sha256_beta = ""

[report]
include_dumps = true
include_layer_log = true

[services]
base_url = ""                   # other services than the ones of this build; the launcher only reads it
```

Status file: `%LOCALAPPDATA%\SixM\status\sixm-client.json`, one file, replaced atomically, and deleted
by the launcher before it starts the game. [`observability.md`](observability.md) §4 owns it: the
schema, the `phase` vocabulary (`loading`, `image_found`, `game_api_ready`, `in_game`,
`shutting_down`), `loader_state` (`initialising`, `initialised`, `inert_second_instance`,
`unsupported_build`, `image_not_found`), and the fields the DLL writes. The launcher adds nothing to
the file. The four fields this document needs from it, which §4 already leaves room for:

| Field | Type | Meaning here |
|---|---|---|
| `launch_nonce` | string, uuid | echoes the launch file's nonce; delete-before-start is the primary correlation, this is the second check |
| `server_address` | string or null | the address the client was told to reach, taken from the launch file |
| `server_state` | `none`, `connecting`, `connected`, `refused` | the connection state the launcher shows |
| `last_error` | `{ code, message, fingerprint? }` or null | the failure the launcher renders, including a protocol rejection reason or `ticket_expired` (§9.2) |

A rejected protocol version is not a `loader_state`: it arrives as `server_state = refused` with the
server's reason in `last_error`. This document introduces no second state vocabulary, so the
launcher's UI is a mapping from `(phase, loader_state, server_state)` to one screen.

The DLL rewrites the file on a `phase` or `loader_state` change and at most every 250 ms, never per
frame (D15). `last_error` carries `{ code, message, resource: Option<String> }`, so D12's refusal is
`loader_state = unsupported_build` with `last_error.code = "unknown-build"` and the identity it found.

The codes of the connection, from `sixm-client-core::visit`: `protocol-mismatch`, `server-full`,
`build-mismatch`, `not-authenticated`, `banned` and `refused` have the message of the server;
`no-answer`, `unknown-host`, `connection-lost` and `ended` are about the way there;
`new-server` has the key of a server nobody has confirmed yet in `fingerprint`, and the client waits
until that key is in `servers.txt` ([security.md](security.md) §7.3); `changed-server` (another key
than the one in that file) and `known-servers` (the file cannot be read) are final. With
`ticket_expired` the client waits for a launch file with the same nonce. A launch file that
is refused is `stale-launch` or `bad-launch-file`, with `server_state = none`.

Launch file, `%LOCALAPPDATA%\SixM\launch\pending.json`:

```json
{
  "schema": 1,
  "nonce": "9f2c4b1e-0d3a-4c77-8a1e-5b6f7c8d9e0f",
  "created_at": "2026-02-14T09:07:02Z",
  "launcher": { "version": "0.1.0", "pid": 19044 },
  "channel": "stable",
  "origin": "uri",
  "target": { "address": "play.example.net:30120" },
  "ticket": "<163 B, base64url; absent for a server that is not from the list>"
}
```

`origin` is `uri | field | browser | last`. `sixm-layers::handoff` renames the file to
`pending.used.json` when it consumes it. The file carries an address and a join ticket — never an
account or session token, so a leaked file costs one single-use 60 s ticket and nothing else.

Layer profile, `data/layers/larp.toml` (schema 1):

```toml
schema = 1
id = "larp"
display_name = "larp"
source = "https://github.com/larpcity/larp"

[executables]
names = ["larp.exe"]
process_names = ["larp.exe"]
dirs = ["bin"]

[fingerprint]
# Evidence only; scoring needs one unique match, else the launcher asks.
version_resource = "absent"
files_any = ["controls.example.ini", "LICENSE.txt"]
files_none = ["launcher.cmd"]
dirs_any = ["bin"]

[mods]
folders = [
  { kind = "root",        suffix = "mods" },
  { kind = "exe_dir",     suffix = "mods" },
  { kind = "local_appdata", suffix = "larp/mods" },
]
install_folder = { kind = "local_appdata", suffix = "larp/mods" }
disable_env = { name = "LARP_NO_MODS", value = "1" }
loader_log = "play.log"

[start]
args = ["run", "{game_exe}", "--execute"]   # observed in spike 11
cwd = "root"

[capabilities]
mods_loader = true
host_name_window = true

[support]
state = "supported"
```

`[start].launch_env`, `[capabilities].asi_handover` and `frame_generation` described in the
implementation plan §2 are M5-planned fields, not part of schema 1 yet; `parse_profile` rejects them
until the schema adds them.

`victory.toml` describes only the inspected `victory.exe` (`victory 0.6.0` / ReVIctory v0.6.0;
V1.3/V1.4 `victory-amd.exe` is `to measure`) and carries `[start] args = []`,
`[capabilities] mods_loader = false` and `[support] state = "unsupported"` with
`reason = "spike 11: no loader in the inspected victory.exe (victory 0.6.0 / ReVIctory v0.6.0);
V1.3/V1.4 victory-amd.exe not inspected (to measure; R12 carried to M10-004)"`. ReVictory's
`folders` use `kind = "exe_dir_parent"` for its first folder (`<exe-dir>\..\mods`).

### 4. Flows

**First install.** 1) First run: no config → scan `candidate_roots`. 2) Fingerprint each candidate;
show the matching one, or ask if ambiguous, or show "unknown layer" with the folder tree and a link.
3) From the chosen root, resolve `ModsFolders`; create the install
folder if it is missing, with those above it (a per-user folder, not a layer file). 4) Fetch and
verify the manifest; pick `[client]`. 5) Shadow scan; on a winning stale copy, block and offer
removal. 6) Download, verify hash, atomic install with `.old` backup. 7) Persist config. Failure
cases: no network (offer "continue offline, install later": Play stays disabled), unwritable install
folder (path + reason), manifest signature failure (hard stop, report an error code the user can
quote), hash mismatch (abort, keep `.old`).

**Update while the game runs.** 1) Start: manifest shows a newer `[client]`. 2) `ProcessProbe` finds
`larp.exe` with the layer root → Home shows "update available, close larp.exe to install". 3) The
user closes the game; a 1 s poll (initial, tune in M5) flips the button to enabled. 4) Install
performs the atomic replace; a lock error falls back to the retry-and-report path. 5) The status file
of the next start confirms the new version. Never: kill the process, install into a `mods` folder of
a second profile the user is not using, or drop a `.part` file that a running loader could pick up.

**Stale DLL shadowing.** 1) Pre-spawn scan finds `<root>\mods\sixm-client.dll`, version 0.0.9. 2) The
dialog names the path, the version, the folder order and the copy that will load. 3) Confirm →
delete that one file (it passes the SixM identity check), rescan, continue. Cancel → Play stays
disabled. 4) A renamed duplicate is caught after start: the DLL's mutex makes it inert, the status
file shows one DLL, and the log shows the second. 5) A wrong-version DLL that still wins fails at
handshake with the protocol error, which is loud.

**Unknown layer.** 1) The user picks a folder with the inspected `victory.exe` (`victory 0.6.0` /
ReVIctory v0.6.0), the only VIctory executable the shipped profile names. 2) Detection returns
`Identified(Victory)`, whose profile is `unsupported`. 3) The window explains that this VIctory
release has no mods loader we can use, cites spike 11, links the layer source, and offers to pick
another folder or to export a report. No install is attempted, no DLL is copied anywhere, no
injection is offered. 4) If the fingerprint matches nothing — including the uninspected V1.3/V1.4
`victory-amd.exe` build (`to measure`; R12 carried to M10-004) — the window lists what it looked for
and asks the user to report the layer (the diagnostics zip includes the tree).

**Direct connect.** 1) `sixm://play.example.net:30120` arrives (URL handler or field or M8 browser)
→ parse strictly with the default port from `sixm-proto` (§9.3); for a URI, show the target on the
Connect screen and wait for the user's Connect press — no ticket request before that. 2) Layer
ready and DLL installed and not shadowed.
3) Request the join ticket from the services, write `pending.json` (address + ticket), set
`SIXM_LAUNCH`, spawn the layer. 4) Watch the status file; show
`phase` moving through `loading → image_found → game_api_ready → in_game`, with `server_state`
`connecting → connected`. 5) On `server_state = refused`, show `last_error`; on `loader_state` other
than `initialised`, show the matching diagnostic (§9.4); on no status file and a dead process, show
the "did not load" diagnostics. 6) A second URI while a game is running is queued: the launcher
offers to restart the game, never starts two game processes silently.

**Crash-dump export.** 1) The user hits Export diagnostics, or a `loader_state` failure offers it.
2) Build the request: which of observability §8's entries exist on this machine, whether the launch
file exists, and whether dumps are included. 3) Show the contents and the size before writing, as §8
requires. 4) Assemble, run §8's privacy pass, and reveal the zip. 5) Failure (disk full, a log locked
by the running game): retry once with the locked file skipped, then list what was skipped. A running
game's log is appended, not locked, so a partial tail is expected.

**Self-update.** 1) The manifest lists a newer launcher build for this target triple. 2) Download the
platform artifact, verify. 3) Stage, spawn `--apply-update`, exit. 4) The helper waits, replaces,
restarts, deletes the staged file. 5) Any failure: `last-error.txt`, restart the old binary, and Home
shows "update failed" with the path to the staged file.

### 5. Work order

Each step is one or two issues of size S or M, mapped to its milestone.

| # | Step | Milestone | Size | Tests |
|---|---|---|---|---|
| 1 | `sixm-layers` skeleton, `data/layers/*.toml` schema, embedded plus override loading, `LayerProfile` | M5 | S | unit: parse every shipped profile; unknown field rejected; override wins |
| 2 | `locate.rs`: `Environment` → `ModsFolders`, install folder, data folders, exe candidates | M5 | S | unit: three folder orders per profile; missing `LOCALAPPDATA`; Windows and Linux separators |
| 3 | `detect.rs`: fingerprint scoring, ambiguity rule, candidate roots, bounded scan | M5 | M | unit: larp vs larp-amd on fixture trees; ties → `Ambiguous`; empty root → `Unknown` |
| 4 | Launcher config: the serde struct and load/save in `apps/launcher`, schema migration in `sixm-layers::config`, fingerprint revalidation in `detect.rs` | M5 | S | unit: round-trip; schema bump; changed fingerprint triggers redetect |
| 5 | `install.rs`: `.part` staging, hash verify, `ReplaceFileW`/`MoveFileExW`, `.old` rollback, uninstall | M5 | M | integration on a temp dir: install, reinstall, rollback, uninstall; locked target simulated by an open handle |
| 6 | `process.rs`: `ProcessProbe`, layer-running gate, single instance | M5 | S | unit with a fake probe; manual: install blocked while the game runs |
| 7 | `shadow.rs`: three-folder scan, identity check, `wins` decision | M5 | S | unit: fixture with copies in each folder; renamed copy not matched by name |
| 8 | `manifest.rs` + `sixm-security::signature`: schema, channel rules, root trust anchors, anti-rollback (`sequence`, `expires_at`); the root → release-key chain; its revocation list is M8-018 | M5 | M | unit: valid, bad signature, unknown root `key_id`, wrong channel, lower `sequence`, expired manifest; fixtures generated in `tests/` |
| 9 | `update.rs`: `UpdateSource`, HTTP implementation, download, size and hash checks, staging, CEF bundle download/verify/unpack (§8) | M5 | M | integration against a local file source; truncated body; wrong hash; hostile archive paths; swapped staged file |
| 10 | `handoff.rs` + `status.rs`: launch write/consume, status read/watch, nonce correlation | M5 | M | unit: freshness window, consumed file, mismatch nonce; integration with a fixture status writer |
| 11 | Start the game: profile argv, cwd, env, spawn, exit watch, "did not load" diagnostics | M5 | M | unit: argv assembly per profile; manual: larp, larp-amd, ReVictory start and load the DLL |
| 12 | `update_apply.rs`: `--apply-update` helper, wait-pid, replace, restart, error file | M5 | M | integration: two throwaway binaries in a temp dir replace each other |
| 13 | `report.rs`: entry enumeration, §8 caps and drop order, privacy pass, zip assembly | M5 | M | unit: missing entries listed; drop order honoured; redaction count reported |
| 14 | Slint shell: window, router, Home, Progress, Error dialog | M5 | M | manual: states render with fixture status; no policy in the screen layer |
| 15 | Slint Layer setup, Settings, Connect, Diagnostics screens wired to `sixm-layers` | M5 | M | manual: ambiguous layer question, channel switch, address validation, shadow listing |
| 16 | `sixm://` handler: `HKCU` registration, argument parsing, single-instance forwarding | M5 | S | unit: URI parser (host, host:port, `[v6]:port`, malformed); manual: browser link starts the launcher |
| 17 | Version summary on Home: launcher, DLL, layer, build from the status file | M5 | S | unit: mismatch matrix renders the right state |
| 18 | Server browser data model, master-list fetch, rows and filters | M8 | M | unit: paging, filters, offline master list; see [`services.md`](services.md) |
| 19 | Account login and token storage in the launcher; join ticket request for a direct connect | M8 | M | unit: the token never reaches a log or a report; the launch file carries the ticket, never the account or session token |
| 20 | Launch a server from a browser row (same `ConnectTarget` path) | M8 | S | integration: browser row and URI produce identical launch files |
| 21 | Linux launcher build: prefix path mapping, Proton release detection, start via the release scripts | M10 | M | manual on Linux: detect, install into the prefix, start, status file; depends on spike 12 |
| 22 | VIctory profile and start path once spike 11 answers | M10 | M | manual: detect and start the released build; profile data only |
| 23 | `sixm://` on Linux through an XDG `.desktop` entry | M10 | S | manual: link opens the launcher |

No hot-path benchmark: the launcher has no per-frame work. Its measurable budgets are startup
(≤ 1 s to an interactive window) and RSS (≤ 80 MB), both measured in step 14 and owned by
[`performance.md`](performance.md)'s "Launcher (outside D15)" table; §13 keeps the derivations.

### 6. Tests

- Unit tests next to the code in every module above, using fixture directory trees written into a
  temp dir; no test touches `%LOCALAPPDATA%` of the machine.
- `crates/adapters/layers/tests/` covers the cross-module behaviour: detect → resolve → plan →
  install → shadow → status, in one integration test per flow in §4.
- Signature fixtures are generated in the test from a throwaway key pair; the production anchors are
  never used in a test.
- The `install` feature gate is tested twice in CI: `cargo test -p sixm-layers` (host side, no
  `install`) and `cargo test -p sixm-layers --features install` (launcher side), so the DLL never
  links install code.
- Manual in-game checks, recorded in the M5 exit note: larp install and start; larp-amd install and
  start; ReVictory install and start; VIctory refused; a stale copy in `<root>\mods` blocks Play; an
  update while the game runs; a diagnostics zip from a crash.

### 7. Spike dependencies

| Spike | Question | If the answer changes |
|---|---|---|
| M1 spike 1 | does a Rust DLL loaded from `%LOCALAPPDATA%\larp\mods` run, log and dump | confirms D2's install folder and the log and dump locations the diagnostics zip enumerates (§10) |
| M1 spike 11 | argv per release, fingerprint evidence, VIctory mods path | `[start].args`, `[fingerprint]` and `victory.toml` change; profile data only, no code (steps 1, 3, 11, 22) |
| M1 spike 12 | Proton: env pass-through, prefix paths, `%LOCALAPPDATA%` inside the prefix | `SIXM_LAUNCH` becomes optional (fixed-path fallback only); `locate.rs` prefix mapping changes (steps 2, 21) |
| M1 spike 2 | build identity | the status file's `build` block is only as good as the identity hash (step 10) |
| M1 spike 8 | CEF in the game | bundle layout, version pinning and the size cap in the manifest (step 8) |
| M1 spike 6 | outbound QUIC from the DLL | if a launcher relay is needed, the launch payload's target becomes loopback and `handoff.rs` grows a relay address (step 10) |

## Open questions

1. **Resolved (spike 11, 2026-12-19):** the exact argv that runs the mods loader is `run
   <game_scarlett_master.exe> --execute` on larp, larp-amd and ReVictory; without `--execute` none
   of them loads mods. `data/layers/*.toml` `[start].args` carries
   `["run", "{game_exe}", "--execute"]`.
2. **Resolved (spike 11, 2026-12-19):** larp and larp-amd are told apart uniquely by the release
   file set (`controls.example.ini`/`LICENSE.txt` versus `launcher.cmd`/`bindings.ini`). Neither
   release embeds a version resource and neither ships `winmm.dll`; the fingerprint verdict is
   unique match, recorded in §4.
3. **Resolved (spike 11, 2026-12-19):** ReVictory's CLI `run <game> --execute` suffices; the
   launcher does not need to drive its launcher window.
4. **Partially resolved (spike 11, 2026-12-19):** the inspected released `victory.exe` (`victory
   0.6.0` / ReVIctory v0.6.0) has no mods loader and no `mods` path; that release is detected and
   stays unsupported. The released V1.3/V1.4 build (`victory-amd.exe`) was not available/inspected,
   so its executable, mods folders and loader are `to measure`; R12 is carried to M10-004 rather than
   closed for that build.
5. **Do environment variables reach the Windows process under the Proton wrapper scripts**, and does
   the launcher know the prefix path the release uses? Spike 12. Blocks step 21 and decides whether
   `SIXM_LAUNCH` is usable on Linux.
6. **Where `%LOCALAPPDATA%` points inside the Proton prefix** for the larp release, and whether a
   per-prefix `SixM` folder is correct or the launcher should use a host-side folder. Spike 12.
7. Update signing key: resolved by [ADR-0027](decisions/0027-release-signing.md) (offline root key, CI release
   key behind a protected environment, launcher pins only the root; §7.1 states the chain,
   anti-rollback and certificate-expiry behaviour, M5-005 implements it and M8-018 added revocation).
8. Removing a shadowing copy: resolved, allowed only on explicit confirmation and only for a proven SixM DLL (the single documented exception to D2, listed under R5 in [risks.md](risks.md)).
9. **Resolved (spike 11, 2026-12-19):** no uninstall registry key exists for larp, larp-amd,
    ReVictory, VIctory or SixM under HKCU/HKLM; the design does not read the registry.
10. **Launcher packaging and self-update on Linux: resolved (M10-008).** A tarball with an install
    script for one user, and the launcher replaces its own binary: no root, no FUSE, and the signed
    update works as on Windows ([ADR-0011](decisions/0011-delivery-launcher.md)).
11. Default server port: resolved, `sixm_proto::DEFAULT_PORT = 30210` (initial; chosen not to clash with a FiveM server on 30120 on the same host), owned by [networking.md](networking.md).
12. Launch file read side: resolved, `sixm-host` consumes it through `sixm-layers::handoff` at start-up (after logging, on the worker thread) and passes the `ConnectTarget` to `sixm-client-core::connect`; issue M5-019 implements it, and [game-adapter.md](game-adapter.md) §3 places it in the process (§9.2).
13. **The address of the update server.** Nothing depends on it but the release build, which sets
    `SIXM_UPDATE_URL` (§7.3). Choose it before the first release. The same goes for the services and
    `SIXM_SERVICES_URL`: `https://`, or this machine for a test. Without it there is no list of servers.
14. One `config.toml` shared by launcher and client: resolved, kept as one file with per-section ownership.
