# SSMCP 插件管理

[English](plugins.md) · [官方插件注册表](../plugins/registry.json) · [Manifest JSON Schema](../plugins/manifest.schema.json) · [服务端 wasmcp 插件](wasmcp-plugins.zh-CN.md)

插件就是一个有名称、有版本的 SSMCP 配置片段。它使用现有发布端的挂载、资源和权限规则，将本地 MCP 服务接入统一文件树，无需另造一套插件通信协议。

## 插件体系总览

SSMCP 将扩展能力清晰划分为三类，各自拥有独立的边界与规范：

| 类别 | 载体与运行位置 | 规范与入口 | 隔离与边界 |
| --- | --- | --- | --- |
| **发布端配置插件**（本文） | 本机 `config.d/plugin-<id>.toml`（禁用为 `.toml.disabled`） | Schema v1（[manifest.schema.json](../plugins/manifest.schema.json)），内置注册表 [registry.json](../plugins/registry.json) | 纯配置声明，不装包、不跑安装脚本；`stdio` 进程以发布账号权限运行、非沙箱 |
| **服务端 `wasmcp` 插件** | 中继 `ssmcpd` 的 `[[tools.wasm]]`（`wasm32-wasip2` 组件） | Schema v1（[wasmcp-manifest.schema.json](../plugins/wasmcp-manifest.schema.json)）+ WIT `wasmcp:mcp-v20251125/tools@0.1.1` | 默认拒绝 Wasmtime 沙箱（无宿主文件/网络/环境变量，限内存、燃料、超时、并发与 SHA-256），见[服务端 wasmcp 插件](wasmcp-plugins.zh-CN.md) |
| **本机运行环境** | 平台独立伴侣包（如 Android `ssmcp-unix` Magisk/KernelSU 模块） | `ssmcp plugin runtimes` 只读探测状态 | 沿用平台包管理器的验证与更新流程，不套用 MCP 清单生命周期 |

## 插件管理统一术语

管理器区分 **MCP 资源**（schema-1 受管配置片段）和 **本机运行环境**（如 Android UNIX 工具等平台独立软件包）。清单版本与程序或配套包版本分别显示，无法确认时标明未知。配置已启用仅代表受审核片段启用，服务是否实际运行或消费者是否具有访问权限仍需验证。

每个状态使用一个主要操作：安装禁用配置 → 审核并启用 → 禁用配置。审核更新与移除配置保持为次要操作；移除仅影响受管片段。UNIX 运行环境保留原有软件包验证和独立设置，无需套用 MCP 清单生命周期。插件的显示或配置启用不会颁发资源权限，用户授权与撤销沿用现有流程。

## 发现与安装

```sh
ssmcp plugin search
ssmcp plugin search desktop
ssmcp plugin inspect p2mcp
ssmcp plugin install p2mcp
ssmcp plugin list
ssmcp plugin enable p2mcp --yes
```

`install` 默认保存为禁用的配置片段。通过 `inspect` 查看完整清单，先自行安装或启动插件所需的软件，审核后显式启用。对已经审核的插件，可以用 `ssmcp plugin install p2mcp --enable` 一次完成安装和启用配置。

已经运行的发布端在重载后可以让启用的插件变为可访问。stdio 服务在初始化时启动；Streamable HTTP 资源连接已运行的本地服务。安装配置本身不会安装软件包、执行安装脚本、登录账号、连接中继、新建服务或启动 coding harness。

## 官方预设

[官方注册表](../plugins/registry.json) 随 SSMCP 一起分发。插件版本号代表配置清单版本，与外部软件版本号相互独立。

