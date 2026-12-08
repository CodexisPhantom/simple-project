# Version summary and mismatch matrix on Home

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional
- Size: S
- Depends on: M5-001, M5-005, M5-007
- Budget: none

## Context

Five versions matter and each has one source of truth
([launcher.md §7](../launcher.md#7-versions-update-manifest-channels-self-update)): the launcher's own
build, the client DLL from the manifest, the layer (advisory only), the game build from the DLL, and the
protocol from `sixm-proto`. Home is where a user sees them in one place and where a mismatch becomes an
action instead of a mystery (work order row 17).

The matrix is the whole point: a DLL version that differs from the manifest offers the update and marks
the shown state stale; a protocol refusal shows the server's reason and the two versions and links the
channel setting; a layer version that differs is a warning only, because the layer is the user's
install and not ours to change.

## Scope

- `apps/launcher/src/screens/home.rs`: the version rows (launcher, DLL installed versus manifest, layer,
  game build, protocol) and the state they produce.
- A pure mapping from the available versions to one of: up to date, update available, stale shown
  state, protocol refused, layer warning — testable without a window.
- Links from a mismatch row to the action that fixes it (update, channel setting, export).
- Unit tests for the matrix with fixture version sets.

## Out of scope

- The comparison and outcome policy behind the status file (M5-007); this issue displays it.
- Installing the update (M5-003, M5-012) and the channel dialog (M5-009).
- The build identity computation itself (`M2-003`, D12, ADR-0022).
- Blocking Play on a layer version mismatch: warn only.

## Acceptance criteria

- `cargo test -p sixm-launcher` includes `home::tests::matrix_rows`: one case per row of the tables in
  [launcher.md §7](../launcher.md#7-versions-update-manifest-channels-self-update) and §9.4, each
  asserting the rendered state, the action and the "stale" marker where it applies.
- `cargo test -p sixm-launcher` includes `home::tests::identical_versions_render_up_to_date` and
  `missing_status_file_renders_not_started`.
- `cargo test -p sixm-launcher` includes `home::tests::layer_mismatch_warns_and_keeps_play_enabled`.
- Manual check, recorded in the M5 exit note: after installing 0.1.0 and starting the game, Home shows
  the launcher version, the DLL version equal to the manifest, the layer id and version, and the game
  build the DLL reported.
- Manual check: with a manifest one version ahead, Home says update available and the button leads to
  the install flow.

## Notes / references

- Spikes that can change this issue: M1-002. The game build row is only as meaningful as the identity
  hash the DLL reports; if spike 2 changes the identity, the row's label changes with it.
- The protocol row is not a `loader_state`: a refused protocol version arrives as
  `server_state = refused` with the reason in `last_error`, and the launcher introduces no second state
  vocabulary ([launcher.md §3](../launcher.md#3-data)).
- The layer version is advisory: the fingerprint, not the version resource, is what detection trusts
  ([launcher.md §4](../launcher.md#4-detection)).
- No budget applies; this is a render over values already in hand.
