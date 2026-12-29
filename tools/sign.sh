#!/usr/bin/env bash
# Sign a file with the release key and check it against the key built into Jumpbox.
# Usage: SIGNING_KEY=... tools/sign.sh <file> <comment>
#
# Accepts the whole jumpbox.key file or just its long key line, however it was pasted.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)

line=$(printf '%s\n' "${SIGNING_KEY:-}" | grep -oE 'RW[A-Za-z0-9+/=]{210}' | head -1 || true)
if [ "${#line}" -ne 212 ]; then
  echo "JUMPBOX_SIGNING_KEY doesn't contain a minisign secret key."
  echo "It should be the full output of: cat jumpbox.key"
  exit 1
fi

key=$(mktemp)
trap 'rm -f "$key"' EXIT
printf 'untrusted comment: minisign secret key\n%s\n' "$line" > "$key"
minisign -S -s "$key" -m "$1" -t "$2" < /dev/null
if ! minisign -V -p "$root/assets/update.pub" -m "$1"; then
  echo "The key in JUMPBOX_SIGNING_KEY isn't the partner of assets/update.pub."
  exit 1
fi
