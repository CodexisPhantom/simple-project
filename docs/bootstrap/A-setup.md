# SixM — Session A: workspace setup and third-party digest

> Paste this into a fresh agent session at the repository root (`sixm/`).
> No feature code is written in this session.

## 0. Role and inputs

You are the lead architect of SixM. Read `docs/bootstrap/00-context.md` first, in full. It holds
the locked decisions (D1–D18), risks (R1–R9), the crate map and the crate rules. This session has
two outputs:

1. A Rust workspace skeleton with tooling and CI.
2. `docs/plan/research/third-party.md`: a digest of the submodules, with citations, that sessions
   B and C read instead of re-reading `third_party/`.

## 1. Prepare

1. Run `git submodule update --init` (local only; CI never checks out submodules).
2. Create a branch `bootstrap/setup` from `dev`. Do not push.

## 2. Workspace skeleton

1. Replace the placeholder root package (`Cargo.toml` + `src/main.rs`) with a virtual workspace:
   `resolver = "3"`, edition 2024, a shared `[workspace.package]` (license `PolyForm-Noncommercial-1.0.0`,
   repository, rust-version), and shared `[workspace.lints]` modeled on
   `third_party/larp/Cargo.toml`: `unsafe_op_in_unsafe_fn = "deny"`, `unused_must_use = "deny"`,
   clippy `all = "warn"`. Each crate sets `lints.workspace = true`.
2. Create the tree from `00-context.md` §5.1: **only the entries with no milestone tag**, plus
   `xtask/`. Follow the §5.3 conventions exactly. Each crate gets a `Cargo.toml` and a
   `lib.rs`/`main.rs` with the four-heading `//!` doc (*Owns*, *Must not*, *Depends on*, *Entry
   points*), and an `error.rs` only once it has errors. Add no other code and no dependencies,
   except what `xtask` needs.
   - `sixm-client` is a `cdylib`.
   - `sixm-client`, `sixm-host` and `sixm-gta6` start with `#![cfg(windows)]` (D13).
   - Every crate under `crates/core/` has `#![forbid(unsafe_code)]`.
   - Add `clippy::undocumented_unsafe_blocks = "deny"` to `[workspace.lints]`, and an empty
     `[workspace.dependencies]` table.
   - Do not create crates for later milestones. Do not create `wit/` yet.
3. Create the directory `data/builds/` with a `README.md` stating that the format is defined in
   M2. No build data yet.
4. Add these files:
   - `rust-toolchain.toml`: pin the current stable version, add the `x86_64-pc-windows-msvc` target.
   - `rustfmt.toml` and `.editorconfig`.
   - `LICENSE`: the PolyForm Noncommercial 1.0.0 text ([ADR-0040](../plan/decisions/0040-noncommercial-license.md)).
   - `THIRD_PARTY_NOTICES.md`: an empty table (source, path, license, commit).
   - `README.md`: a one-screen overview, linking to `docs/plan/`.
   - `CONTRIBUTING.md`: short; covers branches, commits, the issue template and running CI locally.
5. `xtask`: add `cargo xtask layering` as described in `00-context.md` §5.4 rule 1: classify each
   crate by its path (`apps/`, `crates/core/`, `crates/adapters/`), with no hand-kept list.
   Add unit tests with fake metadata graphs: a core-to-adapter dependency fails, a crate outside
   the known folders fails, a valid graph passes. Add a `cargo` alias so `cargo xtask` works.
6. `.gitignore`: keep the existing entries and add `target/`.
7. `.github/workflows/ci.yml`:
   - Run on `windows-latest` and `ubuntu-latest`: fmt check, clippy with `-D warnings`, build, test.
   - Run `cargo xtask layering` on `ubuntu-latest`.
   - Cache with `Swatinem/rust-cache`. No submodule checkout.

## 3. Third-party digest

Write `docs/plan/research/third-party.md`. Use one subagent per submodule, in parallel. Each
subagent's brief contains the submodule path, the questions below and the return format: facts
with `path:line` citations, then unknowns. Integrate the answers yourself. Sections:

- **larp**: overview of the crates; the mods loader (`apps/larp/src/mods.rs`): load order, timing
  relative to D3D12 device creation, threads; environment variables
  (`docs/environment-variables.md`); the network sandbox (`crates/larp-hle/src/modules/net.rs`,
  `xnetworking.rs`) and what it means for a mod DLL (R3); the present path and frame-generation
  hooks in `crates/larp-gpu` (R1); Proton release notes (R6).
- **larp-amd, ReVictory-RDNA3, victory-bogdy**: how each differs from larp (mods path, process
  name, settings, present path). Answer "do they load DLLs from a mods folder, and from where?"
  with evidence, or mark it unknown.
- **vicehook**: `README.md`, `src/core.h`, `src/core.cpp` (game image discovery by PDB name, native
  table scan, script thread election, tick, plugin loading), `sdk/inc/main.h`, `sdk/inc/types.h`
  (16-byte cells), `docs/SPAWNING.md` (R2). Note what we can port to Rust and what is unclear.
- **Kerosene**: `src/ENGINE.md` (layering: features, engine interface, hook adapter, per-build
  data) and how it maps onto our crate rules.
- **Gotchas**: one list of surprising facts, each with a citation.
- **Open questions**: each one tagged with the risk (R1–R9) or M1 spike that will answer it.

## 4. Verify and finish

1. Run and read the output of:
   - `cargo fmt --check`
   - `cargo clippy --workspace -- -D warnings`
   - `cargo build --workspace`
   - `cargo test --workspace`
   - `cargo xtask layering`

   If you are on Windows, also run
   `cargo clippy --workspace --target x86_64-pc-windows-msvc -- -D warnings`.
2. Commit in small coherent groups: workspace and crates; tooling and licenses; CI and xtask;
   research digest. Do not push.
3. Print: the files you created, the output of the verification commands, and the open questions
   from the digest.
