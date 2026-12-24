# Resource developer guide

From an empty folder to a signed resource on a server. This guide is written by hand, and so are the
[examples](examples/) next to it; every block of a script or a manifest below is a part of one of them, and
CI checks and runs them. The reference of the script API is not: [`docs/api/`](../api/README.md) and
[`types/luau/`](../../types/luau/) are generated from [`wit/`](../../wit/), so a change goes there. For *why*
something is as it is, each section links to the design in [scripting.md](../plan/scripting.md).

What does not work yet: there is no public build of the game client, so today you see the server side of a
resource run, with its console. The client side runs in [tests](#8-tests), over a game that is not there.

## 1. Getting started

Build the two programs once. They have to be in the same folder:

```sh
cargo build --release -p sixm-cli -p sixm-server
```

Then make a resource and run it:

```sh
sixm new demo
sixm dev demo
```

`sixm new` has three templates: `basic` (a command and an event), `server` (threads, stored values, an
export) and `ui` (a page). Choose one with `--template`. `sixm dev` starts a server in developer mode with
only this resource. Its log says:

```text
demo 0.1.0 started, sha256:14a7d1ddccc2, not signed: only developer mode starts it
```

Leave it running and save a file: the resource starts again within a second. When what you saved is no
valid script, the version that runs goes on, and the log says why
([hot reload](../plan/scripting.md#73-hot-reload)):

```text
reload of demo failed, previous version is running: demo/server/main.lua:2: Expected ')' (to close '(' at line 1), got <eof>
```

The terminal is the console of the server. It takes the commands of your resource, `restart demo`, and
`resmon`, which shows what each resource costs.

**Your editor.** `sixm new` writes the types of the API and of your own manifest into `types/`, and the
settings for the language server [luau-lsp](https://github.com/JohnnyMorganz/luau-lsp). Run `sixm types demo`
after each change of the manifest. A global of a shared script is unknown to the language server until you
name it in `.luaurc`: `"globals": ["Config"]`.

**A server with several resources** is a folder with a `server.cfg` and the resources in `resources/`.
`sixm dev <folder>` runs it. To follow this guide, copy the [examples](examples/) into `resources/`, and write
this `server.cfg`:

```cfg
grant phone command.broadcast
ensure helpdesk
```

`helpdesk` depends on `phone`, so both start. Section 5 is about the first line.

A third example, [tour](examples/tour/resource.toml), is a whole resource without a page: `tour 5` sends every
player a ped that walks ahead, and the steps are counted and kept. It needs `grant tour game.spawn` and
`grant tour command.tour_reset`.

## 2. The manifest

A resource is a folder with a `resource.toml`. It replaces `fxmanifest.lua`, and it is data: the server knows
all about a resource before a line of it runs. An unknown key is an error. The whole reference is
[section 8 of scripting.md](../plan/scripting.md#8-the-manifest); this is the manifest of
[phone](examples/phone/resource.toml), piece by piece.

```toml
manifest_version = 1
name = "phone"
version = "1.2.0"
```

These three are required. The name is what other resources, the console and the operator call it.

```toml
shared_scripts = ["shared/config.lua"]
client_scripts = ["client/main.lua"]
server_scripts = ["server/main.lua"]

files = ["data/contacts.json", "ui/index.html", "ui/app.js"]
ui_page = "ui/index.html"
```

Scripts run in the order of the list, the shared ones first. `files` are all the files that scripts can read
and pages can load. What is in no list is not part of the package. Players get everything but the content of
the server scripts. They do get this manifest, so keep secrets out of it.

```toml
capabilities = ["kvp.read", "kvp.write", "net.trigger", "players.read", "statebag.write", "ui.page"]
```

What the scripts may do. Section 5 is about these.

```toml
[limits]
memory_mb = 4
threads = 16
```

Less than the defaults, which is a promise to the operator. More than the defaults needs a line in the
`server.cfg` of each server that runs it.

The rest declares what goes in and out: [events, exports and commands](#4-events-exports-and-commands), and the
messages of the [page](#7-a-page). The types of the fields, such as `"string:1..280"` or `"enum(dial,hangup)"`,
are [the same for all of them](../plan/scripting.md#8-the-manifest). The host checks each value before
your script sees it.

A resource that needs another one says so, with the versions it works with
([helpdesk](examples/helpdesk/resource.toml)):

```toml
dependencies = ["phone@^1.2"]
```

## 3. Scripts

Scripts are [Luau](https://luau.org), which runs most Lua 5.4 code
([the differences](../plan/decisions/0038-luau.md)). Each resource has one state on the server and one on each
client. They share no variables, not even those of a shared script: it runs on both sides, once on each.
All scripts of one side of a resource share their globals:

```lua
Config = {
    -- Seconds between two messages of a broadcast.
    pause = 5,
}
```

A file runs once, from top to bottom, when the resource starts. What goes on longer is a thread. It runs until
it waits, and everything else has its turn meanwhile:

```lua
CreateThread(function()
    while true do
        Wait(1000)
        if isDirty then
            isDirty = false
            SetResourceKvp("sent", tostring(sent))
        end
    end
end)
```

The handlers of events and commands are threads as well, so they may wait. The handler of an export may not.

**Time.** A resource has 0.5 ms of each tick on the server, by default. What waits costs nothing. A script that
runs longer in one go is stopped, and `pcall` does not catch that
([CPU budget](../plan/scripting.md#44-cpu-budget)). The time is that of the clock on the wall, so on a
machine that is busy with something else a short script can be stopped too. Only the thread that ran ends, and a
resource that does it five times within a second is stopped as a whole. Do little at a time, and look at the
column `over` of `resmon`.

**Coroutines.** A resource has at most 4,096 of them alive on a server, unless its operator says otherwise
with `sv_max_threads`, and 64 on a client. Each thread and each handler that waits is one. `CreateThread` raises an
error when there is no room. A run of a handler or a timeout that finds none is dropped, and the log of the host
says how many.

**Errors** name the resource, the file and the line, and the way there
([format](../plan/scripting.md#74-errors-with-resourcefileline-and-a-trace)):

```text
[phone] error: server/main.lua:42: attempt to index nil with 'count'
  server/main.lua:42  in function 'loadContacts'
  server/main.lua:12  in main chunk
```

## 4. Events, exports and commands

All three are declared in the manifest first. A script that uses one that is not declared is an error, and
`sixm lint` finds it before a server does.

**Events** go between a server and its clients. The direction is part of the declaration, so a client cannot
send what only the server may ([rules and limits](../plan/scripting.md#101-net-events)):

```toml
[[events]]
name = "phone:send"
direction = "client_to_server"
rate = 2
burst = 4
fields = { to = "player", text = "string:1..280" }
```

The receiving side registers the event and handles it. On the server the second argument is the player it came
from. The server knows that itself, a client cannot claim to be somebody else:

```lua
RegisterNetEvent("phone:send")

AddEventHandler("phone:send", function(message: Event_send, player: PlayerId)
    deliver(GetPlayerName(player), message.to, message.text)
    Player(player).state.lastMessage = { value = GetGameTimer(), replicated = true }
end)
```

The host has checked the types and the rate. Whether *this* player may do *this* is for your script to check.

**Exports** are functions for other resources on the same side. They return at once
([rules](../plan/scripting.md#102-exports)). `phone` declares and registers one:

```toml
[[exports]]
name = "sent"
side = "server"
returns = "u32"
```

```lua
exports("sent", function(): number
    return sent
end)
```

`helpdesk` calls it:

```lua
RegisterCommand("calls", function()
    print(`{exports["phone"]:sent()} messages so far`)
end)
```

**Commands** are typed in the chat or in a console. The arguments are declared, so your handler gets values of
the right type, and somebody who types something else reads how to use it
([rules](../plan/scripting.md#103-commands)):

```toml
[[commands]]
name = "broadcast"
restricted = true
args = { repeats = "u8:1..3", text = "string:1..280" }
```

```lua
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

A `restricted` command takes two permissions, and both are lines of `server.cfg`:

```cfg
# The resource may handle the command.
grant phone command.broadcast
# These players may type it.
add_ace group.mod command.broadcast allow
```

The first is for [the resource](../plan/scripting.md#103-commands), the second for
[the player](../plan/scripting.md#108-player-permissions-a-minimal-ace-model). The console of the server needs
only the first.

## 5. What a resource may do

**Capabilities.** Nothing is allowed unless the manifest asks for it and the operator grants it
([the list, with the defaults](../plan/scripting.md#5-capabilities)). Harmless ones are granted when you
declare them. For the others the resource does not start, and the log has the line to paste:

```text
`phone` may not start: not granted: command.broadcast. server.cfg can allow it:
grant phone command.broadcast
```

A call without its capability is an error of the kind `capability-denied`. Ask for what you use and no more:
operators read this list, and `sixm lint` warns of what no script uses.

**The sandbox.** There is no `io`, no `require`, and nothing that starts a program or opens a connection
([the exact list](../plan/scripting.md#42-sandbox-the-exact-list)). Files of the package are read with
[`LoadResourceFile`](../api/resources.md). A payload has at most 1 KiB and 32 fields, and memory and time have
[limits](../plan/scripting.md#43-memory-cap).

**Where to keep something:**

| | State bag | Stored value (KVP) |
|---|---|---|
| For | what clients or other resources see now | what is still there after a restart |
| Belongs to | an entity, a player or the world | your resource, nobody else reads it |
| Side | both, and the server copies it to the clients when you say so | the server only, there is none on a client |
| Design | [state bags](../plan/scripting.md#104-state-bags) | [persistence](../plan/scripting.md#107-per-resource-persistence-kvp-server-side-only) |

`phone` stores how many messages it has sent, and reads that when it starts:

```lua
local sent = tonumber(GetResourceKvp("sent")) or 0
```

A resource may write 60 times a second and no more, which is why the thread above stores the number once a
second instead of with each message.

**Never trust a client.** Its scripts run on the machine of a player, who can change them. Decide on the
server.

**Three things somebody from FiveM meets first:** events have to be declared, capabilities have to be granted,
and a client has neither stored values nor HTTP. The
[whole table](../plan/scripting.md#6-fivem-concepts-kept) has every difference.

## 6. Shipping

```sh
sixm lint phone
sixm pack phone -o phone.sixm
```

`sixm lint` compares the scripts with the manifest. A typo in the name of an event looks like this, and the exit
code is 1:

```text
server/main.lua:5: error: the manifest declares no net event `phone:recieve`
```

`sixm pack` writes one file, which a server takes in its `resources` folder like a folder. The same files always
give the same bytes.

**Signing.** Outside of developer mode a server starts only packages that are signed. Make a key once, and keep
it to yourself:

```sh
openssl rand -base64 32 > my.key
sixm sign phone.sixm -k my.key
```

It prints what an operator needs: a `sv_trusted_key` line for `server.cfg`, which says that they trust you, and
an `[[enabled]]` entry for `trust.toml`, which says that they want exactly this version. The entry has the
[digest](../plan/scripting.md#3-data) of the package, so each new version needs a new one. Without them the
package does not start, and the log says which is missing:

```text
phone 1.2.0 may not start: it is not signed
```

**What happens at a player's side.** At join a client gets the client side of each resource: the manifest, the
client and shared scripts, the files and the page. It compares every file with its hash and all of them with
the signed digest. A downloaded package that fails its hash does not run, nor does what depends on it. The
other resources do. What was checked stays in a cache, so the next join loads only what changed
([the whole way](../plan/scripting.md#46-sending-client-packages-to-the-client-at-join)).

## 7. A page

A resource can have one page of HTML over the game, its `ui_page`. The messages between the page and the scripts
are declared like events:

```toml
[[ui_callbacks]]
name = "send"
direction = "page_to_script"
fields = { to = "u32", text = "string:1..280" }
returns = "bool"
```

A client script answers the page:

```lua
RegisterNUICallback("send", function(message: Callback_send): boolean
    SetNuiFocus(false, false)
    TriggerServerEvent("phone:send", { to = message.to, text = message.text })
    return true
end)
```

The page calls it with `fetch`:

```js
form.addEventListener("submit", (event) => {
  event.preventDefault();
  const message = { to: Number(form.elements.to.value), text: form.elements.text.value };
  fetch("https://phone.sixm/__callback/send", { method: "POST", body: JSON.stringify(message) });
});
```

`sixm new panel --template ui` makes a page that works. How pages run, what they may load and how focus works
is in [ui.md](../plan/ui.md). `SetNuiFocus` is a request: a player who holds Escape for 2 s always has the
keyboard and the mouse back, and for the next 5 s every request is refused. `ui:focus_lost` says so with
`escape`; do not ask again from its handler. A client without a browser says so once in its log and drops what the scripts do
with their page. The scripts run on.

## 8. Tests

`sixm test phone` runs the files in `tests/`, without the game, without a browser and without a second player.
A file named `server…_spec.lua` is one more script on a server with one player on it, and one named
`client…_spec.lua` is one more on a client. No manifest lists them, so nobody else gets them.

```lua
Test("a message is counted", function()
    local before = exports.phone:sent()
    Expect(MockEvent("phone:send", { to = 1, text = "hello" })):toBe(true)
    Expect(exports.phone:sent()):toBe(before + 1)
end)
```

`MockEvent` is the other side: the client in a server test, and the server or the page in a client test. What
it says goes through the same checks as from a real one. It returns `true` for an event, the answer of the
script for a page, and `nil` with the reason when it was refused. Two more functions,
`After(milliseconds, run)` and `ExpectType(value, "number")`, do what their names say.

- `Wait(60000)` in a test is over at once.
- A test may do what its resource may do, and all it asks for is granted.
- A test fails when anything in the resource raises an error while it runs.
- Each file starts with a new server or client. The tests in one file share it.
- What `dependencies` names has to be in a folder beside the resource.

The report has a line per test in the [Test Anything Protocol](https://testanything.org), and the exit code
is 1 when one failed:

```text
ok 1 - tests/client_spec.lua: the page sends a message
```
