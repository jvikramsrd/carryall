#!/bin/sh
# Measure how many bytes of a source file Carryall reads during a backup (needs strace).
# A backup must read each file once, not once to hash it and again to store it.
#
#   read-once-test.sh <carryall-binary>

set -u
PB="$1"
command -v strace >/dev/null 2>&1 || { echo "strace is not installed"; exit 2; }
W="$(mktemp -d)"
mkdir -p "$W/src"
SIZE=$((64 * 1024 * 1024))
head -c "$SIZE" /dev/urandom >"$W/src/big.bin"
strace -f -e trace=openat,open,read,pread64,close -o "$W/trace" "$PB" backup "$W/out.tar.zst" "$W/src" --no-apps >/dev/null 2>&1
# Descriptors are shared by all threads of a process, so follow the descriptor number from the open of big.bin
# to its close, and add up what read() returned for it. (Every line starts with the thread id.)
awk '
  / open(at)?\(/ && /src\/big\.bin"/ { if ($NF + 0 > 0 && $NF !~ /ENOENT/) isopen[$NF + 0] = 1; next }
  / close\(/ { s = $0; sub(/^[0-9]+ +close\(/, "", s); sub(/\).*/, "", s); delete isopen[s + 0]; next }
  / (p?read|pread64)\(/ { s = $0; sub(/^[0-9]+ +[a-z0-9]+\(/, "", s); sub(/,.*/, "", s); if ((s + 0) in isopen && $NF + 0 > 0) total += $NF + 0 }
  END { printf "%d\n", total }
' "$W/trace" >"$W/total"
total=$(cat "$W/total")
echo "source file: $SIZE bytes; read from it during the backup: $total bytes"
rm -rf "$W"
if [ "$total" -ge "$SIZE" ] && [ "$total" -lt $((SIZE * 3 / 2)) ]; then echo "PASS: the file was read once"; exit 0; fi
echo "FAIL: expected about $SIZE bytes"; exit 1
