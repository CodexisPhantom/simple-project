-- Mail that is tried again, and a password that changes (services.md §3).
-- Every statement is idempotent so applying this file twice succeeds.
ALTER TABLE account.mail_job
  ADD COLUMN IF NOT EXISTS next_attempt_at timestamptz NULL; -- null once it is sent or given up
UPDATE account.mail_job SET next_attempt_at = created_at
  WHERE sent_at IS NULL AND attempts = 0 AND next_attempt_at IS NULL;
CREATE INDEX IF NOT EXISTS mail_job_due ON account.mail_job (next_attempt_at)
  WHERE next_attempt_at IS NOT NULL;

ALTER TABLE account.account
  ADD COLUMN IF NOT EXISTS password_changed_at timestamptz NULL; -- a login that began before it is refused

-- For the ON DELETE of the two references, and for the last mail of an account.
CREATE INDEX IF NOT EXISTS email_verification_account ON account.email_verification (account_id);
CREATE INDEX IF NOT EXISTS password_reset_account ON account.password_reset (account_id);
