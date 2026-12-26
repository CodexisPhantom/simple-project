# Cookbook

Short scripts for common jobs. They are one resource, [examples/cookbook](../examples/cookbook/): take the folder, or
only the file you need. Its tests run each recipe.

Two recipes use restricted commands, and one removes players, so `sixm dev cookbook` alone does not start it. Make a
folder for a server, put the resource into its `resources/` folder, and write this `server.toml` beside that:

```toml
# server.toml
[resources]
start = ["cookbook"]
[capabilities.cookbook]
grant = ["command.motd", "command.boot", "players.admin"]
```

`sixm dev <folder>` then runs it. Type `online` in its console.

## The manifest

Each script has to be in the manifest, with what it needs.

```toml title="cookbook/resource.toml"
manifest_version = 1
name = "cookbook"
version = "0.1.0"
description = "Short scripts, one file for each"

client_scripts = ["client/main.lua"]
server_scripts = [
    "server/online.lua",
    "server/answer.lua",
    "server/counter.lua",
    "server/announce.lua",
    "server/shared_value.lua",
    "server/kick.lua",
    "server/others.lua",
    "server/joins.lua",
]

capabilities = [
    "kvp.read", "kvp.write", "net.trigger", "players.admin", "players.read",
    "statebag.read", "statebag.write",
]

[[events]]
name = "cookbook:notice"
direction = "server_to_client"
fields = { text = "string:1..200" }

[[commands]]
name = "online"

[[commands]]
name = "roll"

[[commands]]
name = "visit"

[[commands]]
name = "motd"
restricted = true
args = { text = "string:1..200" }

[[commands]]
name = "boot"
restricted = true
args = { who = "player", reason = "string:1..200" }
```

## List who is online

Type `online`.

```lua title="cookbook/server/online.lua"
-- `online` lists who is on the server.
RegisterCommand("online", function()
    local players = GetPlayers()
    print(`{#players} online`)
    for _, player in players do
        print(`{player}: {GetPlayerName(player)}, {GetPlayerPing(player)} ms`)
    end
end)
```

## Answer one player

`roll` answers only the player who typed it.

```lua title="cookbook/server/answer.lua"
-- `roll` answers whoever typed it: a player in their game, the console here.
RegisterCommand("roll", function(player: PlayerId?)
    local text = `you rolled {math.random(1, 6)}`
    if player then
        TriggerClientEvent("cookbook:notice", player, { text = text })
    else
        print(text)
    end
end)
```

## Show what the server sends

The client side of the two recipes that send text.

```lua title="cookbook/client/main.lua"
RegisterNetEvent("cookbook:notice")

AddEventHandler("cookbook:notice", function(notice: Event_notice)
    print(notice.text)
end)
```

## Count something for good

The number is still there after a restart.

```lua title="cookbook/server/counter.lua"
-- A number that is still there after a restart. Stored values are text.
local visits = tonumber(GetResourceKvp("visits")) or 0

RegisterCommand("visit", function()
    visits += 1
    SetResourceKvp("visits", tostring(visits))
    print(`visit number {visits}`)
end)
```

## Say something every few minutes

Change the number in the file to say it more or less often: `300` is every five minutes. A test cannot wait
more than a minute, so the example uses 45 seconds.

```lua title="cookbook/server/announce.lua"
-- Tells everybody something again and again.
local seconds = 45

CreateThread(function()
    while true do
        Wait(seconds * 1000)
        TriggerClientEvent("cookbook:notice", nil, { text = "Read the rules: example.net/rules" })
    end
end)
```

## Keep a value that every game can read

A state bag holds it, so a player who joins later sees it too.

```lua title="cookbook/server/shared_value.lua"
-- A value that every player's game can read at any time, also one who joins later.
RegisterCommand("motd", function(_, args: Command_motd)
    GlobalState.motd = { value = args.text, replicated = true }
end)
```

## Remove a player

`boot 3 too loud` removes player 3.

```lua title="cookbook/server/kick.lua"
-- `boot <player> <reason>` removes a player. Who may type it is for the server owner to say.
RegisterCommand("boot", function(_, args: Command_boot)
    local name = GetPlayerName(args.who)
    KickPlayer(args.who, args.reason)
    print(`removed {name}: {args.reason}`)
end)
```

## See who joins and who leaves

There is no event for it, so this looks once a second.

```lua title="cookbook/server/joins.lua"
-- There is no event for a player who joins or leaves. Looking once a second does it.
local here = {}

CreateThread(function()
    while true do
        local now = {}
        for _, player in GetPlayers() do
            now[player] = here[player] or GetPlayerName(player)
            if not here[player] then
                print(`{now[player]} joined`)
            end
        end
        for player, name in here do
            if not now[player] then
                print(`{name} left`)
            end
        end
        here = now
        Wait(1000)
    end
end)
```

## Know when another resource starts or stops

The host fires both events.

```lua title="cookbook/server/others.lua"
-- The host tells each resource when another one starts or stops.
AddEventHandler("onResourceStart", function(other)
    print(`{other.resource} started`)
end)

AddEventHandler("onResourceStop", function(other)
    print(`{other.resource} stopped`)
end)
```

## Next

- [What a resource may do](permissions.md)
- [The script API](../../api/README.md)
