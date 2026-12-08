# Launcher packaging and self-update on Linux

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/sixm-launcher, type/chore, status/provisional, platform/linux
- Size: S
- Depends on: M5-005, M10-002
- Budget: none

## Context

[launcher.md](../launcher.md) open question 10 is assigned to M10 and is not a work-order row:
"AppImage, `.deb` or a tarball, and whether the launcher may replace its own binary outside a package
manager's knowledge."

§7.4 already states the difference from Windows: a Windows image cannot overwrite itself, so the
launcher stages an artifact and spawns `--apply-update --wait-pid`; "Linux (M10) has no such
constraint; the self-update there replaces the file and re-execs". What remains is the format, the
place the artifact and the staged file live, and the refusal path when a package manager owns the
binary.

Without this, a Linux player can only run the launcher from a build tree, which contradicts D11's
"the launcher is what users install".

## Scope

- Decide the format and record the decision: amend
  [ADR-0011](../decisions/0011-delivery-launcher.md) and resolve launcher.md open question 10 with
  one line of reasoning.
- `apps/launcher/src/update_apply.rs`: the Linux branch — replace the file and re-exec, without the
  Windows wait-pid handshake, unless the chosen format forces one.
- `crates/adapters/layers/src/update.rs` and `crates/adapters/layers/src/platform/linux.rs`: the
  staging directory under the state root for updates, the download, hash and signature checks that
  are M5-005's and unchanged, and the refusal when the binary belongs to a package manager.
- `apps/launcher/src/wiring.rs`: the update check on start and the manual check, unchanged in shape
  (launcher.md §7.2 — no background polling).
- Packaging assets for the chosen format: no module tree in the plan names a path for them (Notes).

## Out of scope

- The Windows self-update helper (M5's `--apply-update`).
- Building the layer, or redistributing it: the launcher links to the layer's own source and never
  downloads it (R5).
- Flatpak, Snap and a per-distro repository for the server package (M10-001 covers the server
  archive only).
- A background updater service; checks happen on start and on demand.

## Acceptance criteria

- The format decision is in ADR-0011 (amended), open question 10 of launcher.md is marked resolved
  with one reason, and the staged-file location is named.
- Building the package on the documented distro produces an install a user can start from their
  desktop; on a clean user account the window opens and `sixm-launcher --version` reports the
  packaged version (transcript and the build command in the pull request).
- Self-update works end to end: a manifest advertising the next version makes the launcher stage,
  verify, replace and re-exec; `--version` afterwards reports the new version and the log shows one
  restart, no duplicate process left behind.
- A failed or unverifiable download leaves the installed launcher untouched and reports the cause;
  the staged file stays where the log says, and no partial file is executed (re-uses M5-005's
  signature and hash rules, asserted by the same negative fixtures).
- When the binary is owned by a package manager, an update attempt refuses with that package
  manager's command and writes nothing outside the state root; the test is a file whose directory is
  not writable, or the format's own marker.
- Uninstalling the package removes the binary and the `.desktop` entry (M10-006) and offers to keep
  or delete the state directory; the README states which.

## Notes / references

- Spikes that can change this issue: none of M1-011 or M1-012. This is desktop packaging and the
  Proton answer does not move it.
- Contradiction found while writing: launcher.md §7.4 points at "§14" for the packaging question, and
  the document has thirteen numbered sections plus the implementation plan; the question is open
  question 10. Reported, not edited.
- Open question: no planned path for packaging assets. architecture.md gives `xtask` the word
  "packaging" without a module tree, and this issue needs a real home for a package recipe.
- Open question: whether self-update is allowed at all for the chosen format. If the decision is "no,
  the package manager updates it", the self-update branch moves to a refusal-only path and the
  Windows launcher keeps its own updater; M5-005's channels stay unchanged either way.
- Related: D11 and [ADR-0011](../decisions/0011-delivery-launcher.md); launcher.md §7.2 for channels
  and anti-downgrade.
