# egui dev overlay behind the `dev-tools` feature

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows, status/provisional
- Size: S
- Depends on: M7-005
- Budget: B2 (<= 0.05 ms per present)

## Context

Work order row 16 of [ui.md](../ui.md#5-work-order), marked dev only. D10 allows egui for developer tools and
for nothing else, and [ui.md](../ui.md#9-developer-tools-and-proton) constrains it: the mesh goes into our
own upload heap and is drawn by a triangle pipeline next to the quad pipeline, because
[ADR-0019](../decisions/0019-present-hook.md) forbids creating a device or a window before the layer's.
[observability.md](../observability.md#open-questions) open question 4 settles the timing: no overlay before
M7, and in M7 it reuses the UI compositor, developer mode only.

This is the surface the D18(4) dev console and D18(5) profiler numbers appear on until the in-game console
of M6-012 has a page.

## Scope

- `crates/adapters/host/src/present/dev_tools.rs`: egui mesh upload, the triangle pipeline, the draw after
  the quad pass in the same composite command list.
- The `dev-tools` cargo feature of `sixm-host`, off by default, and `SIXM_OVERLAY=1` to enable it at run time
  in a developer build.
- Counters shown: the client frame cost and its parts, `sixm_client_present_cost_us`, the UI counters added by
  M7-010, and the per-resource script CPU from the M6 profiler.
- `sixm_client_overlay_cost_us`: the overlay pass timed separately, so B2 and the overlay cost stay
  distinguishable.

## Out of scope

- Any overlay in a release build: the feature is not in the release profile's default set.
- The in-game dev console itself, its input handling and its command completion: M6-012.
- A second render pass, a second swap chain or a second window.
- Publishing the overlay's numbers anywhere but the counters and the log line.

## Acceptance criteria

- `cargo build -p sixm-host --release` without the `dev-tools` feature contains no egui: asserted with
  `cargo tree -p sixm-host --no-default-features -e features` and quoted in the pull request.
- The overlay creates no device and no window: the code path only records into the existing composite command
  list, checked in review and by the module's dependency list.
- `sixm_client_overlay_cost_us` p99 is at or below 100 µs over a 60 s run with the overlay on, off by default
  in release ([observability.md](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)).
- In game: `SIXM_OVERLAY=1` shows the counters over a visible page, and the same session with the overlay off
  shows no measurable difference in `sixm_client_present_cost_us` beyond noise.
- The overlay draws after the UI quads, so it is never hidden by a page, and a resized window or a new swap
  chain rebuilds the mesh without a crash (one manual check, recorded).
- B2: `sixm_client_present_cost_us` stays at or below 50 µs with the overlay on, since the overlay shares the
  present budget rather than adding a second one.

## Notes / references

- Spikes that can change this issue: M1-007 (if the composite pass cannot host an egui renderer inside a day,
  the overlay ships as a text quad only and the overlay budget still applies, per
  [observability.md](../observability.md#p7-spike-dependencies)), M1-012 (font rasterisation and DPI under
  Proton).
- Contradiction found: [observability.md](../observability.md#p5-work-order) row 21 schedules the dev overlay
  in "M2–M3" while [ui.md](../ui.md#5-work-order) row 16 puts it in M7 and observability's own open question 4
  says "not before M7". One of the two rows is stale; the M7 date is the one this issue follows.
- Open question: the overlay needs a font atlas and UTF-8 text. Which font, and whether it ships in the DLL
  or comes from the system, is not decided anywhere; a system font read is a file access the core crates
  avoid, and shipping one is a licence question under [ADR-0004](../decisions/0004-license.md).
