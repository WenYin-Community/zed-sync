# Zed 设置与扩展同步完整设计方案（评审稿）

- 日期：2026-12-01
- 状态：待 `/grill-me` 审查
- 参考项目：`/home/zemi/MyWork/zed-settings-sync`
- 导出目录：`/home/zemi/MyDev/zed-sync`

## 1. 背景与已验证事实

### 1.1 本机 Zed

本机命令指向 Fedora COPR 的 `zedg` 国际化构建，`zed --system-specs` 报告：

- Zed：`v1.30.2+stable.15.610ea4b8de1c6e887f03563f067278002f41256e`
- 平台：Linux Wayland，Fedora 45
- 配置：`~/.config/zed/settings.json`，JSONC，支持注释和尾逗号
- 扩展索引：`~/.local/share/zed/extensions/index.json`
- 当前安装 18 个非 dev 扩展
- 二进制包含 `auto_install_extensions`、`auto_update_extensions`、`granted_extension_capabilities`
- CLI 支持 `--diff` 和 `--user-data-dir`

以上仅代表本机可验证行为，不将 COPR 构建的版本号与上游发布节奏混为一谈。

### 1.2 现有项目

现有项目为 Rust 工作区，包含 Zed WASM 扩展、LSP、公共库和 CLI，可复用：

- `zed_extension_api 0.7.0`
- `jsonc-parser` 的 JSONC CST 保真处理
- Octocrab GitHub/Gist 客户端
- `notify` 文件监听
- tower-lsp、Tokio、Clap
- 多平台构建、测试和发布流程

当前限制：

- 仅支持 GitHub Gist。
- LSP 主要是本地到 Gist 的单向逐文件上传。
- CLI 主要负责从 Gist 恢复文件。
- 只监听打开过的用户级 JSON 配置。
- 无可靠双向同步、三方比较和冲突检测。
- 不同步扩展期望清单。
- Token 目前放在 Zed 设置中，上传时只针对一个字段掩码。
- 子目录文件被扁平化，存在同名冲突风险。

### 1.3 Zed 扩展与 UI 能力边界

已核对本机版本对应的扩展 API 和 Zed v1.30.2 相关源码：

| 能力 | 结论 |
|---|---|
| 在原生 Settings UI 注册第三方表单、字段或页面 | 不支持 |
| 注册自定义面板、窗口、菜单、状态栏和全局命令面板动作 | 不支持 |
| 使用 `lsp.<id>.initialization_options` 传递 JSON 配置 | 支持，现有项目已使用 |
| LSP Code Action 和 `workspace/executeCommand` | 支持 |
| `window/showMessage` 和带按钮的 `showMessageRequest` | 支持 |
| `window/showDocument` 打开文件或外部 URL | 支持 |
| Context Server 的配置 schema | 仅适用于 MCP/Agent 场景，不复用于本方案 |

因此，本方案不修改 Zed 核心，也不承诺在原生 Settings UI 中生成自定义表单。

## 2. 目标与非目标

### 2.1 目标

1. 同步 Zed 用户级设置和扩展期望清单。
2. 支持 GitHub Gist 和 WebDAV，共用同一个同步核心。
3. 支持双向同步、离线恢复、冲突检测和本地备份。
4. 设置以 JSONC 原文形式同步，尽量保留注释、格式和尾逗号。
5. 日常使用不依赖命令行：配置、同步、扩展选择和冲突处理均可通过图形交互完成。
6. 不修改 Zed 核心，不维护 Zed 分叉。
7. 凭据不进入远端快照，默认不同步扩展能力授权。

### 2.2 非目标

- 不同步项目级 `.zed/` 配置。
- 不同步扩展 WASM、语言服务器、Node 依赖和 `extensions/work/`。
- 不同步数据库、日志、线程、聊天、Socket 和编辑器会话。
- 不提供实时协同编辑。
- 首期不做精确扩展版本锁定和自动卸载。
- 首期不做通用远端历史版本服务。
- 不为了复用 Context Server schema 而引入伪装的 MCP 服务。

## 3. 需求与非功能约束

### 3.1 功能需求

