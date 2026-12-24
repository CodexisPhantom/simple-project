#!/bin/sh
# Installs the launcher for this user, without root: the program into ~/.local/bin, where it can
# replace itself with a new one, and an entry into the menu of the desktop.
set -eu
umask 022
here=$(dirname -- "$(readlink -f -- "$0")")
data=${XDG_DATA_HOME:-$HOME/.local/share}
program=$HOME/.local/bin/sixm-launcher

fail() {
    echo "$*" >&2
    exit 1
}
[ "$(id -u)" != 0 ] || fail "run this as yourself, not as root"
# What the Exec line of a desktop entry would need escaped. No home folder has such a name.
case $program in
    *[\"\`\$\\%=]*) fail "a menu entry cannot start a program in $HOME" ;;
    *[\ \'\>\<\~\|\&\;\*\?\#\(\)]*) exec="\"$program\"" ;;
    *) exec=$program ;;
esac

mkdir -p "$HOME/.local/bin" "$data/applications" "$data/sixm"
# Beside it and moved over, so that this also works while the old one runs.
cp "$here/sixm-launcher" "$program.new"
chmod 755 "$program.new"
mv -f "$program.new" "$program"
for license in "$here/LICENSE" "$here"/THIRD_PARTY_*; do
    cp "$license" "$data/sixm/"
done
# As the launcher writes it, which also makes it the one for sixm:// links when it first starts.
cat > "$data/applications/sixm-launcher.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=SixM
Exec=$exec %u
Terminal=false
Categories=Game;
MimeType=x-scheme-handler/sixm;
ENTRY
echo "SixM is installed: start it from the menu, or run $program"
