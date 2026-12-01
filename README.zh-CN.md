# Zed Settings Sync

[English](README.md) | **简体中文**

Zed 用户设置与扩展期望清单的双向同步客户端，支持 GitHub Gist 和 WebDAV。

同步核心是 Rust 实现，提供：

- Zed 扩展 / LSP：编辑器内操作、后台自动同步、通知。
- Tauri 原生设置窗口：后端配置、凭据、同步范围、扩展清单、冲突处理。
- CLI：自动化、诊断、迁移和灾难恢复。

设计与评审文档：

- [最终实施方案](ZED_SETTINGS_SYNC_IMPLEMENTATION_PLAN.md)
- [设计评审稿](ZED_SETTINGS_SYNC_DESIGN.md)

## 功能

- 单一版本化快照，设置和扩展清单始终作为一致版本提交。
- JSONC 原文同步，保留无关注释和格式。
- 秘密字段、本机控制配置和本机专属 JSON Pointer 不上传。
- 扩展只同步 `auto_install_extensions` ID 清单，不复制 WASM、语言服务器或 Node 依赖。
- 三方比较：仅本地变化、仅远端变化、双方同改、真实冲突。
- 冲突不静默覆盖；可在设置窗口明确选择本机或远端版本。
- 可选文件删除和远端新增扩展必须确认。
- 核心 `settings.json` 删除默认不传播。
- 本地覆盖前备份，原子写入，跨进程锁。
- 持久化 base、事务日志和恢复状态；远端写入后本地中断可自动恢复。
- Gist 与 WebDAV 使用同一同步协议。
- WebDAV 优先 ETag 条件写入；无 ETag 时明确降级。
- 系统钥匙串保存 Token / 密码。
- 旧版逐文件 Gist 显式迁移。

## 安装

### 方式 A：预编译二进制包（推荐）