- 后端初始化、连接测试和凭据配置。
- 手动同步、自动同步、状态查看和差异查看。
- 设置、扩展清单必选；键位、任务和调试配置可选。
- 新增、修改、删除的本地/远端状态比较。
- 冲突时保留双方数据并提供解决入口。
- 从本机已安装扩展生成初始期望清单。
- 对远端新增扩展进行确认后再启用自动安装。
- 旧版逐文件 Gist 的一次性导入。

### 3.2 非功能需求

- 安全：最小权限、HTTPS、凭据隔离、日志脱敏、远端输入校验。
- 可靠性：本地原子写入、写入前备份、单工作队列、冲突不覆盖。
- 性能：本地事件防抖，避免每次按键都请求远端。
- 可维护性：复用现有 Rust 工作区，后端契约集中，不复制同步算法。
- 可移植性：Linux、macOS、Windows 路径和凭据存储适配。
- 可测试性：后端契约测试、同步矩阵测试、隔离 Zed 环境验证。
- 可恢复性：本地保留基准快照和时间戳备份，CLI 保留恢复能力。

## 4. 总体架构

```mermaid
flowchart TD
    ZedSettings["Zed 用户级 JSONC 配置"] --> Local["本地配置适配器<br/>路径、脱敏、JSONC 转换"]
    ExtIndex["extensions/index.json"] --> Ext["扩展状态适配器"]

    ZedExt["Zed 扩展"] --> LSP["LSP<br/>监听、Code Action、通知"]
    LSP --> Engine
    GUI["本地图形配置页<br/>后端、授权、状态、扩展、冲突"] --> Engine
    CLI["CLI<br/>自动化和故障恢复"] --> Engine

    Local --> Engine["同步核心<br/>三方比较、计划、冲突、备份"]
    Ext --> Engine
    Engine <--> State[("本地状态<br/>base snapshot、device_id、dirty")]
    Engine --> Backup["本地时间戳备份"]

    Engine <--> Backend["SyncBackend"]
    Backend <--> Gist["GitHub Gist"]
    Backend <--> WebDAV["WebDAV"]

    Engine --> Materialize["JSONC 写回<br/>auto_install_extensions"]
    Materialize --> Zed["Zed 原生扩展安装"]
```

约束：

- 同步核心只有一个，LSP、GUI 和 CLI 不得各自实现同步规则。
- 同一台机器同时只允许一个同步事务，使用跨进程本地锁。
- 每台设备只有一个活动后端 Profile；首期不多头写入多个远端。
- 不引入中央服务器或数据库。

## 5. 同步范围与数据所有权

| 数据 | 默认策略 | 权威来源 |
|---|---|---|
| `settings.json` | 同步 | 远端快照与本地 JSONC 的三方比较 |
| 扩展自动安装清单 | 同步 | 快照中的 `extensions.auto_install` |
| 实际已安装扩展和版本 | 本机状态展示 | `extensions/index.json` |
| `keymap.json` | 默认关闭，可启用 | 用户级配置文件 |
| `tasks.json`、`debug.json` | 默认关闭，可启用 | 用户级配置文件 |
| 自定义主题 | 首期不同步 | 后续按相对路径增加 |
| 后端地址和凭据别名 | 本机保留 | 本机 Zed LSP 配置 |
| Token、密码、API Key | 本机保留 | 系统钥匙串或本机设置 |
| `granted_extension_capabilities` | 本机保留 | 每台设备独立授权 |
| dev 扩展 | 默认排除 | 本机开发环境 |

路径规则：

- 使用 Zed 路径 API 和 XDG/平台目录解析，不硬编码 `~`。
- 远端文件采用固定的逻辑名称白名单，不接受任意相对路径。
- 拒绝绝对路径、`..`、重复名称和超限文件。
- 不同步备份文件和临时文件。

## 6. 远端快照协议

### 6.1 单一权威快照

Gist 和 WebDAV 都存储一个 `snapshot` 对象：

