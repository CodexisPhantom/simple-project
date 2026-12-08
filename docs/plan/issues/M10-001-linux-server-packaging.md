# Linux server packaging (tarball, systemd unit)

- Milestone: M10 — Platforms
- Labels: owner/dev-b, area/server, area/xtask, type/feature, status/provisional, platform/linux
- Size: M
- Depends on: M3-006, M6-010
- Budget: none

## Context

D13 makes the dedicated server a Windows and Linux deliverable and keeps the client DLL a Windows
target ([ADR-0013](../decisions/0013-platforms.md), [00-context.md](../../bootstrap/00-context.md)
§3). The M10 exit in [milestones.md](../milestones.md) requires that "a Linux server package runs
the D1 scenario", and no subsystem document owns packaging: [architecture.md](../architecture.md)
lists "packaging" among `xtask`'s jobs without a module tree for it.

What the package must get right is already decided elsewhere:

- Logging is `file + console` for `Role::Server`, one setup in `sixm-common`
  ([observability.md](../observability.md) §2.1), so console on stdout is the journald path, and
  rotation and retention under the server role's log dir are §2.3's.
- `server.cfg` and convars are M6-010's; the package ships an example, not a second configuration
  system.
- Config loading is M0-002's TOML with documented defaults.

This issue is packaging only. Whether the packaged binaries survive the D1 scenario is M10-005.

## Scope

- No new crate module and no logic in the binary: `apps/server/src/main.rs` parses arguments and
  runs, per the app rule in [00-context.md](../../bootstrap/00-context.md) §5.3 rule 6.
- The Linux release build and the tarball layout: `cargo build --release -p sixm-server --target
  x86_64-unknown-linux-gnu`, one archive holding the binary, the two example configs, `LICENSE`
  and an operator README. No module tree in the plan names the packaging code (Notes).
- `sixm-server.service`: `Type=simple`, unprivileged `User=`, `Restart=on-failure`,
  `StateDirectory=sixm`, `NoNewPrivileges=yes`, stdout to the journal, and `ExecStart` pointing at
  the config file the package installs.
- An example `config.toml` (M0-002's schema, documented defaults) and an example `server.cfg`
  (M6-010), with no secrets in either.
- Operator README: install, upgrade keeping state, uninstall, where logs, dumps and sessions go
  ([observability.md](../observability.md) §2.3), how to set the port and the developer-mode cap
  ([networking.md](../networking.md), D9).
- A CI job on the Linux runner that produces the archive as an artifact, so the package is built on
  every release candidate rather than by hand.

## Out of scope

- Windows packaging and the installer.
- Container images, distro repositories, OBS/COPR recipes.
- Master-list registration and heartbeats (M8-006), license keys (M8-004), account services (M8).
- The D1 scenario itself (M10-005) and any tuning of B5.
- A server-side minidump dumper: [observability.md](../observability.md) §3.6 keeps the panic hook
  only.

## Acceptance criteria

- `cargo build --release -p sixm-server --target x86_64-unknown-linux-gnu` succeeds on the Linux CI
  runner, and the job stores the archive as an artifact; the job name and artifact name are quoted
  in the pull request.
- The archive unpacks to the documented layout: the `tar -tzf` listing is in the pull request, it
  contains the binary, both example configs, `LICENSE` and the operator README, and the `ldd`
  output shows no library the stated distro does not ship, with the glibc floor stated in the
  README.
- `systemd-analyze verify sixm-server.service` exits 0; the unit runs as an unprivileged user and
  declares `Restart=on-failure` and a `StateDirectory`.
- On a clean virtual machine of the documented distro, from the archive alone:
  `systemctl start sixm-server` reaches `active (running)`, the journal holds the startup lines, and
  a file log appears under the server role's log dir as [observability.md](../observability.md)
  §2.3 describes. Transcript and `journalctl` excerpt in the pull request.
- 8 `sixm-bot` instances connect and stay connected for 5 minutes in dev auth mode, and a 9th is
  refused with the developer-mode message (M3-005). This proves the packaged binary, the config and
  the example `server.cfg` work together; the transcript is in the pull request.
- `systemctl stop` exits cleanly: the writer flushes and the last line of the log file is not
  truncated, checked by reading the tail.
- Upgrade in place: replacing the binary and restarting reuses the state directory and keeps the
  unit enabled, shown by the second `systemctl status` output.
- Uninstall is documented and exercised: removing the files leaves the state directory, and the
  README says so in one sentence.

## Notes / references

- Spikes that can change this issue: none of M1-011 or M1-012 (both are client-side); a QUIC
  result changes `sixm-net`, not the package.
- Open question: no subsystem document owns server packaging, and `architecture.md` gives `xtask`
  the job without a module tree, so the tarball script has no planned path. Choose between an
  `xtask` subcommand and a plain CI step before starting; the plan owner decides, not this issue.
- Open question: the distro floor and the libc strategy (a modern glibc build, or a musl target for
  a static binary). D13 says "Windows and Linux" and names nothing else.
- The server has no per-frame hot path; its budget is B5, untouched here, and the unit's CPU policy
  is not a budget this issue can move.
- Owner is dev-b because the server binary is the server side ([risks.md](../risks.md)).
- This issue comes from the milestone list alone: no subsystem work order row covers server
  packaging, which is the gap the first open question names.
