#!/bin/sh
# Keys and app data: encrypted only, restored privately, never over a different key.
# Uses throwaway home folders; the real one is never touched. Usage: keys-test.sh path/to/carryall
BIN=${1:-carryall}
W=$(mktemp -d); pass=0; fail=0
export CARRYALL_NO_NOTIFY=1 CARRYALL_CONFIG_DIR="$W/cfg"
chk() { if eval "$2"; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL: $1"; fi; }
mode() { stat -c %a "$1"; }

old=$W/old new=$W/new
mkdir -p $old/.ssh $old/.claude/projects $old/.gnupg $old/docs $new
echo PRIVATE-KEY-OLD > $old/.ssh/id_ed25519; chmod 644 $old/.ssh/id_ed25519   # as copied from a system without permissions
echo pub > $old/.ssh/id_ed25519.pub
echo '{"a":1}' > $old/.claude/projects/s.json
echo '{"account":1}' > $old/.claude.json
echo '[user]' > $old/.gitconfig
echo gpg > $old/.gnupg/pubring.kbx
echo doc > $old/docs/a.txt
export HOME=$old XDG_CONFIG_HOME=$old/.config

"$BIN" backup $W/plain.tar.zst $old/docs --keys --no-apps >$W/log 2>&1
chk "keys without a password are refused" "[ $? -ne 0 ] && [ ! -e $W/plain.tar.zst ] && grep -q 'only backed up encrypted' $W/log"
"$BIN" backup $W/plain2.tar.zst $old/.ssh --no-apps >$W/log 2>&1
chk "the ssh folder given by path is refused too" "[ $? -ne 0 ] && [ ! -e $W/plain2.tar.zst ]"
"$BIN" schedule add k --dir $W/out $old/.ssh >$W/log 2>&1
chk "a schedule with keys and no password file is refused" "[ $? -ne 0 ] && grep -q 'password file' $W/log"
"$BIN" backup $W/docs.tar.zst $old/docs --no-apps >$W/log 2>&1
chk "an ordinary plain backup still works" "[ $? -eq 0 ]"

CARRYALL_PASSWORD=correct-horse "$BIN" backup $W/k.tar.zst.enc $old/docs --keys --no-apps >$W/log 2>&1
chk "encrypted backup with keys" "[ $? -eq 0 ]"
chk "key contents are not readable in the archive" "! grep -q PRIVATE-KEY-OLD $W/k.tar.zst.enc"

export HOME=$new XDG_CONFIG_HOME=$new/.config
CARRYALL_PASSWORD=correct-horse "$BIN" restore $W/k.tar.zst.enc $W/dest --standard >$W/log 2>&1
chk "restore to the new home" "[ $? -eq 0 ]"
chk "ssh key is back in place" "grep -q PRIVATE-KEY-OLD $new/.ssh/id_ed25519"
chk "ssh key is private (600)" "[ \$(mode $new/.ssh/id_ed25519) = 600 ]"
chk "ssh folder is private (700)" "[ \$(mode $new/.ssh) = 700 ]"
chk "claude data is back" "[ -f $new/.claude/projects/s.json ] && [ -f $new/.claude.json ]"
chk "single files are back" "[ -f $new/.gitconfig ] && [ -f $new/.gnupg/pubring.kbx ]"

echo DIFFERENT-KEY > $new/.ssh/id_ed25519
CARRYALL_PASSWORD=correct-horse "$BIN" restore $W/k.tar.zst.enc $W/dest --standard --conflict overwrite >$W/log 2>&1
chk "a different key already there is kept" "grep -q DIFFERENT-KEY $new/.ssh/id_ed25519"
chk "the backed-up key is saved beside it" "grep -q PRIVATE-KEY-OLD '$new/.ssh/id_ed25519 (1)'"
chk "identical files are not duplicated" "[ ! -e $new/.ssh/'id_ed25519 (1).pub' ] && [ ! -e '$new/.claude (1).json' ]"

echo "$pass passed, $fail failed"
rm -rf "$W"
[ $fail -eq 0 ]
