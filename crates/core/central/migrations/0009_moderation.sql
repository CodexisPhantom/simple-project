-- Moderation of the master list (services.md §6.4).
-- Every statement is idempotent so applying this file twice succeeds.
ALTER TABLE listing.server
  ADD COLUMN IF NOT EXISTS moderation smallint NOT NULL DEFAULT 0, -- 0 ok, 1 flagged by reports, 2 delisted
  ADD COLUMN IF NOT EXISTS moderated_at timestamptz NULL;          -- the last decision: older reports are done

CREATE TABLE IF NOT EXISTS listing.server_report (
  id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  server_id           uuid NOT NULL REFERENCES listing.server(id),
  reporter_account_id uuid NOT NULL REFERENCES account.account(id) ON DELETE CASCADE,
  category            varchar(32) NOT NULL,
  text                varchar(512) NOT NULL,
  created_at          timestamptz NOT NULL
);

CREATE INDEX IF NOT EXISTS server_report_server ON listing.server_report (server_id, created_at);
