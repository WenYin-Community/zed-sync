# Zed 设置与扩展同步最终实施方案

- 日期：2026-12-01
- 状态：经 `/grill-me` 两轮审查，已确认核心决策，可直接作为实施依据
- 参考项目：`/home/zemi/MyWork/zed-settings-sync`
- 本方案不修改 Zed 核心代码

> **实施记录（2026-12-01）**
>
> - 阶段 0–6 的主要能力已实现并推送到 `WenYin-Community/zed-sync`。
> - 最终设置界面改为 **Tauri 2 原生窗口**（880×680 logical，最小 700×520），不再通过浏览器和 `window/showDocument` 打开。第 11 节的浏览器页面描述由这一决策取代。
> - 增加 English、简体中文、繁體中文、日本語、한국어界面。
> - 增加本地事务备份列表/恢复、跨进程锁、自适应离线轮询、设置窗口安装指导和 release 打包流程。
> - 配置窗口的安装指导默认折叠；未配置时显示“尚未配置”，手动同步改为提示配置，不再抛出底层 JSON 指针错误。
> - 安装脚本会把预编译扩展（`extension.wasm` + 安装版 `extension.toml`）直接写入 Zed 扩展目录，升级时原地覆盖、不保留安装备份；二进制包用户无需源码或 dev extension。
> - CI 已通过；`v0.1.1` 标签和 GitHub Release 包含 6 个平台资产，资产附带两个二进制、预编译扩展及各平台安装/卸载脚本。
> - 原项目仍未进入 Zed 官方扩展市场；二进制包直接安装预编译扩展，源码构建仍使用 dev extension。

## 1. 最终结论

在现有 Rust 工作区上实施：

> **一个同步核心、一个版本化快照、Gist/WebDAV 两类后端、Zed 内交互与 Tauri 原生设置窗口。**

最终用户体验：

1. 用户安装扩展并打开 Zed 设置。
2. 通过 Zed 内提示或 Code Action 打开 Tauri 原生设置窗口。
3. 在原生窗口完成 Gist/WebDAV 连接、授权、同步内容和扩展清单配置。
4. LSP 在存活期间自动同步，也可在 Zed 内或原生窗口手动同步。
5. 冲突通过原生窗口或 `zed --diff` 解决。
6. 正常使用不需要 CLI；CLI 仅用于自动化、诊断和灾难恢复。

明确不采用：

- 不修改 Zed `settings_ui`、设置 schema 或页面列表。
- 不维护 Zed 分叉。
- 不实现 Tauri/GTK/Qt 桌面窗口。
- 不引入系统守护进程。
- 不让扩展 WASM、数据库或编辑器会话参与同步。
- 不使用 Last-Write-Wins 静默覆盖冲突。

## 2. 已验证事实与技术边界

### 2.1 本机环境

- Zed：`v1.30.2+stable.15.610ea4b8de1c6e887f03563f067278002f41256e`
- 安装来源：Fedora COPR `zedg` 国际化构建
- 平台：Linux Wayland，Fedora 45
- 用户设置：`~/.config/zed/settings.json`
- 设置格式：JSONC，允许注释和尾逗号
- 扩展索引：`~/.local/share/zed/extensions/index.json`
- 本机有 18 个非 dev 扩展
- 支持 `auto_install_extensions`、`auto_update_extensions`、`granted_extension_capabilities`
- 支持 `zed --diff` 和 `zed --user-data-dir`

上述事实用于验证兼容性，不将 COPR 构建号解释为上游发布节奏。

### 2.2 现有项目可复用能力

- Rust 工作区：Zed 扩展、LSP、公共库、CLI、测试工具。
- `zed_extension_api 0.7.0`
- `jsonc-parser` CST 保真处理
- Octocrab Gist 客户端
- `notify` 文件监听
- Tokio、tower-lsp、Clap
- nextest、Clippy、rustfmt 和多平台发布流程

当前主要不足：

- 仅 Gist，且以逐文件单向推送为主。
- 无三方同步、冲突检测和可靠事务恢复。
- 只监听打开过的配置文件。
- 无扩展期望清单同步。
- Token 保存在 Zed 设置中，脱敏范围过窄。
- 正常恢复流程依赖 CLI。

