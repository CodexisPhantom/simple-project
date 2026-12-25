# Environment variables

## Every program with a config file

They win over the file.

| Variable | What it does |
|---|---|
| `SIXM_LOG` | how much is logged, such as `info` or `debug` |
| `SIXM_LOG_DIR` | where log files go |
| `SIXM_LOG_CONSOLE` | `1` prints the lines, `0` does not |
| `SIXM_METRICS_INTERVAL_MS` | how often numbers are written to the log, `5000` by default |
| `LOCALAPPDATA`, `XDG_STATE_HOME`, `HOME` | give the [data folder](settings-files.md), as your system sets them |

## The central services

Each wins over the setting of the same name in their config file.

| Variable | What it sets |
|---|---|
| `SIXM_SERVICES_BIND` | the address they listen on |
| `SIXM_SERVICES_METRICS_BIND` | the address of their numbers |
| `SIXM_SERVICES_DATABASE_URL` | the PostgreSQL database |
| `SIXM_SERVICES_POOL_SIZE` | connections to the database |
| `SIXM_SERVICES_ADMIN_TOKEN` | the admin token; it is never in the config file |
| `SIXM_SERVICES_ADMIN_TOKEN_ENV` | the name of another variable that holds the token |
| `SIXM_SERVICES_MAIL_PROVIDER_ENDPOINT` | the address of the mail provider |
| `SIXM_SERVICES_MAIL_FROM` | the sender of the mails |
| `SIXM_SERVICES_MAIL_API_KEY` | the key of the mail provider |
| `SIXM_SERVICES_MAIL_API_KEY_ENV` | the name of another variable that holds that key |
| `SIXM_SERVICES_REPORTS_DIR` | where reports of players go |
| `SIXM_SERVICES_REQUEST_TIMEOUT_MS` | how long one request may take |
| `SIXM_SERVICES_MAX_AUTH_BODY_BYTES` | the largest login request |
| `SIXM_SERVICES_MAX_HEARTBEAT_BODY_BYTES` | the largest message of a listed server |
| `SIXM_SERVICES_ARGON2_MEMORY_KIB` | cost of a password hash: memory |
| `SIXM_SERVICES_ARGON2_ITERATIONS` | cost of a password hash: rounds |
| `SIXM_SERVICES_ARGON2_PARALLELISM` | cost of a password hash: lanes |

`SIXM_DB_OWNER` is read by `restore.sh` alone: the role of the services, when somebody else restores a backup.

## Client and launcher

| Variable | What it does |
|---|---|
| `SIXM_DUMP` | `0` keeps the game client from writing a memory dump when it crashes |
| `SIXM_LAUNCH` | set by the launcher for the game it starts; do not set it yourself |
| `SIXM_STARTED` | set by the launcher on every start, so that on Linux **Cancel** finds what came of it |
| `SIXM_SERVICES_URL` | read when the launcher is built: the services it uses |
| `SIXM_UPDATE_URL` | read when the launcher is built: where it looks for updates |

## For people who work on SixM

| Variable | What it does |
|---|---|
| `SIXM_BUILD_DATA` | a folder of build data files that the game client reads before its built-in ones |
| `SIXM_COMMIT` | the commit named in a build |
| `SIXM_GAME_IMAGE` | a game image for tests that need one |
| `SIXM_OVERLAY` | `1` shows the numbers of the game client over the game, in a client built with the feature `dev-tools` |
| `SIXM_NO_PRESENT_HOOK` | `1` keeps the game client from drawing over the game, to measure what that costs |
| `SIXM_SHOTS` | a folder for pictures of the launcher's screens from its tests |
| `SIXM_TARGET` | set while the launcher is built: the system it is built for |
| `SIXM_TEST_DATABASE_URL` | the database of the tests |
| `SIXM_TOUR` | runs a fixed test drive in the game client |
| `SIXM_BENCH_...`, `SIXM_SPIKE...` | measurements and experiments |
