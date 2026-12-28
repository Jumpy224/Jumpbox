#!/usr/bin/env bash
# Puts back the Jumpbox version that install.sh replaced.
set -euo pipefail
B="$HOME/.local/bin"
[ -f "$B/jumpbox.previous" ] || { echo "No previous version saved."; exit 1; }
mv "$B/jumpbox.previous" "$B/jumpbox"
echo "Previous version restored."
