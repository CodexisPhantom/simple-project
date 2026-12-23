-- session.* schema (services.md §3, "Accounts and sessions").
-- Every statement is idempotent so applying this file twice succeeds.
CREATE SCHEMA IF NOT EXISTS session;

CREATE TABLE IF NOT EXISTS session.session (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  chain_id     uuid NOT NULL,                    -- the login all rows of a rotation come from
  account_id   uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  refresh_hash bytea NOT NULL UNIQUE,            -- 32 B, SHA-256 of the 32-byte refresh token
  parent_id    uuid NULL REFERENCES session.session(id) ON DELETE SET NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  last_used_at timestamptz NOT NULL DEFAULT now(),
  expires_at   timestamptz NOT NULL,             -- created_at + 30 days
  revoked_at   timestamptz NULL,                 -- set by a rotation too: the token is used up
  client_ip    inet NULL,                        -- truncated to /24 or /64
  user_agent   varchar(128) NULL
);

CREATE INDEX IF NOT EXISTS session_chain ON session.session (chain_id);
-- For the ON DELETE of the two references.
CREATE INDEX IF NOT EXISTS session_account ON session.session (account_id);
CREATE INDEX IF NOT EXISTS session_parent ON session.session (parent_id);
