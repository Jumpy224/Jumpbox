#!/usr/bin/env bash
# Installs Jumpbox for the current user (no sudo needed for the install itself).
set -euo pipefail
cd "$(dirname "$0")"

BIN_DIR="$HOME/.local/bin"
ICON_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
APP_DIR="$HOME/.local/share/applications"

# Needs glibc 2.39+ (Kubuntu/Ubuntu 24.04 or newer).
glibc=$(ldd --version | head -1 | grep -oE '[0-9]+\.[0-9]+$')
if [ "$(printf '%s\n' 2.39 "$glibc" | sort -V | head -1)" != "2.39" ]; then
  echo "This build needs glibc 2.39+ (Ubuntu 24.04+). You have $glibc."
  echo "Build from source instead (see README in the project)."
  exit 1
fi

# Check the WebKitGTK runtime is present.
missing=$(ldd ./jumpbox | awk '/not found/ {print $1}')
if [ -n "$missing" ]; then
  echo "Missing libraries:"
  echo "$missing" | sed 's/^/  /'
  echo
  echo "Install them with:"
  echo "  sudo apt install libwebkit2gtk-4.1-0"
  exit 1
fi

mkdir -p "$BIN_DIR" "$ICON_DIR" "$APP_DIR"
# Keep the version being replaced, so ./rollback.sh can put it back.
if [ -f "$BIN_DIR/jumpbox" ] && ! cmp -s jumpbox "$BIN_DIR/jumpbox"; then
  cp -p "$BIN_DIR/jumpbox" "$BIN_DIR/jumpbox.previous"
fi
install -m 755 jumpbox "$BIN_DIR/jumpbox"
install -m 644 jumpbox.png "$ICON_DIR/jumpbox.png"

cat > "$APP_DIR/jumpbox.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Jumpbox
GenericName=Web Browser
Comment=Lightweight Rust browser with a built-in ad blocker
Exec=$BIN_DIR/jumpbox %U
Icon=jumpbox
Terminal=false
Categories=Network;WebBrowser;
MimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;
StartupWMClass=jumpbox
DESKTOP

command -v update-desktop-database >/dev/null && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true

echo "Installed. Launch Jumpbox from the app menu, or run: $BIN_DIR/jumpbox"
