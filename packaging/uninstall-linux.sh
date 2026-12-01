#!/bin/sh
set -eu

if [ "${1:-}" != "" ] && [ "${1:-}" != "--purge" ]; then
    echo "usage: $0 [--purge]" >&2
    exit 2
fi

PREFIX=${ZED_SETTINGS_SYNC_PREFIX:-"$HOME/.local/bin"}
STATE_ROOT=${ZED_SETTINGS_SYNC_STATE_DIR:-"${XDG_DATA_HOME:-$HOME/.local/share}/zed-settings-sync"}
ZED_DATA_DIR=${ZED_DATA_DIR:-"${XDG_DATA_HOME:-$HOME/.local/share}/zed"}
EXTENSION_DIR=${ZED_SETTINGS_SYNC_EXTENSION_DIR:-"$ZED_DATA_DIR/extensions/installed/settings-sync"}

for binary in zed-settings-sync-lsp zed-settings-sync-window; do
    if [ -e "$PREFIX/$binary" ]; then
        rm -f "$PREFIX/$binary"
        echo "removed $PREFIX/$binary"
    fi
done

if [ -d "$EXTENSION_DIR" ]; then
    rm -rf "$EXTENSION_DIR"
    echo "removed Zed extension from $EXTENSION_DIR"
fi
rm -rf "$STATE_ROOT/install-backups"
echo "Restart Zed to refresh its extension index."

if [ "${1:-}" = "--purge" ]; then
    rm -rf "$STATE_ROOT"
    echo "removed synchronization state: $STATE_ROOT"
fi

echo
echo "Credentials stored in the operating-system keyring were not removed."
echo "Your Zed settings.json was not modified."
