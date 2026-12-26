# Accounts and who may join

## You will have

A server that lets in who you decide: anybody by the name they choose, or only players with an account, when
you use central services.

## Today

A SixM account comes from central services. There are no public central services yet. So unless you run your own,
or use somebody's, a name is all there is: every player joins by the name they choose.

A server refuses a name longer than 64 letters, or fewer with accents or other alphabets (64 bytes).

A name is easily changed. So without central services, **bans and rights for one player do not hold**.

## The setting

```toml title="server.toml"
[server]
accounts = "optional"

[services]
base_url = "https://services.example"  # without this line there are no accounts
```

| `accounts` | With central services | Without them |
|---|---|---|
| `required` | only players who are signed in with an account can join | nobody can join, and the server warns at its start |
| `optional` | players with an account are known by it, everybody else by the name they choose | the same as `off`, also in `/info.json` |
| `off` | everybody is known by the name they choose | the same |

Your server has no built-in way to check an account. It learns it from `[services] base_url`. It asks every 30
seconds, or with every message to the server list when it is on it. Until the services have answered once, players
who come with an account are refused.

## Places

`max_players` is the number of places. A player who finds the server full is told so, with your limit.

The world also has room for 2,048 players, vehicles and other people together. Nobody can join once it is full,
whatever `max_players` says, and the server warns at its start if `max_players` is 2,048 or more.

## Who is refused

The server refuses a player when:

- it is full,
- the player's account is [banned](admin.md#ban-a-player),
- `accounts` is `required` and they are not signed in,
- they come with an account and the services have not answered yet,
- their game build differs from `[net] game_build`,
- their SixM version speaks another protocol.

The player is told which of these it is.

There is no password for a server and no list of allowed players. A resource can turn players away with
[`KickPlayer`](../../api/players.md#kickplayer).

## Recap

- Without central services everybody is known by a name, and bans do not hold.
- `[server] accounts` says whether an account is needed.
- A server has no password and no list of allowed players.

## Next

- [Use central services](using-services.md)
- [Bans and administration](admin.md)
