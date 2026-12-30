#!/bin/sh
# Build carryall_<version>_amd64.deb from an already-built GUI binary.
#   packaging/deb/build-deb.sh PATH/TO/carryall OUTPUT_DIR [VERSION]
# Needs only dpkg-deb. Build the binary on the oldest distribution you want to support
# (the .deb works on any system with at least that glibc).
set -eu
BIN=${1:?usage: build-deb.sh BINARY OUTPUT_DIR [VERSION]}
OUT=${2:?usage: build-deb.sh BINARY OUTPUT_DIR [VERSION]}
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
VERSION=${3:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)}
MAINTAINER=${MAINTAINER:-"Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com>"}

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
PKG="$STAGE/carryall_${VERSION}_amd64"
install -Dm755 "$BIN" "$PKG/usr/bin/carryall"
install -Dm644 "$ROOT/packaging/linux/carryall.desktop" "$PKG/usr/share/applications/carryall.desktop"
install -Dm644 "$ROOT/packaging/linux/carryall.png" "$PKG/usr/share/icons/hicolor/256x256/apps/carryall.png"
install -Dm644 "$ROOT/packaging/linux/carryall.svg" "$PKG/usr/share/icons/hicolor/scalable/apps/carryall.svg"
install -Dm644 "$ROOT/README.md" "$PKG/usr/share/doc/carryall/README.md"
install -Dm644 "$ROOT/LICENSE" "$PKG/usr/share/doc/carryall/copyright"
install -Dm644 "$ROOT/THIRD-PARTY-LICENSES.txt" "$PKG/usr/share/doc/carryall/THIRD-PARTY-LICENSES.txt"
SIZE=$(du -sk "$PKG" | cut -f1)
GLIBC_MIN="2.34"
if command -v objdump >/dev/null 2>&1; then
  DETECTED=$(objdump -T "$BIN" 2>/dev/null | sed -n 's/.*GLIBC_\([0-9][0-9.]*\).*/\1/p' | sort -Vu | tail -n 1 || true)
  [ -n "$DETECTED" ] && GLIBC_MIN="$DETECTED"
fi

mkdir -p "$PKG/DEBIAN"
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: carryall
Version: $VERSION
Section: utils
Priority: optional
Architecture: amd64
Installed-Size: $SIZE
Maintainer: $MAINTAINER
Depends: libc6 (>= $GLIBC_MIN), libgcc-s1
Recommends: xdg-desktop-portal, libdbus-1-3, libxkbcommon0, libwayland-client0, libwayland-egl1, libwayland-cursor0, libegl1 | libgl1, libx11-6, libxkbcommon-x11-0, libxcursor1, libxi6, libxrandr2
Suggests: zenity, libsecret-tools, rclone
Homepage: https://github.com/jvikramsrd/carryall
Description: Carry your files and app list between Windows and Linux
 Carryall backs up your files and the list of apps you use into one portable
 archive (optional password encryption, SHA-256 checksums), and restores it on
 Windows or Linux. Restore also saves a readable list of the apps from the old
 computer. Helping you reinstall them on another system, with equivalents for
 apps that don't exist there, is optional and never automatic.
 .
 The same binary is a command-line tool: run "carryall --help".
CONTROL

mkdir -p "$OUT"
dpkg-deb --root-owner-group --build "$PKG" "$OUT/carryall_${VERSION}_amd64.deb" >/dev/null
echo "$OUT/carryall_${VERSION}_amd64.deb"
