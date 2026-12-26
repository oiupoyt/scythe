#!/usr/bin/env bash
# Installs Scythe for this user. In a release archive it installs the program
# next to it; in the source tree it builds one first.
set -e
cd "$(dirname "$(readlink -f "$0")")"

BIN_DIR="$HOME/.local/bin"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

if [ -f Cargo.toml ]; then
    echo "Building..."
    cargo build --release
    PROGRAM=target/release/scythe
    ENTRY=packaging/scythe.desktop
    UNIT=packaging/linux/scythe-daemon.service
    LOGO=assets/logo
else
    PROGRAM=./scythe
    ENTRY=scythe.desktop
    UNIT=scythe-daemon.service
    LOGO=.
fi

# A program that lacks a library here would only fail later, and silently.
if ! "$PROGRAM" --version; then
    echo "This build does not start on this system. Nothing was installed." >&2
    exit 1
fi

echo "Installing to $BIN_DIR"
install -Dm755 "$PROGRAM" "$BIN_DIR/scythe"
ln -sf scythe "$BIN_DIR/scythe-daemon"
ln -sf scythe "$BIN_DIR/scythe-ui"

# Notifications in the style of gpu-screen-recorder-ui.
if [ -f assets/gsr-notify/gsr-notify ]; then
    install -m 755 assets/gsr-notify/gsr-notify "$BIN_DIR/gsr-notify"
    mkdir -p "$DATA_DIR/gsr-notify/images"
    install -m 644 assets/gsr-notify/images/* "$DATA_DIR/gsr-notify/images/"
fi

# The portals know Scythe by this file name.
install -d "$DATA_DIR/applications"
sed "s|^Exec=scythe-ui |Exec=\"$BIN_DIR/scythe\" |" "$ENTRY" > "$DATA_DIR/applications/com.scythe.Scythe.desktop"
rm -f "$DATA_DIR/applications/scythe.desktop"
install -Dm644 "$LOGO/scythe-256.png" "$DATA_DIR/icons/hicolor/256x256/apps/scythe.png"
install -Dm644 "$LOGO/scythe.svg" "$DATA_DIR/icons/hicolor/scalable/apps/scythe.svg"

install -d "$UNIT_DIR"
sed "s|^ExecStart=/usr/bin/scythe |ExecStart=\"$BIN_DIR/scythe\" |" "$UNIT" > "$UNIT_DIR/scythe-daemon.service"
if systemctl --user daemon-reload 2>/dev/null; then
    if systemctl --user --quiet is-enabled scythe-daemon.service 2>/dev/null; then
        # Older versions of this script linked it to fewer targets.
        systemctl --user --quiet reenable scythe-daemon.service
    fi
    systemctl --user reset-failed scythe-daemon.service 2>/dev/null || true
    systemctl --user try-restart scythe-daemon.service || true
fi

echo "Installed."
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "$BIN_DIR is not in your PATH. Add it, or start Scythe from the application menu." ;;
esac
echo "Open Scythe with 'scythe' or from the application menu."
echo "To start the recorder at login, turn it on in Settings, or run:"
echo "  systemctl --user enable --now scythe-daemon.service"
