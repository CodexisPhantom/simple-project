# How resources work

## You will have

A picture of how a resource runs: two sides that share nothing, what the server checks, and how it starts and
stops.

## What a resource is

A **resource** is a folder with a manifest, scripts and files. It is how anything happens on a server beyond players
walking and driving: a chat, a job, a race. The server starts the resources its owner names, and sends each player the
part that runs in their game.

## Two sides that share nothing

One resource has two sides. The **server** side runs once, on the server. The **client** side runs once in the game of
every player. Each has its own Lua state: a variable you set on one side does not exist on the other, not even from a
shared script, which runs on both, once on each.

So the sides talk. They have three ways to do it:

| Way | Direction | For |
|---|---|---|
| [Events](events.md) | server to client, or client to server | something happened: a message, a request |
| [State bags](permissions.md) | both, kept by the server | what somebody is or has now: fuel, a job, the message of the day |
| [A page](page.md) | page to client script and back | menus and displays over the game |

```mermaid
flowchart TB
  accTitle: How the parts of a resource talk
  accDescr: The server script sends events to the client script, and the client script sends events back. The client script sends messages to the page, and the page calls the client script. Only the server script stores values.
  server["Server script"] -->|"TriggerClientEvent"| client["Client script"]
  client -->|"TriggerServerEvent"| server
  client -->|"SendNUIMessage"| page["Page (HTML)"]
  page -->|"fetch"| client
  server -->|"SetResourceKvp"| store[("Stored values")]
```

## The server decides

A player can change everything that runs on their own computer, client scripts too. So a server script takes what a
client sends as a wish, not as a fact. The host checks the types, the sizes and the rate of an event before your script
sees it. Whether *this* player may do *this now* is yours to check.

## Declared before it runs

The manifest names every event, export, command and page message, with the types of its fields, and every capability.
That has two effects. A typo is an error that `sixm lint` finds, not a message that never arrives. And the owner of a
server can read what a resource wants before they run it.

## A life: started and stopped

```mermaid
stateDiagram-v2
  accTitle: The states of a resource
  accDescr: A resource that is absent is starting after ensure or start, then started. If something is wrong it is failed. A started resource that is stopped is stopped, and can start again.
  [*] --> absent
  absent --> starting: ensure or start
  starting --> started: scripts ran
  starting --> failed: something is wrong
  started --> stopped: stop
  stopped --> starting: start
  failed --> starting: start, after the fix
```

A resource that `dependencies` names starts first and stays while the other runs. `restart` stops and starts it, and
what depends on it, again. When a resource stops, its scripts, threads, commands and state bag values go away. What it
stored with `SetResourceKvp` stays.

The host tells the other resources with the events `onResourceStart` and `onResourceStop`. There is no event for a
player who joins or leaves: a script that needs that looks at [`GetPlayers`](../../api/players.md#getplayers) now and
then, as one [recipe](cookbook.md#see-who-joins-and-who-leaves) does.

## Usual mistakes

- **A global that the other side should see.** It does not. Send an event, or set a state bag.
- **An event without `RegisterNetEvent`** on the side that receives it.
- **Money or health counted on the client.** Count it on the server.
- **A missing grant.** Harmless capabilities come when the manifest asks. For others the owner of the server names them
  in `server.toml`, and the log has the lines ready to copy.
- **A long loop without `Wait`.** The server stops a script that runs too long in one go.

## Recap

- Server and client each have their own Lua state. They talk through events, state bags and pages.
- The server decides.
- Everything a resource says is declared in its manifest.

## Next

- [Your first resource](first-resource.md), if you have not made one yet.
- [What a resource may do](permissions.md)
- [Coming from FiveM](coming-from-fivem.md)
