#!/bin/sh
# Failure and limit behaviour of automatic backups, run as an ordinary user with the real binary:
#   sh schedule-limits-test.sh /path/to/carryall
# Needs root (it makes a user, a tiny disk and a fake notify-send), util-linux (flock) and, for the scheduler parts,
# systemd with a user manager and cron. Runs on a throwaway machine only.
set -u
export PATH="/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
SRC="${1:?usage: schedule-limits-test.sh /path/to/carryall}"
U=tester; H=/home/$U
id $U >/dev/null 2>&1 || useradd -m -s /bin/bash $U
UIDN=$(id -u $U)
BIN=$H/carryall; cp "$SRC" $BIN; chmod +x $BIN; chown $U:$U $BIN
PASS=0; FAIL=0
chk() { # chk "label" "expression"   (passes when the expression, run by this shell, succeeds)
  label=$1; shift
  if eval "$*" >/dev/null 2>&1; then PASS=$((PASS+1)); echo "  ok    $label"; else FAIL=$((FAIL+1)); echo "  FAIL  $label"; fi
}
T() { runuser -u $U -- env HOME=$H PATH=/usr/local/bin:/usr/bin:/bin CARRYALL_NO_NOTIFY=1 "$@"; }
TN() { runuser -u $U -- env -i HOME=$H PATH=$H/fakebin:/usr/bin:/bin "$@"; }   # notices on, like cron: an empty environment
logline() { tail -n 1 "$1/carryall-auto.log" 2>/dev/null | cut -d' ' -f2-; }
nlog() { wc -l < "$1/carryall-auto.log" 2>/dev/null || echo 0; }

rm -rf $H/data $H/limits $H/gone $H/fakebin $H/notes.log $H/.cache/carryall-notified-*
mkdir -p $H/data $H/limits $H/fakebin
i=1; while [ $i -le 20 ]; do head -c $((i*500)) /dev/urandom > $H/data/f$i.bin; i=$((i+1)); done
printf 'a-long-enough-password-1\n' > $H/pw; chmod 600 $H/pw
printf 'pw12345678\n' > $H/pw-open; chmod 644 $H/pw-open
chown -R $U:$U $H/data $H/limits $H/fakebin $H/pw $H/pw-open
L=$H/limits

S() { runuser -u $U -- env HOME=$H XDG_RUNTIME_DIR=/run/user/$UIDN DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$UIDN/bus "$@"; }
CRON=0
if command -v crontab >/dev/null 2>&1; then
  systemctl start cron 2>/dev/null || service cron start 2>/dev/null
  rm -rf $H/bk-cron; mkdir -p $H/bk-cron; chown $U:$U $H/bk-cron
  MIN=$(date -d '+3 minutes' +%M)
  S $BIN --password-file $H/pw schedule add crontest --backend cron --dir $H/bk-cron --every hourly --at $MIN $H/data >/dev/null 2>&1
  chk "cron: an hourly job with a bare minute ($MIN) was added" "runuser -u $U -- crontab -l | grep -q 'carryall:crontest'"
  CRON=1
fi

echo "== a normal run"
T $BIN auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1
chk "it succeeds and logs OK" "logline $L | grep -q '^OK l-'"
sleep 2

echo "== failures are logged (exit codes are non-zero and the log says why)"
n=$(nlog $L); T $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1; rc=$?; sleep 1
chk "a missing source folder fails (exit $rc)" "test $rc -ne 0"
chk "  ...and is logged as FAILED, naming the folder" "logline $L | grep -q 'FAILED The folder .*not-here was not found'"
chk "  ...and no empty archive was made" "[ \$(ls $L/l-*.tar.zst | wc -l) -eq 1 ]"
n=$(nlog $L); T $BIN --password-file $H/pw-open auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1; rc=$?
chk "a password file others can read: exit 2 (got $rc), logged" "[ $rc -eq 2 ] && logline $L | grep -q 'FAILED .*can be read by other users'"
T $BIN --password-file $H/none auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1; rc=$?
chk "a missing password file: exit 2 (got $rc), logged" "[ $rc -eq 2 ] && logline $L | grep -q 'FAILED reading the password file'"
printf '' > $H/empty-pw; chmod 600 $H/empty-pw; chown $U:$U $H/empty-pw
T $BIN --password-file $H/empty-pw auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1
chk "an empty password file is logged" "logline $L | grep -q 'FAILED The password file .* is empty'"
T $BIN auto-backup --dir $H/gone/usb/backups --name p --no-apps $H/data >/dev/null 2>&1; rc=$?
chk "a backup folder whose parent is missing fails (exit $rc) and is NOT created" "[ $rc -ne 0 ] && [ ! -e $H/gone ]"
mkdir -p $H/emptydir; chown $U:$U $H/emptydir
T $BIN auto-backup --dir $L --name l --no-apps $H/emptydir >/dev/null 2>&1; rc=$?
chk "a source folder with nothing in it (an unmounted drive) fails (exit $rc)" "[ $rc -ne 0 ] && logline $L | grep -q 'all empty'"

