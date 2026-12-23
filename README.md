# SixM

A source-available multiplayer platform for GTA VI, in the spirit of FiveM: a client that runs inside
the game process, a dedicated server, and a scripting API a FiveM developer recognizes. Written in
Rust, and free for everything that is not commercial ([license](#license)).

GTA VI ships on consoles only, so the client targets the Xbox Series build 1.0.2.1 running through
a community compatibility layer. SixM reimplements what it needs in pure Rust; the layers under
`third_party/` are reference material, never a runtime dependency of SixM code.

## Layout

| Path | What lives there |
|---|---|
| `apps/` | Binaries only, thin: parse args and config, wire crates, run. |
| `crates/core/` | Game-agnostic crates: proto, net, sync, world, game api, client logic. |
| `crates/adapters/` | The only code that knows a third-party tool or the game. |
| `data/builds/` | Per-game-build data files. |
| `xtask/` | Repository tooling (`cargo xtask`). |
| `docs/` | The plan, ADRs and bootstrap notes: [`docs/plan/`](docs/plan/). The [guide for resource developers](docs/guide/resource-developer-guide.md) and the script API: [`docs/api/`](docs/api/README.md). |
| `third_party/` | Git submodules, reference only. |

The folder a crate lives in is its layer, and `cargo xtask layering` enforces the dependency
direction `apps -> adapters -> core`.

## Build and test

```sh
cargo build --workspace
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask layering
```

The toolchain is pinned in `rust-toolchain.toml`; rustup installs it on the first command. Crates
that only make sense inside the game process start with `#![cfg(windows)]`, so the workspace still
builds and lints on Linux. Do not check out `third_party/` for a build: nothing compiles against it.

## License

SixM is under the [PolyForm Noncommercial License 1.0.0](LICENSE): use, change and share it for any purpose that is
not commercial.

**For commercial use, ask the owners for a license**: [CodexisPhantom on GitHub](https://github.com/CodexisPhantom).
They also give out the license keys that a server needs for more than 8 players and for the server list. Such a key
alone does not permit commercial use.
