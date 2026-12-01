# Zed Settings Sync

Zed 用户设置与扩展期望清单的双向同步客户端。当前仓库是最终实施方案的**第一阶段实现**：同步核心、事务恢复、Gist/WebDAV provider 和诊断 CLI 已完成；Zed LSP、本地图形配置页和系统钥匙串尚未实现。

设计依据：

- [最终实施方案](ZED_SETTINGS_SYNC_IMPLEMENTATION_PLAN.md)
- [评审稿](ZED_SETTINGS_SYNC_DESIGN.md)
- 参考项目：`/home/zemi/MyWork/zed-settings-sync`

## 当前已实现

- 单一版本化快照，固定逻辑文件名和大小限制。
- JSONC 原文保真同步，保留无关注释和格式。
- 同步前移除：
  - `lsp.settings-sync.initialization_options`
  - `granted_extension_capabilities`
  - 配置的本机专属 JSON Pointer
  - `token`、`password`、`api_key` 等秘密字段
- 从 `settings.json.auto_install_extensions` 提取扩展期望清单。
- 拉取时恢复本机秘密、本机配置和已确认的扩展清单。
- 三方比较：仅本地、仅远端、双方相同、双方冲突。
- 同一项冲突时整个事务停止，不使用 Last-Write-Wins。
- `settings.json` 的删除默认不传播。
- 可选文件删除和远端新增扩展需要显式批准。
- 本地覆盖前备份、原子写入、私有权限。
- 持久化 base snapshot、device ID 和事务日志。
- 远端写入成功后本地中断时，可根据事务日志恢复。
- GitHub Gist provider：快照文件读写、写后核对、Secret Gist 创建辅助。
- WebDAV provider：GET/PUT/MKCOL、ETag 条件写入、无 ETag 降级、HTTPS/凭据 URL 校验。
- 诊断/自动化 CLI。

## 尚未实现

按最终方案，以下属于后续阶段：

- Zed 扩展和 LSP 自动监听、轮询、Code Action、通知。
- 本地 Web 图形配置页和 `showDocument` 集成。
- 系统钥匙串；当前 CLI 只从环境变量读取凭据。
- 自动同步调度、防抖和跨进程锁。
- 旧版逐文件 Gist 自动迁移命令。
- 本机扩展导入图形流程。
- 真实 GitHub/WebDAV 端到端验收；当前使用内存后端和本地 WebDAV 测试服务器。

## 原生 settings.json 配置

配置继续放在 Zed 支持的 LSP 命名空间中。CLI 会读取该字段，但**不会**读取或保存凭据。

### Gist

```jsonc
{
  "lsp": {
    "settings-sync": {
      "initialization_options": {
        "backend": {
          "kind": "gist",
          "gist_id": "your-gist-id"
        },
        "local_only_paths": []
      }
    }
  }
}
```

凭据环境变量：

```bash
export ZED_SETTINGS_SYNC_TOKEN='github-token-with-gist-access'
```

### WebDAV Basic

```jsonc
{
  "lsp": {
    "settings-sync": {
      "initialization_options": {
        "backend": {
          "kind": "webdav",
          "url": "https://dav.example.com/zed-sync/",
          "username": "your-name"
        },
        "local_only_paths": ["/proxy"]
      }
    }
  }
}
```

凭据环境变量：

```bash
export ZED_SETTINGS_SYNC_PASSWORD='webdav-password'
```

### WebDAV Bearer

省略 `username` 即使用 Bearer：

```jsonc
"backend": {
  "kind": "webdav",
  "url": "https://dav.example.com/zed-sync/"
}
```

```bash
export ZED_SETTINGS_SYNC_TOKEN='webdav-bearer-token'
```

## CLI

CLI 只用于自动化、诊断和灾难恢复。后续图形界面将复用同一同步核心。

```bash
cargo run -p zed-settings-sync-cli -- status
cargo run -p zed-settings-sync-cli -- check
cargo run -p zed-settings-sync-cli -- sync
```

首次同步新增远端扩展或需要传播可选文件删除时，命令返回退出码 `2`，不会修改文件。逐项批准后重试：

```bash
cargo run -p zed-settings-sync-cli -- sync \
  --approve-local-delete keymap.json \
  --approve-remote-delete tasks.json \
  --approve-extension vue
```

其他退出码：

- `0`：成功或已经是最新状态。
- `1`：I/O、配置、网络或恢复错误。
- `2`：冲突或需要确认。
- `3`：本地有 base，但远端快照缺失；不会自动重建。

创建一个新的 Secret Gist：

```bash
export ZED_SETTINGS_SYNC_TOKEN='github-token-with-gist-access'
cargo run -p zed-settings-sync-cli -- create-gist
```

## 本地路径

默认值：

- Zed 配置：`$XDG_CONFIG_HOME/zed`，否则 `~/.config/zed`
- 同步状态：`$XDG_DATA_HOME/zed-settings-sync`，否则 `~/.local/share/zed-settings-sync`
- 测试覆盖：`--config-dir`、`--state-dir`
- 配置环境变量：`ZED_CONFIG_DIR`
- 状态环境变量：`ZED_SETTINGS_SYNC_STATE_DIR`

状态目录包含 base snapshot、device ID、事务日志和本地备份，权限为当前用户私有。备份可能包含原始本机秘密字段，因此不得上传或提交。

## 同步范围

固定逻辑文件：

- `settings.json`
- `keymap.json`
- `tasks.json`
- `debug.json`

当前版本会读取存在的全部受支持文件。可选文件开关和同步范围过滤属于后续 LSP/配置层工作。

扩展规则：

- 只同步扩展 ID 和 `auto_install_extensions` 布尔值。
- 不同步 WASM、语言服务器、Node 依赖或实际版本。
- dev 扩展导入流程尚未实现。
- 远端新增 `true` 扩展必须显式批准。
- 移除扩展标记不会卸载本机扩展。
- 扩展能力授权不同步。

## 安全边界

- Secret Gist 不是加密存储，按不可信远端处理。
- 远端快照最大 5 MiB，单文件最大 1 MiB。
- 远端输入校验 schema、摘要、文件白名单和扩展 ID。
- SHA-256 只用于损坏检测，不是签名。
- WebDAV 非 loopback 必须使用 HTTPS；URL 不允许包含用户名、密码、查询参数。
- 凭据不会写入快照、状态或错误输出。
- Gist 写入是读—检查—写并带写后核对，仍不是强原子 CAS。
- WebDAV 优先使用 ETag；无 ETag 时进入降级模式。

## 开发

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

测试覆盖：

- 快照摘要、schema 和文件白名单。
- JSONC 注释保留、秘密脱敏和本机字段恢复。
- 敏感字段位于数组时整组本机保留。
- 三方比较、核心设置删除保护、可选文件删除确认。
- 数据面片文件合并与扩展新增确认。
- 初始推送、远端拉取、冲突不写入、远端缺失检测。
- 事务日志恢复。
- WebDAV 条件写入、降级写入、401 映射和 URL 安全规则。

## 工作区

```text
common/      快照、JSONC 规范化、三方计划、事务引擎、状态、配置
providers/   GitHub Gist 与 WebDAV provider
cli/         诊断和自动化 CLI
test_support/后续集成测试夹具
```

没有修改 Zed 核心，也没有把扩展或设置同步伪装成 Zed 原生 Settings UI 字段。
