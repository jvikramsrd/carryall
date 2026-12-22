#!/bin/sh
# Exercise Carryall inside one Linux distribution (run as root, in a throwaway
# container or WSL distro, because it installs packages).
#
#   distro-test.sh <carryall-binary> <fixtures-dir> [exchange-dir]
#
# exchange-dir (optional) is shared with the Windows host. If it holds
# win.tar.zst.enc + win.sha256 (made on Windows) this script restores and checks
# them; it also leaves lin-<distro>.tar.zst.enc + .sha256 there for Windows to check.
#
# Prints PASS:/FAIL: lines and exits non-zero if anything failed.

set -u
PB="$1"
FIX="$2"
XDIR="${3:-}"
PW="distro-test-password-123"
WORK="$(mktemp -d)"
pass=0
fail=0

ok() { echo "PASS: $*"; pass=$((pass + 1)); }
bad() { echo "FAIL: $*"; fail=$((fail + 1)); }
note() { echo "NOTE: $*"; }

# check "description" command args...   (output shown only on failure)
check() {
  desc="$1"; shift
  if "$@" >"$WORK/out.txt" 2>&1; then ok "$desc"; else bad "$desc"; sed 's/^/    | /' "$WORK/out.txt" | tail -n 25; fi
}

# ---------------------------------------------------------------- which distro?
. /etc/os-release
case "$ID" in
  debian|ubuntu|linuxmint|pop|kali) MGR=apt ;;
  fedora|rhel|almalinux|rocky|centos|ol) MGR=dnf ;;
  arch|manjaro|endeavouros|cachyos) MGR=pacman ;;
  opensuse*|sles|suse) MGR=zypper ;;
  alpine) MGR=apk ;;
  void) MGR=xbps ;;
  *) echo "unsupported distro: $ID"; exit 2 ;;
esac
echo "=== ${PRETTY_NAME:-$ID} (manager: $MGR) ==="

refresh() {
  case $MGR in
    apt) apt-get update -qq ;;
    dnf) dnf -q makecache ;;
    pacman) pacman -Syu --noconfirm ;;
    zypper) zypper -n -q --gpg-auto-import-keys refresh ;;
    apk) apk update -q ;;
    xbps) xbps-install -Syu xbps && xbps-install -S ;;
  esac
}
install_native() {
  case $MGR in
    apt) DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@" ;;
    dnf) dnf install -y -q "$@" ;;
    pacman) pacman -S --needed --noconfirm "$@" ;;
    zypper) zypper -n -q install "$@" ;;
    apk) apk add -q "$@" ;;
    xbps) xbps-install -y "$@" ;;
  esac
}
FLATPAK_PKG=flatpak

# Minimal images lack some tools this script itself uses (not Carryall).
need_tools() {
  missing=""
  for t in diff find sha256sum tar grep sed mktemp head; do command -v "$t" >/dev/null 2>&1 || missing="$missing $t"; done
  [ -z "$missing" ] && return 0
  note "installing test prerequisites ($missing )"
  refresh >/dev/null 2>&1
  case $MGR in
    apt) install_native diffutils findutils coreutils tar grep sed ;;
    dnf) install_native diffutils findutils coreutils tar grep sed ;;
    pacman) install_native diffutils findutils coreutils tar grep sed ;;
    zypper) install_native diffutils findutils coreutils tar grep sed ;;
    apk) install_native diffutils findutils coreutils tar grep sed ;;
    xbps) install_native diffutils findutils coreutils tar grep sed ;;
  esac
}
# A fresh Arch image has no package-signing keys yet.
if [ "$MGR" = pacman ] && [ ! -d /etc/pacman.d/gnupg/private-keys-v1.d ]; then
  pacman-key --init >/dev/null 2>&1 && pacman-key --populate archlinux >/dev/null 2>&1 && note "initialised the pacman keyring"