| 插件 ID | 挂载位置 | 资源 | 使用前提 |
| --- | --- | --- | --- |
| `p2mcp` | `/p2mcp` | Streamable HTTP：`http://127.0.0.1:7330/mcp` | 本机 [p2mcp](https://github.com/LIghtJUNction/p2mcp) 已运行并使用默认 MCP 监听地址 |
| `desktop-commander` | `/desktop-commander` | stdio：`desktop-commander` | 已独立安装和审核 [Desktop Commander 本地 MCP](https://github.com/wonderwhy-er/DesktopCommanderMCP) 的 npm 包，发布端的 PATH 能找到该程序 |
| `mcp-memory` | `/mcp-memory` | stdio：`mcp-server-memory` | 已独立安装官方 `@modelcontextprotocol/server-memory` |
| `mcp-sequential-thinking` | `/mcp-sequential-thinking` | stdio：`mcp-server-sequential-thinking` | 已独立安装官方 `@modelcontextprotocol/server-sequential-thinking` |
| `mcp-fetch` | `/mcp-fetch` | stdio：`mcp-server-fetch` | 已独立安装官方 `mcp-server-fetch` |
| `mcp-git` | `/mcp-git` | stdio：`mcp-server-git` | 已独立安装官方 `mcp-server-git` |

### p2mcp

默认地址来自项目的[公开配置示例](https://github.com/LIghtJUNction/p2mcp/blob/main/p2mcp.example.toml)。通过[最新发行页](https://github.com/LIghtJUNction/p2mcp/releases/latest) 或发行版软件包安装，再单独运行 `p2mcp` 或原先已配置的用户级服务。安装插件时 SSMCP 不会替你启动 Codex、Claude Code 或其他 harness。

安装和审核预设配置后：

```sh
ssmcp plugin enable p2mcp --yes
ssmcp shell 'ls /p2mcp'
```

该预设使用默认回环监听器，未设置 bearer token。如果 p2mcp 监听其他端口，用 `ssmcp plugin inspect p2mcp --json` 导出清单，修改嵌入的 TOML `config` 中的 URL，再安装审核过的本地 JSON。如果本地服务需要 token，用常规 SSMCP [资源配置](../README.ai.md#configuration-reference)显式设置；插件清单不承载凭据或 token 文件引用。保持服务在回环地址监听，保留原有认证保护。

曾经使用 `p2mcp install ssmcp` 添加资源的用户，应先检查已有的 host 专属 `/p2mcp` 挂载和 `/local/p2mcp` 资源。插件管理器会拒绝冲突，不自动覆盖旧端口或 token 环境变量引用，也不会替你移除旧配置。需要迁移时先备份并人工确认新的监听和认证方式；使用认证的旧配置可以继续沿用普通挂载。

### Desktop Commander

开源的 [Desktop Commander 本地 MCP](https://github.com/wonderwhy-er/DesktopCommanderMCP#install-in-other-clients) 使用标准 stdio 协议，[npm 发布包](https://www.npmjs.com/package/@wonderwhy-er/desktop-commander) 提供 `desktop-commander` 命令。检查 npm 包对 Node.js 版本的要求，依据官方说明安装审核过的发布版本。例如在已有 npm 的开发机上：

```sh
npm install --global @wonderwhy-er/desktop-commander
ssmcp plugin inspect desktop-commander
ssmcp plugin install desktop-commander
ssmcp plugin enable desktop-commander --yes
ssmcp shell 'ls /desktop-commander'
```

npm 软件包的安装由用户独立执行，SSMCP 直接启动已安装的本地程序，避免发布进程在启动时自动下载新代码。只用它的本地 MCP，不需要开启厂商的 `remote` 设备模式，也无需连接其托管中继。

Windows npm 通常生成 `desktop-commander.cmd` 启动文件。安装前，通过 `ssmcp plugin inspect desktop-commander --json` 获取预设，保存为 UTF-8 JSON 文件，将嵌入 TOML 中的 `command` 修改为 `desktop-commander.cmd`，再安装本地文件。Windows 服务对应账号的 PATH 也需要能找到程序。可以在本地清单中配置等价的原生执行文件或审核过的程序绝对路径。

Desktop Commander 的文件和终端工具以发布端系统账号的权限运行，仅给可信用户启用并限定运行环境。挂载路径本身不是进程沙箱；程序仍可以访问该系统账号有权访问的其他文件。stdio 子进程继承发布进程的环境；清单不含凭据并不意味着程序无法访问环境中的凭据。

## 统一安全配置接口

```sh
ssmcp plugin config p2mcp
ssmcp plugin disable p2mcp
ssmcp plugin configure p2mcp port 7330 7399
ssmcp plugin inspect p2mcp
ssmcp plugin enable p2mcp --yes
ssmcp plugin runtimes
```

根据 `plugin config` 返回的当前端口填写旧值。配置修改仅允许禁用、且与官方审核一致的预设，旧值不匹配会拒绝操作。注册表更新保留已审核的端口。图形客户端可以通过 `plugin inspect ID --update --fingerprint` 获取准确更新预览，再使用 `plugin update-reviewed ID FINGERPRINT --yes`；`plugin install-reviewed ID FINGERPRINT` 则仅安装与当前注册表一致的已审核清单，默认禁用。任意命令、参数、密钥和凭据不属于这套可编辑字段。

### Omarchy 插件管理

打开 SSMCP 状态栏面板的「插件管理」，可查看内置预设与本机已安装片段的真实状态。传输方式、外部运行程序状态及平台运行时组件分别显示；安装预设不安装或启动外部程序。当前经过审阅的设置项是禁用状态下的 p2mcp 端口。启用、更新前审阅完整清单；指纹或原设置值变化时，操作被拒绝，必须重新加载并审阅。取消不会写入配置。桌面面板不会自动安装第三方程序或 Android 运行时。

Android 的 UNIX 伴侣 `ssmcp-unix` 是独立 Magisk/KernelSU 运行时模块，不是 MCP 挂载清单。通过 `plugin runtimes` 查看真实状态和模块管理器更新入口；普通非 Root 模式会报告不可用，非 Android 平台报告不支持，不会自动运行安装脚本。

## 管理插件

| 命令 | 用途 |
| --- | --- |
| `ssmcp plugin search [QUERY] [--transport T] [--tag TAG]` | 搜索内置或外部注册表（支持多词匹配、相关性排序、`--registry-file` / `--registry-url` / `--registry-sha256`）。 |
| `ssmcp plugin list` | 枚举已安装插件及其启用/禁用状态。 |
| `ssmcp plugin inspect ID\|FILE` | 按 ID 查看已安装清单，否则查看注册表清单；也可指定本地文件。 |
| `ssmcp plugin inspect ID --registry` | 预览内置注册表版本，即使已安装另一版本。 |
| `ssmcp plugin init ID` | 输出初始清单模板，再由开发者保存和编辑。 |
| `ssmcp plugin publish FILE [--package \| --into-registry REG]` | 输出已验证的清单 JSON；`--package` 附带 SHA-256 指纹与注册表差异；`--into-registry` 原子写入/更新本地注册表 JSON（不自动上传）。 |
| `ssmcp plugin validate FILE \| --registry-file REG` | 校验本地清单或整份注册表 JSON（可配合 `--registry-sha256`），不安装。 |
| `ssmcp plugin install ID\|FILE [--enable]` | 默认禁用安装；指定参数可显式启用。 |
| `ssmcp plugin enable ID --yes` | 确认启用审核过的插件。 |
| `ssmcp plugin disable ID` | 禁用，保留配置。 |
| `ssmcp plugin update ID [FILE] [--yes]` | 从内置注册表或同 ID 的本地新清单更新；更新已启用插件时必须显式确认。 |
| `ssmcp plugin remove ID` | 移除受管理的配置片段，保留外部程序和数据。 |

插件命令返回 JSON，也可显式指定 `--json`。通过 `ssmcp -F ./work.toml plugin ...` 选择具体发布端配置，也可以通过 `ssmcp plugin ... --system` 选择系统发布端配置（需要相应的系统权限）。先核对正在运行的发布进程使用的配置路径。

插件配置位于[当前配置对应的 `.d` 目录](configuration.d.md)。例如，`config.toml` 对应 `config.d/plugin-p2mcp.toml`；禁用插件则为 `config.d/plugin-p2mcp.toml.disabled`。插件元数据与配置片段一起保存。普通片段加载器跳过禁用的文件后缀。移除、禁用改变发布的挂载，而外部应用和原有数据继续保留。

最后使用普通配置验证：

```sh
ssmcp --check-config
ssmcp shell 'ls /p2mcp'
```

已运行发布端的更新时机沿用[普通配置片段重载规则](configuration.d.md#apply-changes)。命令成功代表完成配置操作，实际发布状态需要通过 `ls /_users/<owner>`（旧 `ls /_users` 已弃用）和所选设备名核对。

## 开发自己的插件

生成本地清单：

```sh
ssmcp plugin init notes > notes.json
```

一个完整的 schema version 1 示例：

```json
{
  "schema_version": 1,
  "id": "notes",
  "name": "Notes MCP",
  "version": "1.0.0",
  "description": "Connect to an already running local notes service.",
  "homepage": "https://example.com/notes",
  "config": "[mounts]\n\"/notes\" = \"resource:/notes\"\n\n[resources.\"/notes\"]\ntype = \"streamable-http\"\nurl = \"http://127.0.0.1:4100/mcp\"\n"
}
```

请将示例主页替换为项目真实的公开源码或文档网址。示例的 notes 服务只是演示配置格式，需要先在指定回环地址运行实际兼容的 MCP 服务。

[JSON Schema](../plugins/manifest.schema.json) 描述清单外层格式，CLI（[src/config/plugin.rs](../src/config/plugin.rs)）是最终校验依据（包括字节大小和命名空间等约束），同时校验嵌入的 TOML：

- `schema_version` 固定为 `1`；`id` 是唯一插件标识，最多 64 个字符，以小写 ASCII 字母开头，仅含小写 ASCII 字母、数字和连字符，末尾不能是连字符，用作受管理的文件名（`plugin-<id>.toml`）和路径前缀（`/<id>`）。
- `name`（1–128 字符）、`version`（1–64 字符，允许字母数字及 `.` `-` `+`）、`description`（1–4096 字符）、`homepage`（无凭据的 `https://` URL，≤ 2048 字符）为必填项，`author` 与 `license` 可选。`version` 用于清单更新，独立于程序版本。
- `config` 是完整的 TOML 片段（≤ 64 KiB；含首行 `# ssmcp-plugin-v1 <JSON>` 元数据注释后的整条受管片段 ≤ 128 KiB），**仅允许** `[mounts]` 与 `[resources]` 两个非空顶层表；两者路径均必须属于 `/<id>` 或其子路径，挂载项之间不得嵌套重叠，且必须与同一清单内的 `resource:/<id>...` 一一对应。
- 资源仅支持 `type = "stdio"`（仅允许 `type`、`command`、`args`）或本地回环 `type = "streamable-http"` / `"http"`（仅允许 `type`、`url`）。禁止安装钩子、任意本地文件或原生命令挂载、中继/host 配置、`env` / `env_vars` / `cwd` / `headers` / `bearer_token_*`、`${VAR}` 环境变量插值及控制字符。额外需求通过用户审核的普通发布端配置处理。
- 受管片段落盘时会附加 `# ssmcp-plugin-v1 <JSON>` 首行注释并要求归属当前用户、权限不开放组/其他（`0600`）、非符号链接且单硬链接；若手工改动正文导致与元数据不一致，插件管理器会拒绝覆盖。
- 清单通过校验不等于 stdio 程序值得信任。审核实际来源、命令参数与权限范围；操作系统层面的隔离需要单独配置。

```sh
ssmcp plugin validate notes.json
ssmcp plugin inspect notes.json
ssmcp plugin install notes.json
ssmcp plugin enable notes --yes
ssmcp plugin list
ssmcp shell 'ls /notes'
ssmcp plugin disable notes
```

上面直接验证真实 CLI 入口。若 notes 服务提供安全的测试工具，以 `read /notes/TOOL` 查看参数定义，选择无害的测试数据后，再用 `exec /notes/TOOL JSON` 调用。

## 插件上传与注册

运行 `ssmcp plugin publish FILE > registry-entry.json` 可生成待提交的已验证 JSON 对象。该命令只向 stdout 输出本地数据，不自动上传。

开发者可以将 manifest JSON 放到公开源码仓库或软件发行页。用户下载和审核后，通过 `ssmcp plugin install ./your-plugin.json` 安装。本体系不提供匿名上传接口或自动远程代码执行。

将插件加入 SSMCP 官方可搜索注册表：

1. 创建并校验本地 manifest；在临时发布端配置中测试实际 MCP 工具枚举。
2. 公开项目源码或说明 MCP 软件的分发来源、安装前提、支持平台、工具范围及账号或权限要求。
3. 向 [SSMCP 仓库](https://github.com/LIghtJUNction/ssmcp) 提交 Pull Request，将完整 manifest 对象加入 [`plugins/registry.json`](../plugins/registry.json) 的 `plugins` 数组。附复现命令和测试证据，保留唯一 ID，提交内容不含 API Key、本机凭据、生成的可执行文件或安装脚本。
4. 注册表变更的 PR 自动运行 Rust 和插件 CLI 验证，维护者审核 manifest 与资源定义后合入注册表。后续 SSMCP 构建/发行中的 `ssmcp plugin search` 即可发现它。

更新官方插件时，提高 manifest 的版本并向同一注册表条目提交审核变更。用户先用 `inspect ID --registry` 查看注册表新条目，再与已安装清单（`inspect ID`）比较后，再执行 `ssmcp plugin update ID`，需要时显式确认。内置注册表是 SSMCP 构建时的快照，随 SSMCP 版本更新；独立发布或尚未收录的插件可以继续使用本地 manifest 安装。

[官方注册表](../plugins/registry.json) · [Manifest 格式](../plugins/manifest.schema.json) · [配置片段](configuration.d.md)


### 修改已审核 p2mcp 预设的本地端口

先禁用已安装预设，查看实际配置，再执行
`ssmcp plugin configure-port p2mcp 7330 7399`（数字分别为当前端口与期望端口）。
命令只修改符合审核规范的 p2mcp 插件片段，继续保持禁用；配置过期或自定义内容
会被拒绝。再次审核清单后显式启用。Android Root 操作页面提供相同的受限配置，
高级清单则通过本地 CLI 管理。


图形客户端审阅：`plugin inspect ID --fingerprint` 同时返回清单与 SHA-256 指纹。审阅后的修改命令只接收指纹；不要将原始清单或凭据放入进程参数。修改操作的诊断日志不输出清单内容。
