# ADR-0039: The tests of a resource run in `sixm-spec`

## Status
Accepted; refines [ADR-0018](0018-scripting-experience.md) item 7

## Context
M7-011 puts the runner of `sixm test` into `apps/bot`. An app holds no logic (rule 6), an app cannot call
another one as a library, and the author of a resource would need a second program beside `sixm`.

## Decision
Add the core crate `sixm-spec` at `crates/core/spec/`. It has a server and a client without the game, runs
the files in `tests/` in them and writes the report. `sixm test` only calls it. The functions a test calls
stay in `sixm-scripting`, which owns everything a script can call.

## Consequences
- `sixm test` is one program with nothing beside it, and links neither CEF nor a socket of its own.
- The server of a test is the host of scripts and not the program `sixm-server`. What only that program has,
  such as entities, is not there in a test.

## Alternatives rejected
- A module of `sixm-bot`: the bot is a client over the network, and a test needs neither a network nor a bot.
- A module of `sixm-scripting`: the client side needs `sixm-client-core`, which depends on it.
