#!/bin/sh
# Installs Taleglass for the current user: the program (with its own copy of FFmpeg),
# a menu entry and the icon. Run it from the unpacked release folder.
# Use ./install.sh --uninstall to remove it again.
set -e
cd "$(dirname "$0")"

LIB="$HOME/.local/lib/taleglass"
BIN="$HOME/.local/bin"
APPS="$HOME/.local/share/applications"
ICONS="$HOME/.local/share/icons/hicolor/256x256/apps"

if [ "$1" = "--uninstall" ]; then
    rm -rf "$LIB"
    rm -f "$BIN/taleglass" "$BIN/taleglass-login" "$APPS/taleglass.desktop" "$ICONS/taleglass.png"
    echo "Taleglass removed. Your library and settings are still in ~/.config/taleglass and ~/.local/share/taleglass."
    exit 0
fi

mkdir -p "$LIB" "$BIN" "$APPS" "$ICONS"
for f in taleglass taleglass-login ffmpeg ffprobe; do
    [ -f "$f" ] && install -m 755 "$f" "$LIB/$f"
done
# Older versions put the sign-in helper straight into ~/.local/bin.
rm -f "$BIN/taleglass-login"
ln -sf "$LIB/taleglass" "$BIN/taleglass"
sed "s|^Exec=.*|Exec=$LIB/taleglass|" taleglass.desktop > "$APPS/taleglass.desktop"
chmod 644 "$APPS/taleglass.desktop"
install -m 644 taleglass.png "$ICONS/taleglass.png"
for f in LICENSE THIRD-PARTY-NOTICES.txt; do
    [ -f "$f" ] && install -m 644 "$f" "$LIB/$f"
done
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$APPS" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true

echo "Installed. Find Taleglass in your app menu, or run: taleglass"
case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "Note: $BIN isn't on your PATH, so 'taleglass' won't work in a terminal until you add it." ;;
esac
