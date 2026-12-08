# `sixm-security` keys, signatures and the token envelope

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-security, type/feature
- Size: M
- Depends on: M3-010
- Budget: none

## Context

Every credential SixM has is an Ed25519 signature over a fixed, versioned byte layout: the 15-minute
session token, the 60-second join ticket and the license certificate
([security.md §7](../security.md#7-identity-on-the-wire),
[services.md §3.1](../services.md#31-token-format)). The primitive and the key-set lookup come first
because three callers need the same verification — the services, the game server and the launcher —
and because a server must verify a ticket **locally** while `auth` is unreachable
([security.md §7.2](../security.md#7-identity-on-the-wire)).

Two properties are the whole point of this issue. First: a verification key is never embedded in the
binary as "the" key; verification goes through a `KeySet` addressed by `kid`, so one release carries
several keys and a rotation is a data change. Second: every lookup fails closed — an unknown `kid` or
an unknown `key_id` refuses, it does not fall back to the newest key.

## Scope

- `crates/core/security/src/key.rs`: `KeyId`, `PublicKey`, `KeySet`, the `key_id` derivation from the
  SubjectPublicKeyInfo, and the fingerprint form used by certificate pinning (a SHA-256 over the SPKI,
  consumed by M3-018).
- `crates/core/security/src/signature.rs`: Ed25519 sign and verify over a byte slice, `KeySet` lookup
  by `kid`, and the refusal path for a tampered byte, an unknown `kid` and a wrong length.
- `crates/core/security/src/token.rs`: the shared envelope — fixed layout helpers (version byte,
  `kid`, `issued_at`, `expires_at`, signature), the sign and verify entry points the three concrete
  formats call, and the 60-second clock-skew allowance as one constant.
- `crates/core/security/tests/token_vectors.rs`: the known-answer vectors for the primitive and the
  envelope (the concrete format vectors belong to M3-019).
- `Cargo.toml` (workspace): the Ed25519 dependency in `[workspace.dependencies]`, no default features
  that pull in heavy code (rule 7 of `00-context.md` §5.3).

## Out of scope

- The three concrete formats and their field tables — `SessionToken` (115 B), `JoinTicket` (163 B),
  `LicenseCertificate` (135 B) — and their fuzz targets: M3-019.
- Nonce redemption of a join ticket (M3-005) and admission (M3-005).
- The QUIC certificate, its pinning and trust-on-first-use: M3-018.
- License file parsing, `ServerIdentity` keypair generation and the services' key custody: M8.
- Update-manifest verification in the launcher: M8.

## Acceptance criteria

- Known-answer vectors: a committed public key, message and signature verify; one flipped bit in the
  message, one in the signature and one in the key each fail with the "invalid signature" error rather
  than a panic.
- An unknown `kid` and an unknown `key_id` both fail closed — the test asserts the specific error
  variant, not only that the call returned an error, so a future fallback path cannot slip in
  (security work order row 2).
- A `KeySet` with two keys verifies a signature made by either and names which key verified; a key
  removed from the set stops verifying on the next call.
- Signature verification covers exactly `bytes[0..N]` of the versioned structure with no extra
  domain-separation byte prepended: a structure whose version byte is mutated fails verification,
  because the version byte is the type tag (security work order row 2's "no domain byte").
- The clock-skew allowance is one constant used by all three formats, and a test at 59 s and 61 s past
  expiry pins the boundary.
- `cargo test -p sixm-security` and `cargo xtask layering` pass; no new dependency has default
  features that pull a second crypto stack into the workspace.

## Notes / references

- Open question for the plan owner: [security.md §1](../security.md#1-crates-and-modules) names
  `key.rs`, `signature.rs` and `token.rs`, while
  [services.md §1](../services.md#1-crates-and-modules) names `keys.rs` and a `token/` directory with
  `token.rs`, `session.rs`, `join_ticket.rs`, `license_certificate.rs`. This issue follows security.md
  and notes that the three concrete formats (M3-019) will likely want the `token/` split anyway; one of
  the two documents should be corrected.
- "No domain byte" is taken literally: the version byte inside the signed range is the type tag, so a
  session token cannot be replayed as a join ticket even though both start with `version = 1`. If the
  reviewer reads the row differently, the change is a one-byte prefix and a protocol-level decision —
  raise it before implementation, not during it.
- The fingerprint derivation is shared with M3-018 so the launcher and the server compute the same 32
  bytes from the same key.
