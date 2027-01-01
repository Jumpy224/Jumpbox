#!/usr/bin/env bash
# Makes the .deb: deb.sh <program> <version> <file.deb>
# It runs on systems at least as new as the one that built the program. Needs dpkg-dev.
set -euo pipefail
program=$(realpath "$1"); version=$2; out=$(realpath -m "$3")
cd "$(dirname "$0")/../.."
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
pkg=$work/pkg

install -Dm755 "$program" "$pkg/usr/bin/jumpbox"
install -Dm644 assets/jumpbox.png "$pkg/usr/share/icons/hicolor/256x256/apps/jumpbox.png"
install -Dm644 packaging/linux/jumpbox.desktop "$pkg/usr/share/applications/jumpbox.desktop"
install -Dm644 packaging/linux/io.github.jumpy224.jumpbox.policy -t "$pkg/usr/share/polkit-1/actions"
install -Dm644 LICENSE "$pkg/usr/share/doc/jumpbox/copyright"
install -Dm644 THIRD-PARTY-LICENSES.txt -t "$pkg/usr/share/doc/jumpbox"

# Let Debian's own tool say which libraries the program needs, and how new.
mkdir "$work/debian"
printf 'Source: jumpbox\n\nPackage: jumpbox\nArchitecture: amd64\n' > "$work/debian/control"
needs=$(cd "$work" && dpkg-shlibdeps -O pkg/usr/bin/jumpbox | sed -n 's/^shlibs:Depends=//p')
case $needs in *libwebkit2gtk-4.1-0*) ;; *) echo "Something's wrong with the list of libraries: $needs"; exit 1 ;; esac

mkdir "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: jumpbox
Version: $version
Architecture: amd64
Maintainer: Jumpy <Jumpy224@users.noreply.github.com>
Installed-Size: $(du -sk --exclude=DEBIAN "$pkg" | cut -f1)
Depends: $needs
Recommends: pkexec | policykit-1, xdg-utils
Provides: www-browser
Section: web
Priority: optional
Homepage: https://github.com/Jumpy224/Jumpbox
Description: lightweight web browser with a built-in ad blocker
 Jumpbox is a small browser written in Rust that uses the system's WebKitGTK to
 draw pages. It has tab groups, private tabs, a command palette, security levels
 and tools for testing websites, and updates itself from signed releases.
CONTROL
(cd "$pkg" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
dpkg-deb --root-owner-group -Zxz --build "$pkg" "$out" > /dev/null
