# Problems and solutions

The server says why it does not start. Read the last lines it printed, or
`sudo journalctl -u sixm-server -n 50` on the Linux package.

## The server does not start

| The message has | What to do |
|---|---|
| `error:` and a file name with a line and column | the config file has a mistake there |
| `error: [server]` | a name, description, region or tag is too long or has a line break, or `max_players` is 0 |
| `server.toml: line` | the server does not know a name or a value in that line |
| `[services] base_url` | use an `https://` address |
| `bans.toml` | the ban list is damaged; restore it from your backup |
| `server-identity.toml` | the key file is damaged or cannot be read; restore it, and check its owner |
| `[net] game_build` | write the name of a build data file, without `.toml` |
| `[environment]` | `minute_of_day` is below 1440, and `clock_rate` is 0 or more |
| an address that is in use | another server or program has the port; stop it or change `[net] bind` |

A wrong command line, such as an unknown option, ends with the usage line.

## It warns but runs

| Warning | What it means |
|---|---|
| `the game build of clients is not checked` | set `[net] game_build` |
| `developer mode: resources need no signature` | fine for tests; write `dev_mode = false` for a public server |
| `more places than the world has room for` | lower `max_players` below 2048 |
| `accounts are required, but [services] base_url is not set` | set `[services] base_url`, or nobody can join |
| `session ended: too many rejections` | the server refused 20 updates of a player within a minute. `refused` says which rules, how often, and the last move. With `simulation stalled` or `tick over budget` near it, the server's computer was too busy |
| something about socket buffers | see [socket buffers](install-linux.md#socket-buffers) |
| `config ... not found; using defaults` | the path after `--config` is wrong |
| `not on the master list; trying again` | the services do not answer; players without an account can still join |
| `no news of the keys that sign join tickets` | the services do not answer; until they did once, players with an account are refused |

## Players cannot join

1. Is the server running? `curl http://127.0.0.1:30210/info.json` on the server.
2. Is UDP open, not only TCP? Check the firewall and the router: see [network](network.md).
3. Do they type the address and port you gave them?
4. Does the message say the server is full, that they are banned, or that an account is needed? See
   [who is refused](accounts.md#who-is-refused).
5. Do many share one address? See [many players behind one address](network.md#many-players-behind-one-address).

## A resource does not start

The log says why. See [resources](resources.md). A right that is missing comes with the `grant` line to add, and a
signature that is missing needs [trust](resources.md#trust-a-resource).

## The players see another server warning

You lost or replaced `server-identity.toml`. Restore it from your backup.
