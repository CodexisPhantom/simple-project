# Settings

The server reads two files. `config.toml` is for the server itself and is described here. `server.cfg`, in the same
folder, is for resources and rights: see [its lines](#servercfg) below.

Start the server with `sixm-server --config <path>`. It reads the files when it starts, so restart it after a
change. A setting you leave out has its default. A value of the wrong kind stops the start, and the message names
the file and the section.

## All defaults

This file says the same as an empty one. Lines that start with `#` show settings that have no value by default.

```toml title="config.toml"
[server]
name = "My server"
description = ""
region = "other"
tags = []
max_players = 32
accounts = "optional"
public_info = true
# address = "play.example.net:30210"

[net]
bind = "0.0.0.0:30210"
connections_per_minute_per_ip = 10
max_half_open_per_ip = 8
threads = 2
require_same_build = true
# game_build = "1794606036-7e4cf638cd8febe3"
snapshot_hz = 20
interp_delay_ms = 100
n_ped = 64
n_vehicle = 16
budget_bytes_per_s = 20480
spawn_position = [655.6, 369.7, 5.5]
# build_data = "1794606036-7e4cf638cd8febe3.toml"
# allowed_models = ["sultan"]
allow_client_create = false
max_vehicles_per_bucket = 256
max_server_peds_per_bucket = 128

[services]
enabled = true
# base_url = "https://services.example"
request_timeout_ms = 5000

[environment]
minute_of_day = 600
weather = 0
clock_rate = 1.0

[log]
# filter = "info"
# dir = "logs"
file = true
console = true
max_file_mb = 64
max_dir_mb = 200
retention_days = 7
queue_lines = 4096
```

## [server]

What the server says of itself, and who may join.

| Setting | Type | Default | What it does | When to change it |
|---|---|---|---|---|
| `name` | text, up to 64 characters | `"My server"` | the name players see | always |
| `description` | one line, up to 500 bytes | empty | a sentence about your server | to say what players find there |
| `region` | text, up to 16 characters | `"other"` | where the server is, such as `eu-west` | when you are on a list |
| `tags` | up to 8 texts of up to 16 characters | none | words such as `rp` or `english` | when you are on a list |
| `max_players` | number from 1 to 65535 | `32` | the places on the server | to fit your computer and your community |
| `accounts` | `"required"`, `"optional"` or `"off"` | `"optional"` | whether players need a SixM account; without `[services] base_url` there are none | see [accounts](accounts.md) |
| `public_info` | `true` or `false` | `true` | whether `/info.json` answers | `false` hides what the server is, and keeps you off the web list |
| `address` | `host:port` | none | where players connect, for the launcher's server list | only to be on that [list](server-lists.md) |

## [net]

The network and the game world. The defaults are meant to be kept unless you have a reason.

| Setting | Type | Default | What it does | When to change it |
|---|---|---|---|---|
| `bind` | `ip:port` | `"0.0.0.0:30210"` | where the server listens, UDP and TCP | for another port, or `[::]:30210` for IPv6 |
| `connections_per_minute_per_ip` | number above 0 | `10` | new connections of one address in a minute | when many players share one [address](network.md#many-players-behind-one-address) |
| `max_half_open_per_ip` | number above 0 | `8` | connections of one address that may be joining at once | the same |
| `threads` | number above 0 | `2` | threads that carry the connections | rarely: the game has a thread of its own |
| `require_same_build` | `true` or `false` | `true` | refuse players whose game build differs from `game_build` | `false` lets every build join, which may break |
| `game_build` | text | none | the game build of your players, as the name of its build data file without `.toml` | set it, or nothing is checked and the server warns |
| `snapshot_hz` | number, 30 at most | `20` | how often per second a player is told where the others are | lower saves bandwidth, and movement is less smooth |
| `interp_delay_ms` | milliseconds | `100` | how far behind a game shows the others, to hide late packets | higher for players with bad connections |
| `n_ped` | number | `64` | other people a player is told about at most | lower saves bandwidth |
| `n_vehicle` | number | `16` | other vehicles a player is told about at most | lower saves bandwidth |
| `budget_bytes_per_s` | bytes per second | `20480` | what one player is sent about positions; above it, less is sent about what is far | lower for a small upload |
| `spawn_position` | three numbers, in metres | `[655.6, 369.7, 5.5]`, a street in Vice City | where new players appear. The place comes from [ViceHook](https://github.com/0x000NULL/vicehook); nobody has stood there with SixM yet | to choose a place on your map |
| `build_data` | path, from the folder of this file | none | a build data file whose `[models]` add to those the server knows, and whose `[seats]` it uses | for a model of your own or measured seats |
| `allowed_models` | list of model names | every model the server knows | the only models that may be created | to limit what resources create |
| `allow_client_create` | `true` or `false` | `false` | whether a player's game may ask for new vehicles or people | only if a resource of yours needs it |
| `max_vehicles_per_bucket` | number | `256` | vehicles in one routing bucket, a separate copy of the world | rarely |
| `max_server_peds_per_bucket` | number | `128` | people in one routing bucket, not counting players | rarely |

The server knows the vehicles and people of game build 1.0.2.1 by name, without a file:
`data/builds/1794606036-7e4cf638cd8febe3.models.toml` in the sources lists them, `sultan` and `brigade` (a police
car) among them. The names come from [ViceHook](https://github.com/0x000NULL/vicehook). Nobody has seen them made
with SixM yet.

## [services]

Central services give accounts and the launcher's server list. A server works without them.

| Setting | Type | Default | What it does | When to change it |
|---|---|---|---|---|
| `enabled` | `true` or `false` | `true` | `false` sends nothing to anybody | to be sure nothing is sent |
| `base_url` | `https://` address | none | where the central services are; accounts need it | to have [accounts](accounts.md) or be on their list |
| `request_timeout_ms` | milliseconds | `5000` | how long one request may take | on a slow connection to the services |

## [environment]

The clock and the weather when the server starts.

| Setting | Type | Default | What it does | When to change it |
|---|---|---|---|---|
| `minute_of_day` | 0 to 1439 | `600` (10:00) | the time of day, in minutes after midnight | to start at another hour |
| `weather` | 0 to 10 | `0` (sunny) | the weather, as its number in the table below | to start with another sky |
| `clock_rate` | number, 0 or more | `1.0` | minutes of the game per second of real time | `0` stops the clock |

The weathers: 0 sunny, 1 clear, 2 high pressure, 3 mixed, 4 fog, 5 heavy fog, 6 heavy rain,
7 thunderstorm, 8 lightning, 9 tropical storm, 10 hurricane. They have not been seen in the game with SixM yet.

## [[spawn]]

Each `[[spawn]]` entry puts one vehicle or person into the world at the start. The server makes it at its start.

| Setting | Type | Default | What it does |
|---|---|---|---|
| `kind` | `"ped"` or `"vehicle"` | needed | a person or a vehicle |
| `model` | name of a model, see `build_data` above | needed | what it looks like |
| `position` | three numbers, in metres | needed | where it is |
| `heading_deg` | degrees | `0.0` | where it looks |
| `bucket` | number | `0` | its routing bucket |

## [log]

| Setting | Type | Default | What it does | When to change it |
|---|---|---|---|---|
| `filter` | text such as `info` or `debug` | `info` | how much is written | `debug` to find a problem |
| `dir` | path | `logs/server` in the [data folder](updates-backups.md#where-things-are) | where log files go | to use another disk |
| `file` | `true` or `false` | `true` | write log files | `false` if the journal is enough |
| `console` | `true` or `false` | `true` | print the lines too | `false` for a quiet console |
| `max_file_mb` | megabytes | `64` | size of one log file | rarely |
| `max_dir_mb` | megabytes | `200` | size of all log files together | to keep more or less |
| `retention_days` | days | `7` | how long log files are kept | to keep them longer or shorter |
| `queue_lines` | number | `4096` | lines that may wait to be written | rarely |

The file may also say `schema = 1` at the top. It is the version of this layout.

## Environment variables

They win over the file.

| Variable | What it does |
|---|---|
| `SIXM_LOG` | like `[log] filter` |
| `SIXM_LOG_DIR` | like `[log] dir` |
| `SIXM_LOG_CONSOLE` | `1` or `0`, like `[log] console` |
| `SIXM_METRICS_INTERVAL_MS` | how often the server writes its numbers to the log, `5000` by default |

## server.cfg

One line is one instruction. Words with spaces go in `"quotes"`. A line that starts with `#` is a comment. A line
the server does not know stops the start, and the message has its number. A server without this file runs no
resources.

| Line | What it does |
|---|---|
| `ensure <resource>` | start it, if it does not run |
| `start <resource>` | start it, or start it again |
| `stop <resource>` | stop it |
| `restart <resource>` | stop it and start it again |
| `set <name> <value>` | a setting for resources on the server; [scripts cannot read it yet](../about/status.md#what-there-is-not) |
| `setr <name> <value>` | the same, and players' games can read it too |
| `secret <name>` | mark a setting as secret |
| `grant <resource> <capability>` | allow a resource to do something: see [resources](resources.md#rights-of-a-resource) |
| `revoke <resource> <capability>` | take it away |
| `add_ace <principal> <right> allow\|deny` | a right for players: see [admin](admin.md#rights-for-players) |
| `add_principal <principal> group.<name>` | put a player or group into a group |
| `sv_trusted_key <key-id> <key>` | trust the signatures of a publisher |
| `sv_dev_mode 0\|1` | `0` starts only signed and enabled resources; without the line it is `1` |
| `sv_max_memory_mb <number>` | the most memory one resource may ask for, `16` by default |
| `sv_max_threads <number>` | the most coroutines one resource may ask for, `4096` by default |
| `sv_max_cpu_ms_per_tick <number>` | the most script time per tick one resource may ask for, `0.5` by default |

A coroutine is a script task that can wait, with `Wait` or for an answer. A waiting one holds about 2 KiB of the
resource's memory, so `sv_max_memory_mb` is the real limit, and the server warns when the two do not fit.
