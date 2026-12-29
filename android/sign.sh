#!/usr/bin/env bash
# sign.sh <unsigned.apk> <signed.apk>, with the line from github-secret.txt in ANDROID_SIGNING_KEY
set -euo pipefail
key=$(printf %s "${ANDROID_SIGNING_KEY:?no signing key}" | tr -d '[:space:]')
[[ $key =~ ^[0-9a-f]{48}:[A-Za-z0-9+/]+=*$ ]] || { echo "ANDROID_SIGNING_KEY should be the one line in github-secret.txt"; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
umask 077
export KEY_PASS=${key%%:*}
base64 -d <<< "${key#*:}" > "$tmp/key.p12"
tools=$(ls -d "$ANDROID_HOME"/build-tools/*/ | sort -V | tail -1)
"$tools/zipalign" -P 16 -f 4 "$1" "$tmp/aligned.apk"
"$tools/apksigner" sign --ks "$tmp/key.p12" --ks-type PKCS12 --ks-key-alias jumpbox \
  --ks-pass env:KEY_PASS --key-pass env:KEY_PASS --v4-signing-enabled false --out "$2" "$tmp/aligned.apk"
certs=$("$tools/apksigner" verify --print-certs "$2" | grep -E "certificate (DN|SHA-256)")
echo "$certs"
# Phones only take an update signed with the key they already know.
if [ -n "${EXPECTED_CERT:-}" ] && ! grep -q "$EXPECTED_CERT" <<< "$certs"; then
  rm -f "$2"; echo "That isn't the key Jumpbox has been released with."; exit 1
fi
