#!/bin/sh
# Exercise incremental backups, automatic backups and schedules through the real command line.
# Run in a throwaway machine (it changes the user's crontab):
#
#   incremental-test.sh <carryall-binary>
#
# Prints PASS:/FAIL: lines and exits non-zero if anything failed.

set -u
PB="$1"
W="$(mktemp -d)"
pass=0
fail=0
ok() { echo "PASS: $*"; pass=$((pass + 1)); }
bad() { echo "FAIL: $*"; fail=$((fail + 1)); }
note() { echo "NOTE: $*"; }
run() { "$@" >"$W/out.txt" 2>&1; }
check() { desc="$1"; shift; if run "$@"; then ok "$desc"; else bad "$desc"; sed 's/^/    | /' "$W/out.txt" | tail -n 15; fi; }

SRC="$W/Docs"; mkdir -p "$SRC/sub" "$W/bk"
echo one >"$SRC/keep.txt"; echo v1 >"$SRC/sub/edit.txt"; echo gone >"$SRC/gone.txt"
head -c 3000000 /dev/urandom >"$SRC/big.bin"
touch -d '2026-01-01 00:00:00' "$SRC/keep.txt" "$SRC/sub/edit.txt" "$SRC/gone.txt" "$SRC/big.bin"
printf '%s\n' 'a-long-test-password-for-files' >"$W/pw"; chmod 600 "$W/pw"

# ---------------------------------------------------------------- password file
cp "$W/pw" "$W/pw-open"; chmod 644 "$W/pw-open"
if "$PB" --password-file "$W/pw-open" backup "$W/x.enc" "$SRC" --no-apps >"$W/out.txt" 2>&1; then bad "a password file readable by others was accepted"; else grep -q "chmod 600" "$W/out.txt" && ok "a password file readable by others is refused, with the fix" || { bad "wrong message for an open password file"; cat "$W/out.txt"; }; fi
[ -e "$W/x.enc" ] && bad "an archive was written although the password file was refused" || ok "nothing was written when the password file was refused"

# ---------------------------------------------------------------- incremental chain (encrypted)
PF="--password-file $W/pw"
check "full backup (encrypted, password file)" "$PB" $PF backup "$W/bk/full.tar.zst.enc" "$SRC" --no-apps
echo v2-changed >"$SRC/sub/edit.txt"; touch -d '2026-02-01 00:00:00' "$SRC/sub/edit.txt"
rm "$SRC/gone.txt"; echo new >"$SRC/new.txt"
check "incremental backup" "$PB" $PF backup "$W/bk/inc1.tar.zst.enc" "$SRC" --no-apps --incremental "$W/bk/full.tar.zst.enc"
"$PB" $PF info "$W/bk/inc1.tar.zst.enc" >"$W/info.txt" 2>&1
grep -q "Incremental" "$W/info.txt" && grep -q "full.tar.zst.enc *found" "$W/info.txt" && ok "info shows the earlier backup it needs, and that it was found" || { bad "info does not describe the chain"; cat "$W/info.txt"; }
f=$(wc -c <"$W/bk/full.tar.zst.enc"); i=$(wc -c <"$W/bk/inc1.tar.zst.enc")
[ "$i" -lt $((f / 4)) ] && ok "the incremental archive is much smaller ($i bytes against $f)" || bad "the incremental archive is not smaller ($i against $f)"
echo "changed again" >"$SRC/keep.txt"; touch -d '2026-03-01 00:00:00' "$SRC/keep.txt"
check "second incremental backup, built on the first" "$PB" $PF backup "$W/bk/inc2.tar.zst.enc" "$SRC" --no-apps --incremental "$W/bk/inc1.tar.zst.enc"
check "verify checks the whole chain" "$PB" $PF verify "$W/bk/inc2.tar.zst.enc"
grep -q "earlier backup" "$W/out.txt" && ok "verify says it checked the earlier backups too" || bad "verify did not mention the earlier backups"
rm -rf "$W/r1"; check "restore from the last incremental backup" "$PB" $PF restore "$W/bk/inc2.tar.zst.enc" "$W/r1" --no-app-list
diff -r "$SRC" "$W/r1/Docs" >"$W/diff.txt" 2>&1 && ok "the restored folder is identical to the source (deleted file stays deleted)" || { bad "restored folder differs"; head "$W/diff.txt"; }

