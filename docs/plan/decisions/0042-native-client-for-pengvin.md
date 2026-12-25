# ADR-0042: A native Linux client for PengVIn

## Status
Accepted. Amends [ADR-0013](0013-platforms.md).

## Context
PengVIn loads the game as a native Linux process and runs mods in it, as shared objects, through a table of functions.
ADR-0013 rejected a native client because there was nothing to hook natively; PengVIn is that something. Three of its
facts force the shape:

- The code of the game keeps the Windows calling convention, and its threads have a Windows thread block.
- The game process has no network. A mod may start a program that has it, and gets one descriptor to it as its input.
- A mod draws over the game from pictures in memory. There are no shared textures, and no library is ever unloaded.

## Decision
The client is built a second time as `libsixm_client_pengvin.so`, for `x86_64-unknown-linux-gnu`. Only the mod differs:
`apps/client-pengvin` is its entry, and what PengVIn alone needs is in `sixm-host`. The connection to a server lives in a
helper program of ours, which the mod starts and talks to over a socket. Pages reach the screen as pictures in memory;
the shared textures that D10 chose stay what the Windows client uses.

## Consequences
- The client, its adapters and the client core build on Linux, and CI tests the built library against a host of our own.
- The mod interface is declared in our own tables, taken from the MIT part of PengVIn. No GPL code of it is in SixM.
- Messages take one more hop, over the socket, and there is one more program to ship and to keep from outliving the game.
- A change of the mod interface of PengVIn is seen only when somebody runs it.

## Alternatives rejected
- The Windows client under Proton only (ADR-0013 as it was): leaves out who runs the game with PengVIn.
- The network in the game process: PengVIn takes it away.
- PengVIn's own natives instead of ours: a second game adapter for the same build.
- A dependency on the `pengvin-mod` crate: CI cannot reach its repository, and we use a fraction of it.
