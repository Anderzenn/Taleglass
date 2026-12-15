#!/bin/sh
# Installs Taleglass for the current user: the program, a menu entry and the icon.
# Run it from the unpacked release folder. Use ./install.sh --uninstall to remove it again.
set -e
cd "$(dirname "$0")"

BIN="$HOME/.local/bin"
APPS="$HOME/.local/share/applications"
ICONS="$HOME/.local/share/icons/hicolor/256x256/apps"

if [ "$1" = "--uninstall" ]; then
    rm -f "$BIN/taleglass" "$BIN/taleglass-login" "$APPS/taleglass.desktop" "$ICONS/taleglass.png"
    echo "Taleglass removed. Your library and settings are still in ~/.config/taleglass and ~/.local/share/taleglass."
    exit 0
fi

mkdir -p "$BIN" "$APPS" "$ICONS"
install -m 755 taleglass "$BIN/taleglass"
[ -f taleglass-login ] && install -m 755 taleglass-login "$BIN/taleglass-login"
install -m 644 taleglass.desktop "$APPS/taleglass.desktop"
install -m 644 taleglass.png "$ICONS/taleglass.png"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$APPS" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true

echo "Installed. Find Taleglass in your app menu, or run: taleglass"
command -v ffmpeg >/dev/null 2>&1 || echo "Note: FFmpeg isn't installed yet. Taleglass needs it to play anything."
case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "Note: $BIN isn't on your PATH, so 'taleglass' won't work in a terminal until you add it." ;;
esac