### 2.3 不修改 Zed 核心时可实现的交互

| 能力 | 是否可用 |
|---|---|
| `lsp.settings-sync.initialization_options` 原生 JSON 配置 | 是 |
| LSP Code Action 和 `workspace/executeCommand` | 是 |
| `window/showMessage` 状态通知 | 是 |
| `window/showMessageRequest` 带按钮提示 | 是 |
| `window/showDocument` 打开文件或 URL | 是 |
| 在原生 Settings UI 注册第三方表单和页面 | 否 |
| 注册全局命令面板、状态栏、菜单和自定义面板 | 否 |

因此，“原生设置”在本方案中指 Zed 原生 `settings.json` 配置体系；图形表单由本地 Web UI 提供，不伪称为 Zed 原生 Settings UI。

## 3. 范围与验收优先级

### 3.1 必须验收

- `settings.json` 双向同步。
- 扩展期望清单双向同步。
- GitHub Gist。
- WebDAV。
- 三方冲突检测、备份和恢复。
- 图形初始化、授权、状态、扩展管理和冲突处理。
- Zed 内同步入口和消息提示。
- 凭据不进入远端。

### 3.2 保留为可选同步项

- `keymap.json`
- `tasks.json`
- `debug.json`

这些文件沿用通用文件同步机制，避免新协议造成功能倒退，但不扩张为首版的独立复杂功能。

### 3.3 非目标

- 项目级 `.zed/` 配置。
- 自定义主题和任意目录递归同步。
- 通用远端历史版本管理。
- 精确扩展版本锁和自动卸载。
- NTLM、Digest、客户端证书等 WebDAV 认证。
- OAuth Device Flow；首版 GitHub 使用 PAT。
- 端到端加密。
- Zed 未运行且 LSP 未启动时的系统级后台同步。

## 4. 总体架构

```mermaid
flowchart TD
    Settings["Zed 用户级 JSONC 配置"] --> Normalize["规范化适配器<br/>本机字段移除、秘密处理、扩展提取"]
    Index["extensions/index.json"] --> Ext["扩展实际状态适配器"]

    ZedExt["Zed 扩展"] --> LSP["LSP<br/>监听、Code Action、通知、恢复"]
    LSP --> Engine
    GUI["本地 Web UI<br/>初始化、授权、状态、扩展、冲突"] --> Engine
    CLI["CLI<br/>自动化、诊断、恢复"] --> Engine

    Normalize --> Engine["同步核心<br/>三方比较、事务计划、冲突、日志"]
    Ext --> Engine
    Engine <--> State[("本地状态<br/>base、device_id、pending transaction")]
    Engine --> Backup["本地权限受控备份"]

    Engine <--> Backend["SyncBackend 统一契约"]
    Backend <--> Gist["GitHub Gist"]
    Backend <--> WebDAV["WebDAV"]

    Engine --> Materialize["JSONC 写回<br/>恢复本机字段和扩展清单"]
    Materialize --> Zed["Zed 原生扩展安装"]
```

核心约束：

- 同步规则只存在于同步核心，LSP、GUI、CLI 不复制算法。
- 所有入口共享跨进程事务锁。
- 每台设备只有一个活动后端 Profile。
- 无中央服务器、无数据库、无 Zed 核心补丁。

## 5. 数据模型与唯一事实源

### 5.1 远端快照

Gist 和 WebDAV 使用同一逻辑对象：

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

- Gist：`zed-settings-sync.json`
- WebDAV：用户所选集合中的 `snapshot.json`

字段规则：

- `schema_version`：未知的新版本禁止写入。
- `revision`：每次提交生成随机唯一 ID，不用时间戳判断先后。
- `base_revision`：本快照基于的远端版本。
- `device_id`：只用于诊断，不是安全身份。
- `sha256`：只用于损坏检测，不代表签名。
- `content`：规范化后的 UTF-8 JSONC，不包含本机控制字段和秘密。

安全默认上限：

