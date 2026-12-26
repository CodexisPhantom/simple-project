# Words

The words of SixM, in the order of the alphabet.

| Word | What it means |
|---|---|
| Account | a player's name and password at central services. A server without services has none |
| ACE, principal | a right that a server owner gives players, and who gets it: see [rights for players](../server/admin.md#rights-for-players) |
| Capability | something a resource may do, such as reading player names. The manifest asks for it |
| Central services | programs that give accounts and the server list of the launcher. A server works without them |
| Client | the part of SixM that runs inside the game, `sixm-client.dll`; also the player's side of a resource |
| Command | a word typed in a console or chat, which a resource handles |
| Compatibility layer, layer | a program that runs the console version of the game on a computer |
| Convar | a setting in `server.toml` for resources. Scripts cannot read it yet |
| Developer mode | the server starts unsigned resources and reloads them when you save. It is for your own tests |
| Digest | a fingerprint of the files of a resource. Another file, another digest |
| Event | a message between the server and a client, or inside one resource |
| Export | a function that a resource offers to other resources on the same side |
| Grant | an entry of `server.toml` that allows a resource a capability |
| Join ticket | what a signed-in player shows a server, made by the central services for that server |
| Key of a server | a long number that only one server has. Its fingerprint is printed when the server starts |
| KVP | the values a resource stores on the server. They are still there after a restart |
| Launcher | the window a player uses to find servers and start the game |
| Manifest | `resource.toml`: what a resource is, which scripts it has and what it may do |
| Mods folder | the folder from which a layer loads mods. SixM goes there |
| Page | HTML that a resource shows over the game |
| Protocol | the language of launcher, client and server. Both ends need the same one |
| Publisher | who made and signed a resource |
| Resource | a package of scripts that changes what a server does |
| Routing bucket | a separate copy of the world on the same server |
| Server | the program that players join, `sixm-server` |
| State bag | values on an entity, a player or the world that the other side can see |
| Tick | one step of the server. There are 30 in a second |
