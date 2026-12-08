# Spike 4: call PLAYER_PED_ID, read position, retc

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-gta6, type/spike, platform/windows
- Size: S
- Depends on: M1-001, M1-002
- Budget: B1 (≤ 1 ms per frame)

## Context

The invoker is the only way SixM talks to the game: a `#[repr(C)]` 24-byte context, 8-byte cells, and
`retc = 4` copied from ViceHook without an explanation
([game-adapter.md §9](../game-adapter.md#9-invoker), `third_party/vicehook/src/core.h:19-24`,
`src/core.cpp:729`). Three things in the plan are guesses: the cost of one call (the D15 split assumes
≤ 20 µs *initial*), what `retc` means and whether it must be 4, and how many return cells a `Vector3`
or an `Entity` really needs. The velocity and animation rows of the state read path
([§12](../game-adapter.md#12-reading-player-state-for-sync)) also depend on whether a
velocity-returning native exists at all.

## Scope

- `crates/adapters/gta6/src/cell.rs`: `Cell`, the fixed 32-cell staging buffer, the 32-cell zeroed
  return buffer, `EntityHandle` and `NativeVector3` encoding (two cells each).
- `crates/adapters/gta6/src/invoker.rs`: `NativeContext`, the call path on the elected script thread
  only, the staged-cell-count check against `args_cells` before the call (`Error::ArgCells`), the
  refusal off the script thread, and the `retc` constant read from build data.
- `crates/adapters/gta6/src/natives.rs`: name to handler resolution for the four natives this spike
  calls.
- `crates/adapters/gta6/benches/invoker_call.rs`: the criterion bench of one call including staging.
- In-game measurement code behind the `spike` feature: `PLAYER_PED_ID`, `GET_ENTITY_COORDS`,
  `GET_ENTITY_HEADING`, `GET_ENTITY_SPEED`, `GET_ENTITY_FORWARD_VECTOR`, `DOES_ENTITY_EXIST`; then the
  same natives with `retc` forced to 1, 2, 4 and 8.

## Out of scope

- The typed wrappers and the `sixm-game-api` traits: M2-001, M2-007.
- The memory module's region cache: M2-008; this spike reads only through the cell contract.
- The velocity and animation decisions themselves: the spike records the evidence, the re-plan decides.
- Calling anything outside the carrier's batch: no call from `DllMain`, no call from the present hook.

## Acceptance criteria

- In-game: the four natives return the expected shapes — `PLAYER_PED_ID` gives a handle that
  `DOES_ENTITY_EXIST` confirms, `GET_ENTITY_COORDS` gives two cells with a plausible position, heading
  one cell — and the log shows the cell counts actually consumed; recorded in
  [game-adapter.md §9](../game-adapter.md#9-invoker) and in the `[natives]` block of the build file.
- In-game: varying `retc` (1, 2, 4, 8) is recorded as either "no observable difference", "wrong results
  below N", or "a fault at N", and the outcome fixes the value in the `[invoker] retc` field. Written
  into §9 and into [game-adapter.md §7.2](../game-adapter.md#72-schema), answering Q8 of
  [answers-A.md](../../bootstrap/answers-A.md) and open question 2 of
  [game-adapter.md](../game-adapter.md#open-questions).
- **Measured cost of one native call**, p50 and p99 from the in-game brackets and the criterion bench,
  recorded in §9 against the ≤ 20 µs *initial* assumption, together with the number of calls that fit in
  the 500 µs batch. Answers open question 10.
- `cargo bench -p sixm-gta6 --bench invoker_call` runs in CI and its number matches the in-game bracket
  within 20%; a wider gap is recorded as measurement error in §9.
- The build data keeps `confidence = "verified"` for exactly the natives this spike called, and
  `"reference"` for the rest ([§7.1](../game-adapter.md#71-confidence)).
- Written result: a "Spike 4 result" subsection in [game-adapter.md §9](../game-adapter.md#9-invoker) and
  the `[natives]` / `[invoker]` blocks of `data/builds/<id>.toml`; [ADR-0020](../decisions/0020-fault-policy.md)
  confirmed (argument cell counts are what turn a wrong list into a logged error) and its Status line
  updated. The velocity and animation evidence is written to
  [§12](../game-adapter.md#12-reading-player-state-for-sync) and open question 3, for
  [M1-013](M1-013-re-plan-after-spikes.md) to decide.

## Notes / references

- `retc = 4` is copied behaviour, not a fact. Do not change the constant in the spike build; vary it per
  call and record, so a fault is attributable.
- Cells: pointer-sized scalar, `f32`, `i32`, `BOOL`, `u32` `Hash` = 1; `Entity` and `Vector3` = 2
  ([§9](../game-adapter.md#9-invoker)). Model keys stay `u64` and are never truncated (gotcha 12 in
  [third-party.md](../research/third-party.md#gotchas)).
- The spike runs inside the carrier detour from [M1-003](M1-003-tick-carrier-and-election.md)'s
  mechanism, so the script-thread precondition is real; there is no separate thread calling natives.
- Feeding the D1 join budget: if the anim row proves unusable, the remote animation snapshot in
  [networking.md](../networking.md) grows (§7 spike dependencies, row 4). Record the evidence either way.
