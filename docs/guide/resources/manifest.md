# The manifest

A resource is a folder with a `resource.toml`. It replaces `fxmanifest.lua`, and it is data: the server knows
all about a resource before a line of it runs. An unknown key is an error. The whole reference is
[section 8 of scripting.md](../../plan/scripting.md#8-the-manifest); this is the manifest of
[phone](../examples/phone/resource.toml), piece by piece.

```toml title="phone/resource.toml"
manifest_version = 1
name = "phone"
version = "1.2.0"
```

These three are required. The name is what other resources, the console and the operator call it.

```toml title="phone/resource.toml"
shared_scripts = ["shared/config.lua"]
client_scripts = ["client/main.lua"]
server_scripts = ["server/main.lua"]

files = ["data/contacts.json", "ui/index.html", "ui/app.js"]
ui_page = "ui/index.html"
```

Scripts run in the order of the list, the shared ones first. `files` are all the files that scripts can read
and pages can load. What is in no list is not part of the package. Players get everything but the content of
the server scripts. They do get this manifest, so keep secrets out of it.

```toml title="phone/resource.toml"
capabilities = ["kvp.read", "kvp.write", "net.trigger", "players.read", "statebag.write", "ui.page"]
```

What the scripts may do. [What a resource may do](permissions.md) is about these.

```toml title="phone/resource.toml"
[limits]
memory_mb = 4
threads = 16
```

Less than the defaults, which is a promise to the operator. More than the defaults needs a line in the
`server.toml` of each server that runs it.

The rest declares what goes in and out: [events, exports and commands](events.md), and the
messages of the [page](page.md). The types of the fields, such as `"string:1..280"` or `"enum(dial,hangup)"`,
are [the same for all of them](../../plan/scripting.md#8-the-manifest). The host checks each value before
your script sees it.

A resource that needs another one says so, with the versions it works with
([helpdesk](../examples/helpdesk/resource.toml)):

```toml title="helpdesk/resource.toml"
dependencies = ["phone@^1.2"]
```

## Next

- [Scripts](scripts.md)
- [Events, exports and commands](events.md)
