#!/usr/bin/env bash
# Publish dist/ as release $VERSION of $WHAT, made from $COMMIT.
set -euo pipefail
version_in() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' "$1"; }
link() { echo "[$1](https://github.com/$GITHUB_REPOSITORY/releases/tag/v$1)"; }
title="Jumpbox $VERSION"
notes=()
case $WHAT in
  desktop)
    title+=" for Linux and Windows"
    notes=(--notes "The newest Android version is $(link "$(version_in dist/update-android.json)").") ;;
  android)
    title+=" for Android"
    notes=(--notes "The newest Linux and Windows version is $(link "$(version_in dist/update-desktop.json)").") ;;
esac
${DRY:+echo} gh release create "v$VERSION" dist/* -R "$GITHUB_REPOSITORY" --latest --target "$COMMIT" --title "$title" --generate-notes ${notes[@]+"${notes[@]}"}
