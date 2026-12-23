-- Any server may be on the master list: there are no licenses (ADR-0041).
-- Every statement is idempotent so applying this file twice succeeds.
ALTER TABLE listing.server DROP CONSTRAINT IF EXISTS server_id_fkey;
DROP SCHEMA IF EXISTS license CASCADE;

-- The id was the one of the license. It is made from the key now, so that nobody has to give it out.
-- A server from before registers again by itself.
DELETE FROM listing.server_report r USING listing.server s
  WHERE s.id = r.server_id AND s.id <> encode(substring(sha256(s.public_key) FOR 16), 'hex')::uuid;
DELETE FROM listing.server
  WHERE id <> encode(substring(sha256(public_key) FOR 16), 'hex')::uuid;

ALTER TABLE listing.server
  ADD COLUMN IF NOT EXISTS accounts varchar(8) NOT NULL DEFAULT 'optional'; -- required, optional, off
CREATE UNIQUE INDEX IF NOT EXISTS server_public_key ON listing.server (public_key);
