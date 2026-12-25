#!/usr/bin/env bash
# The part of test.sh that runs in its container, as an operator with sudo. The package is in the home
# directory.
set -euo pipefail
unit=sixm-services
domain=services.test
config=/etc/sixm-services/config.toml

fail() {
    echo "FAILED: $*" >&2
    sudo journalctl -u $unit | grep -v 'event="metrics"' | tail -n 40 >&2
    sudo journalctl -u pebble | tail -n 20 >&2
    exit 1
}
wait_for() {
    for _ in $(seq 300); do
        if "$@" > /dev/null 2>&1; then return; fi
        sleep 0.5
    done
    fail "waited for: $*"
}
# No `grep -q`: with pipefail the writer it leaves behind would fail the line.
journal_has() { sudo journalctl -u $unit | grep -- "$1" > /dev/null; }
journal_count() { sudo journalctl -u $unit | grep -c -- "$1" || true; }
obtained() { [ "$(journal_count certificate_obtained)" -ge "$1" ]; }
healthy() { curl --silent --fail --max-time 5 https://$domain/v1/healthz; }
serial() { curl --silent --max-time 5 --output /dev/null --write-out '%{certs}' https://$domain/v1/healthz | grep 'Serial Number' | sed -n 1p; }
# The one account of the test: what answers POST /v1/sessions.
login() {
    curl --silent --max-time 30 --output /tmp/login.json --write-out '%{http_code}' \
        --header 'content-type: application/json' \
        --data '{"email":"drill@services.test","password":"correct horse battery"}' \
        https://$domain/v1/sessions
}
main_pid() { systemctl show -p MainPID --value $unit; }

mkdir /tmp/guide
tar -xzf sixm-services-*-linux.tar.gz -C /tmp/guide --wildcards '*/server-owner-guide.md'
guide=$(echo /tmp/guide/*/server-owner-guide.md)
# Runs the commands of one section of the guide, as the package has it, for the domain of the test.
step() {
    local commands
    commands=$(awk -v title="### $1" \
        '/^##/ { here = $0 == title } here && /^```/ { code = !code && /bash/; next } here && code' "$guide" |
        sed "s/services\.example\.net/$domain/g")
    [ -n "$commands" ] || fail "the guide has no commands for $1"
    printf '\n=== %s ===\n%s\n---\n' "$1" "$commands"
    (eval "$commands")
}

# shellcheck source=/dev/null
. /etc/os-release
echo "$PRETTY_NAME, $(uname -m)"

# The names of the test, and the ACME server.
echo "127.0.0.1 $domain" | sudo tee -a /etc/hosts > /dev/null
sudo systemd-run --unit=pebble --setenv=PEBBLE_VA_NOSLEEP=1 /usr/local/bin/pebble -config /pebble/pebble.json
pebble_answers() { curl --silent --fail --cacert /pebble/certs/pebble.minica.pem https://localhost:15000/roots/0; }
wait_for pebble_answers
# What a browser would trust after a certificate of Let's Encrypt: here the root of this run of Pebble.
pebble_answers > /tmp/root.pem
export CURL_CA_BUNDLE=/tmp/root.pem

step "Install the services"
ldd /usr/local/bin/sixm-services | tee /tmp/ldd
if grep 'not found' /tmp/ldd; then fail "a library is missing"; fi
systemd-analyze verify /etc/systemd/system/$unit.service /etc/systemd/system/$unit-backup.service \
    /etc/systemd/system/$unit-backup.timer || fail "systemd-analyze verify"
echo "systemd-analyze verify: exit 0"
printf '\n=== who may read what ===\n'
sudo stat -c '%a %U:%G %n' $config /etc/sixm-services/secrets.env /var/lib/sixm-services /var/backups/sixm-services
[ "$(sudo stat -c '%a %U' $config)" = '600 sixm-services' ] || fail "the config is open"
[ "$(sudo stat -c '%a %U' /etc/sixm-services/secrets.env)" = '600 root' ] || fail "the secrets are open"
key=$(sudo sed -n 's/^secret = "\(.*\)"/\1/p' $config)
token=$(sudo sed -n 's/^SIXM_SERVICES_ADMIN_TOKEN=//p' /etc/sixm-services/secrets.env)
[ ${#key} = 64 ] && [ ${#token} = 64 ] || fail "no new secrets"

step "Set the domain"
sudo sed -i -e "s/^domain = .*/domain = \"$domain\"/" \
    -e 's|^# acme_directory = .*|acme_directory = "https://localhost:14000/dir"\nacme_ca_file = "/pebble/certs/pebble.minica.pem"|' $config
step "Start the services"
wait_for journal_has certificate_obtained
wait_for healthy
step "Check the services"
echo
[ "$(journal_count 'event="start"')" = 1 ] || fail "not one start line"
sudo journalctl -u $unit | grep -e 'event="start"' -e certificate
[ "$(ps -o user= -p "$(main_pid)" | tr -d ' ')" != root ] || fail "it runs as root"
ps -o user:20=,cmd= -p "$(main_pid)"
curl --silent --fail https://$domain/v1/admin/x > /dev/null && fail "an admin route answers without a token"

printf '\n=== an account ===\n'
register=$(curl --silent --max-time 30 --output /tmp/register.json --write-out '%{http_code}' \
    --header 'content-type: application/json' \
    --data '{"email":"drill@services.test","password":"correct horse battery","display_name":"Drill"}' \
    https://$domain/v1/accounts)
echo "register: $register"
case $register in 2??) ;; *) cat /tmp/register.json; fail "not registered" ;; esac
# There is no mail provider here, so the address is confirmed by hand.
(cd / && sudo -u postgres psql sixm_services -c \
    "UPDATE account.account SET email_verified_at = now() WHERE email = 'drill@services.test'") ||
    fail "cannot confirm the address"
[ "$(login)" = 200 ] || { cat /tmp/login.json; fail "no login"; }
echo "login: 200"

printf '\n=== killed, it comes back ===\n'
before=$(main_pid)
sudo systemctl kill --signal=KILL $unit
back() { [ "$(main_pid)" != 0 ] && [ "$(main_pid)" != "$before" ] && healthy; }
wait_for back
wait_for journal_has certificate_loaded
sudo journalctl -u $unit | grep certificate_loaded | tail -n 1

printf '\n=== the certificate is renewed ===\n'
first=$(serial)
count=$(journal_count certificate_obtained)
wait_for obtained $((count + 1))
sudo journalctl -u $unit | grep certificate_obtained | tail -n 1
second=$(serial)
printf 'before: %s\nafter:  %s\n' "$first" "$second"
[ "$first" != "$second" ] || fail "the same certificate is served"

step "Back up now"
printf '\n=== the database is lost ===\n'
sudo systemctl stop $unit
(cd / && sudo -u postgres dropdb sixm_services) && echo "dropped sixm_services"
started=$(date +%s%N)
step "Restore a backup"
wait_for healthy
echo "restored and healthy after $(( ($(date +%s%N) - started) / 1000000 )) ms"
healthy
echo
[ "$(login)" = 200 ] || { cat /tmp/login.json; fail "no login after the restore"; }
echo "login after the restore: 200"

printf '\n=== upgrade while it runs ===\n'
secrets=$(sudo sha256sum $config /etc/sixm-services/secrets.env)
before=$(main_pid)
step "Upgrade the services"
wait_for back
[ "$(sudo sha256sum $config /etc/sixm-services/secrets.env)" = "$secrets" ] || fail "the config changed"
[ "$(login)" = 200 ] || fail "no login after the upgrade"
echo "login after the upgrade: 200"

printf '\n=== the ACME server is gone ===\n'
sudo systemctl stop pebble
wait_for journal_has certificate_expiring
sudo journalctl -u $unit | grep certificate_expiring | tail -n 1

printf '\n=== stop ===\n'
sudo systemctl stop $unit
systemctl show -p ActiveState -p Result -p ExecMainStatus $unit | tee /tmp/stopped
grep -x 'Result=success' /tmp/stopped > /dev/null || fail "not a clean stop"
grep -x 'ExecMainStatus=0' /tmp/stopped > /dev/null || fail "not a clean stop"

printf '\n=== no secret in the logs ===\n'
if sudo journalctl | grep -F -e "$key" -e "$token" > /dev/null; then fail "a secret is in the journal"; fi
# Not on the command line of sudo, which the journal keeps.
printf '%s\n' "$key" "$token" > /tmp/secrets
if sudo grep -r -F -f /tmp/secrets /var/lib/sixm-services > /dev/null; then fail "a secret is in a file"; fi
echo "the signing key and the admin token are nowhere in the journal or the state folder"
echo "OK"
