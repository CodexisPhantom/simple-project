#!/usr/bin/env bash
# The Linux package of the central services:
# target/linux-package/sixm-services-<version>-x86_64-linux.tar.gz.
# CI runs it (.github/workflows/ci.yml), and so can anybody who has the sources.
set -euo pipefail
umask 022
cd "$(dirname "$0")/../.."

# Another target is for trying the package on another kind of processor.
target=${TARGET:-x86_64-unknown-linux-gnu}
cargo build --release --locked --package sixm-services --target "$target"
target_dir=${CARGO_TARGET_DIR:-target}
binary=$target_dir/$target/release/sixm-services

# The oldest glibc the binary starts with, as it says itself. The README promises it to operators.
floor=$(objdump -T "$binary" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)
floor=${floor#GLIBC_}
stated=$(sed -n 's/.*glibc \([0-9.]*[0-9]\) or newer.*/\1/p' ops/services/README.md)
if [ "$floor" != "$stated" ]; then
    echo "the binary needs glibc $floor, and ops/services/README.md says $stated" >&2
    exit 1
fi

version=$(cargo pkgid --locked --package sixm-services)
name=sixm-services-${version##*[#@]}-${target%%-*}-linux
out=$target_dir/linux-package
# Beside the package of the server, which may be there.
rm -rf "${out:?}/$name" "${out:?}/$name.tar.gz"
mkdir -p "$out/$name"
cp "$binary" ops/services/{sixm-services.service,sixm-services-backup.service,sixm-services-backup.timer} \
    ops/services/{config.toml,secrets.env,provision.sh,README.md} ops/{backup.sh,restore.sh} \
    LICENSE THIRD_PARTY_NOTICES.md THIRD_PARTY_LICENSES.txt "$out/$name/"
# The page of the guide is written for the repository, so its links to other pages go there.
repo=https://github.com/CodexisPhantom/sixm/blob/dev
sed -e "s#](\.\./\.\./\.\./#]($repo/#g" -e "s#](\.\./\.\./#]($repo/docs/#g" \
    -e "s#](\.\./resource-developer-guide\.md#]($repo/docs/guide/resource-developer-guide.md#g" \
    -e "s#](\([a-z-]*\.md\)#]($repo/docs/guide/server/\1#g" \
    docs/guide/server/central-services.md > "$out/$name/central-services.md"
chmod 644 "$out/$name"/*
chmod 755 "$out/$name"/{sixm-services,provision.sh,backup.sh,restore.sh}

# The same files whoever packs them: in one order, owned by root, dated by the commit.
mtime=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$mtime" -C "$out" -cf - "$name" |
    gzip -n > "$out/$name.tar.gz"
tar -tvzf "$out/$name.tar.gz"
echo "needs glibc $floor"