```json
{
  "schema_version": 1,
  "revision": "01KEXAMPLE0000000000000000",
  "base_revision": null,
  "created_at": "2026-12-01T00:00:00Z",
  "device_id": "random-device-id",
  "files": {
    "settings.json": {
      "media_type": "application/jsonc",
      "sha256": "payload-sha256",
      "content": "{\n  \"vim_mode\": false\n}\n"
    }
  },
  "extensions": {
    "auto_install": {
      "csharp": true,
      "vue": true
    }
  }
}
```

物理位置：

- Gist：指定 Gist 中的 `zed-settings-sync.json`。
- WebDAV：用户目录下的 `snapshot.json`，默认集合为 `zed-settings-sync/`。

### 6.2 设置与扩展的唯一事实源

为避免双份数据不一致：

1. 构建远端快照时，从 `settings.json` 提取 `auto_install_extensions` 到 `extensions.auto_install`。
2. 远端 `files.settings.json.content` 不再保存该字段。
3. 写回本机时，再将扩展清单注入 JSONC 设置。
4. `extensions/index.json` 只表示实际安装状态，不直接覆盖期望清单。
5. 已安装版本默认不上传，GUI 实时读取用于状态展示。

### 6.3 快照字段语义

- `schema_version`：协议迁移依据，不认识的新版本必须拒绝写入。
- `revision`：每次成功提交生成的随机 ID，不使用时间戳判断先后。
- `base_revision`：本快照所基于的远端 revision。
- `device_id`：诊断并发来源，不作为安全身份。
- `sha256`：截断或损坏检测，不作为防恶意篡改的签名。
- `content`：经过本地保留字段处理后的 UTF-8 JSONC 文本。

### 6.4 取舍

单快照保证跨后端的一致性，避免 WebDAV 多文件部分成功；代价是 Gist 页面里的设置内容不如独立文件便于编辑。首期优先可靠性，后续可增加非权威的独立文件导出。

## 7. 本地状态与备份

每个后端 Profile 保存：

- 活动后端标识，不保存密码。
- 持久随机 `device_id`。
- 上次成功同步的完整 base snapshot。
- 上次成功同步的远端 revision 和后端版本标识。
- dirty 状态、最后同步时间和待处理扩展确认。
- 本地事务锁。

每次覆盖本地文件前：

1. 创建时间戳备份。
2. 在目标目录写临时文件并检查内容。
3. 使用原子重命名替换目标文件。
4. 任一步骤失败都保留原文件并报告错误。

本地 base snapshot 用于三方比较；本地备份用于恢复。二者都不进入远端。

## 8. 存储后端设计

### 8.1 统一契约

后端提供三个逻辑操作：

| 操作 | 输入 | 输出 |
|---|---|---|
| `check` | 本机后端配置和凭据 | 连通性、权限、能力 |
| `read` | 后端位置 | 快照、远端版本标识；不存在时返回空 |
| `write` | 新快照、预期远端版本 | 新版本或条件写入冲突 |

后端返回统一错误类别：未认证、无权限、不存在、冲突、离线、超时、限流、容量不足、协议错误和未知错误。

### 8.2 GitHub Gist

- 复用 Octocrab。
- Token 只授予所需 Gist 权限，并从日志中移除。
- 读取时校验快照 schema、文件大小和摘要。
- 写入前重新读取并比较预期 revision，再更新单一 Gist 文件。
- Gist API 的读—检查—写不能视为完全原子 CAS；并发竞态作为明确残余风险。
- 发生疑似并发覆盖时停止自动同步，利用本地 base、备份及 Gist 历史恢复。
- 旧版逐文件 Gist 只通过显式迁移命令导入，不与新快照混写。

### 8.3 WebDAV

- 使用 HTTPS，localhost 测试环境可例外。
- `GET` 读取快照和 ETag；404 表示首次初始化。
- 必要时用 `MKCOL` 创建集合并检查写入权限。
- 新建使用 `If-None-Match: *`，更新使用 `If-Match: <etag>`。
- 412 转换为远端已变化冲突。
- 服务器不支持 ETag 时标记为降级模式，执行读—检查—写并向用户展示能力限制。
- 认证信息保存在系统钥匙串；URL 中不得嵌入密码。

### 8.4 后续扩展

