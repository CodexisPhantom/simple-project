# The parts of SixM

A **server** is a program that anybody can run. Players join it with the **launcher**, which starts their game with
SixM in it. **Resources** are packages of scripts that say what happens on a server.

GTA VI is made for game consoles. To run it on a computer, a player uses a **compatibility layer**. SixM works
beside the layer. It comes with no layer and no game.

```mermaid
flowchart TB
  accTitle: The parts of SixM
  accDescr: On the computer of a player, the launcher starts the layer, and the layer runs the game with the SixM client in it. The client and the launcher talk over the network with the server, which runs resources on the computer of its owner. Central services are optional and give accounts and a server list to both.
  subgraph player["Computer of a player"]
    launcher["Launcher"] -->|starts| layer["Layer"]
    layer -->|runs| game["Game with<br/>SixM client"]
  end
  subgraph owner["Computer of a server owner"]
    server["Server"] -->|runs| resources["Resources"]
  end
  player <-->|"port 30210"| owner
  player -.-> services["Central services<br/>(optional)"]
  owner -.-> services
```

## What each part does

| Part | Where it runs | What it does |
|---|---|---|
| Launcher, `sixm-launcher` | the computer of a player | sets the layer and the game up, installs and updates SixM, finds servers, starts the game |
| Client, `sixm-client.dll` | inside the game, loaded by the layer | talks with the server, shows the other players, runs the client scripts and pages of resources |
| Server, `sixm-server` | a Linux or Windows computer | lets players join, keeps the shared world, runs the server scripts |
| Resource | both, each side its own part | a chat, a game mode, a phone: whatever its scripts do |
| Central services, `sixm-services` | a Linux computer, if somebody runs them | accounts, and the server list in the launcher |

On Linux, one layer is a Linux program, PengVIn, and SixM is a mod in it instead of the DLL.

## Who decides what

- The **owner of a server** decides the name, the rules, who joins and which resources run. Nobody has to be asked,
  and there is no key to get.
- The **server** decides about the world. What a client sends is checked, because the player can change their own
  computer.
- A **resource** may only do what its manifest asks for and the server owner grants.
- **Nobody** turns the game's own people and traffic on: the streets of a server are empty, and no setting changes
  that. Who is on them comes from players and resources.
- A **player** decides which servers to trust. A server sends scripts that run in their game.

## What people often get wrong

- **"I need the central services to run a server."** No. Players can always join by the address of your server.
- **"The launcher comes with the game."** No. You bring the game and a layer.
- **"My client script can keep the score."** It can, and the player can change it. Keep what counts on the server.

## Next

- [From click to in game](connection.md)
- [Which layers work](../players/layers.md)
- [Your first server](../server/first-server.md)
- [Getting started with resources](../resources/getting-started.md)
