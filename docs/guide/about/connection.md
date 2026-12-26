# From click to in game

This is what happens after a player presses **Connect**. Read it to understand a message of the launcher, or why a
player cannot join your server.

> [!WARNING]
> **Not tried in the game.** The server side is tested with bots. The launcher and the client have not gone this way
> with a real game.

```mermaid
sequenceDiagram
  accTitle: From Connect to standing in the world
  accDescr: The launcher checks the files and starts the layer. The SixM client in the game then connects to the server. The server refuses with a reason or welcomes the player. It sends the list of resources, the client asks for the files it lacks, the server sends them, and the client checks them and starts the client scripts.
  participant L as Launcher
  participant C as Client in game
  participant S as Server
  L->>L: check the files
  L->>C: start the layer
  C->>S: hello
  alt cannot join
    S-->>C: refused, and why
  else can join
    S-->>C: welcome
    S->>C: list of resources
    C->>S: files I lack
    S->>C: the files
    C->>C: check, start scripts
  end
```

The hello says which SixM and which game build this is, and the name of a guest. A player with an account shows a
join ticket instead, which the launcher got from the central services before it started the game.

## Step by step

The launcher shows these steps while they happen.

1. **Check the files.** The layer is closed, the game is where it was, and one copy of SixM is in place. A newer
   SixM is installed first.
2. **Start** the layer. It starts the game.
3. **Load SixM.** The layer loads the client into the game.
4. **Start the game.** The first start after an update takes several minutes.
5. **Join the server.** The client connects to the server over UDP. The connection is encrypted, and the client
   checks that the server has the [key](../players/trust.md#the-key-of-a-server) you trust.
6. **You are in.** The server sends where the others are, 20 times a second unless its owner changes that.

## Why a server says no

The server refuses a player when it is full, when their account is banned, when it wants an account and they have
none, when their game build differs from the one it asks for, or when their SixM speaks another version of the
protocol. The player is told which. See [who is refused](../server/accounts.md#who-is-refused).

## The files of resources

The server sends a player the manifest of each resource, its client and shared scripts, its files and its page. It
never sends server scripts. The client checks every file against its hash before anything runs, and keeps them, so
that the next join downloads only what changed.

## Next

- [The parts of SixM](how-it-works.md)
- [What you see before you connect](../players/trust.md)
- [When something is wrong](../players/problems.md)
