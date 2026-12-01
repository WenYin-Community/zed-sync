# Zed Settings Sync

**English** | [简体中文](README.zh-CN.md)

A bidirectional synchronization client for Zed user settings and the desired extension list, with GitHub Gist and WebDAV backends.

The sync core is written in Rust and provides:

- A Zed extension / LSP for editor actions, background synchronization, and notifications.
- A native Tauri settings window for backend configuration, credentials, sync scope, extension management, and conflict handling.
- A CLI for automation, diagnostics, migration, and disaster recovery.

Design documents:

- [Final implementation plan](ZED_SETTINGS_SYNC_IMPLEMENTATION_PLAN.md)
- [Design review draft](ZED_SETTINGS_SYNC_DESIGN.md)

## Features

- One versioned snapshot keeps settings and extension state consistent.
- JSONC is synchronized as text, preserving unrelated comments and formatting.
- Secret fields, local control configuration, and machine-only JSON Pointers are never uploaded.
- Extensions are synchronized as an `auto_install_extensions` ID list; WASM, language servers, and Node dependencies are not copied.
- Three-way comparison: local-only changes, remote-only changes, identical changes, and real conflicts.
- Conflicts are never silently overwritten. Choose the local or remote version in the settings window.
- Optional-file deletions and newly added remote extensions require confirmation.
- Deleting `settings.json` locally is not propagated by default.
- Backups before local overwrite, atomic writes, and cross-process locking.
- Persistent base state, transaction journal, and recovery after an interrupted local write.
- Gist and WebDAV use the same synchronization protocol.
- WebDAV prefers ETag conditional writes and explicitly reports degraded mode when ETags are unavailable.
- Tokens and passwords are stored in the operating-system keyring.
- Explicit migration from the legacy per-file Gist layout.

## Installation

### Option A: Prebuilt binary package (recommended)

