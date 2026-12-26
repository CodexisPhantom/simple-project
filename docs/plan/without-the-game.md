# What can be shown without the game: the client side

Issue #542, checked in the code on 2026-12-26. Nothing here says that anything works in the game.
The server side is in `without-the-game-server.md`.

- **test**: the named test shows it.
- **missing**: it can be shown without the game, and nothing shows it yet.
- **game**: it needs the game.
- **other**: the plan went another way, or the work is somebody else's.

Short paths: `host/` = `crates/adapters/host/`, `gta6/` = `crates/adapters/gta6/`,
`cef/` = `crates/adapters/ui-cef/`, `ui/` = `crates/core/ui/`, `client/` = `crates/core/client/`,
`sync/` = `crates/core/sync/`. Tests of `host/` and `cef/` run on the Windows runner of CI.

## Missing, the most valuable first

1. **A stand-in game.** `sixm_client.dll` has never run as a whole: no test loads it, lets it
   attach, write its status, join a server and show a second player. A made-up game on the Windows
   runner can do that. The same program shows #29 c5, #32 c3, #42 c4 and the paths behind #43,
   #47 and #157 c4.
2. **The command round and the unknown build** in the stand-in (#47, #43).
3. **Leaks**: join and leave 100 times; pins, handles and memory go back.
4. **The scale of the window** (#144 c5): nothing reads the DPI, so pages are always laid out at
   scale 1.0. This is a gap in the product, not only in the tests.
5. **Bot runs with a verdict**: a leave seen within 60 ticks (#82), no stall at 100 ms (#80), the
   slowest frame at 8 players (#88), 20 rejoins (#82).
6. **The real browser**: no reading across pages (#151 c6), a refused download (#151 c3), the
   headers of each answer (#151 c1), 2 ms for a file (#143 c4), a FiveM page layout (#144 c8).
7. **Steps of CI**: no egui without `dev-tools` (#156), no developer tools in a release (#151),
   `build-diff` (#42), one red bench run (#152), the two budgets CI does not hold (#148 c8,
   #127 c3).
8. **Small tests**: the sampler with a fake clock (#86 c5), the four histograms in the metrics
   line (#45 c3).

## M1, spikes

| Issue (criterion) | State | Shown by, or what to look at |
|---|---|---|
| #15 (1) | test | `host/benches/tick_fast_path.rs`, number in performance.md B7 |
| #15 (5) | test | `host/src/tick/election.rs`, `host/src/tick/tests.rs::id_probe_context_calls_the_original_untouched` (other names than the issue's) |
| #15 (2-4, 6) | game | carrier calls per frame in play, menu, pause, loading; one election that stays; overhead within B1 |
| #16 (4) | test, game | `gta6/benches/invoker_call.rs`; the 20% against the in-game bracket needs the game |
| #16 (1-3, 5, 6) | game | shapes of the four natives, `retc`, cost of a call |
| #17 (6) | test | `gta6/benches/spawn_step.rs`, number in game-adapter.md |
| #17 (1-5, 7, 8) | game | 20 spawns each, latency, forced timeout, burst of 8, entity limit, handle after some hundred ticks |
| #20 | game | pages in the frame, memory per process, composite cost, acquire and blend, sandbox in a layer |
| #22 (1, 2) | test, game | `crates/core/scripting/benches/`, values in scripting.md; the in-game tick needs the game |
| #22 (3-5) | test | `crates/core/scripting/tests/sandbox.rs`, `cpu_budget.rs`, `memory_cap.rs` (Luau and its interrupt, not the hook of the issue) |
| #22 (6) | test | the bench job of CI |
| #22 (7) | game | the written result of the spike, with the in-game figures |
| #24 | game | spikes 1, 4, 6, 7 and 8 under Proton |
| #25 | game | re-plan once the spikes have numbers |
| #26 | game | suppression and environment natives |

## M2

| Issue (criterion) | State | Shown by, or what to look at |
|---|---|---|
| #29 (1) | test | `host/src/image.rs::picks_the_codeview_match` and the 8 cases beside it |
| #29 (2) | test | `host/src/image.rs::discovery_times_out_to_an_owned_error`, `duplicate_candidate_is_dropped` |
| #29 (3) | test | `gta6/src/identity.rs::headers_hash_covers_the_section_table`, `headers_hash_ignores_loader_and_prepare_patches`, `headers_hash_ignores_text` |
| #29 (4) | game | the same build id on each layer |
| #29 (5) | missing | one error line and no detour, end to end (today `host/src/status.rs::unknown_build_writes_unsupported_build_with_the_computed_id`) |
| #30 (1) | test | `crates/adapters/layers/src/profile.rs::parses_every_shipped_profile` and the 3 beside it |
| #30 (2) | test | `host/src/profile.rs::detect_picks_the_profile_for_each_mvp_layer`, `unknown_layer_yields_none` |
| #30 (3, 4) | test | the Ubuntu build and `cargo xtask layering` of CI |
| #30 (5) | game | `host_profile` on each layer |
| #31 (1, 2) | test | `host/src/detour.rs::install_and_remove_roundtrip` and the 4 beside it |
| #31 (3, 5) | test | clippy and layering of CI |
| #31 (4) | game | the carrier detour for 60 s |
| #32 (1) | test | `gta6/src/scan.rs` |
| #32 (2, 5) | test | `gta6/benches/scan_cold.rs`, clippy of CI |
| #32 (3) | missing | the refusal itself is `gta6/src/natives.rs::a_scan_that_found_too_little_is_refused` and `a_missing_required_native_is_named`; "no detour" is not shown |
| #32 (4) | game | bound count and scan time per layer |
| #33 (1-3, 5) | test | `gta6/src/invoker.rs`, `gta6/benches/invoker_call.rs` |
| #33 (4) | game | four natives with 0, 1 and 2 return cells |
| #34 (1-3, 5) | test | `gta6/src/memory.rs`, `gta6/src/program.rs`, `gta6/benches/invoker_call.rs` |
| #34 (4) | game | a bad pointer gives one line and the client goes on |
| #35 (1-3, 6) | test | `host/benches/tick_fast_path.rs`, `host/src/tick/election.rs`, `host/src/tick/tests.rs` |
| #35 (4, 5) | game | about 60 Hz; carrier cost p99 |
| #36 (1, 2, 4, 5) | test | `host/src/tick/batch.rs` |
| #36 (3) | game | tick and frame cost over 60 s |
| #37 (1-3, 6) | test | `gta6/src/player.rs::player_state_maps_seven_calls_to_64_bytes` and beside it, `gta6/benches/invoker_call.rs` |
| #37 (4, 5) | game | the state while walking, sprinting, driving, as passenger |
| #38 (1-3) | test | `gta6/src/spawn/tests.rs`, `gta6/benches/spawn_step.rs` |
| #38 (4-6) | game | a ped appears, no leaked pin, a forced timeout, the limit of remote peds |
| #39 (4, 5) | test | `gta6/src/world/tests.rs`, `client/tests/remote.rs::a_ped_in_a_vehicle_is_not_moved` |
| #39 (1-3, 6) | game | entities move, seats, deletes, tick cost |
| #40 (3-5) | test | `host/src/input.rs`, `host/src/event_queue.rs`, clippy of CI |
| #40 (1, 2) | game | the game stops reacting and comes back, ten times |
| #42 (1, 2) | test | `xtask/src/build_diff.rs` |
| #42 (3) | missing | no step of CI runs `cargo run -p xtask -- build-diff`; `xtask/src/build_diff.rs::the_committed_file_does_not_differ_from_itself` comes close |
| #42 (4) | missing, game | "developer mode off writes no file" in the stand-in; the dump of the game needs the game |
| #43 (1) | test | `host/src/status.rs::status_round_trips_every_documented_key`, `atomic_replace_leaves_no_tmp_file`, `phase_order_is_monotonic` |
| #43 (2) | test | `host/src/attach.rs::second_instance_writes_inert_second_instance`, `host/src/status.rs::unknown_build_writes_unsupported_build_with_the_computed_id` |
| #43 (3, 4) | game | the phases of a real run; the stand-in runs the same path |
| #43 (5) | other | a review |
| #44 (2, 3, 5) | test | `gta6/src/spawn/tests.rs::vehicle_model_key_above_32_bits_survives_to_the_cell`, `vehicle_uses_its_own_template_and_task_type_hash`, `vehicle_spawn_shares_the_pin_ledger`, `gta6/benches/spawn_step.rs` |
| #44 (1, 4) | game | a vehicle appears and drives; the model keys |
| #45 (4, 5) | test | `host/src/tick/cost.rs` |
| #45 (3) | missing | the four histograms in one metrics line |
| #45 (1, 2) | game | the parts against the bracket; p99 over 60 s |
| #47 (1-3) | game | the command round on larp (today against a fake game: `host/src/tour.rs`) |
| #47 (4) | game | the stand-in can run the path first |
| #47 (5) | test | the unit tests of #29 and #32 |
| #47 (6) | missing | a release client started normally spawns nothing: in the stand-in |
| #48 (3) | test | `gta6/src/world/tests.rs` (`suppression_slots_*`), `client/tests/suppression.rs` |
| #48 (1, 2, 4) | game | ambient world, wanted level, missions, saves |
| #49 (2, 3) | test | `gta6/src/world/tests.rs` (`environment_apply_*`), `client/tests/environment.rs` |
| #49 (1) | game | clock and weather as set |

## M4, the client

| Issue (criterion) | State | Shown by, or what to look at |
|---|---|---|
| #80 (1-3, 5) | test | `sync/tests/interpolation.rs` |
| #80 (4) | test | `sync/benches/interp_sample.rs` |
| #80 (6) | missing | a bot walk at 100 ms with no stall and at least 3 samples (today `sync/tests/interpolation.rs::a_steady_link_never_stalls`) |
| #80 (7) | test | `apps/bot/tests/golden.rs::two_replays_give_the_golden_digest`, `apps/bot/tests/drivers.rs::a_recorded_walk_is_the_same_when_it_is_replayed` |
| #80 (8) | game | two clients, no stepping |
| #82 (1) | test | `client/tests/connect.rs::every_refusal_is_its_own_error_and_has_the_message_of_the_server`, `a_client_goes_by_what_the_welcome_says` |
| #82 (2, 3, 7, 8) | test | `client/tests/entity_table.rs` |
| #82 (4) | test | `apps/bot/src/bot/tests.rs::a_minute_of_walking_is_legitimate_and_is_logged` |
| #82 (5) | missing | a leave is gone for the other within 60 ticks |
| #82 (6) | game | spawn latency of the game |
| #82 (9) | missing | the rule is `apps/bot/tests/drivers.rs::a_player_is_known_again_for_thirty_seconds`; 20 cycles in one run are not judged |
| #82 (10) | test | `client/benches/client_frame_80_entities.rs` |
| #83 (1-5) | test | `client/tests/seats.rs` |
| #83 (7) | test | `apps/bot/src/bot/tests.rs::two_bots_share_a_car_and_leave_nothing_in_it` |
| #83 (8) | test | `client/benches/client_frame_80_entities.rs` |
| #83 (6) | game | driver, passenger, swap, exit with two clients |
| #86 (1-3, 6) | test | `client/tests/metrics.rs`, `crates/core/telemetry/benches/metrics_record.rs` |
| #86 (4) | test | `apps/bot/tests/drivers.rs::six_bots_play_the_exit_test` writes `metrics.jsonl`; no run of 10 minutes |
| #86 (5) | missing | the sampler at its pace with a fake clock |
| #86 (7) | game | frame cost and RAM of two clients |
| #88 (1-7) | test | `client/benches/client_frame_80_entities.rs`, `client/tests/frame.rs`, `client/tests/no_alloc.rs`, `client/src/queue.rs::queue_full_drops_oldest`, `cargo xtask lints` |
| #88 (8) | missing | 60 s of 8 bots with no frame above 1 ms |
| #89 (2) | test | `xtask/tests/exit_test_cli.rs` |
| #89 (the rest) | game | two real clients for 30 minutes: errors, pins, B1, B3 |

## M6

| Issue (criterion) | State | Shown by, or what to look at |
|---|---|---|
| #127 (1) | test | `client/tests/scripts.rs::a_ped_comes_moves_and_goes_three_times`, `a_spawn_that_fails_is_an_error_at_its_line` (the test target of the issue does not exist) |
| #127 (2) | game | a resource spawns, moves and deletes a ped |
| #127 (3) | test, game | `crates/core/scripting/benches/tick.rs` holds `tick/idle` when run by hand, CI lets it pass; the figure in game |
| #127 (4) | game | the script share of the frame |
| #127 (5) | test | `client/tests/scripts.rs::a_frame_has_one_tick` |
| #127 (6) | test | clippy of CI |

## M7

The wiring of the browser into `apps/client` is the browser agent's; until it is in, no page shows
in a client.

| Issue (criterion) | State | Shown by, or what to look at |
|---|---|---|
| #142 (1) | test | the Windows build of CI |
| #142 (2, 3, 4) | test | `cef/tests/install.rs` |
| #142 (5) | test | `apps/ui-helper/tests/cef.rs` |
| #142 (6) | other | the helper ends its process and never calls `CefShutdown` (`cef/src/helper.rs`) |
| #142 (7) | test | `cef/src/config.rs::each_log_level_has_its_cef_value` |
| #143 (1, 2, 5) | test | `cef/tests/request.rs`, `cef/tests/origin.rs` |
| #143 (3) | test | `crates/core/resources` manifest tests (`ui_page` needs a DNS label) |
| #143 (4) | missing | 64 KiB served within 2 ms |
| #143 (6) | other | ui.md: every answer is `no-store` |
| #144 (1) | test | `cef/tests/origin.rs`, `apps/ui-helper/tests/cef.rs` |
| #144 (2, 3, 6) | test | `ui/tests/lifecycle.rs` |
| #144 (4) | test | `ui/tests/lifecycle.rs::a_frame_has_the_newest_picture_of_each_page_that_is_seen_the_last_shown_on_top`, `the_pages_follow_a_resize_that_the_present_hook_reports` |
| #144 (5) | missing | no `WM_DPICHANGED` and no DPI is read |
| #144 (7) | game | renderer processes with four pages |
| #144 (8) | missing | a FiveM page layout in the real browser |
| #145 | other | the browser agent's |
| #146 (1) | test | `host/src/present/tests/detours.rs::the_original_is_called_on_every_path_and_a_dead_swap_chain_is_let_go` |
| #146 (2) | test | `host/src/present.rs::window_predicate_ignores_aux_swap_chains`, `host/src/present/swap_chain.rs::registry_keeps_only_the_game_window_among_fixtures` |
| #146 (3, 5, 6, 8) | test | the test of (1), on a WARP device; clippy of CI |
| #146 (4) | game | alt-tab and a change of resolution |
| #146 (7) | game | present cost against no hook |
| #147 (1) | test | `host/src/present/tests/detours.rs` |
| #147 (2) | test | `ui/benches/composite_frame.rs` |
| #147 (5, 6) | test | `host/src/present/composite.rs::alpha_modes_map_to_their_pipeline`, `host/src/present.rs::a_frame_we_drew_on_is_presented_whole_and_any_other_as_the_caller_said` |
| #147 (7) | other | `ExecuteCommandLists` returns nothing; a failing composite is in the detour test |
| #147 (8) | test | clippy of CI |
| #147 (3, 4) | game | present cost; frame generation |
| #148 (1-4) | test | `ui/src/focus.rs`, `ui/tests/focus.rs`, `ui/src/input.rs::window_pixels_become_css_pixels_of_the_page` |
| #148 (8) | test | `host/benches/input_route.rs` holds 100 ns when run by hand, CI lets it pass |
| #148 (5-7) | game | no game action while typing; frame cost |
| #149 (1-3, 5-8) | test | `ui/tests/lifecycle.rs` |
| #149 (4) | other | draining ends the helper (ui.md) |
| #151 (1) | missing | the policy is `cef/tests/request.rs::the_policy_of_a_page_is_the_one_of_the_plan`; that `.css` and `.json` carry it is not shown |
| #151 (2) | test | `apps/ui-helper/tests/cef.rs` |
| #151 (3) | missing | `window.open` is refused in that test; a download and the log line are not |
| #151 (4) | missing | a symbol check in the release job |
| #151 (5) | test | `apps/ui-helper/tests/cef.rs` (the sandbox, or nothing) |
| #151 (6) | missing | one page reading another, in the real browser |
| #152 (1) | test, game | `ui/tests/lifecycle.rs` and `client/tests/pages.rs` (pull request #539); the console in game |
| #152 (2) | test, game | the sampler tests of #539; 250 MB in game |
| #152 (3, 5, 6) | test | the bench job and the checklist (#539) |
| #152 (4) | missing | one red run with a slowed bench |
| #154 (1, 2, 4, 6) | test | `ui/src/texture_cache.rs` |
| #154 (3) | other | there is no acquire: the handle has no keyed mutex |
| #154 (5) | test | `ui/benches/texture_cache.rs` |
| #154 (7) | test | the detour test of #146 |
| #154 (8) | game | present cost with four pages |
| #155 (1-7) | test | `ui/benches/bridge.rs` (budget in #539), `ui/tests/bridge.rs`, `ui/tests/bridge_log.rs`, the counting test `ui/tests/bridge_alloc.rs` |
| #155 (8) | missing, game | 64 callbacks a second through a headless run; then in game |
| #156 (1) | missing | `cargo tree` shows no egui without `dev-tools` |
| #156 (2) | other | a review |
| #156 (3-6) | game | overlay and present cost, resize by hand |
| #157 (1, 3, 5-8) | game | the page over the game, focus, memory, frame generation, the record |
| #157 (2) | missing | a message from a script to a page and back: after the wiring |
| #157 (4) | missing | no `libcef.dll` without a UI resource: in the stand-in, after the wiring |

## #504, the layers of today

| What | State | Shown by, or what to look at |
|---|---|---|
| detect each layer, draw past a layer's own swap chain, capture of window and raw input, pads | test | `host/src/profile.rs`, `host/src/present/tests/detours.rs`, `host/src/input.rs` and its tests |
| a first run on each layer | game | the camera stands still, clicks do not shoot, Alt+Tab and F4, the cursor is locked again, Bogdy's NativeAim off, pad prompts |