fi
need_tools
# The openSUSE container image ships busybox-gawk as its awk. It conflicts with the real gawk that
# desktop-file-utils (needed by Firefox, Kate and others) pulls in, so zypper refuses those installs.
# A normal openSUSE system has gawk, so give the test machine one. Left as it was, Carryall reports
# the conflict itself: it lists those apps as failed and prints zypper's own message.
if [ "$MGR" = zypper ] && ! command -v gawk >/dev/null 2>&1; then
  note "installing gawk: this image's awk is busybox-gawk, which conflicts with the gawk Firefox and Kate need"
  zypper -n -q install --force-resolution gawk >/dev/null 2>&1 || bad "could not install gawk"
fi

# ---------------------------------------------------------------- 1. detection
check "binary runs" "$PB" --version
"$PB" apps managers >"$WORK/managers.txt" 2>&1
if grep -q "^  $MGR " "$WORK/managers.txt"; then ok "apps managers detects $MGR"; else bad "apps managers did not detect $MGR"; sed 's/^/    | /' "$WORK/managers.txt"; fi

# ---------------------------------------------------------------- 2. native install + scan
check "refresh package index" refresh
# RHEL-compatible distributions need EPEL for most desktop apps; the generated script enables it too.
case "$ID" in
  almalinux|rocky|centos|ol) check "enable EPEL (as the generated script does)" sh -c 'dnf install -y -q epel-release && { command -v crb >/dev/null 2>&1 && crb enable; true; }'
    [ "$ID" != ol ] || check "turn on CodeReady Builder (as the generated script does)" sh -c 'dnf install -y -q dnf-plugins-core && dnf config-manager --set-enabled "ol$(rpm -E %rhel)_codeready_builder"' ;;
esac
check "install git jq tree natively" install_native git jq tree
# Already-installed packages keep their "installed as a dependency" flag; mark ours as the user's choice.
case $MGR in
  apt) apt-mark manual git jq tree >/dev/null 2>&1 ;;
  dnf) dnf -q mark install git jq tree >/dev/null 2>&1 || dnf -q mark user git jq tree >/dev/null 2>&1 ;;
  pacman) pacman -D --asexplicit git jq tree >/dev/null 2>&1 ;;
esac
"$PB" apps scan --all -o "$WORK/inv.json" >"$WORK/scan.txt" 2>&1
tail -n 2 "$WORK/scan.txt" | sed 's/^/    scan: /'
for p in git jq tree; do
  if grep -E "\"(name|id)\": \"$p\"" "$WORK/inv.json" >/dev/null 2>&1 || grep -E "\"(name|id)\": \"[a-z0-9-]*$p[a-z0-9-]*\"" "$WORK/inv.json" >/dev/null 2>&1; then ok "scan lists $p"; else bad "scan does not list $p"; fi
done
grep -q "\"source\": \"$MGR\"" "$WORK/inv.json" && ok "scan attributes packages to $MGR" || bad "no package in the scan has source $MGR"

# ---------------------------------------------------------------- 3. is the catalog right for this manager?
"$PB" apps check --manager "$MGR" >"$WORK/check.txt" 2>&1
rc=$?
head -n 1 "$WORK/check.txt" | sed 's/^/    /'
# Gaps with no fallback are failures, unless they are listed as known (tests/fixtures/known-gaps.txt).
: >"$WORK/gaps.new"; : >"$WORK/gaps.known"
grep '^MISSING.*-> no fallback' "$WORK/check.txt" | while read -r _ gid grest; do
  if grep -qE "^$ID[[:space:]]+$gid([[:space:]]|\$)" "$FIX/known-gaps.txt" 2>/dev/null; then echo "$gid $grest" >>"$WORK/gaps.known"; else echo "MISSING $gid $grest" >>"$WORK/gaps.new"; fi
