#!/bin/sh
# Restores a backup into a new database (docs/plan/services-runbook.md, "Backups"). It never touches one
# that exists.
#
#   PGHOST=... PGUSER=... PGPASSFILE=... ops/restore.sh <file.dump> <name of the new database>
#
# SIXM_DB_OWNER names the role of the services, when the one who restores is not it.
set -eu
[ $# -eq 2 ] || { echo "usage: ops/restore.sh <file.dump> <name of the new database>" >&2; exit 2; }

owner=${SIXM_DB_OWNER:-}
createdb --template=template0 ${owner:+--owner="$owner"} "$2"
[ -z "$owner" ] || psql --dbname="$2" --quiet --set=ON_ERROR_STOP=1 --command="REVOKE ALL ON DATABASE \"$2\" FROM PUBLIC"
pg_restore --exit-on-error --single-transaction --no-owner --no-privileges ${owner:+--role="$owner"} --dbname="$2" "$1"
# Sessions that ended since the backup would live again, and mails that were sent would go out again.
psql --dbname="$2" --quiet --set=ON_ERROR_STOP=1 --single-transaction <<'SQL'
UPDATE session.session SET revoked_at = now() WHERE revoked_at IS NULL;
UPDATE account.mail_job SET next_attempt_at = NULL WHERE next_attempt_at IS NOT NULL;
SQL
echo "$2 is ready"
