#!/bin/sh
# Runs tests/linux/distro-test.sh in throwaway Docker containers, one per distribution.
#
#   tests/linux/run-docker.sh [image ...]
#
# Builds the static CLI first (needs `rustup target add x86_64-unknown-linux-musl` and musl-tools),
# unless CARRYALL_BIN points at an existing binary.
set -eu
ENGINE="${CONTAINER_ENGINE:-docker}"  # podman works too
cd "$(dirname "$0")/../.."

BIN="${CARRYALL_BIN:-target/x86_64-unknown-linux-musl/release/carryall}"
if [ ! -x "$BIN" ]; then
  cargo build --release --no-default-features --target x86_64-unknown-linux-musl
fi

IMAGES="${*:-debian:trixie ubuntu:24.04 fedora:latest almalinux:9 archlinux:latest opensuse/tumbleweed alpine:latest}"
failed=""
for img in $IMAGES; do
  echo "=================== $img ==================="
  if ! "$ENGINE" run --rm --security-opt label=disable -v "$PWD:/w:ro" "$img" sh -c \
      "mkdir -p /t/x && cp /w/$BIN /t/carryall && cp -r /w/tests/fixtures /t/fixtures && tr -d '\\r' < /w/tests/linux/distro-test.sh > /t/distro-test.sh && cd /t && sh ./distro-test.sh ./carryall ./fixtures /t/x"; then
    failed="$failed $img"
  fi
done
[ -z "$failed" ] || { echo "FAILED on:$failed"; exit 1; }
echo "All distributions passed."
