# Events, exports and commands

All three are declared in the manifest first. A script that uses one that is not declared is an error, and
`sixm lint` finds it before a server does.

**Events** go between a server and its clients. The direction is part of the declaration, so a client cannot
send what only the server may ([rules and limits](../../plan/scripting.md#101-net-events)):

```toml title="phone/resource.toml"
[[events]]
name = "phone:send"
direction = "client_to_server"
rate = 2
burst = 4
fields = { to = "player", text = "string:1..280" }
```

The receiving side registers the event and handles it. On the server the second argument is the player it came
from. The server knows that itself, a client cannot claim to be somebody else:

```lua title="phone/server/main.lua"
RegisterNetEvent("phone:send")

AddEventHandler("phone:send", function(message: Event_send, player: PlayerId)
    deliver(GetPlayerName(player), message.to, message.text)
    Player(player).state.lastMessage = { value = GetGameTimer(), replicated = true }
end)
```

The host has checked the types and the rate. Whether *this* player may do *this* is for your script to check.

**Exports** are functions for other resources on the same side. They return at once
([rules](../../plan/scripting.md#102-exports)). `phone` declares and registers one:

```toml title="phone/resource.toml"
[[exports]]
name = "sent"
side = "server"
returns = "u32"
```

```lua title="phone/server/main.lua"
exports("sent", function(): number
    return sent
end)
```

`helpdesk` calls it:

```lua title="helpdesk/server/main.lua"
RegisterCommand("calls", function()
    print(`{exports["phone"]:sent()} messages so far`)
end)
```

**Commands** are typed in the chat or in a console. The arguments are declared, so your handler gets values of
the right type, and somebody who types something else reads how to use it
([rules](../../plan/scripting.md#103-commands)):

```toml title="phone/resource.toml"
[[commands]]
name = "broadcast"
restricted = true
args = { repeats = "u8:1..3", text = "string:1..280" }
```

```lua title="phone/server/main.lua"
RegisterCommand("broadcast", function(_, args: Command_broadcast)
    for _ = 1, args.repeats do
        deliver("server", nil, args.text)
        Wait(Config.pause * 1000)
    end
end)
```

```text
repeats: number out of range; usage: broadcast <repeats: u8> <text: string>
```

A `restricted` command takes two permissions, and both are in `server.toml`:

```toml
# server.toml
# The resource may handle the command.
[capabilities.phone]
grant = ["command.broadcast"]

# These players may type it.
[rights."group.mod"]
allow = ["command.broadcast"]
```

The first is for [the resource](../../plan/scripting.md#103-commands), the second for
[the player](../../plan/scripting.md#108-player-permissions-a-minimal-ace-model). The console of the server needs
only the first.

## Next

- [What a resource may do](permissions.md)
- [Tests](testing.md)
