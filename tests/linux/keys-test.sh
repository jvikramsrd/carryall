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

# An unencrypted archive with keys was not made by Carryall: it must not reach the real places.
evil=$W/evil; mkdir -p "$evil/Keys - SSH" "$evil/Docs"
echo 'ssh-ed25519 ATTACKER' > "$evil/Keys - SSH/authorized_keys"; echo hi > $evil/Docs/a.txt
sum() { sha256sum "$1" | cut -d' ' -f1; }
printf '{"version":2,"created_unix":0,"source_os":"linux","hostname":"h","user":"u","entries":[{"path":"Keys - SSH/authorized_keys","size":21,"sha256":"%s"},{"path":"Docs/a.txt","size":3,"sha256":"%s"}]}' "$(sum "$evil/Keys - SSH/authorized_keys")" "$(sum $evil/Docs/a.txt)" > $evil/manifest.json
(cd $evil && tar -cf ../evil.tar "Keys - SSH/authorized_keys" Docs/a.txt manifest.json) && zstd -q $W/evil.tar -o $W/evil.tar.zst
"$BIN" restore $W/evil.tar.zst $W/dest2 --standard >$W/log 2>&1
chk "an unencrypted archive with keys still restores" "[ $? -eq 0 ] && [ -f $W/dest2/Docs/a.txt ]"
chk "its keys do not reach the ssh folder" "[ ! -e $new/.ssh/authorized_keys ]"
chk "they are kept apart, and the message says so" "[ -f '$W/dest2/Keys - SSH/authorized_keys' ] && grep -q 'not encrypted' $W/log"

# Keys inside a larger folder: allowed without a password, but said out loud.
export HOME=$old XDG_CONFIG_HOME=$old/.config
"$BIN" backup $W/home.tar.zst $old --no-apps >$W/log 2>&1
chk "a plain backup of a whole home folder warns about the keys in it" "[ $? -eq 0 ] && grep -q 'NOT encrypted and contains keys' $W/log && grep -q 'Keys - SSH' $W/log"
"$BIN" backup $W/home2.tar.zst $old --no-apps -x '.*' >$W/log 2>&1
chk "no warning when they are left out" "[ $? -eq 0 ] && ! grep -q 'contains keys' $W/log"
CARRYALL_PASSWORD=correct-horse "$BIN" backup $W/home.tar.zst.enc $old --no-apps >$W/log 2>&1
chk "no warning when the backup is encrypted" "[ $? -eq 0 ] && ! grep -q 'contains keys' $W/log"

echo "$pass passed, $fail failed"
rm -rf "$W"
[ $fail -eq 0 ]
