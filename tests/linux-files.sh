#!/usr/bin/env bash
# Builds what linux.py needs: a Jumpbox that looks for updates on this computer, two .debs of it, and
# a release made with a throwaway key.
#   tests/linux-files.sh <folder>
set -euo pipefail
mkdir -p "$1"; out=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
[ -f "$out/key" ] || minisign -G -W -f -p "$out/pub" -s "$out/key" > /dev/null
export JUMPBOX_TEST_UPDATE_SERVER=http://127.0.0.1:8097/update JUMPBOX_TEST_UPDATE_KEY=$(tail -1 "$out/pub")
cargo build --locked
cp "${CARGO_TARGET_DIR:-target}/debug/jumpbox" "$out/jumpbox"
strip "$out/jumpbox"
now=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
packaging/linux/deb.sh "$out/jumpbox" "$now" "$out/now.deb"
release=$out/update; rm -rf "$release"; mkdir "$release"
packaging/linux/deb.sh "$out/jumpbox" 99.0.0 "$release/jumpbox-linux-x86_64.deb"
# Different enough from the one it replaces to tell them apart.
cp "$out/jumpbox" "$release/jumpbox-linux-x86_64"; echo "99.0.0" >> "$release/jumpbox-linux-x86_64"
echo "not a program" > "$release/jumpbox-windows-x86_64.exe"
python3 tools/make_manifest.py 99.0.0 "$release" desktop
minisign -S -s "$out/key" -m "$release/update-desktop.json" -t test
# The same version that's installed, properly signed: nobody gets to go back to it.
mkdir -p "$out/old"; cp "$release"/jumpbox-* "$out/old/"
python3 tools/make_manifest.py "$now" "$out/old" desktop
minisign -S -s "$out/key" -m "$out/old/update-desktop.json" -t test
