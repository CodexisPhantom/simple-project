# What works today

SixM is not finished. This page says what you can use now and what you cannot.

> [!WARNING]
> **Not tried in the game.** Nobody has joined a server in the real game yet. What the pages say about the game
> comes from the programs and their automatic tests.

## What you can use

| Part | State | How it was checked |
|---|---|---|
| Server | runs on Linux and Windows; you build it from the sources | automatic tests; bots join it |
| Many players | 1,024 players on one server, on an Apple M3 with bots | [the measurement](../server/monitoring.md#how-many-players-fit) |
| Resources, server side | run on the server, with reload while you edit | automatic tests, `sixm test` |
| Resources, client side | run in tests, over a game that is not there | `sixm test` |
| The `sixm` tool | `new`, `dev`, `lint`, `test`, `pack`, `sign` | automatic tests |
| Server package for Linux | builds and installs as a service | tried on Ubuntu 24.04 |

## What is written and not tried for real

| Part | What is missing |
|---|---|
| Launcher | nobody has used it by hand on a Windows computer |
| Client in the game | an early version was loaded into the game to read its version; nobody has joined a server with it |
| Pages of resources in the game | never seen in the game |
| Vehicles and people made by the server | it knows them [by name](../server/settings.md#net); nobody has seen one made in the game |
| Linux for players | nobody has tried a layer with the game this way |
| Central services | never run on a public computer; no mail provider tried |

## What there is not

- A public download of the launcher or the server.
- Public central services. So there are no SixM accounts for everybody, and no server list in the launcher.
- Combat between players.
- Some functions of the script API. They answer `this host does not serve`: every convar function (issue #559);
  on a server, every function that reads or makes a vehicle or person (issue #560); in a client script, the player
  functions and `InvokeNative`.
- The pages of servers inside the game on Linux.

## Next

- [Help with the first test in the game](../test-in-game.md)
- [Start your first server](../server/first-server.md)
- [Your first resource](../resources/first-resource.md)
