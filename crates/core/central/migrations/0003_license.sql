-- license.* schema (services.md §5, "License keys").
-- Every statement is idempotent so applying this file twice succeeds.
CREATE SCHEMA IF NOT EXISTS license;

CREATE TABLE IF NOT EXISTS license.license (
  id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  key_hash       bytea NOT NULL UNIQUE,          -- 32 B, SHA-256 of the 32-byte license key
  server_key     bytea NULL UNIQUE,              -- 32 B, Ed25519 public key; null until the first certificate
  previous_key   bytea NULL,                     -- 32 B, kept only during a rotation window
  previous_until timestamptz NULL,
  operator_email citext NOT NULL,
  status         smallint NOT NULL DEFAULT 0,    -- 0 active, 1 revoked
  max_players    integer NOT NULL DEFAULT 0,     -- 0 = uncapped
  issued_at      timestamptz NOT NULL DEFAULT now(),
  expires_at     timestamptz NOT NULL,           -- issued_at + 1 year
  revoked_at     timestamptz NULL,
  revoke_reason  text NULL
);
