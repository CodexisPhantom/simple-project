#!/bin/sh
# Removes what install.sh and the launcher itself have put there, without root. Asks before it deletes
# the settings and logs; `--keep-data` or `--delete-data` answer for it.
set -eu
data=${XDG_DATA_HOME:-$HOME/.local/share}
config=${XDG_CONFIG_HOME:-$HOME/.config}
state=${XDG_STATE_HOME:-$HOME/.local/state}/sixm
program=$HOME/.local/bin/sixm-launcher

rm -f "$program" "$program.old" "$program.part" "$program.new"
rm -f "$data/applications/sixm-launcher.desktop"
# The line that made it the one for sixm:// links. Other programs in the same line stay.
for list in "$config/mimeapps.list" "$data/applications/mimeapps.list"; do
    [ -f "$list" ] || continue
    sed -i -e 's#^\(x-scheme-handler/sixm=.*\)sixm-launcher\.desktop;\{0,1\}#\1#' \
        -e '/^x-scheme-handler\/sixm=$/d' "$list"
done
rm -rf "$data/sixm"
# The sign-in, wherever it is kept.
rm -rf "$config/sixm"
if command -v secret-tool > /dev/null; then
    secret-tool clear application sixm-launcher 2> /dev/null || true
else
    echo "If you were signed in, delete the entry \"SixM sign-in\" in your keyring."
fi

# A game server or services of this user keep their data in the same folder unless told otherwise.
for theirs in server-identity.toml server.toml trust.toml bans.toml kvp resources tls; do
    [ -e "$state/$theirs" ] || continue
    echo "SixM is removed. $state stays: it also holds a game server ($theirs)."
    exit 0
done

case ${1-} in
    --delete-data) answer=y ;;
    --keep-data) answer=n ;;
    *)
        printf 'Also delete settings, logs and downloads in %s? [y/N] ' "$state"
        read -r answer || answer=n
        ;;
esac
case $answer in
    y | Y)
        rm -rf "$state"
        echo "SixM is removed."
        ;;
    *) echo "SixM is removed. Your settings and logs are still in $state." ;;
esac
