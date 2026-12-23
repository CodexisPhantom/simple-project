-- What the retention pass needs (services.md §10).
-- Every statement is idempotent so applying this file twice succeeds.
ALTER TABLE license.license ALTER COLUMN operator_email DROP NOT NULL; -- null 30 days after revocation

-- The table with the most rows: a refresh every ten minutes adds one.
CREATE INDEX IF NOT EXISTS session_expires ON session.session (expires_at);
