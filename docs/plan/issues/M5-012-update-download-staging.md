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
- Retry and timeout policy at the source boundary (10 s, two attempts), recorded in the log with the
  manifest hash and `updates.last_check`.
- `crates/adapters/layers/tests/update.rs` with a file-backed source in a temp directory.

## Out of scope

- Signature and channel rules (M5-005) and the atomic file replace (M5-003); this issue hands verified
  bytes to the installer.
- The CEF bundle download and placement ([launcher.md §8](../launcher.md#8-cef-bundle)); the `Step`
  enum carries `Cef` and M7 fills it in.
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
- `cargo test -p sixm-layers --features install --test update` runs `second_attempt_recovers_from_a_transient_failure`
  against a source that fails once, and `two_failures_report_and_change_nothing`.
- Manual check, recorded: with the network off, Play stays disabled and the launcher offers "continue
  offline, install later" instead of hanging.

## Notes / references

- Spikes that can change this issue: M1-008. Whether the CEF bundle ships at all, and its version
  pinning and size ceiling, come from that spike; the `[cef]` step stays a plan entry until then.
- Open question for the owner: no plan document names the HTTP client, and the workspace declares no
  HTTP dependency today. Whatever is chosen lands in `[workspace.dependencies]` with no heavy default
  features (convention 7) and must not pull a runtime the launcher does not need.
- The 10 s / two-attempt numbers are initial values tuned here
  ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- Anti-downgrade is M5-005's decision, applied when the plan is built; this issue only stages what it
  is told to fetch.
- Nothing downloaded is executed or loaded by the launcher; the DLL is placed and the layer starts it.
