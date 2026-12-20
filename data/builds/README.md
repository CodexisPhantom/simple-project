# Game build data

One file per game build, `data/builds/<build-id>.toml` (D12), holds that build's native ids,
hashes, offsets, signatures and task tokens; the client selects the file at runtime from the PE
timestamp plus a hash of the image, and refuses to start on an unknown build.

The full schema and complete native table are defined in milestone M2. M1 spike 2 committed the
first build file, `1794606036-7e4cf638cd8febe3.toml` for Xbox build 1.0.2.1, with provisional
reference `[identity]` and `[scan]` blocks and the three required tick native ids; the identity and
scan values are pending in-game verification (no committed evidence yet), and M2-002 completes the
schema and the native table.
