#!/bin/sh
# Installs or upgrades the services from the unpacked package, on a computer that has PostgreSQL: the user,
# the database with its role, the config with new keys, and the units. It never overwrites a config, a
# secret or a database, so it is run again for an upgrade.
#
#   sudo ./provision.sh
set -eu
[ "$(id -u)" = 0 ] || { echo "run it with sudo" >&2; exit 1; }
cd "$(dirname "$0")"

id -u sixm-services >/dev/null 2>&1 ||
    useradd --system --home-dir /var/lib/sixm-services --shell /usr/sbin/nologin sixm-services

# PostgreSQL knows the user of the system (peer authentication), so there is no password of the database.
# The role owns its database, and can do nothing else.
(cd / && runuser -u postgres -- psql --quiet --set=ON_ERROR_STOP=1) <<'SQL'
SELECT 'CREATE ROLE "sixm-services" LOGIN'
    WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'sixm-services') \gexec
SELECT 'CREATE DATABASE sixm_services OWNER "sixm-services" TEMPLATE template0 ENCODING ''UTF8'''
    WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'sixm_services') \gexec
REVOKE ALL ON DATABASE sixm_services FROM PUBLIC;
SQL

install -d -m 0755 /etc/sixm-services /usr/local/lib/sixm-services
install -d -o sixm-services -g sixm-services -m 0750 /var/lib/sixm-services /var/lib/sixm-services/reports
install -d -o sixm-services -g sixm-services -m 0700 /var/backups/sixm-services

random() { od -An -tx1 -N32 /dev/urandom | tr -d ' \n'; }
# Writes a file from its template, with a new secret in place of @...@, unless it is there. The secret
# goes through the environment, so that it is in no list of processes.
secret_file() {
    template=$1 file=$2 owner=$3
    [ -e "$file" ] && return
    (umask 077 && SECRET=$(random) awk '{ sub(/@[A-Z_]+@/, ENVIRON["SECRET"]); print }' "$template" >"$file.part")
    chown "$owner" "$file.part"
    mv "$file.part" "$file"
}
secret_file config.toml /etc/sixm-services/config.toml sixm-services:sixm-services
secret_file secrets.env /etc/sixm-services/secrets.env root:root

install -m 0755 sixm-services /usr/local/bin/
install -m 0755 backup.sh restore.sh /usr/local/lib/sixm-services/
install -m 0644 sixm-services.service sixm-services-backup.service sixm-services-backup.timer /etc/systemd/system/
systemctl daemon-reload
echo "Installed. Set your domain in /etc/sixm-services/config.toml before the first start."
