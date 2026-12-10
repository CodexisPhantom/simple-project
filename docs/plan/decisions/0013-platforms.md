# ADR-0013: Platforms

## Status
Accepted

## Context
Server operators use Windows and Linux; the game only runs as a Windows process (natively or
under Proton, `third_party/larp/README.md`). Source: `docs/bootstrap/00-context.md` D13, R6.

## Decision
Server and launcher: Windows and Linux. Client DLL: always `x86_64-pc-windows-msvc`; on Linux it
runs inside larp's Proton release (M1 spike 12). Game-process crates start with `#![cfg(windows)]`.

## Consequences
- The workspace builds and lints on Linux CI; Windows-only crates compile to empty there.
- Linux-only follow-ups have their own M10 issues, not platform-generic code: refresh-token
  storage (Secret Service, `0600` fallback — M10-009), central-services production packaging
  (M10-010), the operator guide (M10-011), and launcher packaging (M10-008).

## Alternatives rejected
- Native Linux client: the game is a Windows binary; nothing to hook natively.
