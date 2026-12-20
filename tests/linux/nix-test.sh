#!/bin/sh
# Exercise Carryall's Nix support on a machine that has Nix installed (run as root, in a throwaway machine:
# it sets up a channel and installs a few packages into root's profile).
#
#   nix-test.sh <carryall-binary> <fixtures-dir>
#
# Nix itself is installed first, from the distribution's own repositories (for example `dnf install nix`),
# so nothing here downloads and runs an installer script.
#
# Prints PASS:/FAIL: lines and exits non-zero if anything failed.

set -u
PB="$1"
FIX="$2"
WORK="$(mktemp -d)"
pass=0
fail=0

ok() { echo "PASS: $*"; pass=$((pass + 1)); }
bad() { echo "FAIL: $*"; fail=$((fail + 1)); }
note() { echo "NOTE: $*"; }
check() {
  desc="$1"; shift
  if "$@" >"$WORK/out.txt" 2>&1; then ok "$desc"; else bad "$desc"; sed 's/^/    | /' "$WORK/out.txt" | tail -n 25; fi
}

command -v nix-env >/dev/null 2>&1 || { echo "nix-env not found: install Nix first (for example: dnf install nix)"; exit 2; }
echo "=== $(nix-env --version) ==="
# nix-env is installed into a profile, so make sure the profile's bin directory is found
PATH="$HOME/.nix-profile/bin:/nix/var/nix/profiles/default/bin:$PATH"; export PATH

# ---------------------------------------------------------------- 1. channel
if nix-instantiate --find-file nixpkgs >/dev/null 2>&1; then
  ok "nixpkgs is already in NIX_PATH"
else
  check "add the nixpkgs channel" nix-channel --add https://channels.nixos.org/nixpkgs-unstable nixpkgs
  check "download nixpkgs" nix-channel --update
fi
check "<nixpkgs> resolves" nix-instantiate --find-file nixpkgs

# ---------------------------------------------------------------- 2. detection and scan
"$PB" apps managers >"$WORK/managers.txt" 2>&1
if grep -q "^  nix " "$WORK/managers.txt"; then ok "apps managers detects nix"; else bad "apps managers did not detect nix"; sed 's/^/    | /' "$WORK/managers.txt"; fi
check "install hello and cowsay" nix-env -f '<nixpkgs>' -iA hello cowsay
echo "--- nix-env -q says:"; nix-env -q | sed 's/^/    /'
"$PB" apps scan --all -o "$WORK/inv.json" >"$WORK/scan.txt" 2>&1
for p in hello cowsay; do
  if tr -d '\n ' <"$WORK/inv.json" | grep -q "\"name\":\"$p\",\"id\":\"$p\",\"version\":\"[0-9][^\"]*\",\"source\":\"nix\""; then ok "scan lists $p with a version, from nix"; else bad "scan does not list $p correctly"; grep -A4 "\"$p\"" "$WORK/inv.json" | head -8 | sed 's/^/    | /'; fi
done

# ---------------------------------------------------------------- 3. is the catalog right for Nix?
"$PB" apps check --manager nix >"$WORK/check.txt" 2>&1
rc=$?
head -n 1 "$WORK/check.txt" | sed 's/^/    /'
[ $rc -eq 0 ] && ok "apps check --manager nix runs" || { bad "apps check --manager nix failed"; tail -n 10 "$WORK/check.txt" | sed 's/^/    | /'; }
grep -c '^MISSING' "$WORK/check.txt" | sed 's/^/    entries missing from nixpkgs: /'
grep '^MISSING' "$WORK/check.txt" | sed 's/^/    | /'
nofb=$(grep '^MISSING.*-> no fallback' "$WORK/check.txt" | while read -r _ gid grest; do grep -qE "^nixos?[[:space:]]+$gid([[:space:]]|\$)" "$FIX/known-gaps.txt" 2>/dev/null || echo "$gid"; done | wc -l | tr -d ' ')
[ "$nofb" -eq 0 ] && ok "no catalog entry for nix is missing without a fallback (or it is a known gap)" || bad "$nofb catalog entries are missing from nixpkgs with no fallback"

# ---------------------------------------------------------------- 4. plans and scripts
check "plan Windows -> nix (with availability check)" "$PB" apps plan --from "$FIX/windows-apps.json" --target nix --check
"$PB" apps script --from "$FIX/windows-apps.json" --target nix --check --dry-run --no-refresh -o "$WORK/dry.sh" >/dev/null 2>"$WORK/gen.err" \
  && ok "generate dry-run script" || { bad "generate dry-run script"; sed 's/^/    | /' "$WORK/gen.err" | tail; }
check "script is valid sh" sh -n "$WORK/dry.sh"
sh "$WORK/dry.sh" >"$WORK/dry.out" 2>&1
rc=$?
tail -n 3 "$WORK/dry.out" | sed 's/^/    dry-run: /'
if [ $rc -eq 0 ]; then ok "dry-run of the Windows plan succeeds on nix"; else bad "dry-run of the Windows plan failed on nix"; sed -n '/^Failed:/,$p' "$WORK/dry.out" | head -n 20 | sed 's/^/    | /'; fi

# ---------------------------------------------------------------- 5. real install through the generated script
"$PB" apps script --from "$FIX/real-install.json" --target nix --check --no-refresh -o "$WORK/real.sh" >/dev/null 2>&1 && ok "generate real install script" || bad "generate real install script"
sh "$WORK/real.sh" >"$WORK/real.out" 2>&1
rc=$?
tail -n 3 "$WORK/real.out" | sed 's/^/    install: /'
[ $rc -eq 0 ] && ok "generated script installs wget and 7zip" || { bad "generated install script failed"; sed 's/^/    | /' "$WORK/real.out" | tail -n 25; }
nix-env -q | grep -q '^wget-' && ok "wget is in the Nix profile" || bad "wget missing from the Nix profile"
nix-env -q | grep -qE '^(7zz|7zip|p7zip)-' && ok "7-Zip is in the Nix profile" || bad "7-Zip missing from the Nix profile"
"$HOME/.nix-profile/bin/wget" --version >/dev/null 2>&1 && ok "the installed wget runs" || bad "the installed wget does not run"

# ---------------------------------------------------------------- 6. no channel: nothing is claimed, nothing breaks
NIX_PATH="" "$PB" apps check --manager nix >"$WORK/nochan.txt" 2>&1
rc=$?
if [ $rc -ne 0 ] && ! grep -q '^MISSING' "$WORK/nochan.txt" && grep -qi 'could not query' "$WORK/nochan.txt"; then ok "without <nixpkgs> the check says it cannot tell, and does not claim packages are missing"
else bad "without <nixpkgs> the check should fail clearly and claim nothing (exit $rc)"; head -n 5 "$WORK/nochan.txt" | sed 's/^/    | /'; fi
NIX_PATH="" sh "$WORK/real.sh" >"$WORK/nochan.out" 2>&1
rc=$?
if [ $rc -eq 0 ] && grep -q 'skipping Nix packages' "$WORK/nochan.out"; then ok "without <nixpkgs>, the script says so and skips Nix packages"; else bad "script without <nixpkgs> did not skip cleanly (exit $rc)"; tail -n 8 "$WORK/nochan.out" | sed 's/^/    | /'; fi

echo
echo "RESULT: $pass passed, $fail failed"
rm -rf "$WORK"
[ "$fail" -eq 0 ]
