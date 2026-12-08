# Client timing brackets: `FrameCost` for the carrier and the present path

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows
- Size: S
- Depends on: M0-008, M1-003, M2-009
- Budget: B1 (≤ 1 ms per frame), B2 (≤ 0.05 ms per present)

## Context

[observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
measures per-frame SixM cost as one number at each entry point we own, not reconstructed from parts,
and [performance.md](../performance.md#how-each-budget-is-measured) names the instrument: a
`QueryPerformanceCounter` bracket around the client tick, p50/p99/max over 1 s windows, logged every
10 s. The carrier path exists after M2-009, so the bracket lands here; the registration and the
histogram type come from M0-008.

Without this, B1 is an assertion. With it, the M2 exit ("within B1") is a number in a log line and in
the metrics snapshot.

## Scope

- `crates/adapters/host/src/metrics.rs`: `FrameCost`, the QPC brackets for the carrier body and the
  present detour, the p50/p99/max window, the 10 s log line.
- `crates/adapters/host/src/tick.rs`: bracket the batch body.
- Registration of `sixm_client_frame_cost_us`, `sixm_client_tick_cost_us`,
  `sixm_client_carrier_cost_ns` and `sixm_client_present_cost_us` in the M0-008 registry.

## Out of scope

- The present *hook* and therefore the present bracket in practice: it is installed by M7-005, so the
  bracket is written and unit-tested here and starts producing samples when the hook exists. The
  `sixm_client_present_cost_us` row of [observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
  is therefore completed in M7.
- The dev overlay: resolved to M7
  ([observability.md open question 4](../observability.md#open-questions)); until then the metrics log
  line is the surface.
- Server-side and `sixm-common` benches: M0 and M3.

## Acceptance criteria

- In game, the carrier bracket produces a frame histogram and the sum of the parts (carrier body plus
  batch) is within 5% of the bracket total, which is
  [observability.md P6](../observability.md#p6-tests-and-benches) row 9.
- In game, `sixm_client_frame_cost_us` p99 ≤ 1000 µs and `sixm_client_carrier_cost_ns` p99 ≤ 1000 ns
  over a 60 s session; the two numbers are pasted into the M2 exit record.
- The metrics line every 10 s carries the four histograms, so the M2 acceptance run can be read from
  one file.
- `cargo test -p sixm-host` includes `bracket_of_an_empty_body_is_within_one_bucket` (the bracket's own
  overhead does not dominate), `window_reports_p50_p99_max`, and
  `bracket_is_absent_when_metrics_are_disabled`.
- `cargo test -p sixm-host` includes `present_bracket_compiles_and_reports_once_per_present` against a
  fake present call, so M7-005 only has to call it.

## Notes / references

- Bracket overhead is the risk: a QPC read pair is tens of nanoseconds, so it is inside the 1 µs B7
  fast path; measure it once and note the number here rather than assuming.
- [observability.md P7](../observability.md#p7-spike-dependencies) row 6: if M1-003 shows the carrier
  fires more than once per frame, `frame_cost_us` becomes per *carrier invocation* and the budget is
  restated as a per-second sum. This issue implements the per-frame form and follows that row if the
  spike says otherwise.
- Decision refs: D15, [ADR-0021](../decisions/0021-tick-without-fibers.md),
  [ADR-0019](../decisions/0019-present-hook.md), [ADR-0025](../decisions/0025-telemetry-crate.md).
