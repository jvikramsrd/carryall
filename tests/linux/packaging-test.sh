#!/bin/sh
# Installs and uninstalls the Linux desktop integration into a throwaway HOME and checks that every
# file lands where expected, the installed binary runs, and nothing is left after uninstalling.
#   packaging-test.sh <carryall-binary>
set -eu
BIN="$1"
here="$(cd "$(dirname "$0")" && pwd)"
pkg="$here/../../packaging/linux"
H="$(mktemp -d)"
export HOME="$H" XDG_DATA_HOME="$H/.local/share"

sh "$pkg/install.sh" "$BIN" >/dev/null 2>&1
for f in .local/bin/carryall \
         .local/share/applications/carryall.desktop \
         .local/share/icons/hicolor/scalable/apps/carryall.svg \
         .local/share/icons/hicolor/256x256/apps/carryall.png; do
  [ -f "$H/$f" ] || { echo "FAIL: install did not create $f"; exit 1; }
done
echo "PASS: install put the binary, desktop entry and icons in place"

"$H/.local/bin/carryall" --version >/dev/null || { echo "FAIL: the installed binary does not run"; exit 1; }
echo "PASS: the installed binary runs"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$H/.local/share/applications/carryall.desktop" && echo "PASS: desktop entry is valid" || { echo "FAIL: desktop entry is invalid"; exit 1; }
fi

sh "$pkg/uninstall.sh" >/dev/null 2>&1
# mimeinfo.cache is written by update-desktop-database, not by Carryall
left="$(find "$H" -type f ! -name mimeinfo.cache)"
[ -z "$left" ] || { echo "FAIL: files left after uninstall:"; echo "$left"; exit 1; }
echo "PASS: uninstall leaves nothing behind"
