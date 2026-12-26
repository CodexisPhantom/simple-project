# Resource developer guide

From an empty folder to a signed resource on a server. A resource is a package of scripts that changes what a
server does, such as a chat or a game mode. Scripts are written in [Luau](https://luau.org), a form of Lua.

This guide is written by hand, and so are the [examples](examples/) next to it; every block of a script or a
manifest in it is a part of one of them, and CI checks and runs them. The reference of the script API is not:
[`docs/api/`](../api/README.md) and [`types/luau/`](../../types/luau/) are generated from [`wit/`](../../wit/), so
a change goes there. For *why* something is as it is, each page links to the design in
[scripting.md](../plan/scripting.md).

> [!WARNING]
> **Not tried in the game.** There is no public build of the game client, so today you see the server side of a
> resource run, with its console. The client side runs in [tests](resources/testing.md), over a game that is not
> there.

## What do you want to do?

| You want to | Read |
|---|---|
| build the tools and set up your editor | [Getting started](resources/getting-started.md) |
| make your first resource, step by step | [Your first resource](resources/first-resource.md) |
| understand the server and client side before you write | [How resources work](resources/how-resources-work.md) |
| know what differs from FiveM | [Coming from FiveM](resources/coming-from-fivem.md) |
| copy a short script for a common job | [Cookbook](resources/cookbook.md) |
| say what your resource is and has | [The manifest](resources/manifest.md) |
| write scripts, threads and handle errors | [Scripts](resources/scripts.md) |
| make client and server talk, add commands | [Events, exports and commands](resources/events.md) |
| know what a resource may do, and keep data | [What a resource may do](resources/permissions.md) |
| show HTML over the game | [A page](resources/page.md) |
| test without the game | [Tests](resources/testing.md) |
| give your resource to a server | [Shipping](resources/shipping.md) |
| look up a function | [Script API](../api/README.md) |

The commands of `sixm` are in the [reference](reference/programs.md#sixm).
