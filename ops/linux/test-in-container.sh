#!/usr/bin/env bash
# The part of test.sh that runs in its container, as a server owner with sudo. The package is in the home
# directory, with a resource beside it.
set -euo pipefail
unit=sixm-server
state=/var/lib/sixm

fail() {
    echo "FAILED: $*" >&2
    sudo journalctl -u $unit | grep -v 'event="metrics"' | tail -n 40 >&2
    for log in /tmp/bots.log /tmp/ninth.log /tmp/console.log; do
        if [ -f $log ]; then
            echo "--- $log" >&2
            tail -n 30 $log >&2
        fi
    done
    exit 1
}
wait_for() {
    for _ in $(seq 60); do
        if "$@" > /dev/null 2>&1; then return; fi
        sleep 0.5
    done
    fail "waited for: $*"
}
# No `grep -q`: with pipefail the writer it leaves behind would fail the line.
journal_has() { sudo journalctl -u $unit | grep -- "$1" > /dev/null; }
journal_count() { sudo journalctl -u $unit | grep -c -- "$1"; }
listens_times() { [ "$(journal_count ' listening ')" -ge "$1" ]; }
fingerprint() { sudo journalctl -u $unit | grep -o 'server fingerprint: sha256:.*' | tail -n 1; }
info() {
    exec 3<> /dev/tcp/127.0.0.1/30210
    printf 'GET /info.json HTTP/1.0\r\n\r\n' >&3
    cat <&3
    exec 3>&-
}
players_are() { info | grep "\"players_online\":$1," > /dev/null; }

mkdir /tmp/guide
tar -xzf sixm-server-*-linux.tar.gz -C /tmp/guide --wildcards '*/server/install-linux.md'
guide=$(echo /tmp/guide/*/server/install-linux.md)
# Runs the commands of one section of the guide, as the package has it.
step() {
    local commands
    commands=$(awk -v title="## $1" \
        '/^##/ { here = $0 == title } here && /^```/ { code = !code; next } here && code' "$guide")
    [ -n "$commands" ] || fail "the guide has no commands for $1"
    printf '\n=== %s ===\n%s\n---\n' "$1" "$commands"
    (eval "$commands")
}

# shellcheck source=/dev/null
. /etc/os-release
echo "$PRETTY_NAME, $(uname -m)"
tar -tvzf sixm-server-*-linux.tar.gz

step Install
ldd /usr/local/bin/sixm-server | tee /tmp/ldd
if grep 'not found' /tmp/ldd; then fail "a library is missing"; fi
systemd-analyze verify /etc/systemd/system/$unit.service || fail "systemd-analyze verify"

step Configure
step Firewall
# What this test sets differently: 8 places, and a resource that runs.
sudo sed -i 's/^max_players = 32$/max_players = 8/' $state/config.toml
printf 'grant phone command.broadcast\nensure phone\n' | sudo tee -a $state/server.cfg > /dev/null
step Start
wait_for listens_times 1
[ "$(systemctl is-active $unit)" = active ] || fail "not active"
step Logs
sudo sh -c "grep ' listening ' $state/logs/server/server-*.log" || fail "no log file"

printf '\n=== who may read what ===\n'
sudo stat -c '%a %U:%G %n' $state $state/config.toml $state/server.cfg $state/server-identity.toml
[ "$(sudo stat -c %a $state/server-identity.toml)" = 600 ] || fail "the key is open"
for file in config.toml server-identity.toml; do
    if sudo -u nobody cat $state/$file > /dev/null 2>&1; then fail "anybody reads $file"; fi
done

printf '\n=== a resource reloads ===\n'
wait_for journal_has 'developer mode'
echo '-- saved again' | sudo tee -a $state/resources/phone/server/main.lua > /dev/null
wait_for journal_has 'phone reloaded'
journal_has 'phone reloaded' && echo reloaded

printf '\n=== 8 players for a minute, and no 9th ===\n'
sixm-bot --server 127.0.0.1:30210 --bots 8 --duration 60s > /tmp/bots.log 2>&1 &
bots=$!
wait_for players_are 8
info
echo
if sixm-bot --server 127.0.0.1:30210 --name ninth --duration 5s > /tmp/ninth.log 2>&1; then
    fail "a 9th got in"
fi
grep 'server is full. Server limit: 8' /tmp/ninth.log || { cat /tmp/ninth.log; fail "not refused as full"; }
sleep 45
players_are 8 || fail "they did not all stay"
wait "$bots" || { tail -n 40 /tmp/bots.log; fail "a bot did not stay"; }
tail -n 8 /tmp/bots.log

printf '\n=== upgrade while it runs ===\n'
before=$(fingerprint)
configs=$(sudo sha256sum $state/config.toml $state/server.cfg)
process=$(systemctl show -p MainPID --value $unit)
step Install
step Upgrade
wait_for listens_times 2
[ "$(systemctl show -p MainPID --value $unit)" != "$process" ] || fail "not restarted"
[ "$(fingerprint)" = "$before" ] || fail "another key"
[ "$(sudo sha256sum $state/config.toml $state/server.cfg)" = "$configs" ] || fail "the config changed"
[ "$(systemctl is-enabled $unit)" = enabled ] || fail "not enabled"
systemctl status $unit --lines 5

printf '\n=== stop ===\n'
sudo systemctl stop $unit
systemctl show -p ActiveState -p Result -p ExecMainStatus $unit | tee /tmp/stopped
grep -x 'Result=success' /tmp/stopped > /dev/null || fail "not a clean stop"
grep -x 'ExecMainStatus=0' /tmp/stopped > /dev/null || fail "not a clean stop"
log=$(sudo sh -c "ls -t $state/logs/server/*.log | head -n 1")
sudo tail -n 4 "$log"
sudo grep 'interrupted, stopping' "$log" > /dev/null || fail "the log does not have the stop"
[ -z "$(sudo tail -c 1 "$log")" ] || fail "the last line is cut off"

[ -z "$(sudo find $state/dumps -type f -size +0)" ] || fail "there is a crash record"

rm -f /tmp/console.log
{
    # Ctrl+C once the server runs and has answered, and also when it never does, so nothing hangs.
    (wait_for grep 'nobody is banned' /tmp/console.log) || true
    (wait_for grep ' listening ' /tmp/console.log) || true
    sudo pkill -INT -x sixm-server
} &
echo banlist | step Console 2>&1 | tee /tmp/console.log
grep 'nobody is banned' /tmp/console.log > /dev/null || fail "no console"
wait
step Start
wait_for listens_times 3

step Uninstall
if [ -e /usr/local/bin/sixm-server ] || [ -e /etc/systemd/system/$unit.service ]; then fail "left behind"; fi
[ "$(systemctl is-active $unit || true)" = inactive ] || fail "still active"
sudo ls -l $state
sudo test -f $state/server-identity.toml || fail "the key is gone"
sudo grep -x 'max_players = 8' $state/config.toml > /dev/null || fail "the config is gone"

printf '\n=== installed again ===\n'
step Install
step Start
wait_for listens_times 4
[ "$(fingerprint)" = "$before" ] || fail "another key"
sudo grep -x 'max_players = 8' $state/config.toml > /dev/null || fail "the config was overwritten"
echo "OK"
