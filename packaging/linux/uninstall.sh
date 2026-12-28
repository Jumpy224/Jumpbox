#!/usr/bin/env bash
# Removes the Jumpbox program and launcher. Your profile (bookmarks, history, settings)
# in ~/.local/share/Jumpbox is kept; delete that folder too for a clean wipe.
set -euo pipefail
rm -f "$HOME/.local/bin/jumpbox" "$HOME/.local/bin/jumpbox.previous" \
      "$HOME/.local/share/icons/hicolor/256x256/apps/jumpbox.png" \
      "$HOME/.local/share/applications/jumpbox.desktop"
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
echo "Jumpbox removed. Profile left at ~/.local/share/Jumpbox"
