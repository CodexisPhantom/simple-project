# Before you connect

A server sends programs that run in your game. Connect only to servers you trust.

## What the server says of itself

When you type an address, the launcher shows what the server says:

- its name and description,
- how many players are on it, and how many it takes,
- whether you need an account,
- a warning if it uses a version that your launcher does not speak.

Nobody checks these texts. A server can also say nothing: **This server says nothing about itself.** You can go there
all the same.

## The key of a server

Each server has a **key**, a long number that only it has. It tells the launcher that it talks to the same server as
before.

- **A server from the list**: the list has its key. The launcher compares it by itself.
- **Another server, the first time**: the launcher asks **Do you trust this server?** and shows the key. Compare it
  with the key that the people who run the server gave you. Then press **Trust it and connect**.
- **Later**: the launcher does not ask again.

## When the key is different

- **... is not the server you know**: the server has another key than before. Either it was set up again, or somebody
  pretends to be it. Ask the people who run it for the new key. Only if it matches, open
  `%LOCALAPPDATA%\SixM\servers.txt`, delete the line of this server, and connect again.
- **... is not the server on the list**: another server answers at this address. Choose another server, or tell the
  people who run this one.

## Next

- [Join a server by its address](join.md)
- [What leaves your computer](privacy.md)
