-- listing.* schema (services.md §6, "Master list and heartbeat").
-- Every statement is idempotent so applying this file twice succeeds.
CREATE SCHEMA IF NOT EXISTS listing;

CREATE TABLE IF NOT EXISTS listing.server (
  id               uuid PRIMARY KEY REFERENCES license.license(id), -- one listing per license, with its id
  public_key       bytea NOT NULL,               -- 32 B, the key that registered: it signs the heartbeats
  name             varchar(64) NOT NULL,
  address          varchar(64) NOT NULL,         -- signed; host:port, IPv6 in brackets
  region           varchar(16) NOT NULL,
  tags             text[] NOT NULL DEFAULT '{}',
  players_online   integer NOT NULL DEFAULT 0,
  max_players      integer NOT NULL DEFAULT 0,
  tick_rate        smallint NOT NULL DEFAULT 30,
  protocol_version integer NOT NULL,
  info             jsonb NOT NULL DEFAULT '{}',  -- capped at 1 KiB by the handler
  info_digest      bytea NOT NULL,               -- 16 B
  last_sequence    bigint NOT NULL DEFAULT 0,    -- monotonic guard against replay
  listed           boolean NOT NULL DEFAULT true,
  first_seen_at    timestamptz NOT NULL DEFAULT now(),
  last_heartbeat_at timestamptz NOT NULL DEFAULT now(),
  observed_ip      inet NULL                     -- truncated; mismatch is a metric, not an error
);

CREATE INDEX IF NOT EXISTS server_listed_heartbeat ON listing.server (last_heartbeat_at DESC) WHERE listed;