done
nofb=$(wc -l <"$WORK/gaps.new" | tr -d ' ')
miss=$(grep -c '^MISSING' "$WORK/check.txt")
if [ $rc -ne 0 ]; then bad "apps check --manager $MGR failed"; sed 's/^/    | /' "$WORK/check.txt" | tail -n 10
elif [ "$nofb" -gt 0 ]; then bad "$nofb catalog entries are missing from $MGR repositories and have no Flatpak/Snap/alternative fallback"; sed 's/^/    | /' "$WORK/gaps.new"
else
  ok "every catalog entry for $MGR is in this distro's repositories, has a fallback, or is a known gap"
  [ "$miss" -gt 0 ] && { note "$miss entries are not in the default $MGR repositories here:"; grep '^MISSING' "$WORK/check.txt" | sed 's/^/    | /'; }
fi

# ---------------------------------------------------------------- 4. plans and scripts
# Apps the distro lacks fall back to Flatpak, and "--check" only knows that once Flathub is configured.
install_native "$FLATPAK_PKG" >/dev/null 2>&1 && FLAT=yes || FLAT=no
if [ "$FLAT" = yes ]; then
  check "add the Flathub remote" flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
else
  note "flatpak could not be installed here, so Flatpak fallbacks cannot be checked"
fi
check "plan Windows -> $MGR (with availability check)" "$PB" apps plan --from "$FIX/windows-apps.json" --target "$MGR" --check
check "plan Linux -> Windows" "$PB" apps plan --from "$FIX/linux-apps.json" --target windows
"$PB" apps script --from "$FIX/windows-apps.json" --target "$MGR" --check --dry-run --no-refresh -o "$WORK/dry.sh" >/dev/null 2>"$WORK/gen.err" \
  && ok "generate dry-run script" || { bad "generate dry-run script"; sed 's/^/    | /' "$WORK/gen.err" | tail; }
check "script is valid sh" sh -n "$WORK/dry.sh"
"$PB" apps script --from "$FIX/windows-apps.json" --target "$MGR" --check --guesses --dry-run --no-refresh -o "$WORK/guess.sh" >/dev/null 2>"$WORK/guess.err" \
  && sh -n "$WORK/guess.sh" && ! grep -qi 'obscure' "$WORK/guess.sh" && grep -q 'Availability was checked' "$WORK/guess.sh" && grep -q 'runs package managers with YOUR privileges' "$WORK/guess.sh" \
  && ok "--guesses leaves out a same-name guess that is not in the repositories; the script states the rights it needs and when availability was checked" \
  || { bad "--guesses script"; sed 's/^/    | /' "$WORK/guess.err" | tail; }
sh "$WORK/dry.sh" >"$WORK/dry.out" 2>&1
rc=$?
tail -n 3 "$WORK/dry.out" | sed 's/^/    dry-run: /'
if [ $rc -eq 0 ]; then ok "dry-run of the Windows plan succeeds on $MGR"
else
  bad "dry-run of the Windows plan failed on $MGR"
  sed -n '/^Failed:/,$p' "$WORK/dry.out" | sed 's/^/    | /' | head -n 20
  echo "    --- the package manager's own messages (errors and problems):"
  grep -i -B2 -A6 -E "problem|error|conflict|nothing provides|not found|cannot|failed|timeout|curl" "$WORK/dry.out" | grep -v '^==>' | head -n 60 | sed 's/^/    | /'
fi

