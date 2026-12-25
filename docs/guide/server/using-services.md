# Use central services

Central services add three things: accounts, the tickets with which a player with an account joins, and the server
list in the launcher. SixM has no public services yet. You can use those of somebody who runs them, or
[run your own](central-services.md). The settings are the same.

A server needs none of this. Players can always join by its address.

## Know whom you trust

Before you use the services of somebody else, know what they can do:

- They sign the tickets that say who a player is. So they can make a ticket for any account, also for one that has
  rights on your server.
- They see the name, the address and the player count of your server, if it is on their list.
- They can hide your server from their list. Players can still join by your address.
- They keep the accounts of your players. Their privacy text holds for those, not yours.

Bans and rights are tied to the accounts of these services. If you change to other services, they match nobody.

## Set your server

Add this to the config of your server, with the address of the services:

```toml
[server]
address = "play.example.net:30210"  # where players connect; only needed to be on the list
accounts = "optional"               # "required" lets in players with an account only

[services]
base_url = "https://services.example.net"
```

To be on the list, also give your server a `name` of its own. The list refuses the default, `SixM server`, and
other names that sound official.

The address of the services starts with `https://`. Plain `http://` works only for services on the same computer.
Restart the server.

Then look at its log:

| Line in the log | What it means |
|---|---|
| `on the master list` | the server is on their list |
| `the keys that sign join tickets are known` | it is not on the list, and it can check accounts |
| `not on the master list; trying again` | they did not answer, or refused it; the line says why |
| `no news of the keys that sign join tickets` | they did not answer; without one answer, nobody joins with an account |

See [accounts and who may join](accounts.md) and [server lists](server-lists.md).

## Tell your players

Each player's launcher needs the address too. The launcher has no field for it. The player closes the launcher, opens
`%LOCALAPPDATA%\SixM\config.toml` with Notepad, adds these two lines at the end, and saves:

```toml
[services]
base_url = "https://services.example.net"
```

When the launcher starts again, it has a **Sign in** button. There the player makes an account. A code comes by mail,
and the account works after the player has typed it in.

The launcher and the server must use the same services. A player should add only the address of services they trust,
because their password goes there.
