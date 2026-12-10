# Update fetch, download, verification and staging

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional
- Size: M
- Depends on: M5-003, M5-005
- Budget: none

## Context

Between a verified manifest and an installed DLL sit four steps that must never leave a half-installed
client ([launcher.md §7.3](../launcher.md#73-what-an-update-decision-looks-like), work order row 9):
fetch `manifest.toml` and `manifest.toml.sig` with a 10 s timeout and two attempts, compare versions,
download `[client].file` into `%LOCALAPPDATA%\SixM\updates\`, check `sha256` and `size`, then install.
A failed signature, a truncated download or an implausible size leaves the installed DLL in place and
reports; the launcher never installs from a partial or unverified artifact.

Checks happen on start and on a manual action only. No background polling: a launch is the only moment
a new version can be used.

## Scope

- `crates/adapters/layers/src/update.rs` (feature `install`): `UpdateSource` trait, `Step`
  (`Launcher`, `Client`, `Cef`), `Plan` with the manifest digest, `plan_update(installed, manifest, own)`
  and `download(source, artifact, into)` with the size and hash checks.
- The HTTP implementation of `UpdateSource` in `apps/launcher/src/wiring.rs`, so tests inject a file
  source and no test opens a socket.
- **The CEF bundle is this issue's too** (launcher.md §8): download `[cef]` from the signed
  manifest, verify `sha256`/`size`, unpack defensively into a temp directory (no absolute paths,
  no `..`, no symlink/reparse entries, unpacked total checked), write `version.txt` last with the
  contents [ui.md §8](../ui.md#8-lifecycle-process-model-and-install-layout) fixes (CEF version,
  per-file SHA-256, SixM build id), then rename into `%LOCALAPPDATA%\SixM\cef\<version>\` beside
  any running bundle. The layout/`version.txt` contract comes from M7-002; the code path, repair
  action and removal live here. The client DLL never downloads CEF (ui.md §8).
- Staging is TOCTOU-safe: the updates folder is per-user only, artifacts are written with
  `create_new` under non-loadable names and never through a symlink, and the returned plan carries
  the expected hashes so the installer re-verifies from the same handle immediately before the
  rename (launcher.md §5, M5-003).
- Retry and timeout policy at the source boundary (10 s, two attempts), recorded in the log with the
  manifest hash and `updates.last_check`.
- `crates/adapters/layers/tests/update.rs` with a file-backed source in a temp directory.

## Out of scope

- Signature and channel rules (M5-005) and the atomic file replace (M5-003); this issue hands verified
  bytes to the installer.
- The CEF layout contract itself (`version.txt` contents, loaded-by-full-path rule): M7-002 /
  [ui.md §8](../ui.md#8-lifecycle-process-model-and-install-layout). This issue implements the
  download and placement against that contract; it does not define it.
- Launcher self-update (M5-013).
- The Progress screen (M5-009) and the channel switch dialog.

## Acceptance criteria

- `cargo test -p sixm-layers --features install --test update` runs `download_writes_bytes_into_the_updates_dir`
  and `wrong_sha256_is_refused_before_install`: on a hash mismatch no artifact path is returned and the
  installed DLL is untouched.
- `cargo test -p sixm-layers --features install --test update` runs `truncated_body_is_refused`: a
  source that returns fewer bytes than `size` fails with a message naming both numbers.
- `cargo test -p sixm-layers --features install --test update` runs `implausible_size_is_refused`
  before the bytes are transferred when `size` disagrees with the manifest by an order of magnitude.
- `cargo test -p sixm-layers --features install --test update` runs `plan_lists_launcher_client_cef_in_order`
  and `equal_versions_plan_nothing`.
- `cargo test -p sixm-layers --features install --test update` runs `cef_bundle_installs_from_the_manifest`:
  a fixture bundle lands in `cef/<version>\` with a `version.txt` naming the version and every
  file's hash, written last (a bundle without it is refused as incomplete), and the previously
  installed version stays in place beside it.
- `cargo test -p sixm-layers --features install --test update` runs `hostile_archive_paths_are_refused`:
  an archive containing `..\evil.dll`, an absolute path or a symlink entry aborts, names the
  entry, and leaves the installed bundle untouched.
- `cargo test -p sixm-layers --features install --test update` runs `staged_file_is_reverified_before_install`:
  bytes swapped in the updates dir after `download` fail the installer's re-hash (M5-003) and no
  path is handed on as verified.
- `cargo test -p sixm-layers --features install --test update` runs `second_attempt_recovers_from_a_transient_failure`
  against a source that fails once, and `two_failures_report_and_change_nothing`.
- Manual check, recorded: with the network off, Play stays disabled and the launcher offers "continue
  offline, install later" instead of hanging.

## Notes / references

- Spikes that can change this issue: M1-008. Whether the CEF bundle ships at all, and its version
  pinning and size ceiling, come from that spike; the `[cef]` step stays a plan entry until then.
- Resolved: CEF ownership. The launcher downloads, verifies and installs the bundle from the
  signed manifest (this issue); M7-002 owns the layout and `version.txt` contract it must
  satisfy. An earlier draft of this issue left `Step::Cef` for M7 to fill in; that is withdrawn
  (launcher.md §8).
- Open question for the owner: no plan document names the HTTP client, and the workspace declares no
  HTTP dependency today. Whatever is chosen lands in `[workspace.dependencies]` with no heavy default
  features (convention 7) and must not pull a runtime the launcher does not need.
- The 10 s / two-attempt numbers are initial values tuned here
  ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- Anti-downgrade is M5-005's decision, applied when the plan is built; this issue only stages what it
  is told to fetch.
- Nothing downloaded is executed or loaded by the launcher; the DLL is placed and the layer starts it.
