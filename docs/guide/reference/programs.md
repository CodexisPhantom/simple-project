# Programs

An exit code is the number a program leaves when it ends. A script can read it.

| Exit code | Meaning, for all four programs |
|---|---|
| 0 | it did what was asked |
| 1 | something is wrong with a file, a setting, the machine or the resource |
| 2 | it does not understand the command line |

## sixm-server

The game server.

```text
usage: sixm-server [--config <path>] [--record <path>] [--record-max-mb <n>] [--resource <path>] [--resmon <address>]
```

| Option | What it does |
|---|---|
| `--config <path>` | the [settings file](../server/settings.md); without it, `server.toml` in the data folder |
| `--record <path>` | write what players send into a file, to replay a problem |
| `--record-max-mb <n>` | the largest that file may get, `256` by default |
| `--resource <path>` | start one more resource from outside the `resources` folder |
| `--resmon <address>` | in developer mode, send resource costs to `sixm resmon`; only `127.0.0.1` |
| `--help`, `-h` | show the usage line |

An option and its value may also be written `--config=<path>`. A recording holds what players sent, so keep it
private.

## sixm

The tool of resource developers.

```text
usage: sixm <command>

  new <name> [--template basic|server|ui]  write a new resource into the folder <name>
  dev [path] [--resmon <address>]          run a server for a resource, or for a folder with a
                                           server.toml, and reload what is saved
  lint [path]                              say what is wrong with a resource
  test [path]                              run the tests of a resource, without the game
  pack [path] [-o <file>]                  write a resource into one .sixm file
  sign <path> -k <key file>                sign a folder or .sixm file; a key comes from
                                           `openssl rand -base64 32`
  types [path]                             write what an editor has to know, after each change of
                                           resource.toml
  resmon [--json] [--server <address>]     show what each resource of a `sixm dev` costs
  kvp delete <resource> [--server <folder>]  forget what a resource stored; stop the server first

[path] is the folder you are in when you leave it out.
```

`sixm dev` runs the program `sixm-server`, which has to be in the same folder as `sixm`. `sixm resmon` and
`sixm dev` use `127.0.0.1:30121` unless you name another address. `sixm help` does not exist: use `sixm --help`.

## sixm-launcher

The window players use, on Windows.

```text
Usage: sixm-launcher [sixm://<host>[:<port>]]
       sixm-launcher --version | --help
```

A `sixm://` link names a server. The launcher asks before it joins.

## sixm-services

The central services: accounts and the launcher's server list.

```text
usage: sixm-services [--config <path>]
```

| Option | What it does |
|---|---|
| `--config <path>` | the settings file; without it, `config.toml` in the data folder |
| `--help`, `-h` | show the usage line |
