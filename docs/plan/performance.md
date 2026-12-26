# Performance

Budgets are requirements ([ADR-0015](decisions/0015-performance-budgets.md)). A budget regression
fails review. Where each budget is spent: [architecture.md](architecture.md#where-each-d15-budget-is-spent).

## Budgets

| # | Budget | Value | Source |
|---|---|---|---|
| B1 | Client CPU added to the game thread | <= 1 ms per frame | D15 |
| B2 | Client CPU in the present hook | <= 0.05 ms per present (initial, measured in [#553](https://github.com/CodexisPhantom/simple-project/issues/553)) | [ADR-0019](decisions/0019-present-hook.md) |
| B3 | Client extra RAM without UI | <= 150 MB | D15 |
| B4 | CEF processes RAM, four pages | <= 250 MB (initial; becomes what [#553](https://github.com/CodexisPhantom/simple-project/issues/553) measures, also if that is more) | [ADR-0015](decisions/0015-performance-budgets.md) |
| B5 | Server tick | 30 Hz fixed, `sixm_server_tick_us` p99 <= 16 600 µs (initial: 50% of the 33 333 µs period so a 2x spike still fits; kept in M9) | D15 |
| B6 | Bandwidth per client | per [networking.md](networking.md) (budget with arithmetic) | D16 |
| B7 | Tick carrier fast path | <= 1 µs per call (initial, measured in [#553](https://github.com/CodexisPhantom/simple-project/issues/553)); our part takes 7 ns on an Apple M3, and 54 ns with its cost measured | [ADR-0021](decisions/0021-tick-without-fibers.md) |
| B8 | Hot-loop allocations on the server | 0 per tick in steady state | D15 |

**Spike 7 result (2026-12-20, harness only):** no in-game PresentMon capture was possible because
the game, the layers and the frame-generation backends are unavailable in the spike environment.
The harness that measures it is in place: `SIXM_SPIKE_OVERLAY=1` draws one file-texture quad
(nothing is drawn without it), the hook logs a `present_metrics` line every second with the QPC
bracket p50/p99/max, `composite_runs` and `Present1` dirty-rect counters, and PresentMon captures
with and without the variable over 60 s on the same scene give the frame-time p50/p99 delta. B2
therefore stays the initial 0.05 ms per present; the first in-game run replaces this paragraph and
this row with the measured delta and the observed composites-per-game-frame count.

## Launcher (outside D15)

The launcher is a desktop app outside the game process, so D15 does not cover it; these two numbers
are still requirements and a regression fails review. Measured in
[launcher.md](launcher.md)'s work order step 14.

| Budget | Value | Source |
|---|---|---|
| Launcher startup to an interactive window | <= 1 s | D11 |
| Launcher RSS | <= 80 MB | D11 |

## How each budget is measured

| Budget | Benchmark (CI) | In-game / in-process counter | Load test |
|---|---|---|---|
| B1 | criterion benches for each step on the fake game in `sixm-bot` (interpolation, state read mapping, script resume) | `QueryPerformanceCounter` around the client tick; p50/p99/max over the time since the last metrics line, shown in the dev overlay and logged in that line every 5 s by default (`SIXM_METRICS_INTERVAL_MS`, [observability.md](observability.md#54-export); set to 10 000 for a 10 s window) | D1 exit test logs the histogram |
| B2 | - | timer around our draw in the present hook (`present_metrics` p50/p99/max per 1 s window) | PresentMon frame-time p50/p99 with and without SixM (spike 7 harness ready, in-game run pending; M7) |
| B3 | - | process private bytes at menu, after connect, after 30 min; delta vs the same layer without SixM | D1 exit test |
| B4 | - | sum of private bytes of CEF processes (job object or process tree walk) | M7 UI test with 4 UI pages |
| B5 | criterion benches: validation, interest, delta encode, script tick with N entities | per-tick duration histogram, overrun counter, server console `perf` command | `sixm-bot` step-up test (below) |
| B6 | criterion benches for encoded size per entity | bytes sent/received per session per second | `sixm-bot` step-up test |
| B7 | criterion bench of the fast-path logic | carrier calls per frame counter (spike 3) | - |
| B8 | `cargo test -p sixm-server steady_tick`: a counting allocator around the server tick, for 10 000 ticks and with 128 players; a failure prints where the first allocation was made | - | - |

Benchmarks run on CI with a stored baseline (`benches/baseline/<target-triple>.json`, compared by
`cargo xtask bench`). A reported regression must clear both the 10% threshold (initial, tune in M3)
and a 2 ns absolute noise floor (`--min-regression-ns`): shared runners jitter by roughly a
nanosecond on sub-nanosecond benchmarks, so a percentage-only gate turns that noise red. A
benchmark that clears both limits is a candidate; only the failing benchmarks are re-run once and
the job fails only when the regression reproduces. A confirmed regression needs an explicit review
note.

Next to that relative limit each bench on a hot path has an absolute one in
[benches/budgets.toml](../../benches/budgets.toml), the only place where these numbers are written. A
bench fails when its mean is over its budget, twice, or when it has a budget and was not run. The
hosted runners are slower than the machine the budgets are for: where that matters the file gives them
a limit of their own (`runner_ns`), and the report still says that the budget is exceeded.

## M9 method: max players per process

1. Hardware: one documented machine profile (CPU model, cores, RAM, NIC); results are published
   per profile.
2. Scenario: `sixm-bot` instances replay movement recordings from M4 ([observability.md](observability.md)):
   a mix of on-foot and in-vehicle players spread over the map, with one routing bucket, plus a
   standard resource set (initial: 5 resources with timers and events).
3. Step-up: start at 8 bots, add 8 every 2 minutes (initial), until any of B5 (p99 tick time),
   B6 (bandwidth per client) or server RAM (initial ceiling 8 GB) breaks for 30 consecutive
   seconds. The last step under all budgets is the result.
4. Record per step: players, tick p50/p99/max, CPU per player per tick, bandwidth per client
   (mean, p99), server RSS.
5. Profile the top three costs at the breaking step (`tracing` spans plus a sampling profiler),
   fix, repeat.
6. Publish the curve (players vs tick time vs bandwidth vs RAM) next to
   [fivem-baseline.md](fivem-baseline.md), with the scenario and hardware.

The result is in [scaling.md](scaling.md). FiveM was not measured on the same hardware; that document says why.
