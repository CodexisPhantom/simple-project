# Third-party notices

SixM is under the PolyForm Noncommercial License 1.0.0 and reuses code from the projects below, each reused piece recorded in
this table with the submodule commit it came from.

| Source | Path | License | Commit |
|---|---|---|---|
| Native names, ids and argument types of `data/builds/`: [GTA VI NativeDB](https://github.com/modpapi/scripthook-vi) | `third_party/vicehook/sdk/inc/natives.h` | CC BY 4.0 (`third_party/vicehook/data/LICENSE-nativedb`), a selection in another format | `10d4c35` |
| Model names and keys of `data/builds/*.models.toml`: the vehicle and ped lists of ViceMenu of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/menu/spawnlist.h` | MIT, the text in the file itself | `f1c765b7` |
| `sixm-host::image` and `sixm-gta6::identity`: how the image of the game is found among the modules, of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/src/core.cpp:105-151` | MIT | `10d4c35` |
| `sixm-gta6::scan`: the native scan of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/src/core.cpp:167-192` | MIT | `10d4c35` |
| `sixm-gta6::program` and `sixm-gta6::spawn`: the script program with its task types and strong handles, creating an entity in a task, and holding it until it is over, of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/src/spawn.cpp:48-244`, `docs/SPAWNING.md` | MIT | `10d4c35` |
| `sixm-gta6::invoker` and `sixm-gta6::cell`: the calling convention of the natives, of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/src/core.h:19-25`, `src/core.cpp:708-738`, `sdk/inc/nativeCaller.h` | MIT | `10d4c35` |
| `sixm-host::tick` and `sixm-gta6::carrier`: the detour of the carrier, the frame gate and the election of the script thread, of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/src/core.cpp:328-442` | MIT | `10d4c35` |
| `sixm-host::input`: the detours that keep keys and pads from the game, of [ViceHook](https://github.com/0x000NULL/vicehook) | `third_party/vicehook/src/input.cpp:22-34`, `:109-115` | MIT | `10d4c35` |
| `sixm-host::pengvin`: the tables of the mod interface, of the `pengvin-mod` crate of PengVIn | `crates/pengvin-mod/src/lib.rs`, `include/pengvin_mod.h` of PengVIn, only these MIT files | MIT | ABI 1.8 |

Files of other projects that are part of a program we ship:

| Source | Path | License |
|---|---|---|
| [Slint](https://slint.dev) 1.19.1 | the window of the launcher | Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0, with the `AboutSlint` mark in the settings |
| [Overpass](https://github.com/RedHatOfficial/Overpass) 4.000 | `apps/launcher/ui/fonts/` | SIL OFL 1.1 (`apps/launcher/ui/fonts/OFL.txt`) |

The license texts of these and of every dependency are in
[`THIRD_PARTY_LICENSES.txt`](THIRD_PARTY_LICENSES.txt), made by `cargo xtask licenses` and carried by every package, the
release and the launcher.
