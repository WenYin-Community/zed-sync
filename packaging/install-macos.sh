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
if [ -n "${ZED_DATA_DIR:-}" ]; then
    ZED_DATA_DIR="$ZED_DATA_DIR"
elif [ -n "${XDG_DATA_HOME:-}" ]; then
    ZED_DATA_DIR="$XDG_DATA_HOME/zed"
else
    ZED_DATA_DIR="$HOME/Library/Application Support/Zed"
fi
EXTENSION_DIR=${ZED_SETTINGS_SYNC_EXTENSION_DIR:-"$ZED_DATA_DIR/extensions/installed/settings-sync"}
BINARIES="zed-settings-sync-lsp zed-settings-sync-window"

for binary in $BINARIES; do
    if [ ! -f "$SCRIPT_DIR/$binary" ]; then
        echo "error: $binary is missing next to this installer" >&2
        exit 1
    fi
done
for file in extension.wasm extension.toml; do
    if [ ! -f "$SCRIPT_DIR/$file" ]; then
        echo "error: $file is missing next to this installer" >&2
        exit 1
    fi
done

mkdir -p "$PREFIX"
for binary in $BINARIES; do
    cp "$SCRIPT_DIR/$binary" "$PREFIX/$binary"
    chmod 0755 "$PREFIX/$binary"
    echo "installed $PREFIX/$binary"
done

rm -rf "$EXTENSION_DIR"
mkdir -p "$EXTENSION_DIR"
cp "$SCRIPT_DIR/extension.wasm" "$SCRIPT_DIR/extension.toml" "$EXTENSION_DIR/"
echo "installed Zed extension to $EXTENSION_DIR"
rm -rf "$STATE_ROOT/install-backups"

case ":${PATH:-}:" in
    *":$PREFIX:"*) ;;
    *)
        echo
        echo "$PREFIX is not on PATH. Add this to your shell profile:"
        echo "  export PATH=\"$PREFIX:\$PATH\""
        ;;
esac

echo
echo "Restart Zed to load the prebuilt extension."
echo "Start the native settings window with:"
echo "  zed-settings-sync-window"