- 单快照最大 5 MiB。
- 单配置文件最大 1 MiB。
- 扩展条目最大 1000 个。
- 超限拒绝读取和写入，不尝试无限分配内存。

### 5.2 设置和扩展的唯一事实源

1. 本地 `settings.json.auto_install_extensions` 在生成快照时提取到 `extensions.auto_install`。
2. 远端设置正文不再保存该字段。
3. 写回本地时重新注入该字段。
4. `extensions/index.json` 仅表示实际安装状态，不直接覆盖期望清单。
5. 实际扩展版本只用于本机 GUI 展示，默认不上传。

### 5.3 本机保留字段

默认本机保留：

- 整个 `/lsp/settings-sync/initialization_options`
- `/granted_extension_capabilities`
- 所有识别为秘密的字段
- 用户配置的 `local_only_paths`

`local_only_paths` 使用精确 JSON Pointer，不在首版实现复杂匹配表达式。

上传转换：

1. 解析 JSONC CST。
2. 移除同步插件控制配置。
3. 提取扩展自动安装清单。
4. 移除扩展能力授权。
5. 移除 `local_only_paths` 指定字段。
6. 递归处理敏感键，如 `token`、`access_token`、`refresh_token`、`api_key`、`password`、`client_secret`。
7. 任一解析或转换步骤失败，终止上传。

下载转换：

1. 解析远端 JSONC。
2. 恢复当前本机仍存在的控制字段、秘密和 `local_only_paths`。
3. 注入已确认的扩展清单。
4. 新设备没有的秘密保持缺失，不写入伪造占位值。
5. 只保证无关字段和注释尽量保真；被移除字段附近的注释不承诺无损。

所有同步的 JSONC 文件都执行秘密检查，不只处理 `settings.json`。

### 5.4 规范化比较

- 三方比较使用规范化后的内容，不包含本机保留字段。
- 仅修改本机字段不会触发上传。
- JSONC 格式或注释变化属于有效内容变化。
- 元数据 `created_at`、`device_id` 不参与业务内容相等判断。

## 6. 本地状态、备份与事务日志

### 6.1 本地状态

每个后端 Profile 保存：

- 持久随机 `device_id`
- 上次成功提交的完整 base snapshot
- base 对应的远端版本标识/ETag
- dirty 状态
- 最后同步时间和错误摘要
- 待恢复事务记录
- 本机备份索引

状态和备份目录仅当前用户可读写；秘密若出现在原始本地备份中，不得上传或写入日志。

### 6.2 备份

- 每次本地覆盖前保存原始文件。
- 使用临时文件、内容检查和原子重命名写回。
- 默认保留最近 20 个事务备份，可在 GUI 查看。
- 自动清理仅限同步程序自己创建的过期备份；清理失败只告警，不影响同步。
- `settings.json` 删除或强制覆盖前必须额外备份。

### 6.3 为什么需要事务日志

远端和本地不是一个原子事务。若远端写入成功后进程崩溃，本地 base 尚未推进，单纯重跑三方比较可能产生可恢复却被误报的冲突。

事务日志至少保存：

- base revision
- 目标 revision
- 预期远端版本
- 计划修改的逻辑文件列表
- 是否已观察到远端目标 revision
- 备份位置

事务日志不保存 Token、密码或完整秘密正文。

## 7. 存储后端

### 7.1 统一契约

| 操作 | 输入 | 输出 |
|---|---|---|
| `check` | 本机配置和凭据 | 连通性、权限、ETag/CAS 能力 |
| `read` | 远端位置 | 快照及版本标识；不存在时返回空 |
| `write` | 新快照、预期版本 | 新版本或条件冲突 |

统一错误类型：

- 未认证、无权限、不存在
- 远端版本冲突
- 离线、超时、限流
- 容量不足
- 协议/schema/摘要错误
- 未知错误

HTTP 日志不得输出 Authorization、Token、密码和带凭据的 URL。重定向不得把凭据转发到其他主机。

### 7.2 GitHub Gist

