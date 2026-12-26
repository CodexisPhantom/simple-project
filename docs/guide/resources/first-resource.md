# Your first resource

## You will have

A resource of your own, `hello`, made from an empty folder: the server greets the players, and each player's game
answers. You write five small files, check them, test both sides and run them on a server.

You need the two programs `sixm` and `sixm-server`: [build them](getting-started.md) first. It takes no game and no
second computer.

> [!NOTE]
> The finished files are in [examples/hello](../examples/hello/). You can copy them instead of typing.

## 1. Make the folders

In a folder of your own:

**Linux**

```sh
mkdir -p hello/server hello/client hello/tests
```

**Windows**

```powershell
mkdir hello\server, hello\client, hello\tests
```

## 2. Say what the resource is

Make `hello/resource.toml`. This file is the **manifest**. It names the scripts, what they may do, and every
message between the server and a client.

```toml title="hello/resource.toml"
manifest_version = 1
name = "hello"
version = "0.1.0"
description = "The server greets, and each player answers"

client_scripts = ["client/main.lua"]
server_scripts = ["server/main.lua"]

# What the scripts may do. The operator of a server has to grant it too.
capabilities = ["net.trigger", "players.read"]

[[commands]]
name = "greet"
args = { text = "string:1..80" }

[[events]]
name = "hello:greet"
direction = "server_to_client"
fields = { text = "string:1..80" }

[[events]]
name = "hello:answer"
direction = "client_to_server"
fields = { text = "string:1..80" }
```

## 3. Write the server script

The server script runs once, on the server. It adds the command `greet`, and prints what a player answers.

```lua title="hello/server/main.lua"
-- `greet <text>` in the console of the server.
RegisterCommand("greet", function(_, args: Command_greet)
    -- Without a player it goes to all of them.
    local receipt = TriggerClientEvent("hello:greet", nil, { text = args.text })
    print(`greeted {receipt.accepted} players`)
end)

-- Without this line the server does not take the event from a client.
RegisterNetEvent("hello:answer")

AddEventHandler("hello:answer", function(answer: Event_answer, player: PlayerId)
    print(`{GetPlayerName(player)} answered: {answer.text}`)
end)
```

## 4. Write the client script

The client script runs in the game of each player. It prints the greeting and answers.

```lua title="hello/client/main.lua"
RegisterNetEvent("hello:greet")

AddEventHandler("hello:greet", function(greeting: Event_greet)
    print(`the server says: {greeting.text}`)
    TriggerServerEvent("hello:answer", { text = "hello, server" })
end)
```

## 5. Check it

```sh
sixm lint hello
```

`lint` compares the scripts with the manifest. You should see `0 errors, 0 warnings`.

## 6. Test both sides

A test stands in for the other side: in the server test, for a client, and in the client test, for the server.

```lua title="hello/tests/server_spec.lua"
Test("the server takes the answer of a player", function()
    Expect(MockEvent("hello:answer", { text = "hello, server" })):toBe(true)
end)

Test("greet runs", function()
    ExecuteCommand(nil, "greet welcome")
    -- The command runs in the next tick, and its error would fail this test.
    Wait(0)
end)
```

```lua title="hello/tests/client_spec.lua"
Test("the client takes the greeting", function()
    Expect(MockEvent("hello:greet", { text = "welcome" })):toBe(true)
end)
```

```sh
sixm test hello
```

You should see a line that starts with `ok` for each of the three tests, and no line with `not ok`. **This shows that
the two sides understand each other.**

## 7. Run it on a server

```sh
sixm dev hello
```

The log says `hello 0.1.0 started`. The terminal is now the console of the server. Type this and press Enter:

```text
greet welcome
```

It answers `greeted 0 players`, because nobody is on the server. Change the text in `hello/server/main.lua`, for
example `greeted` to `said hello to`, save, and type the command again. The new text comes: the resource started again
by itself.

Stop the server with Ctrl+C.

> [!WARNING]
> **Not tried in the game.** A player's game has never run a client script. Step 6 is how you see that side today.

## Try it yourself

Add a command `online` that lists who is on the server, and the ping of each. Declare it in the manifest with a
`[[commands]]` block that has `name = "online"`. `GetPlayers` gives the numbers of the players.

<details>
<summary>Show a solution</summary>

Add this to `hello/server/main.lua`. The manifest already asks for `players.read`.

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

</details>

## Recap

- The manifest names every command, event and capability.
- The two sides talk only through what the manifest declares.
- `sixm lint` and `sixm test` check both without the game, and `sixm dev` starts again when you save.


```mermaid
sequenceDiagram
  accTitle: The two messages of hello
  accDescr: The console of the server runs the command greet. The server script sends hello:greet to the client script of each player. The client script sends hello:answer back.
  participant K as Console
  participant S as Server script
  participant C as Client script
  K->>S: greet welcome
  S->>C: hello:greet
  C->>S: hello:answer
```

`greet` is not restricted, so on a real server every player could send any text to everybody with it: before you use
it there, [make it a restricted command](events.md) and give the right only to those you trust.

## Next

- [How resources work](how-resources-work.md): the two sides, and what keeps them apart.
- [Events, exports and commands](events.md): limits, rates and the other ways to talk.
- [Cookbook](cookbook.md): short scripts for common jobs.