Download the asset matching your system from [Releases](https://github.com/WenYin-Community/zed-sync/releases):

| System | Architecture | Asset |
|---|---|---|
| Linux | x86_64 | `zed-settings-sync-lsp-x86_64-unknown-linux-gnu.tar.gz` |
| Linux | aarch64 | `zed-settings-sync-lsp-aarch64-unknown-linux-gnu.tar.gz` |
| macOS | Intel | `zed-settings-sync-lsp-x86_64-apple-darwin.tar.gz` |
| macOS | Apple Silicon | `zed-settings-sync-lsp-aarch64-apple-darwin.tar.gz` |
| Windows | x86_64 | `zed-settings-sync-lsp-x86_64-pc-windows-msvc.zip` |
| Windows | ARM64 | `zed-settings-sync-lsp-aarch64-pc-windows-msvc.zip` |

Every archive contains both binaries and the platform's install/uninstall scripts:

```text
# Linux
zed-settings-sync-lsp
zed-settings-sync-window
extension.wasm
extension.toml
install-linux.sh
uninstall-linux.sh

# macOS
zed-settings-sync-lsp
zed-settings-sync-window
extension.wasm
extension.toml
install-macos.sh
uninstall-macos.sh

# Windows
zed-settings-sync-lsp.exe
zed-settings-sync-window.exe
extension.wasm
extension.toml
install-windows.ps1
uninstall-windows.ps1
```

**Both binaries must remain in the same directory** because the LSP locates the settings window next to itself.

`extension.wasm` is the prebuilt Zed extension, and `extension.toml` is its installed manifest. The installers copy them into Zed's extension directory, so binary-package users do not need the source tree or a dev extension.

#### Linux

```bash
tar -xzf zed-settings-sync-lsp-<target>.tar.gz
chmod +x install-linux.sh uninstall-linux.sh
./install-linux.sh
```

The installer copies both binaries to `${ZED_SETTINGS_SYNC_PREFIX:-$HOME/.local/bin}`, installs the prebuilt extension into `${ZED_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/zed}/extensions/installed/settings-sync`, and prints a `PATH` instruction when needed. Upgrading overwrites the previous version in place without keeping installer backups. Restart Zed after installing. Start the window with:

```bash
zed-settings-sync-window
```

Uninstall:

```bash
./uninstall-linux.sh
./uninstall-linux.sh --purge
```

`--purge` also removes local synchronization state. It does not remove keyring credentials or modify Zed settings.

The Linux runtime requires WebKitGTK 4.1, GTK 3, libsoup3, and libdbus. Most desktop installations already provide them.

#### macOS

```bash
tar -xzf zed-settings-sync-lsp-<target>.tar.gz
chmod +x install-macos.sh uninstall-macos.sh
./install-macos.sh
```

The macOS installer uses the same `${ZED_SETTINGS_SYNC_PREFIX:-$HOME/.local/bin}` destination, installs the prebuilt extension into Zed's data directory, and prints a `PATH` instruction when needed. Upgrades overwrite the previous version without backups. Restart Zed after installing. Start the window with:

```bash
zed-settings-sync-window
```

Uninstall:

```bash
./uninstall-macos.sh
./uninstall-macos.sh --purge
```

The macOS binaries are unsigned. If Gatekeeper blocks the first launch, allow the application manually under **System Settings → Privacy & Security**.

#### Windows

```powershell
Expand-Archive zed-settings-sync-lsp-<target>.zip -DestinationPath $env:TEMP\zed-sync -Force
Set-Location $env:TEMP\zed-sync
powershell -ExecutionPolicy Bypass -File .\install-windows.ps1
```

The installer copies both executables to `%LOCALAPPDATA%\ZedSettingsSync\bin`, installs the prebuilt extension into `%LOCALAPPDATA%\Zed\extensions\installed\settings-sync`, and adds the binary directory to the user `PATH`. Upgrades overwrite the previous version without backups. Restart Zed after installing. Open a new terminal and run:

```powershell
zed-settings-sync-window.exe
```

Uninstall:

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall-windows.ps1
powershell -ExecutionPolicy Bypass -File .\uninstall-windows.ps1 -Purge
```

`-Purge` also removes local synchronization state. It does not remove Windows Credential Manager entries or modify Zed settings.

Windows 10/11 normally includes the WebView2 Runtime. If it is missing, install Microsoft Edge WebView2 Runtime first.

You can also copy both binaries manually into any directory, keep them together, and add that directory to `PATH`.

#### Automatic download

After installing the Zed extension, it can also download the LSP and settings window from the latest GitHub Release automatically. The manual binary package is intended for offline environments, pinned versions, or users who prefer to manage `PATH` themselves.

The prebuilt archives do **not** include the CLI. Use Option B if you need the CLI.

### Option B: Build from source

```bash
cargo install --path lsp
cargo install --path settings-window
cargo install --path cli
```

Make sure `~/.cargo/bin` is on `PATH`. The extension prefers binaries found on `PATH`.

Building the Tauri settings window on Linux requires:

```bash
sudo dnf install webkit2gtk4.1-devel gtk3-devel librsvg2-devel
```

On Ubuntu/Debian:

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libxdo-dev
```

### Install the Zed extension

The binary package installers copy the prebuilt extension (`extension.wasm` and the installed `extension.toml`) directly into Zed's extension directory. After running the installer, restart Zed to load it; there is no source download, build step, or manual `zed: install dev extension` step.

When building from source, install the repository as a dev extension instead:

1. Open the command palette and run `zed: install dev extension`.
2. Select the repository root.
3. Run `workspace: reload`.

## First-time setup

### Native settings window

The settings UI is a **native Tauri window**, not a browser page or a URL bar. The default size is **880×680**, with a minimum of **700×520**; the window is resizable.

A collapsible **Installation guide** is available at the top of the window and starts collapsed. It walks through extension installation, binary placement, backend configuration, and the first synchronization.

Run the window from the binary package:

```bash
zed-settings-sync-window
```

Development mode:

```bash
cargo run -p zed-settings-sync-window
```

With the CLI installed:

```bash
zed-settings-sync ui
```

Alternatively, open Zed `settings.json` and use a Code Action:

- `Settings Sync: Open Configuration`
- `Settings Sync: Sync Now`
- `Settings Sync: Show Status`

When the LSP detects that synchronization is not configured, it offers a **Configure / Later** prompt. The settings window shows **Not configured** and keeps the underlying missing-configuration error internal instead of exposing the raw JSON pointer.

The settings window supports:

- English as the base language, plus Simplified Chinese, Traditional Chinese, Japanese, and Korean.
- Automatic system WebView language detection; the selection is stored locally.
- Gist or WebDAV backend selection and connection testing.
- Creating a new Secret Gist.
- Creating a WebDAV collection.
- Storing tokens/passwords in the operating-system keyring.
- Automatic sync, polling interval, and optional file scope.
- Importing local extensions and editing the desired extension list.
- Sync status, conflict choices, deletion confirmation, and new-extension confirmation.
- Listing and restoring local transaction backups; current files are backed up before restore.
- A localized installation guide that starts collapsed for the first-run workflow.

### Native settings.json

The settings window writes the following non-secret configuration. It can also be edited manually:

```jsonc
{
  "lsp": {
    "settings-sync": {
      "initialization_options": {
        "backend": {
          "kind": "gist",
          "gist_id": "your-gist-id"
        },
        "credential_id": "default",
        "sync": {
          "auto": true,
          "interval_seconds": 300,
          "settings": true,
          "extensions": true,
          "keymap": false,
          "tasks": false,
          "debug": false
        },
        "local_only_paths": ["/proxy"]
      }
    }
  }
}
```

WebDAV Basic authentication:

```jsonc
"backend": {
  "kind": "webdav",
  "url": "https://dav.example.com/zed-sync/",
  "username": "your-name"
}
```

For WebDAV Bearer authentication, omit `username`.

Constraints:

- `settings` and `extensions` must be `true`.
- `interval_seconds` must be between 30 and 86400 seconds.
- The entire `initialization_options` object is local control-plane configuration and is not uploaded in snapshots.
- Credentials are never written to Zed settings; the settings window stores them in the operating-system keyring.

## Credentials

The operating-system keyring is used by default:

- macOS Keychain
- Windows Credential Manager
- Linux Secret Service (KWallet / GNOME Keyring)

Environments without a desktop keyring can override credentials with environment variables:

```bash
export ZED_SETTINGS_SYNC_TOKEN='github-or-bearer-token'
export ZED_SETTINGS_SYNC_PASSWORD='webdav-basic-password'
```

Environment variables apply only to that process and are not written to disk. Both the settings window and the LSP prefer environment variables, then fall back to the keyring.

Linux builds depend on `libdbus`; normal desktop installations provide it. CI and build machines need `libdbus-1-dev` and `pkg-config`.

## Automatic synchronization

While the LSP is running:

- The complete Zed user configuration directory is watched.
- Local events are debounced for about two seconds.
- Remote changes are checked according to `sync.interval_seconds`.
- Offline failures keep the dirty state and retry on later events/polls; failed polls use exponential backoff.
- Background conflicts produce deduplicated notifications instead of repeated popups.
- Automatic synchronization never approves deletions or newly added extensions by itself.

There is no system daemon while the LSP is not running. The next startup first recovers unfinished transactions, then performs a catch-up synchronization.

## Extension synchronization rules

- Use **Import from this machine** once to add non-dev extensions to the desired list.
- A newly added remote extension with value `true` requires confirmation.
- Extension versions are not pinned; Zed installs the currently compatible version.
- Removing an entry only disables automatic installation; it does not uninstall the extension locally.
- `granted_extension_capabilities` is not synchronized.
- Dev extensions are excluded by default.

## CLI

The CLI is intended for automation and recovery; normal configuration and synchronization do not require a terminal.

```bash
zed-settings-sync ui
zed-settings-sync status
zed-settings-sync check
zed-settings-sync sync
zed-settings-sync backups
zed-settings-sync restore --id BACKUP_ID
```

`restore` backs up the current files first, then restores the selected transaction backup. Run `sync` afterwards to reconcile with the remote snapshot.

Approve deletions or new extensions:

```bash
zed-settings-sync sync \
  --approve-local-delete keymap.json \
  --approve-remote-delete tasks.json \
  --approve-extension vue
```

Resolve divergent items explicitly:

```bash
zed-settings-sync sync \
  --keep-local settings.json \
  --keep-remote extensions
```

Create a Secret Gist:

```bash
zed-settings-sync create-gist
```

Migrate a legacy per-file Gist:

```bash
zed-settings-sync import-legacy-gist --gist-id OLD_GIST_ID
```

By default this imports only `keymap.json`, `tasks.json`, and `debug.json`, and does not overwrite existing files:

- `--overwrite`: overwrite existing files after creating a backup.
- `--include-settings`: also import the legacy `settings.json`, which may replace local sync configuration. This must be enabled explicitly.
- Migration only reads the old Gist and never modifies it. Run `sync` afterwards to create the new snapshot.

Exit codes:

- `0`: success or already up to date.
- `1`: I/O, configuration, network, keyring, or recovery error.
- `2`: conflict or confirmation required; no files were written.
- `3`: a local base exists but the remote snapshot is missing; automatic recreation was refused.

## Security boundaries

- A Secret Gist is not encrypted storage and is treated as an untrusted remote.
- The remote snapshot is limited to 5 MiB and each file to 1 MiB.
- Schema, SHA-256, logical file allowlists, and extension IDs are validated.
- Unknown file paths and oversized content are rejected.
- SHA-256 detects corruption; it is not a digital signature.
- Gist writes use read-check-write followed by read-after-write verification, not a strong atomic CAS.
- WebDAV requires HTTPS outside loopback, and URLs may not contain embedded credentials.
- The settings window's internal API binds only to `127.0.0.1`, uses a random port, a one-time fragment token, Host/Origin validation, and a strict CSP.
- The Tauri window has no address bar or external web navigation. Closing the window ends the settings process.
- Backup directories are private to the current user. Backups may contain raw local secret fields and must not be uploaded or committed.

## Development

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --target wasm32-wasip1 -p zed-settings-sync
cargo build -p zed-settings-sync-window
node --check gui/static/app.js
```

Workspace:

```text
src/          Zed WASM extension entry point
extension.toml
common/       Snapshot, JSONC, normalization/redaction, three-way plan, transaction engine, state, config, extensions
providers/    GitHub Gist, WebDAV, shared runtime factory
lsp/          Zed LSP: code actions, notifications, watching, polling, automatic sync
gui/          Settings pages, locale resources, and loopback API
settings-window/ Tauri native settings window
cli/          Diagnostics, automation, migration, and recovery
packaging/    Linux, macOS, and Windows install/uninstall scripts
test_support/ Test fixtures
```

Test coverage includes:

- Snapshot digests, schema, allowlists, and size limits.
- JSONC comment preservation, secret redaction, and local-field restoration.
- Optional file scope, core-settings deletion protection, deletion and extension confirmations.
- Three-way conflicts, explicit conflict resolution, and extension conflict resolution.
- Initial push, pull, missing remote, cross-process lock, and transaction recovery.
- WebDAV ETag, degraded writes, authentication errors, and URL safety.
- Full two-device WebDAV synchronization.
- Local transaction backup listing, path validation, and restore.
- LSP initialize, code actions, and command registration.
- Settings-window internal API authorization.
- Locale key-set consistency across five languages and locale routes.
- Unix and Windows install/uninstall scripts in the release workflow.

## Release

Current version: **[v0.1.1](https://github.com/WenYin-Community/zed-sync/releases/tag/v0.1.1)**, with six Linux, macOS, and Windows assets covering x86_64 and aarch64. Each asset includes both binaries, the prebuilt Zed extension, and platform-specific install and uninstall scripts.

Pushing a `v*` tag triggers GitHub Actions:

1. Build the LSP and Tauri settings window for Linux x86_64/aarch64, macOS x86_64/aarch64, and Windows x86_64/aarch64.
2. Upload `zed-settings-sync-lsp-<target>.tar.gz` or `.zip`, each containing both binaries, the prebuilt `extension.wasm` with its installed `extension.toml`, and the matching install/uninstall scripts.
3. Create a GitHub Release.

The Zed extension downloads assets from the latest stable Release in `WenYin-Community/zed-sync`; the LSP finds the settings window in the same directory.

## UI localization

The settings UI uses English as its source language, with `gui/static/i18n/en.json` as the complete key-set baseline. Current locales:

- `en`: English
- `zh-CN`: Simplified Chinese
- `zh-TW`: Traditional Chinese
- `ja`: Japanese
- `ko`: Korean

On first launch, the UI follows the system WebView language. Users can switch from the top-right selector, and the choice is stored locally. Locale resources are served from `/i18n/{locale}`. To add a language:

1. Copy `en.json` and translate the values.
2. Embed the resource in `gui/src/lib.rs` and add it to the route allowlist.
3. Add the language to the selector in `gui/static/index.html`.

Automated tests verify that every locale has exactly the same key set as the English baseline.

## Known limitations

- The extension is not yet in the official Zed extension marketplace. Binary-package installers place the prebuilt extension directly into Zed's data directory; source builds use a dev extension.
- The Gist API does not provide strong atomic conditional writes. Concurrent-overwrite windows rely on read-after-write checks, backups, and Gist history for recovery.
- A WebDAV server may not support ETags or conditional requests; it then runs in degraded mode.
- Extension versions are not pinned, and automatic uninstallation is not implemented.
- There is no system-level background synchronization while the LSP is not running.
- The Tauri settings window is a separate process and exits when the window is closed. The Linux runtime requires WebKitGTK 4.1.
- The local Zed installation is a COPR build with internationalization patches; the implementation relies only on standard extension APIs and LSP behavior.

---

**English** | [简体中文](README.zh-CN.md)
