# What can be shown without the game: server side

As of 2026-12-26, part of #542. The client side is in `without-the-game.md`. One row per acceptance
criterion of the open issues (the numbers are those of the issue), checked against the code on `dev`.

- **shown**: a test or a CI job does what the criterion says; it is named.
- **missing**: it can be shown without the game, and nothing does yet, or only in part.
- **person**: the game, a Windows computer with a person, or an owner.
- **overtaken**: the criterion asks for something a later decision removed, mostly
  [ADR-0041](decisions/0041-open-servers.md): no licenses, no player caps, no local ids for bans.

"CI" means that the criterion is a build, lint or format command that CI runs.

## Worth doing, most first

1. **The programs together** (#176, #139): one run of services, server with a sample resource, the launcher's code with a
   stand-in layer, and bots. The parts are tested one by one; no test crosses all of them.
2. **The D1 comparison over a bot run** (#89.2, .9): nothing runs `cargo xtask exit-test` on what `sixm-bot` records.
3. **Recorded movement and replay as load** (#183.1, .4, .5): `sixm-bot replay --connections` does not exist, the driver's
   bandwidth is compared within 25% and not 5%, and the script time at 64 players was not compared with the prediction.
4. **Fuzzing runs enough** (#133.1): a pull request runs `host_function` about 22,000 times and `lua_chunk` 58,000 times
   in its 240 s, under the 100,000 asked for.
5. **Small holes**: #72 (a run between two containers, IPv4 and IPv6), #78.7 (no test reads the reject counter from the
   metrics line), #81.4 (no test sees the spawn message before the first record over the wire), #166.5 (tick time with and
   without services, one minute each), #174 and #176.4 (search all logs of a run for credentials).

## M3: network core

| Criterion | State | Shown by, or what is missing |
|---|---|---|
| #72.1, .3, .4 run over a non-loopback address, pinned certificate, IPv6 and IPv4 | missing | `core/net/tests/nonloopback.rs::a_minute_between_two_hosts` is ignored and was not run; two containers can run it (that is not a LAN) |
| #72.2 bound to an explicit address | shown | `nonloopback.rs::loopback_and_wildcard_addresses_prove_nothing` |
| #72.5 ignored in CI, documented | shown | the same file |
| #72.6 what to do if it fails | - | nothing to show until it runs |

## M4: sync

| Criterion | State | Shown by, or what is missing |
|---|---|---|
| #78.1 to .3 validation, freeze, disconnect | shown | `core/sync/tests/validate.rs` (`validate_checks_*`, `third_violation_freezes`, `disconnect_threshold`) |
| #78.4 200 ns per record | shown | bench `validate_update`, budget in `benches/budgets.toml` |
| #78.5 no allocation | shown | `core/sync/tests/no_alloc.rs::no_alloc_in_the_validation_pass` |
| #78.6 replay of the D1 session | person | there is no D1 recording; `sync/tests/players.rs::a_teleporter_loses_its_ped_and_then_its_session` covers the rejection |
| #78.7, .8 reject counter in the metrics | missing | the name is pinned in `core/telemetry/src/metrics.rs`; no test reads the value from the line or the console |
| #79.1 to .7, .9 interest | shown | `core/sync/tests/interest.rs` |
| #79.8, .10 bench and 32 peds under a full link | shown | CI bench job; `interest.rs::saturated_bandwidth` |
| #81.1 to .3, .5 creation, caps, no allocation | shown | `core/sync/tests/create.rs`, `no_alloc.rs::no_alloc_when_entities_come_and_go` |
| #81.4 seeded cars seen by a bot before their first record | missing | only `apps/server/src/spawns.rs::the_entries_are_in_the_world_before_anyone_joins`, in the process |
| #86.1 to .3 client metrics | shown | `core/client/tests/metrics.rs` |
| #86.4 ten minutes of bots, RAM in the summary | shown, shorter | `apps/bot/tests/drivers.rs::six_bots_play_the_exit_test` runs 22 s; ten minutes are not run |
| #86.5 memory every five seconds | shown | `core/telemetry` sampler, `the_memory_is_read_every_five_seconds_whatever_the_interval` |
| #86.6 record cost | shown | bench `metrics_record` |
| #86.7 in the game | person | the numbers of a real client |
| #89.1, .3 to .5 30 minutes with two clients | person | game, two computers |
| #89.2, .9 one command over a run | missing | no run of `xtask exit-test` over bots at 100 ms and 1% loss |
| #89.6 to .8, .10, .11 | person | the same run; the comparison and the clock check can come with #89.2 |

## M5: launcher

| Criterion | State | Shown by, or what is missing |
|---|---|---|
| #92.1 window in 1 s, 80 MB | person | Windows, stopwatch |
| #92.2 `--version` | shown | `apps/launcher/src/args.rs::the_other_starts` |
| #92.3 every screen | shown | `launcher/src/screens/tests.rs::every_screen_has_a_reachable_route` |
| #92.4 look at three screens | person | `every_screen_can_be_drawn` draws them |
| #92.5, .6 | shown | CI |
| #94.1 to .5 layer detection | shown | `adapters/layers/tests/detect.rs`; `victory.exe` is the VIctory of the test, `victory-amd.exe` is VIctory Bogdy now |
| #94.6 the folders of one machine | person | Windows |
| #103.1 to .3 ambiguity, channel, address | person | the logic: `launcher/src/wiring/tests.rs` (`a_folder_with_two_layers_asks_once`, `a_channel_changes_only_after_the_question`, `a_bad_address_starts_nothing`) |
| #103.4 diagnostics by eye | person | `a_report_is_shown_before_it_is_written` |
| #103.5 routes | shown | `screens/tests.rs` |
| #103.6 review | shown | no `sixm_layers::install` or `detect` call under `screens/` |
| #104.1 to .8 download and staging | shown | `adapters/layers/tests/update.rs` |
| #104.9 offline by hand | person | `wiring/tests.rs::without_a_connection_the_client_can_come_later` |
| #105.1 to .4 self-update | shown | `launcher/src/update_apply.rs` tests |
| #105.5 by hand | person | |
| #105.6 bare `--apply-update` | shown | `args.rs::nothing_comes_with_a_link` |
| #106.1 to .3 start | shown | `adapters/layers/src/start.rs` tests |
| #106.4, .7 the DLL loads | person | game |
| #106.5, .6 by hand | person | `wiring/tests.rs` (`a_switch_that_turns_mods_off_is_said_and_never_changed`, `a_layer_that_ends_without_a_word_is_explained`) |
| #107.1, .6 link parsing | shown | `args.rs` |
| #107.2 to .5 by hand | person | `layers/src/platform/windows.rs::links_belong_to_the_program_that_registered_last` runs on Windows CI |
| #107.7 review | shown | `HKCU` only, `platform/windows.rs` |
| #108.1 to .3 Home | shown | `launcher/src/screens/home.rs` tests |
| #108.4, .5 by hand | person | |
| #109.1 to .4 launch file | shown | `layers/tests/handoff.rs` (other names than in the issue), `adapters/host/src/launch.rs::startup_consumes_the_launch_file_before_connecting` |
| #109.5 in the game | person | |
| #109.6 no install code in the DLL | missing | `release.yml` builds launcher and client in one `cargo build`, which turns the `install` feature on for both; the linker drops what is unused, and nothing checks it |
| #110.1 to .4 clean account | person | |
| #110.5 commands green | shown | CI |

## M6: scripting

| Criterion | State | Shown by, or what is missing |
|---|---|---|
| #129.1 profiler arithmetic and line | shown | `core/scripting/src/profiler.rs` tests |
| #129.2 table | shown | `apps/server/tests/resmon_table.rs` |
| #129.3, .6 cost and no allocation | shown | `scripting/tests/profiler.rs::a_look_at_sixteen_resources_costs_little_and_allocates_nothing` |
| #129.4 in the game | person | |
| #129.5 `resmon --json` | shown | `profiler.rs::a_stream_is_shown_look_by_look`, `apps/server/tests/resmon_stream.rs` |
| #133.1 100,000 runs each in CI | missing | about 22,000 and 58,000 on a pull request; the weekly 1,200 s reaches it |
| #133.2 the assertions | shown | targets `host_function`, `lua_chunk` |
| #133.3 a broken converter is found | missing | not recorded in the issue |
| #133.4 first weekly run green | missing | the next one is the first with these targets (2026-12-28) |
| #133.5 Luau version in the crate doc | shown | `core/scripting/src/lib.rs` |
| #139.1 sample on the server | shown | `apps/server/tests/exit_sample.rs` (in `sixm-server`, not `sixm-scripting`) |
| #139.2 to .7 in the game | person | |

## M8: central services

| Criterion | State | Shown by, or what is missing |
|---|---|---|
| #166.1, .3, .4 retry, outage, messages | shown | `core/security/src/services/tests.rs`, `core/security/tests/services.rs` |
| #166.2 one run against real services | shown in part | `core/central/tests/exit_run.rs`; license revocation is overtaken |
| #166.5 tick time with and without services | missing | |
| #166.6, .7 licenses | overtaken | |
| #166.8 | shown | CI |
| #167.1 query | shown | `security/src/services/api.rs::browse_query_encoding` |
| #167.2 2,000 listings on screen | person | `core/central/tests/browser_flow.rs::two_thousand_servers` |
| #167.3, .4 offline, start time | person | |
| #167.5 without an account | shown | `launcher/src/wiring/tests/browser.rs::the_list_grows_page_by_page_and_needs_no_account` |
| #168.1 sign in | shown | `launcher/src/wiring/tests/account.rs` |
| #168.2 refresh | shown | `services/tests.rs::refresh_before_expiry` |
| #168.3 no token in logs | shown in part | `layers/tests/report.rs::token_never_in_report`; the manual export is a person's |
| #168.4, .5 kept, revoked, signed out | shown | `account.rs::a_session_that_ended_elsewhere_asks_for_the_password_and_silence_does_not` |
| #168.6 start time and memory | person | |
| #171.1 to .8 mail and reset | shown | `core/central/src/mail/tests.rs`, `central/tests/account_flow.rs` |
| #171.9 provider and sending domain | person | owner |
| #171.10 | shown | CI |
| #174.1 to .4 ticket in the launch file | shown | `layers/tests/handoff.rs`, `status.rs`, `launcher/src/wiring/tests/ticket.rs` |
| #174.5 in the game | person | |
| #174.6 without an account | shown | `ticket.rs::a_server_that_is_on_no_list_says_itself_whom_it_lets_in` |
| #176.1 exit run | shown | `exit_run.rs`; license and revocation are overtaken |
| #176.2 unlicensed server | overtaken | |
| #176.3 by hand, screenshot | person | |
| #176.4 no credential left | missing | |
| #176.5 one line per criterion | shown | services.md §6 |
| #177.1 ban file | shown | `core/security/src/ban/tests.rs` |
| #177.2 refused before the cap | shown | `security/src/admission/tests.rs::banned_account_refused`; the local id is overtaken |
| #177.3 counts at the next join | shown | `apps/server/tests/bans.rs::a_ban_from_the_console_counts_at_the_next_join` |
| #177.4 nothing in the services | shown | `crates/core/central/src` has no ban |
| #177.5 new local id evades | overtaken | `bans.rs::who_has_no_account_cannot_be_banned` |
| #179.1 restore of a real backup | person | owner: there is no deployed instance |
| #179.2 revoke all | shown | `core/central/src/admin/tests.rs::revoke_all_sessions` |
| #179.3 every threshold has a metric | shown | `central/src/metrics/tests.rs::every_alert_has_a_metric_and_a_page_in_the_runbook` |
| #179.4 privacy and acceptable use | shown | `docs/legal/`; `central/src/retention/tests.rs` |
| #179.5 export of one account | shown | `admin/tests.rs::an_export_has_all_of_one_account_and_no_secret` |
| #179.6 audit | - | M0's |

## M9, M10 and the rest

| Criterion | State | Shown by, or what is missing |
|---|---|---|
| #183.1 `replay --connections 8` | missing | no such option |
| #183.2, .3 three steps, forced overload | shown | `apps/bot/tests/load.rs` |
| #183.4 within 5% of the server | missing | the test allows 25% |
| #183.5 script time against the prediction | missing | reported per step, not compared at 64 players |
| #183.6 who measured what | shown | `summary.json`, `core/telemetry/src/loadtest.rs` |
| #202.1, .2, .4, .5 package, restart, backup, no secret | shown | CI job "linux services package" (`ops/services/test.sh`), with Pebble for the certificate |
| #202.1, .3 a real domain and Let's Encrypt staging | person | owner |
| #430 Linux package builds with the profile | shown | CI jobs "linux server package" and "linux services package"; benches in #447 |
| #430 release workflow builds with it | person | it runs on a tag |
