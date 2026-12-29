#!/usr/bin/env bash
# Make the key that signs the Android app: new-key.sh [folder]
# Run it once, on your own computer. Android only installs an update that's signed with the same
# key as the app already on the phone, so losing this means everyone has to reinstall.
set -euo pipefail
umask 077
dir=${1:-$HOME/jumpbox-android-key}
if [ -e "$dir" ]; then echo "$dir already exists. Not replacing it."; exit 1; fi
mkdir -p "$dir"
pass=$(openssl rand -hex 24)
openssl req -x509 -newkey rsa:4096 -nodes -sha256 -days 18250 -subj "/CN=Jumpy" \
  -keyout "$dir/tmp.key" -out "$dir/tmp.crt" 2>/dev/null
openssl pkcs12 -export -name jumpbox -inkey "$dir/tmp.key" -in "$dir/tmp.crt" \
  -passout "pass:$pass" -out "$dir/jumpbox-android.p12"
rm "$dir/tmp.key" "$dir/tmp.crt"
echo "$pass:$(base64 < "$dir/jumpbox-android.p12" | tr -d '\n')" > "$dir/github-secret.txt"
echo "Done. The secret to paste into GitHub is in $dir/github-secret.txt"