echo "== two runs at once, and a run that is killed"
sleep 2
flock $L/.carryall-auto.lock sleep 12 &
sleep 1
T $BIN auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1; rc=$?
chk "a second run while another holds the lock is skipped, logged as SKIPPED, not FAILED" "logline $L | grep -q '^SKIPPED Another automatic backup'"
wait
sleep 2
T $BIN auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1
chk "the run after the lock holder ended works" "logline $L | grep -q '^OK l-'"
# a big source so that a run lasts several seconds, then kill -9 in the middle (what a power cut does to the process)
mkdir -p $H/big; head -c 120000000 /dev/urandom > $H/big/blob.bin; chown -R $U:$U $H/big
sleep 2
T $BIN auto-backup --dir $L --name big --no-apps --level 19 $H/big >/dev/null 2>&1 &
sleep 3
PID=$(pgrep -u $U -f "auto-backup --dir $L --name big" | head -n 1)
[ -n "$PID" ] && kill -9 $PID; wait 2>/dev/null
chk "a run was really killed in the middle (no finished 'big' archive)" "! ls $L/big-*.tar.zst >/dev/null 2>&1"
T $BIN auto-backup --dir $L --name small --no-apps $H/data >/dev/null 2>&1
chk "the very next run is NOT blocked by the dead one's lock file" "logline $L | grep -q '^OK small-'"
chk "  ...and the killed run left no half-finished archive behind that looks real" "! ls $L/big-* >/dev/null 2>&1 || ls $L/big-*.partial >/dev/null 2>&1"
rm -rf $H/big

echo "== disk full (a 300 KB disk): the earlier backup survives and the failure is logged"
mkdir -p /mnt/small; umount /mnt/small 2>/dev/null; mount -t tmpfs -o size=300k tmpfs /mnt/small
mkdir -p /mnt/small/bk; chown $U:$U /mnt/small/bk
mkdir -p $H/tiny $H/huge; echo hello > $H/tiny/a.txt; head -c 900000 /dev/urandom > $H/huge/blob.bin; chown -R $U:$U $H/tiny $H/huge
T $BIN auto-backup --dir /mnt/small/bk --name s --no-apps $H/tiny >/dev/null 2>&1; sleep 2
first=$(ls /mnt/small/bk/s-*.tar.zst | head -n 1)
T $BIN auto-backup --dir /mnt/small/bk --name s --no-apps --no-incremental $H/huge >/dev/null 2>&1; rc=$?
chk "a full disk makes the run fail (exit $rc) and logs it" "[ $rc -ne 0 ] && logline /mnt/small/bk | grep -q 'FAILED The drive is full'"
chk "  ...the earlier backup is still there and verifies" "T $BIN verify $first | grep -q 'match.*checksum'"
chk "  ...no half-written archive was left" "[ \$(ls -A /mnt/small/bk | grep -v -e carryall-auto -e '^s-.*\.tar\.zst\$' -e lock | wc -l) -eq 0 ]"
umount /mnt/small

