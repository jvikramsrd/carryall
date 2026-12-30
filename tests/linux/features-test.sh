#!/bin/sh
# The command line as a person uses it: preview, single files, clean-up, checks, copies and the password store.
#
#   features-test.sh <carryall-binary>
#
# Touches nothing outside a temporary folder: secret-tool and rclone are small stand-ins here, so neither the real
# keyring nor any remote is used.
set -u
PB="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
export HOME="$W/home" CARRYALL_NO_NOTIFY=1 XDG_CONFIG_HOME="$W/home/.config" XDG_CACHE_HOME="$W/home/.cache"
mkdir -p "$HOME" "$W/bin" "$W/store" "$W/remote" "$W/src/Docs/Work" "$W/src/Pics"
pass=0; fail=0
chk() { if eval "$2"; then echo "PASS: $1"; pass=$((pass + 1)); else echo "FAIL: $1"; fail=$((fail + 1)); sed 's/^/    | /' "$W/log" | tail -n 12; fi; }

cat > "$W/bin/secret-tool" <<SH
#!/bin/sh
cmd=\$1; for last; do :; done
case \$cmd in
  store) cat > "$W/store/\$last" ;;
  lookup) [ -f "$W/store/\$last" ] && cat "$W/store/\$last" ;;
  clear) rm -f "$W/store/\$last" ;;
