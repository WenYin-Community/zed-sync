#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PREFIX=${ZED_SETTINGS_SYNC_PREFIX:-"$HOME/.local/bin"}
if [ -n "${ZED_SETTINGS_SYNC_STATE_DIR:-}" ]; then
    STATE_ROOT="$ZED_SETTINGS_SYNC_STATE_DIR"
elif [ -n "${XDG_DATA_HOME:-}" ]; then
    STATE_ROOT="$XDG_DATA_HOME/zed-settings-sync"
else
    STATE_ROOT="$HOME/Library/Application Support/zed-settings-sync"
fi
BACKUP_ROOT="$STATE_ROOT/install-backups"
BINARIES="zed-settings-sync-lsp zed-settings-sync-window"

for binary in $BINARIES; do
    if [ ! -f "$SCRIPT_DIR/$binary" ]; then
        echo "error: $binary is missing next to this installer" >&2
        exit 1
    fi
done

mkdir -p "$PREFIX"
stamp=$(date +%Y%m%dT%H%M%S)
backup_dir="$BACKUP_ROOT/$stamp"
for binary in $BINARIES; do
    if [ -e "$PREFIX/$binary" ]; then
        mkdir -p "$backup_dir"
        cp -p "$PREFIX/$binary" "$backup_dir/$binary"
    fi
done

for binary in $BINARIES; do
    cp "$SCRIPT_DIR/$binary" "$PREFIX/$binary"
    chmod 0755 "$PREFIX/$binary"
    echo "installed $PREFIX/$binary"
done

if [ -d "$backup_dir" ]; then
    echo "previous binaries backed up to $backup_dir"
fi

case ":${PATH:-}:" in
    *":$PREFIX:"*) ;;
    *)
        echo
        echo "$PREFIX is not on PATH. Add this to your shell profile:"
        echo "  export PATH=\"$PREFIX:\$PATH\""
        ;;
esac

echo
echo "Start the native settings window with:"
echo "  zed-settings-sync-window"
