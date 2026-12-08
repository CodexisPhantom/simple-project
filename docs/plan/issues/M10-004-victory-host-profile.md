# VIctory host profile (if supported)

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/sixm-host, area/sixm-layers, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M1-011, M2-004, M5-002
- Budget: B1 (<= 1 ms per frame), B7 (<= 1 µs per tick carrier call)

## Context

D2 makes larp and its forks first and VIctory second. The rule that bounds this issue is fixed in
[answers-A](../../bootstrap/answers-A.md) Q5: "VIctory is supported only through a loader the layer
itself provides. We never plant a proxy DLL or inject with `CreateRemoteThread`". The vendored
source has no loader and refuses host DLLs outside `System32`
(`third_party/victory-bogdy/runtime/crates/victory-hle/src/host.rs`),
with a test that enforces "never from the current folder"
(the `no_dll_planting.rs` test in the same crate).
The released V1.3/V1.4 build may ship a mods folder
(`third_party/victory-bogdy/CHANGELOG.md`), which is what spike 11 inspects.

[game-adapter.md](../game-adapter.md) §4 lists `victory` as "unknown" folders with status "M10,
after M1 spike 11"; [launcher.md](../launcher.md) §3 lists it detected and unsupported. R12 is the
risk. The M10 exit accepts either outcome: "VIctory profile works or is documented as unsupported".

## Scope

Two outcomes, one issue; the spike result decides which half is executed.

- If spike 11 finds a loader:
  - `data/layers/victory.toml`: executables (`victory-amd.exe`), mods folders in loader order,
    install folder, start arguments, `[fingerprint]` evidence, `mods_loader = true`.
  - `crates/adapters/host/src/profile.rs`: fill the VIctory profile from that data.
  - `crates/adapters/layers/src/detect.rs` and `crates/adapters/layers/src/locate.rs`: no schema
    change, only the data and the fingerprint, per [ADR-0026](../decisions/0026-layer-data.md).
  - `apps/launcher/src/screens/setup.rs` and `apps/launcher/src/wiring.rs`: the "detected,
    unsupported" state becomes installable, and the window offers install and Play.
- If it finds none:
  - No code. The verdict goes to launcher.md §3, game-adapter.md §4, [risks.md](../risks.md) R12
    closed as "no loader, unsupported", and the M10 exit line in [milestones.md](../milestones.md).
  - `data/layers/victory.toml` stays with `mods_loader = false` so detection can still name the
    layer and explain the refusal.
- Either way: `crates/adapters/host/src/image.rs` — confirm the `victory-image-` module-name hint of
  game-adapter.md §5 against the released build, and correct it if the module is named differently
  (the hint can only add a candidate, never win over the 64 MiB rule).

## Out of scope

- Any injection mechanism: no proxy DLL, no `CreateRemoteThread`, no manual "copy it here anyway"
  path (answers-A Q5).
- Porting or vendoring any part of victory-bogdy.
- Proton under VIctory: M10-002 and M10-007 cover larp's release only.
- A second game build; D12's per-build data is untouched by a layer profile.

## Acceptance criteria

- The spike 11 result is restated as one of the two verdicts at the top of the pull request, and the
  diff matches it. A diff that claims both, or neither, fails the issue.
- Supported path, unit: `cargo test -p sixm-layers` parses `data/layers/victory.toml`, an unknown
  field is rejected, and `detect` returns `Identified(Victory)` with `mods_loader = true` on a
  fixture tree.
- Supported path, manual in game: the released build starts through the launcher, the status file
  reports `host_profile = "victory"` and `phase = in_game`, and the carrier runs about 60 Hz with
  the `FrameCost` p99 over 60 s within B1; `crates/adapters/host/benches/tick_fast_path.rs` stays
  within B7.
- Unsupported path, unit: `detect` returns `Identified(Victory)` with `mods_loader = false`, no
  install plan is produced, and a test asserts the refusal reason is shown rather than an install
  button.
- Either path: `cargo xtask layering` is green. Layering rule 4 holds — a new layer is a new host
  profile plus layer data, with no change to any core crate.
- Either path: the diff contains no call to `CreateRemoteThread`, `SetWindowsHookEx`, or any DLL-copy
  path outside `install.rs` into a layer folder; reviewed line by line in the pull request.

## Notes / references

- Spikes that can change this issue: M1-011 (the whole issue turns on it), M1-001 (a Rust DLL loaded
  by a layer at all), M1-007 (the present path if VIctory stacks frame generation differently).
- Open question: whether a supported-VIctory diff should also widen the launcher's release notes and
  the supported-layer table. No document owns that text for a layer change, and this issue will need
  one line somewhere; report rather than invent a file.
- The 64 MiB candidate rule and the CodeView match are build-identity concerns (M2-003), not profile
  concerns; this issue only supplies the hint.
- R12 closes here in both outcomes, which is what the M10 exit asks for.