- 复用 Octocrab 和 PAT。
- GUI 支持填写已有 Gist ID，也支持用户明确点击后创建 Secret Gist。
- Secret Gist 不视为加密或访问控制保证。
- 写入前重新读取并检查预期 revision。
- 写入后读取并核对目标 revision，用于发现立即可见的异常覆盖。
- API 读—检查—写仍不是强原子 CAS，该限制必须显示在诊断文档中。
- Gist 内容被 API 标记为截断时，应读取原始内容地址；无法取得完整内容则拒绝处理。
- 疑似并发覆盖时停止自动同步，使用 base、本地备份和 Gist 历史恢复。
- 不自动修改旧版逐文件 Gist。

### 7.3 WebDAV

- 首版支持 HTTPS Basic 和 Bearer。
- 不允许忽略 TLS 证书错误；localhost 测试可例外。
- `GET` 读取快照和 ETag，404 表示空远端。
- `MKCOL` 只在用户明确初始化/创建集合时执行。
- 新建使用 `If-None-Match: *`。
- 更新使用 `If-Match: <etag>`。
- 412 进入远端冲突流程。
- 无 ETag 时显示“降级模式”，采用读—检查—写，不宣称强并发保证。
- 首版不支持 NTLM、Digest 和客户端证书。

### 7.4 后端扩展原则

测试使用 fake backend。只有出现明确需求时才新增 S3、Git 或本地目录 provider，不提前实现假想后端。

## 8. 三方同步算法

### 8.1 基本判定

对设置、每个可选文件和扩展清单分别比较 base、local、remote：

| local 相对 base | remote 相对 base | 结果 |
|---|---|---|
| 未变 | 未变 | 无操作 |
| 已变 | 未变 | 采用本地 |
| 未变 | 已变 | 采用远端 |
| 双方内容相同 | 双方内容相同 | 无操作 |
| 双方发生不同修改 | 双方发生不同修改 | 冲突 |

不同项的独立修改可合成一个目标快照；同一项发生不同修改则冲突。

扩展清单按整体比较，首版不做可能复活删除条目的自动集合并。

### 8.2 首次初始化

| 本地状态 | 远端状态 | 处理 |
|---|---|---|
| 有设置 | 空 | 显示首次上传预览，确认后建立远端快照 |
| 全新/空 | 有快照 | 备份已有默认文件后拉取 |
| 有设置 | 有快照 | 规范化比较；相同则建立 base，不同则进入冲突 |
| 无 base | 旧版 Gist | 走显式迁移，不冒充新快照 |

首次初始化不得仅凭“本地为空字符串”判断可覆盖，应同时检查文件是否存在及是否有有效配置。

### 8.3 删除

- 可选配置文件的删除进入三方计划，并在 GUI 中明确展示。
- 自动同步遇到待传播删除时请求确认，不静默执行。
- `settings.json` 本地删除默认不传播。
- 远端异常删除核心设置时按冲突处理。
- 扩展清单删除不删除扩展二进制。

### 8.4 事务顺序

1. 获取跨进程锁。
2. 读取并验证 base、local、remote。
3. 生成规范化状态和目标快照。
4. 若无业务变化，只更新必要状态并结束。
5. 若存在冲突、待确认删除或待确认新增扩展，中止整个事务，不写远端、不写本地、不推进 base。
6. 为所有即将修改的本地文件建立备份。
7. 写入事务日志。
8. 若远端需要更新，先按预期版本写入目标快照。
9. 验证远端写入结果；失败则保留 base 和事务日志。
10. 按目标快照执行本地写回，恢复本机字段和秘密。
11. 所有本地写入成功后保存新的 base。
12. 清除事务日志和 dirty，返回完整结果。

### 8.5 崩溃恢复

启动同步核心时先检查事务日志：

- 若 base 已是目标 revision，且本地校验完成，直接清除日志。
- 若远端已是目标 revision，而本地尚未完成，按事务日志重试本地写回，再推进 base。
- 若远端仍是 base revision，按原事务计划重新执行。
- 若远端既不是 base 也不是目标 revision，停止恢复并进入冲突，不覆盖第三方新版本。
- 无法确认状态时保留现场和备份，要求用户选择。

### 8.6 冲突解决

