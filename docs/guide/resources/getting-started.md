# Getting started

Build the two programs once. They have to be in the same folder:

```sh
cargo build --release -p sixm-cli -p sixm-server
```

The two programs are then in `target/release`. Add that folder to your `PATH`, or type the path in place of `sixm`.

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

Keep `.sixm/` out of git, with a line in `.gitignore`: `sixm dev` keeps the key of its local server in that folder
of your resource.

Leave it running and save a file: the resource starts again within a second. When what you saved is no
valid script, the version that runs goes on, and the log says why
([hot reload](../../plan/scripting.md#73-hot-reload)):

```text
reload of demo failed, previous version is running: demo/server/main.lua:2: Expected ')' (to close '(' at line 1), got <eof>
```

The terminal is the console of the server. It takes the commands of your resource, `restart demo`, and
`resmon`, which shows what each resource costs.

**Your editor.** `sixm new` writes the types of the API and of your own manifest into `types/`, and the
settings for the language server [luau-lsp](https://github.com/JohnnyMorganz/luau-lsp). Run `sixm types demo`
after each change of the manifest. A global of a shared script is unknown to the language server until you
name it in `.luaurc`: `"globals": ["Config"]`.

**A server with several resources** is a folder with a `server.toml` and the resources in `resources/`.
`sixm dev <folder>` runs it. To follow this guide, copy the [examples](../examples/) into `resources/`, and write
this `server.toml`:

```toml
# server.toml
[resources]
start = ["helpdesk"]

[capabilities.phone]
grant = ["command.broadcast"]
```

`helpdesk` depends on `phone`, so both start. [Rights](permissions.md) are about the first line.

A third example, [tour](../examples/tour/resource.toml), is a whole resource without a page: `tour 5` sends every
player a ped that walks ahead, and the steps are counted and kept. It needs `game.spawn` and
`command.tour_reset` in the `grant` of `[capabilities.tour]`.

## Next

- [Your first resource](first-resource.md)
- [The manifest](manifest.md)
