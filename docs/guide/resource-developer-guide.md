# Resource developer guide

From an empty folder to a signed resource on a server. A resource is a package of scripts that changes what a
server does, such as a chat or a game mode. Scripts are written in [Luau](https://luau.org), a form of Lua.

This guide is written by hand, and so are the [examples](examples/) next to it; every block of a script or a
manifest in it is a part of one of them, and CI checks and runs them. The reference of the script API is not:
[`docs/api/`](../api/README.md) and [`types/luau/`](../../types/luau/) are generated from [`wit/`](../../wit/), so
a change goes there. For *why* something is as it is, each page links to the design in
[scripting.md](../plan/scripting.md).

What does not work yet: there is no public build of the game client, so today you see the server side of a
resource run, with its console. The client side runs in [tests](resources/testing.md), over a game that is not
there.

## Pages

1. [Getting started](resources/getting-started.md): your first resource, and your editor.
2. [The manifest](resources/manifest.md): what `resource.toml` says.
3. [Scripts](resources/scripts.md): server, client, threads, time and errors.
4. [Events, exports and commands](resources/events.md): how the parts talk.
5. [What a resource may do](resources/permissions.md): capabilities, sandbox and storage.
6. [Shipping](resources/shipping.md): check, pack and sign.
7. [A page](resources/page.md): HTML over the game.
8. [Tests](resources/testing.md): run your resource without the game.

The commands of `sixm` are in the [reference](reference/programs.md#sixm).
