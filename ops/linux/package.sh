#!/usr/bin/env bash
# The Linux package of the server: target/linux-package/sixm-server-<version>-x86_64-linux.tar.gz.
# CI runs it (.github/workflows/ci.yml), and so can anybody who has the sources.
set -euo pipefail
umask 022
cd "$(dirname "$0")/../.."

# Another target is for trying the package on another kind of processor.
target=${TARGET:-x86_64-unknown-linux-gnu}
cargo build --release --locked --package sixm-server --target "$target"
target_dir=${CARGO_TARGET_DIR:-target}
binary=$target_dir/$target/release/sixm-server

# The oldest glibc the binary starts with, as it says itself. The README promises it to operators.
floor=$(objdump -T "$binary" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)
floor=${floor#GLIBC_}
stated=$(sed -n 's/.*glibc \([0-9.]*[0-9]\) or newer.*/\1/p' ops/linux/README.md)
if [ "$floor" != "$stated" ]; then
    echo "the binary needs glibc $floor, and ops/linux/README.md says $stated" >&2
    exit 1
fi

version=$(cargo pkgid --locked --package sixm-server)
name=sixm-server-${version##*[#@]}-${target%%-*}-linux
out=$target_dir/linux-package
rm -rf "$out"
mkdir -p "$out/$name"
cp "$binary" ops/linux/{sixm-server.service,config.toml,server.cfg,README.md} \
    LICENSE THIRD_PARTY_NOTICES.md THIRD_PARTY_LICENSES.txt "$out/$name/"
# The guide is written for the repository: its pages for server owners come along, and its links to
# other pages go there.
repo=https://github.com/CodexisPhantom/sixm/blob/dev
mkdir "$out/$name/server"
sed -e "s#](\.\./#]($repo/docs/#g" -e "s#](resource-developer-guide\.md#]($repo/docs/guide/resource-developer-guide.md#g" \
    docs/guide/server-owner-guide.md > "$out/$name/server-owner-guide.md"
for page in docs/guide/server/*.md; do
    sed -e "s#](\.\./\.\./\.\./#]($repo/#g" -e "s#](\.\./\.\./#]($repo/docs/#g" \
        -e "s#](\.\./resource-developer-guide\.md#]($repo/docs/guide/resource-developer-guide.md#g" \
        "$page" > "$out/$name/server/${page##*/}"
done
chmod 644 "$out/$name"/*.* "$out/$name/LICENSE" "$out/$name"/server/*
chmod 755 "$out/$name/sixm-server"

# The same files whoever packs them: in one order, owned by root, dated by the commit.
mtime=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$mtime" -C "$out" -cf - "$name" |
    gzip -n > "$out/$name.tar.gz"
tar -tvzf "$out/$name.tar.gz"
echo "needs glibc $floor"
