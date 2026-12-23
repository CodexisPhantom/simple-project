#!/bin/sh
# One backup of the database of the services (docs/plan/services-runbook.md, "Backups").
#
#   SIXM_BACKUP_DIR=/srv/sixm/backups PGHOST=... PGUSER=... PGPASSFILE=... PGDATABASE=sixm_services ops/backup.sh
#
# The connection comes from the PG* variables, so that no password is in the list of processes.
# SIXM_BACKUP_METRICS is the textfile folder of the node_exporter, for the alert BackupOld.
set -eu
umask 077
: "${SIXM_BACKUP_DIR:?is not set}" "${PGDATABASE:?is not set}"

name="$SIXM_BACKUP_DIR/sixm-$(date -u +%Y%m%dT%H%M%SZ).dump"
trap 'rm -f "$name.part"' EXIT
pg_dump --format=custom --no-owner --no-privileges --file="$name.part"
# A dump that broke off has no list of contents.
pg_restore --list "$name.part" >/dev/null
mv "$name.part" "$name"

# Deleted accounts are in the old ones, and docs/legal/privacy.md promises 14 days.
find "$SIXM_BACKUP_DIR" -name 'sixm-*.dump' -mtime +13 -delete

if [ -n "${SIXM_BACKUP_METRICS:-}" ]; then
    # The exporter runs as another user.
    (umask 022 && echo "sixm_backup_bytes $(wc -c <"$name")" >"$SIXM_BACKUP_METRICS/sixm_backup.prom")
fi
echo "$name"