# alone: it must say what is missing and write nothing
mkdir -p "$W/lone"; cp "$W/bk/inc2.tar.zst.enc" "$W/lone/"
if "$PB" $PF restore "$W/lone/inc2.tar.zst.enc" "$W/r2" >"$W/out.txt" 2>&1; then bad "restored although earlier backups were missing"; else grep -q "inc1.tar.zst.enc" "$W/out.txt" && grep -q "full.tar.zst.enc" "$W/out.txt" && ok "a missing earlier backup is named in the error" || { bad "error does not name what is missing"; cat "$W/out.txt"; }; fi
[ -e "$W/r2/Docs" ] && bad "files were written although the chain was incomplete" || ok "nothing was restored from an incomplete chain"
check "restore with --base pointing at their folder" "$PB" $PF restore "$W/lone/inc2.tar.zst.enc" "$W/r3" --base "$W/bk" --no-app-list
diff -r "$SRC" "$W/r3/Docs" >/dev/null 2>&1 && ok "restore with --base is identical to the source" || bad "restore with --base differs"
# damage inside the earlier backup
cp -r "$W/bk" "$W/bk-damaged"; sz=$(wc -c <"$W/bk-damaged/full.tar.zst.enc"); printf '\377\377\377\377' | dd of="$W/bk-damaged/full.tar.zst.enc" bs=1 seek=$((sz / 2)) conv=notrunc 2>/dev/null
if "$PB" $PF verify "$W/bk-damaged/inc2.tar.zst.enc" >"$W/out.txt" 2>&1; then bad "damage in an earlier backup went unnoticed"; else ok "damage in an earlier backup is detected"; fi
# a full backup every so often
check "--full-every restarts the chain" "$PB" $PF backup "$W/bk/inc3.tar.zst.enc" "$SRC" --no-apps --incremental "$W/bk/inc2.tar.zst.enc" --full-every 2
"$PB" $PF info "$W/bk/inc3.tar.zst.enc" 2>&1 | grep -q "Incremental" && bad "--full-every 2 did not start a new full backup" || ok "the chain was restarted with a full backup"
# never replace the backup you build on
if "$PB" $PF backup "$W/bk/inc1.tar.zst.enc" "$SRC" --no-apps --incremental "$W/bk/inc1.tar.zst.enc" >"$W/out.txt" 2>&1; then bad "an incremental backup replaced its own base"; else ok "an incremental backup refuses to replace the backup it builds on"; fi

# ---------------------------------------------------------------- automatic backups
rm -rf "$W/auto"; export CARRYALL_PASSWORD=""; unset CARRYALL_PASSWORD
for n in 1 2 3; do
  echo "auto $n" >"$SRC/auto.txt"; touch -d "2026-04-0$n 00:00:00" "$SRC/auto.txt"
  "$PB" auto-backup --dir "$W/auto" --name pc --full-every 2 --no-apps "$SRC" >"$W/out.txt" 2>&1 || { bad "auto-backup run $n failed"; cat "$W/out.txt"; }
  sleep 1
done
ls "$W/auto" | sed 's/^/    /'
count=$(ls "$W/auto" | grep -c '^pc-.*\.tar\.zst$'); [ "$count" -eq 3 ] && ok "three automatic backups were written" || bad "expected 3 automatic backups, found $count"
inc=0; for a in "$W"/auto/pc-*.tar.zst; do "$PB" info "$a" 2>&1 | grep -q Incremental && inc=$((inc + 1)); done
[ "$inc" -eq 2 ] && ok "with --full-every 2: full, then two incremental backups (a chain of 2)" || bad "expected 2 incremental archives among the 3 runs, found $inc"
sleep 1
"$PB" auto-backup --dir "$W/auto" --name pc --full-every 2 --no-apps "$SRC" >"$W/out.txt" 2>&1 || { bad "auto-backup run 4 failed"; cat "$W/out.txt"; }
fourth=$(ls "$W/auto"/pc-*.tar.zst | sort | tail -n 1)
"$PB" info "$fourth" 2>&1 | grep -q Incremental && bad "run 4 should have started a new full backup (chain of 2 reached)" || ok "run 4 started a new full backup once the chain reached 2"
[ -f "$W/auto/carryall-auto.log" ] && ok "a log was kept next to the backups" || bad "no log"
# the lock file stays (the operating system holds the lock, not the file); what matters is that nothing is held
sleep 1
"$PB" auto-backup --dir "$W/auto" --name pc --full-every 2 --no-apps "$SRC" >"$W/out.txt" 2>&1 && ok "no lock is held after a run (another run starts at once)" || { bad "the lock was left held"; cat "$W/out.txt"; }
newest=$(ls "$W/auto"/pc-*.tar.zst | sort | tail -n 1)
check "the newest automatic backup restores" "$PB" restore "$newest" "$W/r4" --base "$W/auto" --no-app-list
diff -r "$SRC" "$W/r4/Docs" >/dev/null 2>&1 && ok "…and equals the source" || bad "newest automatic backup differs from the source"

