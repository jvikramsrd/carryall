#!/bin/sh
# Build carryall-<version>-1.<dist>.x86_64.rpm from an already-built GUI binary.
#   packaging/rpm/build-rpm.sh PATH/TO/carryall OUTPUT_DIR [VERSION]
# Needs rpmbuild (package "rpm-build"). Build the binary on the oldest distribution you want to support.
set -eu
BIN=${1:?usage: build-rpm.sh BINARY OUTPUT_DIR [VERSION]}
OUT=${2:?usage: build-rpm.sh BINARY OUTPUT_DIR [VERSION]}
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
VERSION=${3:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)}

TOP=$(mktemp -d)
trap 'rm -rf "$TOP"' EXIT
mkdir -p "$TOP/SOURCES" "$TOP/SPECS" "$TOP/BUILD" "$TOP/RPMS" "$TOP/SRPMS" "$TOP/BUILDROOT"
cp "$BIN" "$TOP/SOURCES/carryall"
cp "$ROOT/packaging/linux/carryall.desktop" "$ROOT/packaging/linux/carryall.png" "$ROOT/packaging/linux/carryall.svg" "$ROOT/README.md" "$ROOT/LICENSE" "$ROOT/THIRD-PARTY-LICENSES.txt" "$TOP/SOURCES/"
rpmbuild -bb --quiet --define "_topdir $TOP" --define "pkgversion $VERSION" --define "_buildhost localhost" "$HERE/carryall.spec"
mkdir -p "$OUT"
cp "$TOP"/RPMS/x86_64/*.rpm "$OUT/"
ls "$TOP"/RPMS/x86_64/*.rpm | sed "s#.*/#$OUT/#"
