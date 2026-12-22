#!/bin/sh
# Install a Carryall .deb or .rpm on this machine, check it, use it, remove it.
#
#   sh tests/linux/package-install-test.sh /path/to/carryall_0.1.2_amd64.deb
#   sh tests/linux/package-install-test.sh /path/to/carryall-0.1.2-1.el9.x86_64.rpm
#
# Needs root. It installs and removes a package, so run it only in a disposable machine.
# Recommended packages (desktop portal, GL libraries) are NOT installed, so this tests the
# package itself and the command line, not a graphical session.
set -u
PKG=${1:?usage: package-install-test.sh PACKAGE_FILE}
pass=0
fail=0
ok() { echo "PASS: $*"; pass=$((pass + 1)); }
bad() { echo "FAIL: $*"; fail=$((fail + 1)); }
# not cmp: small container images do not have it
sum() { sha256sum <"$1" 2>/dev/null; }
check() { desc=$1; shift; if "$@" >/tmp/pkgtest.out 2>&1; then ok "$desc"; else bad "$desc"; sed 's/^/    | /' /tmp/pkgtest.out | tail -n 15; fi; }

[ "$(id -u)" = 0 ] || { echo "run as root"; exit 2; }
. /etc/os-release
echo "=== $PRETTY_NAME: $(basename "$PKG") ==="

case "$PKG" in
  *.deb) KIND=deb ;;
  *.rpm) KIND=rpm ;;
  *.pkg.tar.zst) KIND=pacman ;;
  *) echo "not a .deb, .rpm or .pkg.tar.zst"; exit 2 ;;
esac

# ---- install
if [ "$KIND" = deb ]; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq >/dev/null 2>&1
  check "install .deb (without recommended packages)" apt-get install -y --no-install-recommends "$PKG"
elif [ "$KIND" = pacman ]; then
  # A throwaway machine: refresh the package database so dependencies resolve (never do this on a machine you use).
  pacman -Sy --noconfirm >/dev/null 2>&1
  check "install .pkg.tar.zst with pacman" pacman -U --noconfirm "$PKG"
elif command -v dnf >/dev/null 2>&1; then
  check "install .rpm with dnf (without weak dependencies)" dnf install -y --setopt=install_weak_deps=False "$PKG"
elif command -v zypper >/dev/null 2>&1; then
  # The package is unsigned, so a local file needs --no-gpg-checks.
  check "install .rpm with zypper (without recommended packages)" zypper --non-interactive --no-gpg-checks install --no-recommends "$PKG"
else
  bad "no dnf or zypper to install an rpm"
fi

# ---- what was installed
command -v carryall >/dev/null 2>&1 && ok "carryall is on the PATH" || bad "carryall is not on the PATH"
[ "$(carryall --version 2>&1)" = "carryall $(basename "$PKG" | sed -n "s/^carryall[_-]\([0-9][0-9.]*\)[_-].*/\1/p")" ] && ok "carryall --version" || bad "carryall --version printed: $(carryall --version 2>&1 | head -n 1)"
for f in /usr/share/applications/carryall.desktop /usr/share/icons/hicolor/256x256/apps/carryall.png /usr/share/icons/hicolor/scalable/apps/carryall.svg; do
  [ -f "$f" ] && ok "installed $f" || bad "missing $f"
done
if command -v desktop-file-validate >/dev/null 2>&1; then
  check "desktop-file-validate" desktop-file-validate /usr/share/applications/carryall.desktop
else
  echo "NOTE: desktop-file-validate is not installed here, skipped"
fi
if [ "$KIND" = pacman ]; then
  out=$(pacman -Qkk carryall 2>&1)
  # Arch's container image leaves documentation out of every package
  grep -q '^NoExtract.*usr/share/doc' /etc/pacman.conf && ! echo "$out" | grep -v '/usr/share/doc' | grep -q '^warning' && out=" 0 altered files"
  case "$out" in *" 0 altered files"*) ok "pacman -Qkk: installed files match the package" ;; *) bad "pacman -Qkk reported problems: $out" ;; esac
elif [ "$KIND" = deb ]; then
  # container images of Ubuntu are set up to leave documentation out of every package
  out=$(dpkg -V carryall 2>&1); grep -rqs '^path-exclude=/usr/share/doc' /etc/dpkg/dpkg.cfg.d && out=$(echo "$out" | grep -v '^missing  *\(c \)\?/usr/share/doc/')
  [ -z "$out" ] && ok "dpkg -V: installed files match the package" || { bad "dpkg -V reported changes"; echo "$out" | head; }
else
  out=$(rpm -V carryall 2>&1); [ -z "$out" ] && ok "rpm -V: installed files match the package" || { bad "rpm -V reported changes"; echo "$out" | head; }
fi

# ---- it works as a command-line tool (the same binary as the GUI)
T=$(mktemp -d)
mkdir -p "$T/Docs/sub dir"
printf 'hello\n' >"$T/Docs/a.txt"
printf 'unicode\n' >"$T/Docs/ünï-çödé.txt"
head -c 200000 /dev/urandom >"$T/Docs/sub dir/random.bin"
export CARRYALL_PASSWORD="package-test-password"
check "carryall apps managers lists this distro's package manager" sh -c "carryall apps managers | grep -q ."
check "carryall backup (encrypted)" carryall backup "$T/b.tar.zst.enc" "$T/Docs" --no-apps
check "carryall verify" carryall verify "$T/b.tar.zst.enc"
check "carryall restore" carryall restore "$T/b.tar.zst.enc" "$T/out"
if [ "$(cat "$T/Docs/a.txt")" = "$(cat "$T/out/Docs/a.txt" 2>/dev/null)" ] && [ "$(sum "$T/Docs/sub dir/random.bin")" = "$(sum "$T/out/Docs/sub dir/random.bin")" ]; then ok "restored files are identical"; else bad "restored files differ"; fi
if CARRYALL_PASSWORD="wrong" carryall verify "$T/b.tar.zst.enc" >/dev/null 2>&1; then bad "wrong password was accepted"; else ok "wrong password rejected"; fi
unset CARRYALL_PASSWORD

# ---- remove
if [ "$KIND" = deb ]; then
  check "remove the .deb" apt-get remove -y carryall
elif [ "$KIND" = pacman ]; then
  check "remove the package" pacman -R --noconfirm carryall
elif command -v dnf >/dev/null 2>&1; then
  check "remove the .rpm" dnf remove -y carryall
else
  check "remove the .rpm" zypper --non-interactive remove carryall
fi
hash -r 2>/dev/null || true
command -v carryall >/dev/null 2>&1 && bad "carryall is still on the PATH after removal" || ok "carryall is gone from the PATH"
left=""
for f in /usr/bin/carryall /usr/share/applications/carryall.desktop /usr/share/icons/hicolor/256x256/apps/carryall.png /usr/share/icons/hicolor/scalable/apps/carryall.svg; do
  [ -e "$f" ] && left="$left $f"
done
[ -z "$left" ] && ok "no installed files left behind" || bad "files left behind:$left"
rm -rf "$T"

echo "=== $PRETTY_NAME ($KIND): $pass passed, $fail failed ==="
[ "$fail" -eq 0 ]