esac
SH
# "nas:x" is the folder remote/x. "bad:" always fails.
cat > "$W/bin/rclone" <<SH
#!/bin/sh
cmd=
while [ \$# -gt 0 ]; do case \$1 in listremotes) exit 0 ;; lsjson|copyto|copy) cmd=\$1; shift; break ;; esac; shift; done
[ -n "\$cmd" ] || exit 1
while [ \$# -gt 0 ] && [ "\$1" != -- ]; do shift; done; [ \$# -gt 0 ] && shift
path() { case \$1 in bad:*) echo "Failed: no route to host" >&2; exit 1 ;; nas:*) echo "$W/remote/\${1#nas:}" ;; *) echo "\$1" ;; esac; }
a=\$(path "\$1") || exit 1
case \$cmd in
  lsjson) [ -d "\$a" ] || exit 3; printf '['; sep=; for f in "\$a"/*; do [ -f "\$f" ] || continue; printf '%s{"Name":"%s","Size":%s}' "\$sep" "\$(basename "\$f")" "\$(stat -c %s "\$f")"; sep=,; done; printf ']' ;;
  copyto) b=\$(path "\$2") || exit 1; mkdir -p "\$(dirname "\$b")"; cp "\$a" "\$b" ;;
  copy) b=\$(path "\$2") || exit 1; mkdir -p "\$b"; cp "\$a"/*.tar.zst.enc "\$b/" ;;
esac
SH
chmod +x "$W/bin/"*
PATH="$W/bin:$PATH"; export PATH
echo one > "$W/src/Docs/a.txt"; echo two > "$W/src/Docs/Work/b.txt"; echo three > "$W/src/Docs/Work/c.txt"; echo pic > "$W/src/Pics/d.jpg"
D="$W/src/Docs"; P="$W/src/Pics"

# ---------------------------------------------------------------- list, single files, preview
"$PB" backup "$W/plain.tar.zst" "$D" "$P" --no-apps >"$W/log" 2>&1
chk "list shows every file" "[ \$($PB list $W/plain.tar.zst 2>/dev/null | wc -l) -eq 4 ]"
chk "list --find narrows it down" "[ \"\$($PB list $W/plain.tar.zst --find WORK 2>/dev/null | wc -l)\" -eq 2 ]"
"$PB" restore "$W/plain.tar.zst" "$W/r1" --path Docs/Work/b.txt >"$W/log" 2>&1
chk "one file comes back, and nothing else" "[ \"\$(cat $W/r1/Docs/Work/b.txt)\" = two ] && [ \$(find $W/r1 -type f | wc -l) -eq 1 ]"
"$PB" restore "$W/plain.tar.zst" "$W/r2" --path Docs/Work/ >"$W/log" 2>&1
chk "one folder comes back" "[ \$(find $W/r2 -type f | wc -l) -eq 2 ]"
"$PB" restore "$W/plain.tar.zst" "$W/r3" --path Docs/Wor >"$W/log" 2>&1
chk "a name that is not there is an error, not an empty success" "[ $? -ne 0 ] && grep -q 'carryall list' $W/log && [ ! -d $W/r3/Docs ]"
"$PB" restore "$W/plain.tar.zst" "$W/r4" >"$W/log" 2>&1
echo mine > "$W/r4/Docs/a.txt"; touch -d '2001-01-01' "$W/r4/Docs/a.txt"; rm "$W/r4/Pics/d.jpg"
before=$(cd "$W/r4" && find . -type f -exec sha256sum {} + | sort)
"$PB" restore "$W/plain.tar.zst" "$W/r4" --preview >"$W/log" 2>&1
chk "preview counts new, replaced and unchanged files" "grep -q '1 new, 1 would replace a different file, 2 already here and the same' $W/log && grep -q 'replace .*Docs/a.txt' $W/log"
chk "preview writes nothing" "[ \"\$before\" = \"\$(cd $W/r4 && find . -type f -exec sha256sum {} + | sort)\" ]"
"$PB" restore "$W/plain.tar.zst" "$W/r4" --preview --conflict skip >"$W/log" 2>&1
chk "preview follows --conflict" "grep -q '3 already here and left alone' $W/log"

# ---------------------------------------------------------------- password store
CARRYALL_PASSWORD='correct horse battery' "$PB" password set home >"$W/log" 2>&1
chk "a password is stored" "[ \"\$(cat $W/store/home)\" = 'correct horse battery' ] && ! grep -q 'correct horse' $W/log"
"$PB" --keyring home backup "$W/enc.tar.zst.enc" "$D" --no-apps >"$W/log" 2>&1
CARRYALL_PASSWORD='correct horse battery' "$PB" verify "$W/enc.tar.zst.enc" >>"$W/log" 2>&1
chk "a backup made with the stored password opens with the typed one" "[ $? -eq 0 ]"
"$PB" --keyring nothere verify "$W/enc.tar.zst.enc" >"$W/log" 2>&1
chk "a missing password says how to save it" "[ $? -ne 0 ] && grep -q 'carryall password set nothere' $W/log"
"$PB" verify "$W/enc.tar.zst.enc" >"$W/log" 2>&1 </dev/null
chk "with nobody there, no password is asked for" "[ $? -ne 0 ]"

# ---------------------------------------------------------------- automatic: copy, check, keep
auto() { "$PB" --keyring home auto-backup --dir "$W/bk" --name pc "$D" --no-apps --full-every 1 "$@" >"$W/log" 2>&1; rc=$?; sleep 1.1; return $rc; }
n() { ls "$W/$1" | grep -c 'tar.zst'; }
for i in 1 2 3 4; do echo $i > "$D/n$i"; auto; done
chk "without --keep nothing is deleted" "[ \$(n bk) -eq 4 ]"
auto --keep 2 --verify-days 7 --copy-to nas:laptop
chk "the run succeeds, checks itself, copies and cleans" "[ $? -eq 0 ] && for w in OK COPIED VERIFIED CLEANED; do grep -q \" \$w \" $W/bk/carryall-auto.log || exit 1; done"
left=$(n bk); newest=$(ls "$W/bk"/pc-*.enc | tail -n 1)
"$PB" --keyring home verify "$newest" >"$W/log" 2>&1
chk "what is left still works ($left files)" "[ $? -eq 0 ] && [ $left -lt 5 ]"
chk "the copy has everything the newest backup needs" "$PB --keyring home verify $W/remote/laptop/$(basename "$newest") >$W/log 2>&1"
r="$W/remote/laptop/$(basename "$newest")"; cp "$r" "$W/keep"; echo cut > "$r"
"$PB" --keyring home push "$newest" nas:laptop >"$W/log" 2>&1
chk "a different file with that name at the destination is left alone" "[ $? -ne 0 ] && [ \"\$(cat $r)\" = cut ] && grep -q 'left alone' $W/log"
cp "$W/keep" "$r"
auto --keep 1 --copy-to bad:x; rc=$?
chk "a copy that fails is an error, and then nothing is deleted" "[ $rc -ne 0 ] && grep -q COPYFAILED $W/bk/carryall-auto.log && [ \$(n bk) -eq $((left + 1)) ]"
"$PB" auto-backup --dir "$W/bk2" --name pc "$D" --no-apps --copy-to nas:x >"$W/log" 2>&1
chk "an unencrypted backup is never copied away" "[ $? -ne 0 ] && grep -q 'Only encrypted' $W/log && [ ! -d $W/remote/x ]"
"$PB" push "$W/plain.tar.zst" nas:x >"$W/log" 2>&1
chk "push refuses an unencrypted backup" "[ $? -ne 0 ] && [ ! -d $W/remote/x ]"
"$PB" pull nas:laptop "$W/back" >"$W/log" 2>&1
chk "pull brings the backups back" "[ \$(n back) -eq \$(n remote/laptop) ]"

# a damaged backup is noticed, and the next one does not build on it
f=$(ls "$W/bk"/pc-*.enc | tail -n 1); s=$(stat -c %s "$f"); printf 'XXXX' | dd of="$f" bs=1 seek=$((s / 2)) conv=notrunc 2>/dev/null
"$PB" --keyring home verify "$f" >"$W/log" 2>&1
chk "damage is found" "[ $? -ne 0 ]"

# ---------------------------------------------------------------- clean
mkdir "$W/c"
for i in 1 2 3; do "$PB" auto-backup --dir "$W/c" --name pc "$D" --no-apps --no-incremental >"$W/log" 2>&1; sleep 1.1; done
"$PB" clean "$W/c" --name pc --keep 1 >"$W/log" 2>&1
chk "clean only shows what would go" "[ \$(n c) -eq 3 ] && [ \$(grep -c '^Would delete' $W/log) -eq 2 ] && grep -q 'add --yes' $W/log"
"$PB" clean "$W/c" --name pc --keep 1 --yes >"$W/log" 2>&1
chk "clean --yes keeps the newest" "[ \$(n c) -eq 1 ] && $PB verify $W/c/pc-*.tar.zst >/dev/null 2>&1"
"$PB" clean "$W/c" --name pc --keep 0 --yes >"$W/log" 2>&1
chk "keeping none is refused" "[ $? -ne 0 ] && [ \$(n c) -eq 1 ]"

# ---------------------------------------------------------------- schedule
"$PB" --keyring home schedule add t1 --dir "$W/bk" "$D" --keep 5 --verify-days 30 --copy-to nas:laptop --backend cron --print >"$W/log" 2>&1
chk "a schedule carries the options and never the password" "grep -q -- '--keyring' $W/log && grep -q -- '--keep' $W/log && grep -q -- '--copy-to' $W/log && ! grep -q 'correct horse' $W/log"
"$PB" schedule add t1 --dir "$W/bk" "$D" --copy-to nas:laptop --backend cron --print >"$W/log" 2>&1
chk "a schedule that copies unencrypted backups is refused" "[ $? -ne 0 ]"

# ---------------------------------------------------------------- a second drive
# (an ordinary folder here; the kind of drive is decided by unit tests with a pretend /sys)
new=$(ls "$W"/back/pc-*.enc | tail -n 1); export CARRYALL_PASSWORD='correct horse battery'; mkdir -p "$W/usb"
"$PB" push "$new" "$W/usb" >"$W/log" 2>&1
chk "push copies a backup to a folder, with what it needs, and it can be checked there" "[ $? -eq 0 ] && $PB verify $W/usb/$(basename "$new") >/dev/null 2>&1 && cmp -s $new $W/usb/$(basename "$new")"
"$PB" push "$new" "$W/gone/copies" >"$W/log" 2>&1
chk "a drive that is not there is said to be missing, and never created" "[ $? -ne 0 ] && grep -q 'is the drive connected' $W/log && [ ! -e $W/gone ]"
echo change >> "$D/notes-drive.txt"
"$PB" auto-backup --dir "$W/bk3" --name pc "$D" --no-apps --copy-to "$W/usb" --copy-to "$W/gone/copies" --copy-to nas:three >"$W/log" 2>&1
chk "an automatic backup goes to every place, and one that is away is no failure" "[ $? -eq 0 ] && [ \$(grep -c ' COPIED ' $W/bk3/carryall-auto.log) -eq 2 ] && grep -q ' COPYWAITS ' $W/bk3/carryall-auto.log && ls $W/remote/three/pc-*.enc >/dev/null && [ ! -e $W/gone ]"
unset CARRYALL_PASSWORD
"$PB" auto-backup --dir "$W/bk4" --name pl "$D" --no-apps --copy-to "$W/usb" >"$W/log" 2>&1
chk "a drive of your own also takes a backup without a password" "[ $? -eq 0 ] && ls $W/usb/pl-*.tar.zst >/dev/null"
mkdir -p "$HOME/Dropbox" "$HOME/.dropbox"; printf '{"personal":{"path":"%s"}}' "$HOME/Dropbox" > "$HOME/.dropbox/info.json"
"$PB" auto-backup --dir "$W/bk5" --name pl "$D" --no-apps --copy-to "$HOME/Dropbox" >"$W/log" 2>&1
chk "but a folder that goes to the internet does not" "[ $? -ne 0 ] && grep -q 'Only encrypted' $W/log && [ -z \"\$(ls $HOME/Dropbox)\" ]"
"$PB" --keyring home schedule add t2 --dir "$W/bk" "$D" --copy-to "$W/usb" --copy-to relative/folder --backend cron --print >"$W/log" 2>&1
chk "a place without a full path is refused" "[ $? -ne 0 ] && grep -q 'full path' $W/log"
"$PB" drives >"$W/log" 2>&1
chk "drives lists this computer and the online folder" "grep -q '^This computer' $W/log && grep -q '^Dropbox .*Online storage' $W/log"

"$PB" checklist >"$W/log" 2>&1
chk "the checklist prints the steps" "grep -q 'Carryall never runs these steps' $W/log"

echo "=== features: $pass passed, $fail failed ==="
[ "$fail" -eq 0 ]
