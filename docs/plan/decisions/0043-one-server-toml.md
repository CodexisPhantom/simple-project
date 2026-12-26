# ADR-0043: One `server.toml`

## Status
Accepted. Amends [ADR-0017](0017-fivem-spirit.md).

## Context
A server owner had two files with two grammars: `config.toml`, the same name as the file of the launcher and the
client, and `server.cfg`, FiveM lines such as `ensure`, `set`, `add_ace` and `sv_dev_mode`. A setting had to be
looked for in both, and `config.toml` let an unknown table through, so that several programs could share it.

## Decision
The server reads one file, `server.toml`. An unknown name in any table stops the start with its line. There is no
reader of `server.cfg`; one found beside `server.toml` stops the start and says that it is not read. The client,
the launcher and the services keep `config.toml`.

## Consequences
- One grammar, one parser from a crate we already use, and editors understand it.
- Who comes from FiveM rewrites the lines once; the settings page of the guide has a table for that.
- The console keeps the FiveM command names (`ensure`, `start`, `stop`, `restart`). `stop` and `restart` have no
  line in the file: it says what runs at the start.

## Alternatives rejected
- Both files: two places to look for a setting.
- Reading `server.cfg` as well for a while: a second parser to keep, and no server is old enough to need it.
- YAML or JSON: a new dependency, and JSON takes no comments.
