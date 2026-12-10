# Server validation: speed, teleport, state changes

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/security, type/feature
- Size: M
- Depends on: M3-007, M4-003
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state)

## Context

The client is never trusted ([ADR-0007](../decisions/0007-security.md)): every `StateUpdate` record
passes `validate_update` before it reaches the world
([networking.md §7.3](../networking.md#73-validation)). The checks are deliberately slack — a 1.25
speed factor and a 2 m teleport allowance cover quantization, tick jitter and simulation order — so a
speed hack has to exceed the limit every tick and is caught on the third tick, while an honest hitch is
not punished.

This is security work-order row 10 (`sixm-sync::validate`: window bounds, caps from build data,
counters, snap-back) with the done-when "recorded replay with injected teleports; zero false positives
on the D1 trace". Row 10 is where the false-positive risk of the whole netcode lands: a limit that is
too tight punishes honest players, and the D1 exit test is the only evidence that it is not.

Work-order coverage: the validation half of [networking.md](../networking.md#5-work-order) row 14, and
[security.md](../security.md#5-work-order) row 10.

## Scope

- `crates/core/sync/src/validate.rs`: `Verdict` (`Accept`, `Reject(RejectReason)`,
  `Takeback(TakebackReason)`), `validate_update`, and the six checks of
  [§7.3](../networking.md#73-validation): ownership, speed, teleport, state change, monotonic tick,
  field range.
- `crates/core/sync/src/config.rs`: `Limits` with `max_speed` per kind and movement state, the 1.25
  factor, the 2 m teleport allowance, the 30-tick violation window and the 3-violation threshold.
- Violation accounting: `sixm_server_validation_rejects_total`, the per-entity violation counter, and
  the 20-rejections-in-60-s disconnect with reason `validation` (security flow G,
  [security.md §4](../security.md#4-malicious-client)).
- Snap-back: reject the record, keep the last accepted state, and let
  [M4-003](M4-003-ownership-transfer-take-back.md)'s freeze put the server state into the next snapshot.
- The `Limits` values with their confidence source, so a wrong M2 measurement is one data edit.

## Out of scope

- The freeze and revocation mechanics themselves: [M4-003](M4-003-ownership-transfer-take-back.md).
- Event schema validation and rate limits: M3-010 and M6 (work-order steps 5 and 6 of
  [security.md](../security.md#5-work-order)).
- Anti-cheat in any form: Later ([ADR-0014](../decisions/0014-later-scope.md)).
- Tuning the limits: the values come from M2 measurements, and M4 only records whether the D1 trace
  produces false positives.

## Acceptance criteria

- `cargo test -p sixm-sync validate_checks` has one test per row of
  [§7.3](../networking.md#73-validation): a foreign owner is dropped, an 8 m/s ped at 12 m/s is
  rejected, a 30 m jump is a teleport, `in vehicle` without an occupancy row is rejected, a stale or
  replayed tick is dropped silently, and a tick more than 30 ahead of the server is dropped as a
  future tick (the §7.3 row added for replay resistance). Health has no rejection test: the 8-bit
  field cannot exceed 255 on the wire, and every value is accepted as cosmetic with no gameplay
  effect ([ADR-0030](../decisions/0030-no-combat-sync-v1.md)).
- `cargo test -p sixm-sync third_violation_freezes` shows three speed violations inside 30 ticks
  producing a freeze, and a legal respawn teleport (`dead` to `idle` within 2 s) classified as legal.
- `cargo test -p sixm-sync disconnect_threshold` shows 20 rejections inside 60 s disconnecting the
  session with reason `validation`, while 19 do not.
- `crates/core/sync/benches/validate_update.rs::validate_update` <= 200 ns per record, which at 8 clients x 10
  records x 30 Hz is under 0.1 % of a tick: B5.
- `cargo test -p sixm-sync --release no_alloc` reports 0 allocations per tick for the validation pass:
  B8.
- Zero false positives on the D1 trace: a `sixm-bot` load replay of the recorded D1 session
  ([M4-010](M4-010-bot-recording-and-replay.md)) injects teleports and yields exactly the injected
  rejections and no others — the done-when of [security.md](../security.md#5-work-order) row 10.
- `sixm_server_validation_rejects_total` appears in the `event="metrics"` line and in the server
  console `metrics` table ([observability.md §5.3](../observability.md#53-server-counters)).
- The violation counters reach no hot-path allocation and are readable from the console without locks
  (a test asserts the counter is an atomic add, per the registry contract).

## Notes / references

- [networking.md §7.3](../networking.md#73-validation) owns the rules;
  [security.md §5.2](../security.md#52-ownership-and-movement-validation) owns the policy and flow G
  owns the disconnect.
- Open question 8 of [security.md](../security.md#open-questions): the 90 m/s vehicle assumption. The
  fastest vehicle on 1.0.2.1 is measured in M2 and the D1 trace checks whether a legitimate car breaks
  the one-second window cap during a network hitch. This issue is where that trace is read.
- Recorded contradiction (networking open question 15): this issue implements the per-tick checks of
  [§7.3](../networking.md#73-validation) (ped sprint 8 m/s, vehicle 60 m/s initial), while
  [security.md §5.2](../security.md#52-ownership-and-movement-validation) describes a 1 s-window check
  with ped 12 m/s and vehicle 90 m/s. The M2 measurement and this issue's D1 trace decide which caps
  (and which mechanism) ship; the losing document is corrected. Until then the per-tick values above
  are what the code builds against.
- Open question 4 of [networking.md](../networking.md#open-questions): the real `max_speed` per
  movement state. A wrong value causes false take-backs, not corruption, which is why the initial
  values are conservative (ped walk 3.0 m/s, sprint 8.0 m/s, vehicle 60 m/s) and live in config.
- The rejection policy stays non-punitive until this trace is read, on purpose.
