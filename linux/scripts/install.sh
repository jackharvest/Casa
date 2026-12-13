#!/bin/sh
# Builds Casa (or takes the prebuilt one from a release tarball) and installs it for the current user (no root needed):
#   ~/.local/bin/casa
#   ~/.local/share/applications/casa.desktop   (the name matches Casa's Wayland app id)
#   ~/.local/share/icons/hicolor/512x512/apps/casa.png
#
#   scripts/install.sh            install
#   scripts/install.sh --default  install, and make Casa the default image viewer
#   scripts/install.sh --uninstall
set -eu
cd "$(dirname "$0")/.."
BIN="$HOME/.local/bin/casa"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICONS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN" "$APPS/casa.desktop" "$ICONS/512x512/apps/casa.png"
    update-desktop-database "$APPS" 2>/dev/null || true
    echo "Casa removed. (Any default-app choice in ~/.config/mimeapps.list is left as it was.)"
    exit 0
fi

# A release tarball ships a prebuilt ./casa; a source checkout builds one.
if [ -x ./casa ] && [ ! -f Cargo.toml ]; then
    SRC=./casa
else
    cargo build --release
    SRC=target/release/casa
fi
install -Dm755 "$SRC" "$BIN"
install -Dm644 data/casa.png "$ICONS/512x512/apps/casa.png"
MIME="$("$BIN" --print-mime-types);"
mkdir -p "$APPS"
sed -e "s|@BIN@|$BIN|g" -e "s|@MIME@|$MIME|" data/casa.desktop.in > "$APPS/casa.desktop"
update-desktop-database "$APPS" 2>/dev/null || true
kbuildsycoca6 >/dev/null 2>&1 || true
echo "Installed $BIN"

if [ "${1:-}" = "--default" ]; then
    echo "$MIME" | tr ';' '\n' | while read -r m; do
        [ -n "$m" ] && xdg-mime default casa.desktop "$m"
    done
    echo "Casa is now the default for images. Double-click a photo in Dolphin."
else
    echo "To make Casa the default image viewer: scripts/install.sh --default"
    echo "(or Dolphin: right-click a photo > Open With > Other Application > Casa, 'Remember')"
fi
