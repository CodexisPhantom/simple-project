# Bans and administration

## You will have

The commands of the server's console, and a way to keep a player out who has an account.

## Console commands

The console is the terminal the server runs in. Type a command and press Enter. A server that runs as the Linux
service has no console: see [how to get one](install-linux.md#console).

| Command | What it does |
|---|---|
| `ban <player> [duration] [reason]` | keep a player's account out; it does not remove them |
| `unban <player>` | let the account in again |
| `banlist` | show who is banned |
| `ensure <resource>` | start a resource, if it does not run |
| `start <resource>` | start it, or start it again |
| `stop <resource> [--force]` | stop it; with `--force` also what needs it |
| `restart <resource>` | stop it and start it again |
| `resmon` | what each resource costs |
| `metrics` | the numbers of the server |
| `perf` | what each part of a tick costs |

`resmon`, `metrics` and `perf` take `json` for one line of data, or `watch [seconds]` to repeat until you press
Enter. A tick is one step of the game on the server; there are 30 in a second.

Resources can add commands of their own. An unknown word lists the commands.

## Ban a player

`<player>` is the number of a player (the log shows it), their name, or their account number.

The duration is like `30m`, `12h`, `7d`, `4w` or `permanent`. Without one the ban is permanent.

```text
ban 3 7d cheating
```

**Bans work only for accounts.** For a player without one, the server answers
`a name is easily changed, so only accounts can be banned`. On a server without central services that is every
player: you cannot ban anybody, and a right for one player does not hold. See [accounts](accounts.md).

`ban` does not remove a player who is on the server. A resource can remove them with
[`KickPlayer`](../../api/players.md#kickplayer), or restart the server.

Bans are kept in `bans.toml`, beside your config. The file holds 10,000 at most, and a reason has at most 256 bytes.
If the file is damaged, the server does not start, so that no ban is lost without notice.

## Rights for players

A resource can have commands that only some players may use. You give the right in `server.toml`:

```toml title="server.toml"
# These players may type the command of the resource.
[rights."group.mod"]
allow = ["command.broadcast"]

# This account is in the group.
[groups]
mod = ["identifier:account:123456"]
```

`identifier:dev:<name>` names a player by their chosen name. Anybody can take that name, so never give a right to a
name on a public server. The server warns about such a line.

## Your duties

Read [what you owe your players](responsibilities.md).

## Recap

- The console is the terminal the server runs in.
- Bans, and rights for one player, need accounts.
- `ban` does not remove a player who is on the server.