只有出现明确需求时才增加 S3、Git 或本地目录后端。测试期使用 fake backend，不为假想需求提前实现更多 provider。

## 9. 同步算法

### 9.1 三方比较

设 base 为上次同步快照，local 为当前本地规范化状态，remote 为远端快照。

对每个逻辑文件和扩展清单分别判断：

| local 相对 base | remote 相对 base | 决策 |
|---|---|---|
| 未变 | 未变 | 无操作 |
| 已变 | 未变 | 使用本地 |
| 未变 | 已变 | 使用远端 |
| 双方内容相同 | 双方内容相同 | 无操作 |
| 双方发生不同修改 | 双方发生不同修改 | 冲突 |

不同文件的独立修改可以合成一个新快照；同一项双方修改不同则必须解决冲突。扩展清单也按整体处理，首期不做可能复活已删除条目的自动集合并。

### 9.2 添加和删除

- base 不存在、local 存在、remote 不存在：新增上传。
- base 存在、local 不存在、remote 未变：本地删除。
- base 存在、remote 不存在、local 未变：远端删除。
- 配置删除写入远端前保留备份；可选文件的远端删除在 GUI 中明确展示。
- `settings.json` 的本地删除默认不自动传播，避免误删造成全局配置丢失。

### 9.3 一次同步事务

1. 获取本地锁，阻止 LSP、GUI、CLI 并发写入。
2. 读取本地文件、base snapshot 和 remote snapshot。
3. 验证远端 schema、大小、摘要和逻辑文件名。
4. 生成规范化本地状态，剔除本机字段并提取扩展清单。
5. 计算同步计划；没有变化则结束。
6. 若存在冲突或需要确认的扩展变化，保存现场并请求用户处理。
7. 覆盖本地文件前先备份，再原子写入。
8. 上传时携带预期远端版本；失败则不推进 base。
9. 成功后保存新的 base 和远端版本，清除 dirty。
10. 返回逐项结果，不以一次“成功”通知掩盖部分失败。

### 9.4 自动同步

- 监听整个 Zed 用户配置目录，而不是只监听打开过的文件。
- 处理创建、修改、删除和重命名事件。
- 使用 1～2 秒防抖和单工作队列，合并连续变化。
- 通过内容摘要忽略自身写回造成的重复事件。
- LSP 存活期间定时检查远端；默认 5 分钟，可配置。
- 离线设置 dirty 并指数退避，不循环弹出错误。
- LSP 未运行时承诺仅限于下一次启动/打开相关文件后的同步，不宣称系统级常驻。

### 9.5 冲突解决

- 默认不采用 Last-Write-Wins。
- GUI 展示本地、base、远端的差异和来源。
- 提供“保留本机”“采用远端”“在 Zed 中打开 Diff”。
- 手工编辑后重新运行三方比较，而不是直接强制覆盖。
- 强制推送或强制拉取必须单独确认并先备份。

## 10. 扩展清单同步

### 10.1 初始导入

- 从 `extensions/index.json` 读取非 dev 扩展 ID。
- 由 GUI 的“从本机导入扩展”生成 `auto_install` 清单。
- 不在每次同步时把所有本机扩展静默加入远端。

### 10.2 应用远端清单

1. 显示新增、移除自动安装标记和本机额外扩展。
2. 远端新增扩展需要用户确认。
3. 确认后将清单写回 `settings.json.auto_install_extensions`。
4. 由 Zed 原生能力安装缺失扩展。
5. 再读取 `index.json` 展示成功、待安装和失败状态。

### 10.3 明确限制

- 仅安装 Zed 当前提供的兼容版本，不承诺精确版本锁。
- 从清单移除只表示不再自动安装，不直接删除本地扩展。
- 不直接操作 `installed/`、`staging/`、`work/` 目录实现卸载。
- dev 扩展默认排除。
- `granted_extension_capabilities` 不同步，每台设备重新授权。
- 远端快照不是扩展供应链信任依据，新扩展必须经用户确认。

## 11. 原生设置与图形交互

### 11.1 原生 settings.json 配置