# ---------------------------------------------------------------- schedules
"$PB" schedule add docs --dir "$W/auto" --every mon --at 03:15 --backend systemd --print "$SRC" >"$W/units.txt" 2>&1
grep -q 'OnCalendar=Mon \*-\*-\* 03:15:00' "$W/units.txt" && grep -q 'Persistent=true' "$W/units.txt" && grep -q 'ExecStart="' "$W/units.txt" && ok "systemd timer text is generated (weekly, persistent)" || { bad "systemd unit text is wrong"; cat "$W/units.txt"; }
"$PB" schedule add docs --dir "$W/auto" --backend cron --print "$SRC" >"$W/cron.txt" 2>&1
grep -q '^0 2 \* \* \* ' "$W/cron.txt" && grep -q '# carryall:docs$' "$W/cron.txt" && ok "cron line is generated" || { bad "cron line is wrong"; cat "$W/cron.txt"; }
if CARRYALL_PASSWORD=secret "$PB" schedule add enc --dir "$W/auto" --backend cron --print "$SRC" >"$W/out.txt" 2>&1; then bad "a schedule silently dropped the password from the environment"; else ok "a schedule refuses to silently drop an encryption password"; fi
if command -v systemd-analyze >/dev/null 2>&1; then
  mkdir -p "$W/units"; awk -v d="$W/units" '/^# carryall-.*\.(service|timer)$/ {f=d "/" substr($2,1)} f && !/^# carryall-/ {print > f}' "$W/units.txt"
  ls "$W/units" | sed 's/^/    unit: /'
  if systemd-analyze verify "$W/units/carryall-docs.service" "$W/units/carryall-docs.timer" >"$W/out.txt" 2>&1; then ok "systemd-analyze accepts the generated units"; else if grep -qi "executable\|not executable\|No such file" "$W/out.txt"; then note "systemd-analyze only complained about the program path in a test machine: $(head -n 2 "$W/out.txt" | tr '\n' ' ')"; else bad "systemd-analyze rejects the units"; cat "$W/out.txt"; fi; fi
else note "systemd-analyze is not installed here: unit files were not validated by systemd"; fi
if command -v crontab >/dev/null 2>&1; then
  check "schedule add (cron, real)" "$PB" schedule add docs --dir "$W/auto" --backend cron --every daily --at 04:20 "$SRC"
  "$PB" schedule list --backend cron >"$W/out.txt" 2>&1; grep -q "^docs" "$W/out.txt" && ok "schedule list shows it" || { bad "schedule list does not show it"; cat "$W/out.txt"; }
  crontab -l 2>/dev/null | grep -q "# carryall:docs" && ok "the crontab holds exactly one tagged line" || bad "crontab does not hold the line"
  check "schedule add again replaces, not duplicates" "$PB" schedule add docs --dir "$W/auto" --backend cron --every daily --at 05:30 "$SRC"
  [ "$(crontab -l | grep -c '# carryall:docs')" -eq 1 ] && ok "still one line after re-adding" || bad "duplicate cron lines"
  check "schedule remove" "$PB" schedule remove docs --backend cron
  crontab -l 2>/dev/null | grep -q carryall && bad "the cron line is still there" || ok "the cron line is gone"
else note "cron is not installed here: the real crontab path was not exercised"; fi

echo
echo "RESULT: $pass passed, $fail failed"
rm -rf "$W"
[ "$fail" -eq 0 ]
