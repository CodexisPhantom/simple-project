# Game build data

One file per game build, `data/builds/<build-id>.toml` (D12), holds that build's native ids,
hashes, offsets, signatures and task tokens; the client selects the file at runtime from the PE
timestamp plus a hash of the image, and refuses to start on an unknown build.

The schema is [game-adapter.md §7](../../docs/plan/game-adapter.md#7-build-data) and
`crates/adapters/gta6/src/build_data.rs` reads it. `1794606036-7e4cf638cd8febe3.toml` is Xbox build
1.0.2.1. A value nobody measured is written `"to measure"`.

`<build-id>.models.toml` holds the `[models]` of the build: every vehicle and person by name. The client reads it
after the build file, and the server carries it.

For a new build, `cargo xtask build-id <game_scarlett_master.exe>` prints the start of its file, and
`cargo xtask build-diff <old.toml> <new.toml>` what is still missing in it.