# ---------------------------------------------------------------- 5. real install through the generated script
"$PB" apps script --from "$FIX/real-install.json" --target "$MGR" --check --no-refresh -o "$WORK/real.sh" >/dev/null 2>&1 && ok "generate real install script" || bad "generate real install script"
# remember what was already there: the scanner lists what the user chose to install, not what came with the system
WGET_BEFORE=no; command -v wget >/dev/null 2>&1 && WGET_BEFORE=yes
Z7_BEFORE=no; for c in 7z 7zz 7za; do command -v "$c" >/dev/null 2>&1 && Z7_BEFORE=yes; done
sh "$WORK/real.sh" >"$WORK/real.out" 2>&1
rc=$?
tail -n 3 "$WORK/real.out" | sed 's/^/    install: /'
[ $rc -eq 0 ] && ok "generated script installs wget and 7zip" || { bad "generated install script failed"; sed 's/^/    | /' "$WORK/real.out" | tail -n 25; }
command -v wget >/dev/null 2>&1 && ok "wget is installed" || bad "wget missing after install"
if command -v 7z >/dev/null 2>&1 || command -v 7zz >/dev/null 2>&1 || command -v 7za >/dev/null 2>&1; then ok "7-Zip is installed"; else bad "7-Zip missing after install"; fi
# the scan must now see them
"$PB" apps scan --all -o "$WORK/inv2.json" >/dev/null 2>&1
# wget may be named wget2-wget (Fedora); 7-Zip may be 7zip, p7zip, p7zip-full...
if [ "$WGET_BEFORE" = no ]; then
  grep -E '"(name|id)": "[a-z0-9-]*wget[a-z0-9-]*"' "$WORK/inv2.json" >/dev/null && ok "rescan sees wget" || bad "rescan does not see wget"
else note "wget came with this system, so it is not expected in the rescan"; fi
if [ "$Z7_BEFORE" = no ]; then
  grep -E '"(name|id)": "[a-z0-9-]*7zip[a-z0-9-]*"' "$WORK/inv2.json" >/dev/null && ok "rescan sees 7-Zip" || bad "rescan does not see 7-Zip"
else note "7-Zip came with this system, so it is not expected in the rescan"; fi

