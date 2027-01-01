#!/usr/bin/env bash
# Publish dist/ as release $VERSION of $WHAT, made from $COMMIT.
set -euo pipefail
version_in() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' "$1"; }
link() { echo "[$1](https://github.com/$GITHUB_REPOSITORY/releases/tag/v$1)"; }
title="Jumpbox $VERSION"
notes=$(python3 "$(dirname "$0")/changelog.py" notes "$VERSION" "$WHAT")
desktop='- **Kubuntu, Ubuntu, Mint, Debian:** `jumpbox-linux-x86_64.deb` (Ubuntu 24.04, Mint 22, Debian 13 or newer)
- **Linux, without administrator rights:** `jumpbox-linux-x86_64.tar.gz`, then run `install.sh`
- **Windows 10 and 11:** `jumpbox-windows-x86_64.zip`'
android='- **Android 9 or newer:** `jumpbox-android.apk`'
case $WHAT in
  all) get="$desktop"$'\n'"$android" ;;
  desktop)
    title+=" for Linux and Windows"
    get="$desktop"$'\n\n'"The newest Android version is $(link "$(version_in dist/update-android.json)")." ;;
  android)
    title+=" for Android"
    get="$android"$'\n\n'"The newest Linux and Windows version is $(link "$(version_in dist/update-desktop.json)")." ;;
esac
notes+=$'\n\n'"### Get it"$'\n'"$get"$'\n\n'"Already have Jumpbox? It tells you when there's an update. Here's [what changed in every version](https://github.com/$GITHUB_REPOSITORY/blob/main/CHANGELOG.md)."
${DRY:+echo} gh release create "v$VERSION" dist/* -R "$GITHUB_REPOSITORY" --latest --target "$COMMIT" --title "$title" --notes "$notes"
