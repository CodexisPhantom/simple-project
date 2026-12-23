-- report.* schema (services.md §8.1, "Diagnostics report upload"). The zips are files, not rows.
-- Every statement is idempotent so applying this file twice succeeds.
CREATE SCHEMA IF NOT EXISTS report;

CREATE TABLE IF NOT EXISTS report.diagnostics (
  id         uuid PRIMARY KEY,                   -- the file is <id>.zip
  account_id uuid NOT NULL REFERENCES account.account(id), -- no cascade: the file has to go first
  bytes      bigint NOT NULL,
  files      integer NOT NULL,                   -- entries in the zip
  has_dump   boolean NOT NULL,                   -- memory of the game, which nobody can scan
  created_at timestamptz NOT NULL
);

CREATE INDEX IF NOT EXISTS diagnostics_account ON report.diagnostics (account_id);
