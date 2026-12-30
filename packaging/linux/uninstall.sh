#!/usr/bin/env sh
# Remove what install.sh added for the current user.
set -eu
prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
rm -f "$HOME/.local/bin/carryall" \
      "$prefix/applications/carryall.desktop" \
      "$prefix/icons/hicolor/scalable/apps/carryall.svg" \
      "$prefix/icons/hicolor/256x256/apps/carryall.png"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$prefix/applications" || true
if [ -f "$prefix/icons/hicolor/index.theme" ]; then
  command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -f "$prefix/icons/hicolor" || true
else
  rm -f "$prefix/icons/hicolor/icon-theme.cache"
fi
echo "Carryall removed."
