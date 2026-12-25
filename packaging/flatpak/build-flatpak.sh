#!/bin/sh
# Build carryall-<version>-x86_64.flatpak, a file people can install directly, from an already-built GUI binary.
#   packaging/flatpak/build-flatpak.sh PATH/TO/carryall OUTPUT_DIR [VERSION]
# Needs flatpak and appstreamcli (package appstream, on Debian and Ubuntu also appstream-compose). The runtime is not
# needed to build, only to run. The binary must not need a newer glibc than the runtime has (2.42 in 25.08).
set -eu
BIN=${1:?usage: build-flatpak.sh BINARY OUTPUT_DIR [VERSION]}
OUT=${2:?usage: build-flatpak.sh BINARY OUTPUT_DIR [VERSION]}
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
VERSION=${3:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)}
ID=io.github.jvikramsrd.carryall # src/host.rs has it too
RUNTIME=25.08

grep -q "<release version=\"$VERSION\"" "$HERE/$ID.metainfo.xml" || { echo "$ID.metainfo.xml has no release $VERSION" >&2; exit 1; }

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
APP="$STAGE/app"
# what `flatpak build-init` makes, but that wants the whole SDK installed, and nothing is compiled here
mkdir -p "$APP/files" "$APP/var/tmp"
printf '[Application]\nname=%s\nruntime=org.freedesktop.Platform/x86_64/%s\nsdk=org.freedesktop.Sdk/x86_64/%s\n' $ID $RUNTIME $RUNTIME > "$APP/metadata"
F="$APP/files"
install -Dm755 "$BIN" "$F/bin/carryall"
# the launcher and the icons must carry the app's id
mkdir -p "$F/share/applications"
sed "s/^Icon=.*/Icon=$ID/; s/^StartupWMClass=.*/StartupWMClass=$ID/" "$ROOT/packaging/linux/carryall.desktop" > "$F/share/applications/$ID.desktop"
install -Dm644 "$ROOT/packaging/linux/carryall.png" "$F/share/icons/hicolor/256x256/apps/$ID.png"
install -Dm644 "$ROOT/packaging/linux/carryall.svg" "$F/share/icons/hicolor/scalable/apps/$ID.svg"
install -Dm644 "$HERE/$ID.metainfo.xml" "$F/share/metainfo/$ID.metainfo.xml"
install -Dm644 "$ROOT/LICENSE" "$F/share/licenses/$ID/LICENSE"
install -Dm644 "$ROOT/THIRD-PARTY-LICENSES.txt" "$F/share/licenses/$ID/THIRD-PARTY-LICENSES.txt"
# the name, description and icon that software centres and `flatpak info` show
appstreamcli compose --prefix=/ --origin=$ID --result-root="$F" --data-dir="$F/share/app-info/xmls" --icons-dir="$F/share/app-info/icons/flatpak" --components=$ID "$F" >"$STAGE/compose.log" 2>&1 || { cat "$STAGE/compose.log" >&2; exit 1; }

# What the sandbox opens, and why:
#   host, /tmp       a backup program reads and writes wherever the person's files and drives are
#   ~/.var/app       the settings of other Flatpak apps, which Flatpak hides otherwise
#   gvfs             network folders opened in the file manager
#   Flatpak          run the computer's own package managers, scheduler, rclone, password store and file manager
#                    (src/host.rs). With this the sandbox protects nothing from Carryall; the README says so.
flatpak build-finish "$APP" --command=carryall \
  --socket=wayland --socket=fallback-x11 --share=ipc --device=dri \
  --filesystem=host --filesystem=/tmp --filesystem=~/.var/app --filesystem=xdg-run/gvfs \
  --talk-name=org.freedesktop.Flatpak
flatpak build-export "$STAGE/repo" "$APP" stable >/dev/null
mkdir -p "$OUT"
FILE="$OUT/carryall-$VERSION-x86_64.flatpak"
# whoever opens the file also gets the runtime, from Flathub
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo "$STAGE/repo" "$FILE" $ID stable
echo "$FILE"
