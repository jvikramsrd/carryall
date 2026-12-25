#!/bin/sh
# Use the installed Carryall Flatpak the way a person would, and check that it works on this computer and not on its
# own sandbox. Not as root, with a session bus:
#
#   flatpak install --user carryall-<version>-x86_64.flatpak
#   dbus-run-session sh tests/linux/flatpak-test.sh          (or without dbus-run-session on a desktop)
#
# With CARRYALL_TEST_HOST=1 it also adds a cron job and an rclone account of its own, uses them and
# removes them. With a display (xvfb-run) it runs
# the app's self-test in a window too.
set -u
APP=io.github.jvikramsrd.carryall
pass=0
fail=0
ok() { echo "PASS: $*"; pass=$((pass + 1)); }
bad() { echo "FAIL: $*"; fail=$((fail + 1)); }
[ "$(id -u)" != 0 ] || { echo "run it as a normal user"; exit 2; }
T=$(mktemp -d "$HOME/carryall-test.XXXXXX")
trap 'rm -rf "$T"' EXIT
check() { desc=$1; shift; if "$@" >"$T/log" 2>&1; then ok "$desc"; else bad "$desc"; sed 's/^/    | /' "$T/log" | tail -n 15; fi; }
says() { desc=$1; want=$2; shift 2; "$@" >"$T/log" 2>&1; if grep -qF -- "$want" "$T/log"; then ok "$desc"; else bad "$desc (no \"$want\")"; sed 's/^/    | /' "$T/log" | tail -n 15; fi; }
refuses() { desc=$1; want=$2; shift 2; if "$@" >"$T/log" 2>&1; then bad "$desc: it was accepted"; elif grep -qF -- "$want" "$T/log"; then ok "$desc"; else bad "$desc (no \"$want\")"; sed 's/^/    | /' "$T/log" | tail -n 15; fi; }
carryall() { flatpak run $APP "$@"; }
export CARRYALL_NO_NOTIFY=1

says "it starts" "carryall " carryall --version

# ---- this computer, not the runtime
. /etc/os-release
says "the distribution is this computer's ($PRETTY_NAME)" "$PRETTY_NAME" carryall apps managers
says "it finds Flatpak outside the sandbox" "flatpak" carryall apps managers
says "it lists itself among the Flatpak apps" "flatpak    Carryall" carryall apps scan --all
for m in apt dnf pacman; do command -v $m >/dev/null && says "it lists the packages of this computer ($m)" "$m  " carryall apps scan --all; done
says "the checklist is for this computer" "$PRETTY_NAME" carryall checklist

# ---- files
mkdir -p "$T/Docs/sub dir"
printf 'hello\n' >"$T/Docs/a.txt"
printf 'unicode\n' >"$T/Docs/ünï-çödé.txt"
head -c 200000 /dev/urandom >"$T/Docs/sub dir/random.bin"
export CARRYALL_PASSWORD=flatpak-test-password
check "backup (encrypted, with the app list)" carryall backup "$T/b.tar.zst.enc" "$T/Docs"
check "verify" carryall verify "$T/b.tar.zst.enc"
check "restore" carryall restore "$T/b.tar.zst.enc" "$T/out"
check "the restored files are identical" diff -r "$T/Docs" "$T/out/Docs"
says "the backup has this computer's apps" "(flatpak)" carryall apps list --from "$T/b.tar.zst.enc" --all
unset CARRYALL_PASSWORD
TMPF=$(mktemp -u /tmp/carryall-test-XXXXXX.tar.zst)
carryall backup "$TMPF" "$T/Docs" --no-apps >/dev/null 2>&1
if [ -s "$TMPF" ]; then ok "/tmp is this computer's"; else bad "a backup saved in /tmp is not there"; fi
rm -f "$TMPF"
# a backup that only the sandbox can see would be lost
refuses "it refuses to save in the sandbox's own /var" "cannot reach" carryall backup /var/tmp/b.tar.zst "$T/Docs" --no-apps
refuses "it refuses to save in a folder that is not there outside" "cannot reach" carryall backup /no-such-place/b.tar.zst "$T/Docs" --no-apps
refuses "it refuses to back up the sandbox's own /etc" "cannot reach" carryall backup "$T/etc.tar.zst" /etc --no-apps
refuses "it refuses to restore into the sandbox's own /usr" "cannot reach" carryall restore "$T/b.tar.zst.enc" /usr/share/x

# ---- programs of this computer
says "it finds the drive with the home folder" "This computer" carryall drives
if ! command -v rclone >/dev/null; then
  says "a missing rclone is explained" "rclone is not installed" carryall drives
elif [ "${CARRYALL_TEST_HOST:-}" = 1 ]; then
  rclone config create carryallfptest alias remote "$T/far" >/dev/null 2>&1
  says "it uses this computer's rclone" "file(s) copied" env CARRYALL_PASSWORD=flatpak-test-password flatpak run $APP push "$T/b.tar.zst.enc" carryallfptest:x
  check "the copy is the same" cmp "$T/b.tar.zst.enc" "$T/far/x/b.tar.zst.enc"
  rclone config delete carryallfptest
fi
command -v secret-tool >/dev/null || refuses "a missing password store is explained" "secret-tool" carryall password check fptest
says "a schedule starts the Flatpak" "\"$(command -v flatpak)\" \"run\" \"$APP\" \"auto-backup\"" carryall schedule add fptest --backend systemd --print --dir "$T/auto" "$T/Docs"
if [ "${CARRYALL_TEST_HOST:-}" = 1 ]; then
  export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
  check "add a cron job" carryall schedule add fptest --backend cron --dir "$T/auto" "$T/Docs"
  says "it is in this computer's crontab" "'run' '$APP' 'auto-backup'" crontab -l
  carryall schedule list --backend cron >"$T/log" 2>&1
  if grep -q '^fptest' "$T/log" && ! grep -q WARNING "$T/log"; then ok "it is listed, without a warning"; else bad "the list is wrong: $(cat "$T/log")"; fi
  # as cron would: next to nothing in the environment
  job=$(crontab -l | sed -n 's/^\([^ ]* \)\{5\}\(.*\) # carryall:fptest$/\2/p' | sed 's/\\%/%/g')
  check "the job runs" env -i HOME="$HOME" PATH=/usr/bin:/bin sh -c "$job"
  if ls "$T"/auto/fptest-*.tar.zst >/dev/null 2>&1; then ok "it made a backup"; else bad "it made no backup"; fi
  check "remove the cron job" carryall schedule remove fptest --backend cron
  if crontab -l 2>/dev/null | grep -q carryall:fptest; then bad "the job is still there"; else ok "the job is gone"; fi
fi

# ---- the window
if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  mkdir "$T/window"
  says "the app's self-test in a window" "SELFTEST OK" timeout 300 flatpak run --env=CARRYALL_SELFTEST="$T/window" $APP
else
  echo "NOTE: no display, so the window was not tested"
fi

echo "=== Flatpak on $PRETTY_NAME: $pass passed, $fail failed ==="
[ "$fail" -eq 0 ]
