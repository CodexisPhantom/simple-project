# Game build data

One file per game build, `data/builds/<build-id>.toml` (D12), holds that build's native ids,
hashes, offsets, signatures and task tokens; the client selects the file at runtime from the PE
timestamp plus a hash of the image, and refuses to start on an unknown build.

The file format is defined in milestone M2. There is no build data yet: only Xbox build 1.0.2.1 is
known, and its data lands with M2.
