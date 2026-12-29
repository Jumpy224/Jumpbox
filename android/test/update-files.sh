#!/usr/bin/env bash
# Builds what drive.py needs to try the updater: two versions of the app that look for updates on
# the computer running the emulator, and a release made with a throwaway key.
#   update-files.sh <folder>
set -euo pipefail
mkdir -p "$1"; out=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
minisign -G -W -f -p "$work/pub" -s "$work/key" > /dev/null
export JUMPBOX_TEST_UPDATE_SERVER=http://10.0.2.2:8098 JUMPBOX_TEST_UPDATE_KEY=$(tail -1 "$work/pub")
OUT=$work/libs ABIS=x86_64 ./build-core.sh
for v in 0.0.1 99.0.0; do
  ./gradlew --no-daemon --console=plain -q assemblePreview "-PjumpboxVersion=$v" "-PjumpboxLibs=$work/libs"
  cp app/build/outputs/apk/preview/app-preview.apk "$out/$v.apk"
done
cp "$out/99.0.0.apk" "$out/jumpbox-android.apk"
# The other platforms aren't in this test, but the manifest names them.
touch "$out/jumpbox-linux-x86_64" "$out/jumpbox-windows-x86_64.exe"
python3 ../tools/make_manifest.py 99.0.0 "$out"
minisign -S -s "$work/key" -m "$out/update.json" -t test
rm "$out/99.0.0.apk"
