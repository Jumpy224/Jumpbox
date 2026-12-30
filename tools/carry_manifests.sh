#!/usr/bin/env bash
# carry_manifests.sh <folder> <file...>: copy update files, still signed, from the newest release.
# Installed copies always look at the newest release, so it has to describe every platform.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
folder=$1; shift
latest=$(gh api "repos/$GITHUB_REPOSITORY/releases/latest" -q .tag_name)
for f in "$@"; do
  if ! gh release download "$latest" -R "$GITHUB_REPOSITORY" -D "$folder" -p "$f" -p "$f.minisig" || [ ! -s "$folder/$f.minisig" ]; then
    echo "$latest has no $f, so there's nothing to tell the other platforms. Use the Release workflow, for everything, once first."
    exit 1
  fi
  minisign -V -q -p "$root/assets/update.pub" -m "$folder/$f" || { echo "$f in $latest isn't signed properly"; exit 1; }
done
