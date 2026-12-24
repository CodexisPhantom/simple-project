#!/usr/bin/env bash
# The download for a new Linux player: target/linux-package/sixm-launcher-<version>-linux-x64.tar.gz.
# What replaces an installed launcher later is the program alone, which the update manifest names.
#
# package.sh [<built program> <folder for the archive>]: without them it builds the release program.
set -euo pipefail
umask 022
if [ $# -gt 0 ]; then
    binary=$(realpath "$1")
    out=$(realpath "$2")
    cd "$(dirname "$0")/../../.."
else
    cd "$(dirname "$0")/../../.."
    # Another target is for trying the package on another kind of processor.
    target=${TARGET:-x86_64-unknown-linux-gnu}
    cargo build --release --locked --package sixm-launcher --target "$target"
    target_dir=${CARGO_TARGET_DIR:-target}
    binary=$target_dir/$target/release/sixm-launcher
    out=$target_dir/linux-package
    mkdir -p "$out"
fi

version=$(cargo pkgid --locked --package sixm-launcher)
# x86_64 is "x64" in the names of the releases.
processor=$(objdump -f "$binary" | sed -n 's/^architecture: \([^,]*\),.*/\1/p')
case $processor in
    i386:x86-64) processor=x64 ;;
    aarch64) processor=arm64 ;;
esac
name=sixm-launcher-${version##*[#@]}-linux-$processor

staged=$(mktemp -d)
trap 'rm -rf "$staged"' EXIT
mkdir "$staged/$name"
cp "$binary" "$staged/$name/sixm-launcher"
cp ops/linux/launcher/{install.sh,uninstall.sh,README.md} LICENSE THIRD_PARTY_NOTICES.md "$staged/$name/"
# The license texts of the dependencies, once they are in the repository (#415).
if [ -f THIRD_PARTY_LICENSES.txt ]; then cp THIRD_PARTY_LICENSES.txt "$staged/$name/"; fi
chmod 644 "$staged/$name"/*
chmod 755 "$staged/$name"/{sixm-launcher,install.sh,uninstall.sh}

# The same files whoever packs them: in one order, owned by root, dated by the commit.
mtime=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$mtime" -C "$staged" -cf - "$name" |
    gzip -n > "$out/$name.tar.gz"
tar -tvzf "$out/$name.tar.gz"
floor=$(objdump -T "$binary" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)
echo "needs glibc ${floor#GLIBC_}"