继续使用 Zed 已支持的 LSP 配置通道：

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
        "credential_id": "default",
        "sync": {
          "auto": true,
          "interval_seconds": 300,
          "settings": true,
          "extensions": true,
          "keymap": false,
          "tasks": false
        }
      }
    }
  }
}
```

Gist 后端示例：

```jsonc
"backend": {
  "kind": "gist",
  "gist_id": "your-gist-id"
}
```

配置规则：

- `github_token`、WebDAV 密码不出现在示例和远端快照中。
- 整个 `lsp.settings-sync.initialization_options` 属于本机控制面，上传设置时移除，拉回时保留本机值。
- `credential_id` 只是系统钥匙串别名。
- 配置变更由 LSP 重新读取；失败时给出明确错误，不静默使用旧配置。

### 11.2 Zed 内交互入口

为 LSP 增加：

- `textDocument/codeAction`：在 Zed 设置文件中提供“打开配置”“立即同步”“查看状态”。
- `executeCommandProvider`：只接受服务端声明且由 Code Action 返回的命令。
- `window/showMessage`：同步结果和错误。
- `window/showMessageRequest`：重试、打开配置、查看差异等按钮。
- `window/showDocument`：打开本地图形配置页或冲突文件。

首次打开 Zed 设置且未配置时，可显示“立即配置/稍后”。入口位于设置文件的 Code Actions 菜单，不声称注册到了全局命令面板。

### 11.3 本地图形配置页

推荐使用本地 Web UI，由 Rust 进程提供页面和 API，Zed 通过 `showDocument` 打开。相比引入 Tauri/GTK/Qt，可减少桌面依赖和跨平台发布成本。

页面包括：

1. 首次配置向导：后端选择、地址、授权、连接测试。
2. 同步选项：自动同步、周期、文件范围、设备名称。
3. 扩展管理：从本机导入、期望清单、实际状态和新增确认。
4. 状态页：本地/远端 revision、最后同步时间、立即同步。
5. 冲突页：差异、采用本机、采用远端、Zed Diff。
6. 诊断页：脱敏日志、后端能力和错误详情。

安全约束：

- 只绑定 `127.0.0.1`，随机端口。
- 使用一次性随机会话令牌，校验 Host 和 Origin，并防止 CSRF。
- 令牌和密码不写日志；页面不缓存密码。
- 配置会话可超时关闭，不向局域网暴露。
- GUI 与 LSP 使用同一个同步核心和本地事务锁。

### 11.4 不采用的路线

- 不修改 Zed `settings_ui`、设置 schema 或页面列表。
- 不通过 MCP Context Server 伪装同步设置页。
- 不承诺第三方扩展能够添加原生 Settings UI 表单。
- CLI 保留用于自动化和无图形环境恢复，但不再是正常使用的必要步骤。

## 12. 凭据与安全模型

### 12.1 凭据

- GitHub Token、WebDAV 密码进入操作系统钥匙串。
- 本机配置只保存 `credential_id`。
- 无可用钥匙串时明确提示；只有用户确认后才可使用权限为本机用户的备用凭据文件。
- 内存和日志尽量避免复制、输出秘密；HTTP 错误不打印授权头。

### 12.2 设置脱敏与本机字段保留

上传前通过 JSONC CST 处理：

- 移除整个同步插件的本机控制配置。
- 提取 `auto_install_extensions` 到扩展清单。
- 移除 `granted_extension_capabilities`。
- 按明确路径及敏感键名处理 Token、Password、Secret、API Key。
- 拉取时恢复仍存在于本机的秘密和本机字段；新设备不生成伪造秘密值。
- JSONC 解析或脱敏失败时终止上传，禁止退化为上传原文。

### 12.3 远端输入

- Secret Gist 也按不可信输入处理。
- 校验 schema、文件白名单、UTF-8、大小和摘要。
- 远端扩展变化不静默触发安装。
- SHA-256 只用于损坏检测；需要抗抵赖或端到端加密时应另行设计，不在首期声称具备。

## 13. 错误处理与恢复

- 所有异步 I/O 返回可操作的错误信息。
- 自动同步对重复离线错误降噪，GUI 中保留完整诊断。
- 上传失败不推进 base，本地修改保持 dirty。
- 本地下载写入失败恢复原文件，并保留远端冲突副本。
- 条件写入失败重新读取远端并进入冲突流程。
- 旧配置或旧 Gist 迁移先备份，迁移失败不修改原远端。
- CLI 提供恢复入口，GUI 提供本机备份列表和恢复确认。

## 14. CLI 与 GUI 命令边界

CLI 保留：

- `status`
- `sync`
- `diff`
- `restore`
- `doctor`
- 旧 Gist 显式迁移

GUI 覆盖正常用户的全部流程，包括初始化、授权、同步、扩展导入和冲突处理。`push --force`、`pull --force` 等危险操作不作为普通按钮，必须经过专门确认。

## 15. 对现有项目的改造边界

### `common`

- 保留并扩展 JSONC 处理能力。
- 将逐文件 `Client` 契约演进为快照后端契约。
- 增加 Snapshot、本地 base、同步计划、冲突和统一错误模型。
- 将凭据与同步内容分离。

### `github_client`

- 从逐文件上传/下载适配为快照读写。
- 旧格式逻辑仅用于迁移，不继续作为新协议主路径。

### `lsp`

- 监听完整用户配置目录。
- 增加串行队列、防抖、轮询和 dirty 重试。
- 增加 Code Action、执行命令、消息按钮和 `showDocument`。
- 提供或启动本地图形配置页。

### `cli`

- 从仅 `load` 演进为状态、同步、差异和恢复工具。
- 正常 GUI 使用不依赖 CLI。

### `test_support`

- 增加 fake backend、临时 XDG 目录和同步状态夹具。
- 保持现有 nextest 运行约束。

不重写现有扩展入口，不修改 Zed 核心，不增加与需求无关的 service/repository 分层。

## 16. 关键 ADR 摘要

以下均为评审前建议状态。

### ADR-001：复用现有 Rust 工作区

- 决策：扩展现有项目，不重写。
- 收益：复用扩展、LSP、JSONC、Gist 和发布体系。
- 代价：需要替换现有逐文件同步契约。

### ADR-002：采用单一版本化快照

- 决策：设置和扩展清单作为一个对象提交。
- 收益：跨后端一致，避免多文件半提交。
- 代价：Gist 网页直接编辑设置不够友好。

### ADR-003：JSONC 整文件三方比较

- 决策：不做字段级自动合并。
- 收益：保留注释和格式，冲突行为可解释。
- 代价：双方修改同一文件时需要人工处理。

### ADR-004：扩展只同步期望 ID 清单

- 决策：使用 Zed 原生自动安装，不同步二进制。
- 收益：跨平台、数据量小。
- 代价：不能精确锁版本，也不能承诺自动卸载。

### ADR-005：不修改 Zed 核心

- 决策：原生 settings.json + LSP 交互 + 本地图形页。
- 收益：无分叉维护成本，可独立发布。
- 代价：不能获得真正的原生 Settings UI 自定义表单。

### ADR-006：冲突不静默覆盖

- 决策：三方比较，冲突暂停相关同步。
- 收益：避免 Last-Write-Wins 丢配置。
- 代价：多设备同时修改时需要用户介入。

### ADR-007：凭据与同步内容分离

- 决策：系统钥匙串保存秘密，本机控制配置不上传。
- 收益：降低 Gist/WebDAV 泄露和远端目标篡改风险。
- 代价：增加平台凭据适配和首次授权流程。

## 17. 分阶段实施与验证

### 阶段 0：现有行为表征

- 为现有 JSONC 脱敏、Gist 文件映射和配置读取补表征测试。
- 固定旧 Gist 导入样例，不包含真实凭据。
- 验证：现有测试在 nextest 下通过。

### 阶段 1：同步核心

- 实现 Snapshot、规范化、本地 base、三方比较和冲突模型。
- 使用 fake backend 覆盖新增、修改、删除和双方冲突。
- 实现本地锁、备份和原子写入。
- 验证：无网络条件下同步矩阵全部通过。

### 阶段 2：Gist 双向同步和扩展清单

- 适配 Gist 快照读写和旧格式导入。
- 实现扩展清单导入、JSONC 提取/写回和新增确认。
- 验证：两个隔离本地环境可通过同一测试 Gist 同步；真实远端写入前另行取得确认。

### 阶段 3：WebDAV

- 实现连接检查、GET/PUT/MKCOL、ETag 条件写入和降级提示。
- 验证：覆盖 401、403、404、409、412、超时、离线、无 ETag 和损坏快照。

### 阶段 4：LSP 自动化与 Zed 内操作

- 完整目录监听、防抖、串行队列和远端轮询。
- Code Action、执行命令、消息按钮和 Diff 入口。
- 验证：设置文件无需保持打开即可被监听；自身写回不形成同步循环。

### 阶段 5：图形配置与凭据

- 首次配置向导、Gist/WebDAV 授权、系统钥匙串。
- 状态、扩展、冲突和诊断页面。
- 本地 Web 安全检查和会话过期。
- 验证：用户不使用终端即可完成后端配置、同步和冲突解决。

### 阶段 6：发布前验证

- `cargo fmt --all -- --check`
- `cargo clippy --workspace -- -D warnings`
- `cargo nextest run --workspace`
- 在临时 XDG 配置、数据目录及 `zed --user-data-dir` 下验证。
- 检查发布包不包含测试 Token、本机路径和真实 WebDAV 凭据。

## 18. 验收测试矩阵

### JSONC 与隐私

- 注释、尾逗号和格式在无关字段同步后保留。
- 缺少可选秘密字段不会导致同步失败。
- 解析或脱敏失败时不上传原文。
- 本机后端配置不被远端覆盖。
- 日志不包含 Token、密码和 Authorization。

### 同步核心

- 空远端首次上传、空本机首次拉取。
- 仅本地变化、仅远端变化、双方相同变化、双方不同变化。
- 新增、删除、修改组合和不同文件的无冲突合并。
- 上传中断、本地写入中断、远端版本变化和损坏快照。
- GUI、LSP、CLI 同时请求时只有一个事务执行。

### 扩展

- 本机 18 个扩展可生成初始清单。
- dev 扩展被排除。
- 新扩展需要确认，已确认清单能写回原生自动安装设置。
- 移除清单不直接删除本地文件。
- 扩展能力授权不进入远端。

### UI

- Gist 和 WebDAV 均可在图形页配置和测试。
- Zed 设置文件的 Code Action 可触发配置和同步。
- 冲突可通过 GUI 或 Zed Diff 处理。
- 本地 Web 页面不能从无令牌的其他 Origin 调用。

## 19. 风险与残余限制

| 风险/限制 | 处理 |
|---|---|
| Gist 条件写入非强原子 | 读—检查—写、冲突暂停、本地备份、Gist 历史恢复 |
| 部分 WebDAV 无 ETag | 明确降级，不宣称强并发保证 |
| LSP 不是系统常驻服务 | 只承诺 LSP 存活期间自动同步及下次启动补偿 |
| 原生 Settings UI 不可扩展 | 使用原生 JSON 设置和本地图形页，不改核心 |
| 扩展安装具有供应链风险 | 新增确认，能力授权按设备保留 |
| JSONC 整文件冲突需手工解决 | 提供 base 对照和 Zed Diff |
| 单快照不便网页编辑 | 首期接受，后续可增加非权威导出 |
| 本机为 COPR 构建 | 以标准扩展/LSP 能力实现，并在上游 Zed 做兼容验证 |

## 20. 推荐结论

采用“一个同步核心、一个远端快照、两类存储后端、三种操作入口”的结构：

- 一个核心：负责三方比较、冲突、备份和恢复。
- 一个快照：保证设置与扩展清单版本一致。
- 两类后端：Gist 和 WebDAV 实现同一契约。
- 三种入口：Zed 内 LSP 交互、本地图形页、用于恢复/自动化的 CLI。

不修改 Zed 核心；不在无法扩展的原生 Settings UI 上投入分叉维护；不让命令行继续承担正常用户的主要配置流程。