- 整个事务暂停，避免分项 base 和 pending 状态扩散。
- GUI 展示本地、base、远端来源及差异。
- 提供“保留本机”“采用远端”“在 Zed 中打开 Diff”。
- 手工编辑后重新计算三方计划。
- 强制推送/拉取是独立危险操作，必须确认和备份。

## 9. 自动同步与 LSP 生命周期

- 监听完整 Zed 用户配置目录，而非只监听打开过的文件。
- 处理创建、修改、删除和重命名。
- 本地事件默认 2 秒防抖。
- 单工作队列合并连续变化。
- 通过规范化摘要避免自身写回形成同步循环。
- LSP 存活期间默认每 5 分钟检查远端，可配置。
- 离线设置 dirty，指数退避并尊重限流的 `Retry-After`。
- 后台成功不反复弹窗；手动同步显示成功结果。
- 离线错误降噪，冲突和需确认操作持续保留在 GUI。
- LSP 未运行时不承诺后台同步；下次启动先恢复事务，再补偿同步。

## 10. 扩展同步实施

### 10.1 初始导入

- GUI 的“从本机导入扩展”读取 `index.json`。
- 默认排除 `dev = true` 条目。
- 用户勾选后生成 `auto_install` 清单。
- 不在每次同步时静默收养所有本机扩展。

### 10.2 新增和应用

1. 显示新增、删除自动安装标记和本机额外扩展。
2. 远端新增扩展未确认时中止整个快照事务。
3. 确认后写回 `settings.json.auto_install_extensions`。
4. 由 Zed 原生机制安装兼容版本。
5. 重新读取 `index.json`，展示已安装、待安装和失败状态。

### 10.3 限制与安全

- 不承诺精确版本锁。
- 移除清单只取消自动安装，不直接卸载。
- 不直接修改 `installed/`、`staging/`、`work/` 实现安装或卸载。
- dev 扩展默认排除。
- 能力授权每台设备独立确认。
- 远端快照不是扩展供应链信任依据。

## 11. 原生设置与图形界面

