# Coming from FiveM

You know resources, events and `server.cfg` already. Most names are the same. This page lists what is different. A
FiveM resource does not run unchanged.

## The manifest

| In FiveM | In SixM |
|---|---|
| `fxmanifest.lua`, which is Lua | [`resource.toml`](manifest.md), which is data |
| `fx_version`, `game` | `manifest_version = 1` |
| `client_scripts`, `server_scripts`, `shared_scripts`, `files`, `ui_page`, `dependencies` | the same names |
| `exports` and `server_export` lines | `[[exports]]`, with the types of the arguments |
| nothing to declare for events or commands | `[[events]]`, `[[commands]]` and `[[ui_callbacks]]` declare each one |
| no list of what a resource may do | `capabilities`, which the server owner may have to grant |

## The language

Scripts are [Luau](https://luau.org), not Lua 5.4. Most code runs as it is. These do not:

| Not there | Instead |
|---|---|
| `goto`, `<const>`, `<close>`, `__gc` | |
| the operators `& | ~ << >>` | the `bit32` library |
| backtick hashes | a backtick string is a string with values in it |
| `Citizen.CreateThread`, `Citizen.Wait` | `CreateThread`, `Wait` |
| `vector3(x, y, z)` | `vector.create(x, y, z)` |
| `json` | events carry tables; a stored value is text that you build and read yourself |
| `require` | list the files in the manifest, or call an export |
| `io`, HTTP requests | read a listed file with `LoadResourceFile`; there are no requests |

## Events

| In FiveM | In SixM |
|---|---|
| `RegisterNetEvent(name, handler)` | `RegisterNetEvent(name)`, then `AddEventHandler(name, handler)` |
| the global `source` | the second argument of the handler on the server |
| any arguments | one table with the fields the manifest declares, at most 1 KiB |
| `TriggerClientEvent(name, -1, ...)` | `TriggerClientEvent(name, nil, payload)` |
| `TriggerEvent` runs the handlers at once | they run once your thread waits or ends |
| you declare no rate | each event has a rate; what is over it is dropped |
| `playerConnecting`, `playerDropped` | there are none: compare [`GetPlayers`](../../api/players.md#getplayers) over time |
| `onResourceStart(name)`, also for itself | `onResourceStart` with `{ resource = name }`, for other resources only |

## Commands, exports, pages

| In FiveM | In SixM |
|---|---|
| `RegisterCommand(name, handler, restricted)` | `restricted = true` in the manifest, and no third argument |
| the handler gets `source`, a list of words, the line | the player or `nil`, a table of the declared arguments by name, the line |
| the console is `source` 0 | the console is `nil` |
| `exports("name", handler)`, `exports.other:name()` | the same, declared in the manifest; the export may not `Wait` |
| `RegisterNUICallback` with a `cb` | the handler returns the answer |
| `https://cfx-nui-<resource>/<name>` | `https://<resource>.sixm/__callback/<name>` |

## The game

Client scripts reach the game through [typed functions](../../api/entities.md), such as `GetEntityCoords`, not through
natives. A vehicle or person that a client script makes is seen by that player only. There are no objects or props.

Stored values (`SetResourceKvp`) and state bags keep their names. A resource reads only its own stored values, and only
on the server.

## Not there yet

The [script API](../../api/README.md) lists some functions that answer `this host does not serve` today:

- every convar function, such as `GetConvar`,
- on a server, every function that reads or makes a vehicle or person,
- in a client script, `GetPlayers` and the other player functions, and `InvokeNative`.

## The server

There is no `server.cfg`: one [`server.toml`](../server/settings.md) holds every setting. The `ensure` lines are the
list `start` of `[resources]`, `set` and `setr` are `[convars.server]` and `[convars.shared]`, and `add_ace` and
`add_principal` are `[rights."<principal>"]` and `[groups]`. What a resource may do beyond the harmless is in
`[capabilities.<resource>]`. Scripts cannot read a convar yet. A name that the server does not know stops the start.
[From server.cfg](../server/settings.md#from-servercfg).

There is no license key and no list you have to be on.

## Next

- [Your first resource](first-resource.md)
- [The script API](../../api/README.md)
