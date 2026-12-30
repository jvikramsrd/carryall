#!/usr/bin/env sh
# Install Carryall for the current user (no root needed).
# Usage: ./install.sh [path/to/carryall]   (default: ../../target/release/carryall, or ./carryall)
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
bin="${1:-}"
if [ -z "$bin" ]; then
  for c in "$here/carryall" "$here/../../target/release/carryall"; do
    [ -f "$c" ] && bin="$c" && break
  done
fi
[ -f "$bin" ] || { echo "carryall binary not found; build with 'cargo build --release' or pass its path" >&2; exit 1; }

prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 "$bin" "$HOME/.local/bin/carryall"
mkdir -p "$prefix/applications"
# Desktop launchers do not always have $HOME/.local/bin in PATH, so point Exec at the installed binary.
escaped_bin=$(printf '%s' "$HOME/.local/bin/carryall" | sed 's/[&|\\]/\\&/g')
sed "s|^Exec=carryall$|Exec=\"$escaped_bin\"|" "$here/carryall.desktop" > "$prefix/applications/carryall.desktop"
chmod 644 "$prefix/applications/carryall.desktop"
install -Dm644 "$here/carryall.svg" "$prefix/icons/hicolor/scalable/apps/carryall.svg"
install -Dm644 "$here/carryall.png" "$prefix/icons/hicolor/256x256/apps/carryall.png"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$prefix/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t -f "$prefix/icons/hicolor" || true
echo "Installed. Launch 'Carryall' from your app menu, or run: carryall"
case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) echo "Note: add \$HOME/.local/bin to your PATH to run it from a terminal." ;; esac
