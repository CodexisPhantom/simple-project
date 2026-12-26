# What a resource may do

## You will have

A resource that asks for no more than it uses, and keeps its data in the right place.

## Capabilities

Nothing is allowed unless the manifest asks for it and the operator grants it
([the list, with the defaults](../../plan/scripting.md#5-capabilities)). Harmless ones are granted when you
declare them. For the others the resource does not start, and the log has the lines to paste:

```text
`phone` may not start: not granted: command.broadcast. server.toml can allow it:
[capabilities.phone]
grant = ["command.broadcast"]
```

A call without its capability is an error of the kind `capability-denied`. Ask for what you use and no more:
operators read this list, and `sixm lint` warns of what no script uses.

**The sandbox.** There is no `io`, no `require`, and nothing that starts a program or opens a connection
([the exact list](../../plan/scripting.md#42-sandbox-the-exact-list)). Files of the package are read with
[`LoadResourceFile`](../../api/resources.md). A payload has at most 1 KiB and 32 fields, and memory and time have
[limits](../../plan/scripting.md#43-memory-cap).

**Where to keep something:**

| | State bag | Stored value (KVP) |
|---|---|---|
| For | what clients or other resources see now | what is still there after a restart |
| Belongs to | an entity, a player or the world | your resource, nobody else reads it |
| Side | both, and the server copies it to the clients when you say so | the server only, there is none on a client |
| Design | [state bags](../../plan/scripting.md#104-state-bags) | [persistence](../../plan/scripting.md#107-per-resource-persistence-kvp-server-side-only) |

`phone` stores how many messages it has sent, and reads that when it starts:

```lua title="phone/server/main.lua"
local sent = tonumber(GetResourceKvp("sent")) or 0
```

A resource may write 60 times a second and no more, which is why [the thread of `phone`](scripts.md) stores the number once a
second instead of with each message.

**Never trust a client.** Its scripts run on the machine of a player, who can change them. Decide on the
server.

**Three things somebody from FiveM meets first:** events have to be declared, capabilities have to be granted,
and a client has neither stored values nor HTTP. The
page [Coming from FiveM](coming-from-fivem.md) lists more.

## Recap

- Nothing is allowed unless the manifest asks for it and the server owner grants it.
- A state bag holds what is true now. A stored value is still there after a restart.
- Never trust a client.

## Next

- [Shipping](shipping.md)
- [Script API](../../api/README.md)
