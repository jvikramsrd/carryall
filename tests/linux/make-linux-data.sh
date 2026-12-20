#!/bin/sh
# Creates sample files on Linux that stress a Windows restore, plus DIR.sha256 listing the
# files whose names Windows can store unchanged (sha256sum format, relative paths).
#   make-linux-data.sh DIR
set -eu
D="$1"
rm -rf "$D" "$D.sha256"
mkdir -p "$D/sub dir/deeper"
printf 'plain\n' >"$D/plain.txt"
printf 'unicode accents\n' >"$D/$(printf '\303\274n\303\257-\303\247\303\266d\303\251.txt')" # ünï-çödé.txt
printf 'cjk\n' >"$D/$(printf '\346\227\245\346\234\254\350\252\236.txt')"                   # 日本語.txt
printf 'spaces\n' >"$D/sub dir/file one.txt"
head -c 500000 /dev/urandom >"$D/sub dir/deeper/random.bin"
: >"$D/empty.txt"
# names Windows cannot store as they are: restore must rename them, not fail
printf 'colon and question mark\n' >"$D/report: final?.txt"
printf 'reserved device name\n' >"$D/CON.txt"
# symbolic links are not archived
ln -s plain.txt "$D/link-to-plain"
(cd "$D" && find . -type f ! -name 'report: final?.txt' ! -name 'CON.txt' | sed 's|^\./||' | sort | while IFS= read -r f; do sha256sum "$f"; done) >"$D.sha256"