# ---------------------------------------------------------------- 6. backup, verify, restore on this Linux
D="$WORK/data/Docs"
mkdir -p "$D/sub/deeper" "$D/with space"
printf 'hello\n' >"$D/a.txt"
printf 'unicode name\n' >"$D/ünï-çödé.txt"
printf 'spaces\n' >"$D/with space/file one.txt"
head -c 300000 /dev/urandom >"$D/sub/deeper/random.bin"
: >"$D/empty.txt"
ln -s a.txt "$D/link-to-a" 2>/dev/null
export CARRYALL_PASSWORD="$PW"
check "backup (encrypted, with app list)" "$PB" backup "$WORK/lin.tar.zst.enc" "$D"
grep -q 'symbolic link' "$WORK/out.txt" && ok "backup reports the symbolic link it did not follow" || bad "backup did not mention the skipped symbolic link"
check "info shows app list and encryption" sh -c "'$PB' info '$WORK/lin.tar.zst.enc' | grep -q 'includes app list' && '$PB' info '$WORK/lin.tar.zst.enc' | grep -q encrypted"
check "verify" "$PB" verify "$WORK/lin.tar.zst.enc"
check "restore" "$PB" restore "$WORK/lin.tar.zst.enc" "$WORK/restored"
# Portable comparison (BusyBox diff has no --exclude): list "checksum  path" for regular files on both sides.
sumtree() { (cd "$1" && find . -type f | sort | while IFS= read -r f; do sha256sum "$f"; done); }
sumtree "$D" >"$WORK/a.sum" 2>/dev/null
sumtree "$WORK/restored/Docs" >"$WORK/b.sum" 2>/dev/null
if [ -s "$WORK/a.sum" ] && [ "$(cat "$WORK/a.sum")" = "$(cat "$WORK/b.sum")" ]; then ok "restored files identical ($(wc -l <"$WORK/a.sum" | tr -d ' ') files, symlinks are not archived)"; else bad "restored files differ from the originals"; diff "$WORK/a.sum" "$WORK/b.sum" 2>&1 | head -n 10 | sed 's/^/    | /'; fi
# The old computer's app list is always kept readable: restore writes it next to the files (unless turned off),
# and `apps list` shows or exports it without planning any install.
first_match() { for f in "$@"; do [ -f "$f" ] && { echo "$f"; return 0; }; done; return 1; }
LIST=$(first_match "$WORK"/restored/Apps\ from\ *.md)
if [ -n "$LIST" ] && grep -q '^# Apps on' "$LIST" && grep -q 'never installs anything unless you ask' "$LIST"; then ok "restore saved a readable list of the apps from the old computer"; else bad "restore did not write the readable app list"; fi
check "restore --no-app-list" "$PB" restore --no-app-list "$WORK/lin.tar.zst.enc" "$WORK/restored-nolist"
if [ -z "$(first_match "$WORK"/restored-nolist/Apps\ from\ *.md)" ] && [ -f "$WORK/restored-nolist/Docs/a.txt" ]; then ok "--no-app-list restores the files but writes no list"; else bad "--no-app-list did not behave"; fi
"$PB" apps list --from "$WORK/lin.tar.zst.enc" >"$WORK/list.md" 2>&1 && grep -q '^# Apps on' "$WORK/list.md" && ok "apps list shows the list stored in the archive" || { bad "apps list from archive"; sed 's/^/    | /' "$WORK/list.md" | tail; }
"$PB" apps list --from "$WORK/lin.tar.zst.enc" --format csv >"$WORK/list.csv" 2>&1 && [ "$(head -n 1 "$WORK/list.csv")" = "name,version,source,package,category,licence_or_sign_in,settings_folder" ] && ok "apps list --format csv" || bad "apps list --format csv"
"$PB" apps list --from "$WORK/lin.tar.zst.enc" --format json -o "$WORK/list.json" >/dev/null 2>&1 && grep -q '"apps"' "$WORK/list.json" && ok "apps list --format json -o file" || bad "apps list --format json -o file"
"$PB" apps plan --from "$WORK/lin.tar.zst.enc" --target "$MGR" >"$WORK/fromarchive.txt" 2>&1 && grep -q '^# App migration plan' "$WORK/fromarchive.txt" && ok "app list read back from the archive" || { bad "reading app list from archive"; sed 's/^/    | /' "$WORK/fromarchive.txt" | tail; }
if CARRYALL_PASSWORD="wrong-password" "$PB" verify "$WORK/lin.tar.zst.enc" >"$WORK/wrongpw.txt" 2>&1; then bad "wrong password was accepted"; else ok "wrong password rejected"; fi
head -c 100000 "$WORK/lin.tar.zst.enc" >"$WORK/trunc.enc"
if "$PB" verify "$WORK/trunc.enc" >"$WORK/trunc.txt" 2>&1; then bad "truncated archive was accepted"; else ok "truncated archive rejected"; fi

# ---------------------------------------------------------------- 7. archives that cross between Windows and Linux
if [ -n "$XDIR" ] && [ -f "$XDIR/win.tar.zst.enc" ]; then
  rm -rf "$WORK/xr"
  check "restore archive made on Windows" "$PB" restore "$XDIR/win.tar.zst.enc" "$WORK/xr"
  if [ -f "$XDIR/win.sha256" ]; then
    check "Windows files arrive intact on Linux" sh -c "cd '$WORK/xr/WinDocs' && sha256sum -c '$XDIR/win.sha256'"
  fi
fi
if [ -n "$XDIR" ]; then
  # one file Windows cannot store as-is, to prove it gets a safe name instead of failing
  printf 'odd\n' >"$D/report: final?.txt"
  "$PB" backup "$XDIR/lin-$ID.tar.zst.enc" "$D" >/dev/null 2>&1 && ok "made archive for Windows to restore" || bad "could not make archive for Windows"
  (cd "$D" && find . -type f ! -name 'report: final?.txt' ! -name 'link-to-a' | sed 's|^\./||' | sort | while IFS= read -r f; do sha256sum "$f"; done) >"$XDIR/lin-$ID.sha256"
fi

rm -rf "$WORK"
echo "=== $ID: $pass passed, $fail failed ==="
[ "$fail" -eq 0 ]