echo "== notices (a fake notify-send, started like cron: no desktop variables at all)"
cat > $H/fakebin/notify-send <<'EON'
#!/bin/sh
echo "NOTE bus=${DBUS_SESSION_BUS_ADDRESS:-none} | $*" >> /home/tester/notes.log
EON
chmod +x $H/fakebin/notify-send; chown $U:$U $H/fakebin/notify-send
mkdir -p /run/user/$UIDN; [ -e /run/user/$UIDN/bus ] || : > /run/user/$UIDN/bus   # a container has no bus; only finding it matters here
TN $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1
chk "a failure shows one notice with the reason" "[ \$(grep -c NOTE $H/notes.log) -eq 1 ] && grep -q 'was not found' $H/notes.log && grep -q 'did not run' $H/notes.log"
chk "  ...it found the desktop's message bus by itself" "grep -q 'bus=unix:path=/run/user/$UIDN/bus' $H/notes.log"
TN $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1
chk "the same failure again at once shows no second notice" "[ \$(grep -c NOTE $H/notes.log) -eq 1 ]"
sleep 1; TN $BIN auto-backup --dir $L --name l --no-apps $H/data >/dev/null 2>&1
TN $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1
chk "after a good run the next failure is announced again" "[ \$(grep -c NOTE $H/notes.log) -eq 2 ]"
rm -f $H/.cache/carryall-notified-*
T $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1
chk "CARRYALL_NO_NOTIFY=1 silences it" "[ \$(grep -c NOTE $H/notes.log) -eq 2 ]"
printf '#!/bin/sh\nsleep 60\n' > $H/fakebin/notify-send
rm -f $H/.cache/carryall-notified-*
s=$(date +%s); TN $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1; e=$(date +%s)
chk "a notification service that hangs cannot hang the backup ($((e-s)) s)" "test $((e-s)) -lt 15"
rm -f $H/fakebin/notify-send
rm -f $H/.cache/carryall-notified-*
TN $BIN auto-backup --dir $L --name l --no-apps $H/not-here >/dev/null 2>&1; rc=$?
chk "with no notify-send installed the failure still just fails normally (exit $rc)" "test $rc -eq 1"

echo "== the schedule list warns about a program that is gone"
if [ -S /run/user/$UIDN/bus ] || loginctl enable-linger $U 2>/dev/null; then
  for i in $(seq 1 30); do [ -S /run/user/$UIDN/bus ] && break; sleep 1; done
fi
if [ -S /run/user/$UIDN/bus ]; then
  mkdir -p $H/prog; cp $BIN $H/prog/carryall; chown -R $U:$U $H/prog
  S $H/prog/carryall schedule add gone-prog --backend systemd --dir $L --every daily --at 03:00 $H/data >/dev/null 2>&1
  chk "a schedule whose program exists has no warning" "! S $BIN schedule list | grep -q WARNING"
  rm -f $H/prog/carryall
  OUT=$(S $BIN schedule list)
  chk "after the program is deleted, list says so" "printf '%s\\n' \"\$OUT\" | grep -q 'WARNING: the program .*prog/carryall is missing'"
  S $BIN schedule remove gone-prog >/dev/null 2>&1
  chk "and the schedule can still be removed" "! ls $H/.config/systemd/user/carryall-gone-prog.* >/dev/null 2>&1"
else
  echo "  (no systemd user manager here: skipped)"
fi
if [ $CRON -eq 1 ]; then
  echo "== cron fires by itself (waiting for minute $MIN, up to 4 minutes)"
  for i in $(seq 1 48); do ls $H/bk-cron/*.enc >/dev/null 2>&1 && break; sleep 5; done
  chk "cron ran the job on its own: an encrypted archive appeared" "ls $H/bk-cron/crontest-*.tar.zst.enc"
  chk "  ...it logged OK" "logline $H/bk-cron | grep -q '^OK crontest-'"
  chk "  ...it verifies with the password file" "T $BIN --password-file $H/pw verify $H/bk-cron/crontest-*.tar.zst.enc | grep -q 'match.*checksum'"
  S $BIN schedule remove crontest --backend cron >/dev/null 2>&1
  chk "the cron job was removed again" "! runuser -u $U -- crontab -l 2>/dev/null | grep -q carryall"
fi
echo; echo "passed $PASS, failed $FAIL"
[ "$FAIL" -eq 0 ]
