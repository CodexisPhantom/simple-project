-- account.* schema (services.md §3, "Accounts and sessions").
-- Every statement is idempotent so applying this file twice succeeds.
CREATE EXTENSION IF NOT EXISTS citext;

CREATE SCHEMA IF NOT EXISTS account;

CREATE TABLE IF NOT EXISTS account.account (
  id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  email             citext NOT NULL UNIQUE,
  email_verified_at timestamptz NULL,
  password_hash     text NOT NULL,               -- PHC string, ~97 bytes, self-describing parameters
  display_name      varchar(32) NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  disabled_at       timestamptz NULL,
  failed_attempts   smallint NOT NULL DEFAULT 0,
  locked_until      timestamptz NULL
);

CREATE TABLE IF NOT EXISTS account.email_verification (
  id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  account_id  uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  secret_hash bytea NOT NULL UNIQUE,             -- 32 B
  created_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL,              -- created_at + 24 h
  consumed_at timestamptz NULL
);

CREATE TABLE IF NOT EXISTS account.password_reset ( -- same shape, 30 min expiry
  id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  account_id  uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  secret_hash bytea NOT NULL UNIQUE,
  created_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL,
  consumed_at timestamptz NULL
);

CREATE TABLE IF NOT EXISTS account.mail_job (     -- outbox so a provider outage cannot lose a verify mail
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  to_address citext NOT NULL,
  template   text NOT NULL,                      -- 'verify_email' | 'password_reset'
  payload    jsonb NOT NULL,
  attempts   smallint NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(),
  sent_at    timestamptz NULL
);