从 [Releases](https://github.com/WenYin-Community/zed-sync/releases) 下载与系统匹配的资产：

| 系统 | 架构 | 资产 |
|---|---|---|
| Linux | x86_64 | `zed-settings-sync-lsp-x86_64-unknown-linux-gnu.tar.gz` |
| Linux | aarch64 | `zed-settings-sync-lsp-aarch64-unknown-linux-gnu.tar.gz` |
| macOS | Intel | `zed-settings-sync-lsp-x86_64-apple-darwin.tar.gz` |
| macOS | Apple Silicon | `zed-settings-sync-lsp-aarch64-apple-darwin.tar.gz` |
| Windows | x86_64 | `zed-settings-sync-lsp-x86_64-pc-windows-msvc.zip` |
| Windows | ARM64 | `zed-settings-sync-lsp-aarch64-pc-windows-msvc.zip` |

每个归档都同时包含两个二进制、预编译扩展和当前平台的安装/卸载脚本：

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

Windows 对应文件带 `.exe`。两个二进制**必须放在同一目录**，LSP 会从自身目录查找设置窗口。

`extension.wasm` 是预编译的 Zed 扩展，`extension.toml` 是安装版清单。安装脚本会把它们直接写入 Zed 扩展目录，因此二进制包用户不需要源码目录，也不需要 dev extension。

#### Linux

```bash
tar -xzf zed-settings-sync-lsp-<target>.tar.gz
chmod +x install-linux.sh uninstall-linux.sh
./install-linux.sh
```

安装脚本会把两个二进制复制到 `${ZED_SETTINGS_SYNC_PREFIX:-$HOME/.local/bin}`，把预编译扩展安装到 `${ZED_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/zed}/extensions/installed/settings-sync`；如果目录不在 `PATH` 中，会打印配置提示。升级时直接覆盖旧版本，不保留安装备份。安装后重启 Zed。启动设置窗口：

```bash
zed-settings-sync-window
```

卸载：

```bash
./uninstall-linux.sh
./uninstall-linux.sh --purge
```

`--purge` 会额外删除本机同步状态，但不会删除钥匙串凭据，也不会修改 Zed 设置。

Linux 运行环境需要 WebKitGTK 4.1、GTK 3、libsoup3 和 libdbus；主流桌面环境通常已自带。

#### macOS

```bash
tar -xzf zed-settings-sync-lsp-<target>.tar.gz
chmod +x install-macos.sh uninstall-macos.sh
./install-macos.sh
```

安装脚本使用与 Linux 相同的 `${ZED_SETTINGS_SYNC_PREFIX:-$HOME/.local/bin}` 目标目录，把预编译扩展安装到 Zed 数据目录；目录不在 `PATH` 中时会打印配置提示。升级时直接覆盖旧版本，不保留备份。安装后重启 Zed。启动设置窗口：

```bash
zed-settings-sync-window
```

卸载：

```bash
./uninstall-macos.sh
./uninstall-macos.sh --purge
```

macOS 的预编译二进制未签名，首次运行若被 Gatekeeper 阻止，请到“系统设置 → 隐私与安全性”中手动允许。

#### Windows

```powershell
Expand-Archive zed-settings-sync-lsp-<target>.zip -DestinationPath $env:TEMP\zed-sync -Force
Set-Location $env:TEMP\zed-sync
powershell -ExecutionPolicy Bypass -File .\install-windows.ps1
```

安装脚本会把两个可执行文件复制到 `%LOCALAPPDATA%\ZedSettingsSync\bin`，把预编译扩展安装到 `%LOCALAPPDATA%\Zed\extensions\installed\settings-sync`，并把二进制目录加入当前用户 `PATH`。升级时直接覆盖旧版本，不保留备份。安装后重启 Zed。重新打开终端后运行：

```powershell
zed-settings-sync-window.exe
```

卸载：

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall-windows.ps1
powershell -ExecutionPolicy Bypass -File .\uninstall-windows.ps1 -Purge
```

`-Purge` 会额外删除本机同步状态，但不会删除 Windows 凭据管理器中的凭据，也不会修改 Zed 设置。

Windows 10/11 通常已包含 WebView2 Runtime。若无，请先安装 Microsoft Edge WebView2 Runtime。

也可以不使用脚本，把两个二进制手动复制到同一目录并加入 `PATH`。

#### 关于自动下载

安装 Zed 扩展后，扩展也可以从最新 GitHub Release 自动下载 LSP 和设置窗口；手动二进制包适合离线环境、固定版本或希望自行管理 PATH 的用户。

预编译包不包含 CLI。需要 CLI 时使用方式 B 从源码安装。

### 方式 B：从源码构建

```bash
cargo install --path lsp
cargo install --path settings-window
cargo install --path cli
```

确保 `~/.cargo/bin` 在 `PATH` 中。扩展会优先使用 PATH 中的二进制。

Tauri 设置窗口在 Linux 构建时需要：

```bash
sudo dnf install webkit2gtk4.1-devel gtk3-devel librsvg2-devel
```

Ubuntu/Debian 对应包：

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libxdo-dev
```

### 安装 Zed 扩展

二进制包的安装脚本会把预编译扩展（`extension.wasm` 和安装版 `extension.toml`）直接复制到 Zed 扩展目录。运行安装脚本后重启 Zed 即可加载；无需下载源码、执行构建或手动使用 `zed: install dev extension`。

从源码构建时，仍可将本仓库作为 dev extension 安装：

1. 打开命令面板，执行 `zed: install dev extension`。
2. 选择本仓库根目录。
3. 执行 `workspace: reload`。

## 首次配置

### 原生设置窗口

设置界面是 **Tauri 原生窗口**，不是浏览器页面或带地址栏的网页。默认窗口为 **880×680**，最小 **700×520**，可正常缩放。

窗口顶部提供可折叠的“安装指导”，默认收起，涵盖扩展安装、二进制放置、后端配置和首次同步。

运行二进制包中的窗口：

```bash
zed-settings-sync-window
```

源码开发模式：

```bash
cargo run -p zed-settings-sync-window
```

安装 CLI 后：

```bash
zed-settings-sync ui
```

或打开 Zed `settings.json`，通过 Code Action 选择：

- `Settings Sync: Open Configuration`
- `Settings Sync: Sync Now`
- `Settings Sync: Show Status`

LSP 检测到尚未配置时，会显示“Configure / Later”提示；配置窗口显示“尚未配置”，不再把底层的缺失 JSON 配置路径作为错误展示。

设置窗口支持：

- English 基准界面、简体中文、繁體中文、日本語、한국어。
- 自动跟随系统 WebView 语言；选择结果保存在本机。
- Gist 或 WebDAV 后端选择与连接测试。
- 创建新的 Secret Gist。
- 创建 WebDAV 集合。
- 保存 Token / 密码到系统钥匙串。
- 自动同步开关、轮询间隔和可选文件范围。
- 本机扩展导入和扩展清单编辑。
- 同步状态、冲突选择、删除和新扩展确认。
- 本机事务备份列表与恢复；恢复前自动备份当前文件。
- 多语言、默认收起的首次安装指导。

### 原生 settings.json

设置窗口会写入以下非秘密配置；也可手工编辑：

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

WebDAV Basic：

```jsonc
"backend": {
  "kind": "webdav",
  "url": "https://dav.example.com/zed-sync/",
  "username": "your-name"
}
```

WebDAV Bearer：省略 `username`。

约束：

- `settings` 和 `extensions` 必须为 `true`。
- `interval_seconds` 范围为 30–86400 秒。
- 整个 `initialization_options` 是本机控制面，不随快照上传。
- 凭据不写入 Zed 设置；由设置窗口保存到系统钥匙串。

## 凭据

默认使用操作系统钥匙串：

- macOS Keychain
- Windows Credential Manager
- Linux Secret Service（KWallet / GNOME Keyring）

无桌面钥匙串的环境可使用环境变量覆盖：

```bash
export ZED_SETTINGS_SYNC_TOKEN='github-or-bearer-token'
export ZED_SETTINGS_SYNC_PASSWORD='webdav-basic-password'
```

环境变量只用于该进程，不会写入磁盘。设置窗口和 LSP 均优先读取环境变量，然后读取钥匙串。

Linux 构建依赖系统 `libdbus`；常规桌面安装自带。CI 和构建机需要 `libdbus-1-dev` 与 `pkg-config`。

## 自动同步

LSP 存活期间：

- 监听整个 Zed 用户配置目录。
- 本地事件防抖约 2 秒。
- 按 `sync.interval_seconds` 定时检查远端。
- 离线后保留 dirty 状态并在后续事件/轮询重试，失败轮询按指数退避。
- 后台冲突使用去重通知，不重复刷屏。
- 自动同步不会自动批准删除或新增扩展。

LSP 不运行时没有系统守护进程；下次启动会先恢复事务，再执行补偿同步。

## 扩展同步规则

- 首次可点击“从本机导入”，把非 dev 扩展加入期望清单。
- 远端新增 `true` 扩展需要确认。
- 不承诺扩展版本锁定，由 Zed 安装当前兼容版本。
- 从清单移除只取消自动安装，不自动卸载本机扩展。
- 不同步 `granted_extension_capabilities`。
- dev 扩展默认不导入。

## CLI

CLI 用于自动化和故障恢复，正常配置与同步不需要终端。

```bash
zed-settings-sync ui
zed-settings-sync status
zed-settings-sync check
zed-settings-sync sync
zed-settings-sync backups
zed-settings-sync restore --id BACKUP_ID
```

`restore` 会先备份当前文件，再恢复指定事务备份；恢复后需重新执行 `sync` 完成远端对齐。

批准删除或新增扩展：

```bash
zed-settings-sync sync \
  --approve-local-delete keymap.json \
  --approve-remote-delete tasks.json \
  --approve-extension vue
```

解决分歧项：

```bash
zed-settings-sync sync \
  --keep-local settings.json \
  --keep-remote extensions
```

创建 Secret Gist：

```bash
zed-settings-sync create-gist
```

旧版逐文件 Gist 迁移：

```bash
zed-settings-sync import-legacy-gist --gist-id OLD_GIST_ID
```

默认只导入 `keymap.json`、`tasks.json`、`debug.json`，不覆盖已有文件：

- `--overwrite`：覆盖已有文件，覆盖前自动备份。
- `--include-settings`：同时导入旧 `settings.json`，可能替换本机同步配置，需显式启用。
- 迁移只读取旧 Gist，不修改旧文件；随后执行 `sync` 创建新快照。

退出码：

- `0`：成功或已经是最新状态。
- `1`：I/O、配置、网络、钥匙串或恢复错误。
- `2`：冲突或需要确认，未写入任何文件。
- `3`：存在本地 base，但远端快照缺失；拒绝自动重建。

## 安全边界

- Secret Gist 不是加密存储，按不可信远端处理。
- 远端快照最大 5 MiB，单文件最大 1 MiB。
- 校验 schema、SHA-256、逻辑文件白名单和扩展 ID。
- 拒绝未知文件路径和超限内容。
- SHA-256 只检测损坏，不是数字签名。
- Gist 写入采用读—检查—写和写后核对，不是强原子 CAS。
- WebDAV 非 loopback 必须 HTTPS；URL 不允许内嵌凭据。
- 设置窗口内部的本地 API 只绑定 `127.0.0.1`，使用随机端口、一次性 fragment token、Host/Origin 校验和严格 CSP。
- Tauri 窗口不提供地址栏或外部网页导航，关闭窗口即结束设置进程。
- 备份目录权限为当前用户私有；备份可能包含原始秘密字段，不得上传或提交。

## 开发

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --target wasm32-wasip1 -p zed-settings-sync
cargo build -p zed-settings-sync-window
node --check gui/static/app.js
```

工作区：

```text
src/          Zed WASM 扩展入口
extension.toml
common/       快照、JSONC、规范化和脱敏、三方计划、事务引擎、状态、配置、扩展
providers/    GitHub Gist、WebDAV、统一运行时工厂
lsp/          Zed LSP：Code Action、通知、监听、轮询、自动同步
gui/          设置页面、语言资源与 loopback API
settings-window/ Tauri 原生设置窗口
cli/          诊断、自动化、迁移和恢复
packaging/    Linux、macOS、Windows 安装与卸载脚本
test_support/ 测试夹具
```

测试覆盖包括：

- 快照摘要、schema、白名单和大小限制。
- JSONC 注释保留、秘密脱敏和本机字段恢复。
- 可选文件范围、核心设置删除保护、删除和扩展确认。
- 三方冲突、显式冲突解决、扩展冲突解决。
- 初始推送、拉取、远端缺失、并发锁和事务恢复。
- WebDAV ETag、降级写入、认证错误、URL 安全。
- WebDAV 双设备完整同步。
- 本地事务备份列表、路径校验和恢复。
- LSP initialize、Code Action 和命令注册。
- 设置窗口内部 API 鉴权。
- 五种界面语言的键集一致性和 locale 路由。
- Release 工作流中的 Unix/Windows 安装与卸载脚本。

## 发布

当前版本：**[v0.1.1](https://github.com/WenYin-Community/zed-sync/releases/tag/v0.1.1)**，包含 Linux、macOS、Windows 的 x86_64/aarch64 六组资产，每组均带两个二进制、预编译 Zed 扩展及对应平台的安装和卸载脚本。

推送 `v*` tag 会触发 GitHub Actions：

1. 为 Linux x86_64/aarch64、macOS x86_64/aarch64、Windows x86_64/aarch64 构建 LSP 和 Tauri 设置窗口。
2. 上传同时包含两个二进制、预编译 `extension.wasm` 及其安装版 `extension.toml`、对应安装/卸载脚本的 `zed-settings-sync-lsp-<target>.tar.gz` 或 `.zip`。
3. 创建 GitHub Release。

Zed 扩展从 `WenYin-Community/zed-sync` 最新稳定 Release 下载资产；LSP 从同目录发现设置窗口二进制。

## 界面本地化

设置界面以英文为源语言，`gui/static/i18n/en.json` 是完整键集基准。当前包含：

- `en`：English
- `zh-CN`：简体中文
- `zh-TW`：繁體中文
- `ja`：日本語
- `ko`：한국어

首次打开时按系统 WebView 语言自动匹配；用户可从右上角切换，选择保存在本机。语言资源通过 `/i18n/{locale}` 提供，新增语言只需：

1. 复制 `en.json` 并翻译值。
2. 在 `gui/src/lib.rs` 中内嵌资源并加入路由允许列表。
3. 在 `gui/static/index.html` 的语言选择器中加入该语言。

自动测试会校验所有 locale 与英文基准具有完全相同的键集。

## 已知限制

- 尚未进入 Zed 官方扩展市场。二进制包安装脚本会把预编译扩展直接写入 Zed 数据目录；源码构建使用 dev extension。
- Gist API 无强原子条件写入；并发覆盖窗口依赖写后核对、备份和 Gist 历史恢复。
- WebDAV 服务器可能不支持 ETag 或条件请求，此时为降级模式。
- 扩展版本不锁定，自动卸载不实现。
- LSP 未运行时没有系统级后台同步。
- Tauri 设置窗口是独立进程，关闭窗口即退出；Linux 运行环境需要 WebKitGTK 4.1。
- 本机 Zed 版本为带有国际化补丁的 COPR 构建；核心能力按标准扩展 API 和 LSP 实现。

---

[English](README.md) | **简体中文**
