# Windows clippy job for `x86_64-pc-windows-msvc`

> **Superseded.** The `windows-clippy` job was removed: it ran on a Windows runner, where `check (windows)`
> already runs the same `cargo clippy` on an `x86_64-pc-windows-msvc` host. Kept as the record of why
> cross-linting from Linux was tried and dropped.

- Milestone: M0 — Foundation
- Labels: owner/dev-a, area/ci, type/chore, platform/windows
- Size: S
- Depends on: none
- Budget: none

## Context

The client DLL is always a Windows target (D13,
[decisions/0013-platforms.md](../decisions/0013-platforms.md)). CI currently lints the host target
only: the `check` job runs `cargo clippy --workspace --all-targets -- -D warnings` on a
`ubuntu-latest`/`windows-latest` matrix, and on the Windows leg the host target happens to equal the
MSVC target, so nothing lints the workspace *for* `x86_64-pc-windows-msvc` from the cheap Linux leg.
The M0 exit criterion is "CI green on Windows and Linux (fmt, clippy `-D warnings`, build, test,
layering)" ([milestones.md](../milestones.md#m0--foundation)).

`rust-toolchain.toml` already declares `targets = ["x86_64-pc-windows-msvc"]`, so `rustup show` installs
it on every runner and no extra install step is needed.

## Scope

- `.github/workflows/ci.yml`: a `windows-clippy` job on `ubuntu-latest` running
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`, after
  `rustup show` and the existing cache step, with the same `submodules: false` checkout as the other
  jobs.
- `.github/workflows/ci.yml`: keep the existing matrix leg for build and test; do not duplicate them in
  the new job.

## Out of scope

- Cross-linking or cross-testing for Windows: clippy checks, it does not link.
- Installing the MSVC toolchain or `link.exe` on a Linux runner.
- `cargo test --target x86_64-pc-windows-msvc`, which needs a Windows runner and belongs to the
  existing matrix leg.
- Dependency policy checks: `cargo deny` and `cargo audit` are
  [M0-011](M0-011-supply-chain-cargo-deny-and-cargo-audit.md)
  ([ADR-0029](../decisions/0029-supply-chain.md)), not this issue.
- The benches job (M0-004).

## Acceptance criteria

- The `windows-clippy` job is green on the pull request, and its log quotes the target:
  `cargo clippy ... --target x86_64-pc-windows-msvc -- -D warnings`.
- `rustup target list --installed` appears in the job log and already contains
  `x86_64-pc-windows-msvc` without an extra `rustup target add` step, proving `rust-toolchain.toml`
  is enough.
- The job can fail: on a throwaway branch, adding `#[cfg(windows)] fn probe() { let unused = 1; }` to
  `apps/client/src/lib.rs` turns the job red while the Linux leg stays green. The red run is linked in
  the pull request and the change reverted.
- `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` passes in a
  Linux checkout, so the job mirrors a command a contributor can run.
- Total workflow wall time grows by less than the Windows matrix leg: the new job is cached and its
  duration is quoted in the pull request.

## Notes / references

- Open question: cross-linting to `msvc` from Linux is check-only and works for pure Rust code, but a
  build script that needs the MSVC toolchain would break it. The fallback is the identical command on
  `windows-latest`; decide after the first red run.
- Crates that only exist inside the game process start with `#![cfg(windows)]`
  ([00-context.md](../../bootstrap/00-context.md#53-conventions-inside-every-crate) rule 5), which
  compiles to nothing on Linux. This job therefore does not replace the Windows matrix leg; it adds a
  cheap, cached lint over the Windows code paths.
- Existing state: `.github/workflows/ci.yml` has `check` (matrix over `ubuntu-latest` and
  `windows-latest`) and `layering` (Ubuntu); `rust-toolchain.toml` pins 1.98.1 with `rustfmt`, `clippy`
  and the MSVC target.