### 11.1 原生 settings.json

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
        },
        "local_only_paths": []
      }
    }
  }
}
```

Gist 后端：

```jsonc
"backend": {
  "kind": "gist",
  "gist_id": "your-gist-id"
}
```

规则：

- 后端配置、用户名和 `credential_id` 每台设备独立，不上传。
- Token 和密码只存系统钥匙串。
- GUI 修改设置后，LSP 重读配置；失败必须提示，不静默沿用旧配置。
- 新设备必须通过图形向导初始化后端。

### 11.2 Zed 内入口

LSP 增加：

- Code Action：`打开配置`、`立即同步`、`查看状态`
- `executeCommandProvider`：仅执行服务端声明且由 Code Action 返回的命令
- `showMessage`：结果与错误
- `showMessageRequest`：`重试`、`打开配置`、`查看差异`
- `showDocument`：打开图形页、Gist 或冲突文件

首次打开 Zed 设置且未配置时显示：

```text
Settings Sync 尚未配置
[立即配置] [稍后]
```

这些入口位于设置文件和 LSP 消息中，不声称出现在全局命令面板或原生 Settings UI。

### 11.3 本地 Web UI

技术方案：

- 在 LSP 进程内按需启动本地 HTTP 服务。
- Rust 提供 API 和嵌入静态资源。
- 前端使用静态 HTML、ES6 和 CSS，无 React/Vue、无 Node 构建。
- Zed 通过 `showDocument` 打开浏览器。
- 空闲 15 分钟后可关闭配置服务；LSP 同步能力不受影响。

页面：

1. 初始化向导：Gist/WebDAV、已有/新建远端、连接测试。
2. 授权：PAT、Basic、Bearer，写入系统钥匙串。
3. 同步选项：自动同步、周期、文件范围、`local_only_paths`。
4. 扩展管理：本机导入、期望清单、实际状态和新增确认。
5. 状态：本地/base/远端 revision、最后同步时间、立即同步。
6. 冲突：差异、选择方向、Zed Diff、备份恢复。
7. 诊断：脱敏日志、后端能力、降级模式和事务恢复状态。

### 11.4 本地 Web 安全

- 只绑定 `127.0.0.1`，使用随机端口。
- 每次配置会话生成高熵一次性令牌。
- 令牌通过 URL fragment 交给页面，不进入 HTTP 请求路径和访问日志。
- 页面读取令牌后清除 fragment，API 使用自定义请求头认证。
- 严格校验 Host、Origin 和会话令牌，禁止跨域。
- 使用 CSRF 防护、`Cache-Control: no-store` 和严格 CSP。
- 静态资源全部本地提供，不加载第三方 CDN。
- API 不接受任意文件路径，只接受预定义逻辑文件和操作。
- 配置会话超时后令牌失效。
- GUI、CLI 和 LSP 操作都经过同一事务锁。

## 12. 凭据、日志与远端输入安全

### 12.1 凭据

- 使用系统钥匙串保存 PAT、WebDAV 密码或 Bearer Token。
- `credential_id` 只是别名。
- 无钥匙串时明确提示；备用明文文件必须经用户单独确认并设置仅当前用户可读写。
- 内存和错误日志尽量避免复制秘密。
- URL 不允许嵌入密码。

### 12.2 远端输入

- 不信任 Gist 或 WebDAV 返回内容。
- 校验 schema、大小、UTF-8、摘要、文件白名单和扩展数量。
- 拒绝绝对路径、`..`、重复逻辑名称和未知关键操作。
- 不执行远端快照中的命令。
- 不静默安装远端新增扩展。
- SHA-256 仅检测损坏，不宣称抵抗恶意篡改。

### 12.3 本机控制面防篡改

远端设置中的以下值永不覆盖本机：

- 后端类型和地址
- Gist ID
- WebDAV 用户名
- 凭据别名
- 自动同步策略
- `local_only_paths`

这些值若需同步，应另做明确的控制面同步设计，不属于首版。

## 13. 错误处理、迁移与恢复

- 所有异步 I/O 返回可操作错误，不静默失败。
- 上传失败不推进 base，本地保持 dirty。
- 本地写入失败按事务日志恢复。
- 条件写入失败重新读取远端并进入冲突。
- 重复离线错误只更新状态，不持续弹窗。
- 旧 Gist 采用显式、单向、带备份的导入。
- 新协议写独立快照文件，不写旧格式。
- 旧文件保持原样，迁移失败不破坏原远端。
- GUI 可查看和恢复本地事务备份。
- CLI 保留 `status`、`sync`、`diff`、`restore`、`doctor` 和显式迁移。

## 14. 项目改造与依赖预算

### 14.1 模块改造

**`common`**

- Snapshot、LocalState、Transaction、SyncPlan、Conflict 类型。
- 规范化 JSONC 转换。
- 三方比较、事务恢复、统一错误。
- 快照级后端契约。

**`github_client`**

- 适配快照读写。
- 处理截断内容和写后核对。
- 旧格式仅用于显式迁移。

**`lsp`**

- 完整目录监听、防抖、串行队列和轮询。
- Code Action、执行命令、消息按钮和 `showDocument`。
- 事务启动恢复。
- 按需本地 Web UI。

**`cli`**

- 状态、同步、差异、恢复和诊断。
- 不作为正常 GUI 使用的前置条件。

**`test_support`**

- fake backend、临时 XDG 目录、事务崩溃点和冲突夹具。
- 保持 nextest 约束。

### 14.2 依赖预算

实施时先检查现有 Cargo.lock，复用已有版本，不升级无关依赖。仅允许为明确功能评估以下直接依赖：

- WebDAV HTTP：`reqwest`
- 本地 Web UI：`axum`
- 系统钥匙串：`keyring`

不引入 Tauri、React/Vue、Node 构建、数据库或 ORM。实际修改工作区依赖前按项目规范进行依赖变更确认。

### 14.3 实施纪律

- 每阶段小步提交，先测试后实现。
- 公共接口变更或单批涉及 5 个以上文件时，先给出风险审计并等待确认。
- 不顺带重构无关模块。
- 不创建额外 service/repository 分层。
- 不提交真实凭据，不自动 push，不操作线上服务器。

## 15. 分阶段实施计划

### 阶段 0：表征现有行为

交付：

- 配置读取、JSONC 脱敏、旧 Gist 文件映射测试。
- 无真实凭据的旧格式样例。

验收：

- 现有 nextest 测试通过。
- 明确哪些行为保留、哪些由新协议替代。

### 阶段 1：同步核心与事务恢复

交付：

- Snapshot、规范化、base、三方计划、冲突。
- 本地锁、备份、原子写入、事务日志。
- fake backend 和崩溃点测试。

验收：

- 无网络同步矩阵通过。
- 在远端写前、远端写后、本地写中、base 保存前后注入崩溃，均可恢复或安全冲突，不丢本地数据。

### 阶段 2：Gist 新协议与旧格式导入

交付：

- 快照读写、版本检查、写后核对。
- 已有 Gist 和显式创建 Secret Gist。
- 单向旧格式导入。

验收：

- 两个隔离本地环境可同步。
- 模拟远端版本变化会进入冲突。
- 真实 Gist 写入测试需用户单独确认并使用专用测试账号/Gist。

### 阶段 3：WebDAV

交付：

- Basic/Bearer、GET/PUT/MKCOL、ETag 条件写入。
- 无 ETag 降级提示和统一错误映射。

验收：

- 覆盖 401、403、404、409、412、超时、离线、限流、容量不足、无 ETag 和损坏快照。
- 所有后端契约测试在 Gist fake 和 WebDAV 测试服务上语义一致。

### 阶段 4：扩展清单和 JSONC 写回

交付：

- 本机扩展导入、dev 排除、新增确认。
- `auto_install_extensions` 提取与写回。
- 本机字段和秘密恢复。

验收：

- 本机 18 个扩展可生成初始清单。
- 远端新增未确认时不修改本地或远端。
- 移除清单不删除扩展文件。
- 本机授权和后端配置不被远端覆盖。

### 阶段 5：LSP 自动化和 Zed 内操作

交付：

- 完整目录监听、2 秒防抖、串行队列、5 分钟轮询。
- Code Action、消息按钮、Diff 和配置入口。
- 启动事务恢复和 dirty 补偿。

验收：

- 设置文件关闭后，LSP 存活期间仍能处理外部修改。
- 自身写回不形成循环。
- 多设备模拟修改不会静默覆盖。

### 阶段 6：图形配置和系统钥匙串

交付：

- 初始化、授权、同步选项、扩展、状态、冲突和诊断页面。
- PAT/Basic/Bearer 凭据入钥匙串。
- 本地 Web 安全控制和会话超时。

验收：

- 用户无需终端即可完成 Gist 和 WebDAV 初始化、同步和冲突解决。
- 无令牌、错误 Origin/Host、跨域和过期会话请求均被拒绝。
- 日志和远端快照不包含秘密。

### 阶段 7：发布前验证

执行：

```bash
cargo fmt --all -- --check
cargo clippy --workspace -- -D warnings
cargo nextest run --workspace
```

另外验证：

- 临时 `XDG_CONFIG_HOME`、`XDG_DATA_HOME` 和 `zed --user-data-dir`。
- 本机 zedg；如环境提供上游 Zed stable，再做一次兼容验证，否则明确记录未验证。
- 发布包不包含真实 Token、密码、本机路径和测试远端信息。
- 文档明确首次安装方式：二进制包由安装脚本直接部署预编译扩展，源码构建使用 dev extension。

## 16. 核心验收测试矩阵

### 16.1 数据与隐私

- JSONC 注释、尾逗号和无关格式尽量保留。
- 缺少可选秘密字段不会导致失败。
- 解析/脱敏失败不上传原文。
- 本机控制字段变化不触发上传。
- 新设备不会得到伪造秘密。
- 日志无 Token、密码、Authorization 和带秘密 URL。

### 16.2 三方同步

- 空远端首传、空本机首拉。
- 双方已有内容但无 base 时，相同则收养，不同则冲突。
- 仅本地、仅远端、双方相同、双方不同修改。
- 不同文件独立修改合并。
- 删除需确认，核心设置删除默认不传播。
- 冲突事务不产生部分提交或部分 base。

### 16.3 事务恢复

分别在以下时点终止进程：

- 远端写入前
- 远端写入成功后
- 第一个本地文件写入后
- 最后一个本地文件写入后
- base 保存前
- base 保存后、日志清理前

每次重启都必须满足：自动恢复、或安全冲突；不得静默丢数据。

### 16.4 后端

- Gist 截断、限流、版本变化和疑似并发覆盖。
- WebDAV ETag、无 ETag、401/403/404/409/412、超时和离线。
- 凭据不跨主机重定向。
- 快照过大、schema 未知、摘要不匹配时拒绝。

### 16.5 扩展与 UI

- dev 扩展排除。
- 新增扩展需确认。
- 能力授权不同步。
- Code Action 可打开配置和同步。
- GUI 与 LSP/CLI 并发请求被串行化。
- 本地 Web 页面不能由其他 Origin 或无令牌请求调用。

## 17. 风险与残余限制

| 风险/限制 | 最终处理 |
|---|---|
| Gist 非强原子 CAS | 乐观检查、写后核对、事务日志、备份、历史恢复 |
| WebDAV 无 ETag | 降级提示，不宣称强并发保证 |
| LSP 非系统常驻 | 存活期间自动同步，启动补偿，不增加守护进程 |
| 无原生 Settings UI 扩展点 | 原生 JSON 设置 + LSP 交互 + 本地 Web UI |
| 扩展供应链风险 | 新增确认、能力授权本机保留 |
| JSONC 字段级合并复杂 | 整文件三方比较和人工冲突 |
| 单快照网页编辑不便 | 首版接受，后续可增加非权威导出 |
| 未进入官方扩展市场 | 二进制包由安装脚本直接部署预编译扩展；源码构建使用 dev extension |
| 本机为 COPR 构建 | 标准 API 实现，上游稳定版兼容性单独记录 |

## 18. 完成定义（Definition of Done）

只有同时满足以下条件，才认为首版完成：

1. `settings.json` 和扩展清单可在两个隔离环境间双向同步。
2. Gist 和 WebDAV 均通过后端契约及冲突测试。
3. 所有事务崩溃点均可恢复或安全冲突。
4. 无 Last-Write-Wins 静默覆盖。
5. 正常初始化、授权、同步、扩展管理和冲突解决完全不需要 CLI。
6. 未修改 Zed 核心，未引入系统守护进程。
7. 远端快照和日志不包含秘密。
8. 远端新增扩展和删除操作不会被静默应用。
9. rustfmt、Clippy、nextest 全部通过。
10. 文档如实记录 Gist、WebDAV、LSP 生命周期和扩展安装限制。

## 19. 已确认的审查决策记录

| 决策 | 结果 |
|---|---|
| 首版范围 | 设置和扩展必验，保留其他 JSON 可选同步 |
| 远端格式 | 单一版本化快照 |
| 设置合并 | JSONC 整文件三方比较 |
| 扩展语义 | 显式期望清单、新增确认、不自动卸载、不锁版本 |
| GUI | 本地 Web UI，不引入重型桌面框架 |
| 后台运行 | 不增加系统守护进程 |
| 凭据 | 系统钥匙串，远端无秘密，首版无端到端加密 |
| Gist 并发 | 接受乐观检测，不宣称强 CAS |
| WebDAV 无 ETag | 支持但标记降级 |
| 冲突事务 | 整个事务中止，不部分推进 base |
| 后端配置 | 每台设备独立初始化，不跨设备同步 |
| 删除 | 可选文件明确确认，核心设置默认不传播 |
| 旧版迁移 | 显式单向导入，保留旧文件 |
| 机器专属配置 | 默认规则 + 精确 `local_only_paths` |
| WebDAV 认证 | HTTPS Basic/Bearer |

本方案已覆盖上述决策及其下游的事务恢复、首次初始化、本地 Web 安全和崩溃验收规则，可作为后续开发的唯一实施基线。
