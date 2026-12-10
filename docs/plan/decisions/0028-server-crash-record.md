# ADR-0028: Server crash record always, no server minidump in v1

## Status
Accepted

## Context
A dedicated server fault can be a Rust panic or a native fault outside Rust code (for example
inside `mlua` or CEF). A minidump writer in the faulting process shares that process's allocator
and locks, so the dump can deadlock or corrupt the very evidence it is meant to save
([observability.md](../observability.md#36-the-other-binaries), open question 9). The client is
different: it already has a pre-created crash thread and a pre-opened dump handle ([ADR-0020](0020-fault-policy.md)).

## Decision
Not in v1: a dedicated server, bot, launcher or services binary writes a panic crash record always
(same format as the client crash record: message, location, role, build, aborted marker), and no
minidump. On Linux the operator may enable core dumps (`ulimit -c`, `core_pattern` or
`coredumpctl`); SixM ships no dumper of its own and documents that the core is the operator's
choice, not a SixM artefact. On Windows the operator may use Windows Error Reporting local dumps
the same way. Revisit only if M6 or M9 shows repeated native faults where the crash record alone
is not actionable; a future dumper then needs its own ADR.

## Consequences
- `sixm-server`, `sixm-bot`, `sixm-launcher` and `sixm-services` install the panic hook only
  (M0-010 installs it in the server and the bot; the launcher and services follow in M5 and M8).
- A native segfault leaves no SixM-written record beyond what the panic hook already flushed; the
  operator's core dump or WER dump is the evidence. Failure behaviour is fail-closed for the
  process (it dies) and start-up never fails because crash handling is absent.
- [observability.md](../observability.md#36-the-other-binaries) implements this decision; the
  client minidump path is unchanged.

## Alternatives rejected
- Server minidump in v1: shares the faulting allocator and locks, and duplicates the client
  crash-thread machinery for a process with no game code in it.
- Separate crash-writer process for the server in v1: same cost, speculative need; the client
  already covers the case where a dump is proven necessary (M1 spike 1).
- Core dumps written by SixM: the kernel or systemd owns core handling on Linux; SixM enabling
  or collecting them would surprise the operator and can contain other tenants' data on a
  shared host.
