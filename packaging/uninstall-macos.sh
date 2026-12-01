#!/bin/sh
set -eu

if [ "${1:-}" != "" ] && [ "${1:-}" != "--purge" ]; then
    echo "usage: $0 [--purge]" >&2
    exit 2
fi

PREFIX=${ZED_SETTINGS_SYNC_PREFIX:-"$HOME/.local/bin"}
if [ -n "${ZED_SETTINGS_SYNC_STATE_DIR:-}" ]; then
    STATE_ROOT="$ZED_SETTINGS_SYNC_STATE_DIR"
elif [ -n "${XDG_DATA_HOME:-}" ]; then
    STATE_ROOT="$XDG_DATA_HOME/zed-settings-sync"
else
    STATE_ROOT="$HOME/Library/Application Support/zed-settings-sync"
fi

for binary in zed-settings-sync-lsp zed-settings-sync-window; do
    if [ -e "$PREFIX/$binary" ]; then
        rm -f "$PREFIX/$binary"
        echo "removed $PREFIX/$binary"
    fi
done

if [ "${1:-}" = "--purge" ]; then
    rm -rf "$STATE_ROOT"
    echo "removed synchronization state and install backups: $STATE_ROOT"
fi

echo
echo "Credentials stored in the macOS Keychain were not removed."
echo "Your Zed settings.json was not modified."
