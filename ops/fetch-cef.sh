#!/usr/bin/env bash
# The CEF distribution that data/cef.toml names into <folder>, as far as the browser bundle takes it.
# Nothing is unpacked before its digest matches. A folder that has it already is left alone.
#
# fetch-cef.sh <folder>
set -euo pipefail
toml=$(dirname "$0")/../data/cef.toml
folder=$1
# The one for Linux on Linux, else the one for Windows.
case $(uname -s) in
  Linux) table=linux-x64 library=libcef.so ;;
  *) table=windows-x64 library=libcef.dll ;;
esac
[ -f "$folder/Release/$library" ] && exit 0
value() { sed -n "/^\[$table\]/,/^size/s/^$1 = \"\(.*\)\"$/\1/p" "$toml"; }
mkdir -p "$folder"
archive=$folder.tar.bz2
curl --fail --silent --show-error --location --max-time 600 --output "$archive" "$(value url)"
echo "$(value sha256) *$archive" | sha256sum --check
tar -xjf "$archive" -C "$folder" --strip-components=1 --wildcards '*/Release/*' '*/Resources/*'
rm "$archive"
