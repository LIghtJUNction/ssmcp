<div align="center">
  <img src="website/ssmcp-logo.svg" alt="SSMCP 产品标志" width="152" height="152">
  <h1>SSMCP</h1>
</div>

<!-- readmeter:views -->
![README](https://github.com/LIghtJUNction/gh-readmeter/releases/download/portfolio-readmeters/repo-1459020791.gif)![README views (estimated)](https://img.shields.io/github/downloads/LIghtJUNction/gh-readmeter/portfolio-readmeters/repo-1459020791.gif.svg?label=README+%E6%9F%A5%E7%9C%8B%E6%AC%A1%E6%95%B0%EF%BC%88%E4%BC%B0%E7%AE%97%EF%BC%89&style=flat-square&labelColor=24292f&color=087f70&displayAssetName=false)
<!-- /readmeter:views -->

<div align="center">

[English](README.md) · **简体中文** · [公开体验](#公开体验服务器) · [CLI 安装](#安装-cli) · [下载](#下载与安装) · [项目对比](#ssmcp-与-desktop-commander-对比) · [交互配置](#首次登录与配置) · [给 AI 的操作手册](README.ai.md) · [Orca 插件](#ssmcp-for-orca) · [插件与注册表](#插件与注册表) · [深入探索](#深入探索)

*SSMCP Shares Mounted Capabilities with Permission.* 只共享你挂载并授权的能力。

</div>

## 项目赞助

<p align="center">
  <a href="https://www.jtti.cc/zh?g=zzChromaOS" target="_blank" rel="sponsored noopener">
    <img src="website/jtti-banner.png" alt="Jtti.cc 港/日/美/新 CN2 云服务器" width="420" />
  </a>
</p>

特别感谢 **[Jtti.cc](https://www.jtti.cc/zh?g=zzChromaOS)** 为 SSMCP 提供开源基础设施服务器赞助。

- Jtti.cc 港/日/美/新CN2服务器40% OFF起，CN2 GIA/9929/CMIN2精品线路，无超售，建站首选
- Jtti.cc 一手自有硬件与IP资源，高峰期稳定，终身循环优惠，支持USDT/支付宝/PayPal

特别感谢 **[ClouDNS](https://www.cloudns.net/)** 为 SSMCP 赞助抗 DDoS 托管 DNS 与 DNS 故障转移服务。

**SSMCP（Secure Sharing MCP）是可自建的模型上下文协议（MCP）网关和命令行客户端。** AI 客户端通过一个地址访问你在不同设备上指定的文件、命令和本地 MCP 服务。[快速入门](https://ssmcp.lmm.best/guide/zh)

**保持简单，约定优于配置。** 统一采用一个主配置文件加一个同级 `.d/` 片段目录，凭据与运行状态独立保存。

- **用户配置：** `~/.config/ssmcp/config.toml` + `config.d/`（Windows：`%USERPROFILE%\.config\ssmcp\config.toml` + `config.d\`）。非空 `XDG_CONFIG_HOME` 可覆盖用户配置根目录。
- **Linux 系统配置：** `/etc/ssmcp/config.toml` + `config.d/`；**Android Root 模块：** `/data/adb/ssmcp/config.toml` + `config.d/`。使用 `-F FILE` 时，片段目录将主文件扩展名替换为 `.d`。
- **接收端（`ssmcpd`）：** 默认使用 `/etc/ssmcpd/tunnel.toml`（或自身的 `-F FILE`），独立于发布端片段。[配置路径与覆盖规则](docs/configuration.d.md) · [Android 普通模式](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md)

通过 SSMCP，你可以从手机查看项目、在设备之间传文件，或通过 [p2mcp](https://github.com/LIghtJUNction/p2mcp) 继续电脑上的 Codex 或 Claude Code 会话。

## 公开体验服务器

我们部署了一台公开的 SSMCP 演示服务器（2 核 2 GiB 内存，Debian 13，公网 IP `177.3.91.61`），由本机 `ssmcp` 将无特权 `public` 用户的 Shell（`/bash`、`/sh`）与可写目录 `/workspace` 发布到本机 `ssmcpd`，对外开放免账号、免登录访问：

- **Streamable HTTP MCP 地址：** `https://public.lmm.best/mcp`
- **健康检查：** `https://public.lmm.best/healthz`
- **已挂载能力：** `/bash`、`/sh`、`/workspace`
- **权限隔离：** 以不可提权至 `root` 的 `public` 用户运行（开启 `NoNewPrivileges=yes`、零 Linux Capabilities、无 `sudo`、配置与二进制路径只读，并限制 512 MiB 内存与 128 进程）。

在支持 Streamable HTTP 的任意 MCP 客户端直接填入 `https://public.lmm.best/mcp` 即可连接（无需 Token 或登录），随后通过 `shell` 工具执行 `ls /` 或 `{"interpreter":"/bash","command":"id; uname -a"}` 体验远端控制。该节点为公共共享环境，请勿存放任何敏感数据或凭据。

## SSMCP 与 Desktop Commander 对比

**客户端与中继服务端，双端完全开源。** SSMCP 原生[客户端（`ssmcp`）](src/bin/ssmcp.rs)和[中继服务端（`ssmcpd`）](src/bin/ssmcpd.rs)均采用 [MIT 许可证](LICENSE)。你可以审计两端源码、自行编译，并将中继部署在自己掌控的基础设施上。

| 对比 | SSMCP | Desktop Commander |
| --- | --- | --- |
| 设备端 | MIT 开源原生客户端／发布端 | [MIT 开源本地 MCP 服务及设备代理](https://github.com/wonderwhy-er/DesktopCommanderMCP) |
| 远程中继 | **MIT 开源原生服务端，实现源码公开** | [远程托管服务](https://github.com/desktop-commander/remote-desktop-commander)为专有服务；文档和清单公开，后端实现未开源 |
| 部署方式 | 可在自己的网络或服务器上[自建原生中继](README.ai.md#run-the-server) | 本地 MCP 可自行运行；远程访问使用厂商托管中继 |
| 共享范围 | 显式[挂载文件、命令和 MCP 资源](docs/filesystem.zh-CN.md)，配置权限位与访问授权 | 文件／终端工具以已配对设备的系统用户身份运行，支持[配置限制和撤销设备](https://github.com/desktop-commander/remote-desktop-commander/blob/main/SECURITY.md) |

任意命令执行本身并非沙箱：SSMCP 的可执行 Shell 挂载可以使用发布进程的系统权限。这里的开源声明针对原生核心；可选的 [Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) 独立维护，遵循[其单独的许可证](https://github.com/LIghtJUNction/ssmcp-worker/blob/main/LICENSE)。

## 插件与注册表

无需修改 SSMCP 核心，即可通过两套边界清晰的扩展机制按需扩展（平台独立运行环境如 Android `ssmcp-unix` 则通过 `ssmcp plugin runtimes` 只读探测）：

- **发布端配置插件（`ssmcp`）**：有名称、有版本的 JSON 清单，落盘为主配置同级的 `config.d/plugin-<id>.toml`（禁用为 `.toml.disabled`），直接复用 `[mounts]` / `[resources]` 与热重载，无安装脚本、不另造插件进程协议。
- **服务端 `wasmcp` 插件（`ssmcpd`）**：在 `[[tools.wasm]]` 中加载 `wasm32-wasip2` WebAssembly 组件，实现 `wasmcp:mcp-v20251125/tools@0.1.1`，运行于默认拒绝的 Wasmtime 沙箱（无宿主文件/网络/环境变量，限内存、燃料、超时、并发与 SHA-256 钉扎）。

| 官方预设 | 接入能力 |
| --- | --- |
| `p2mcp` | 接入独立运行的本地 [p2mcp](https://github.com/LIghtJUNction/p2mcp) MCP 端点，访问编码智能体会话 |
| `desktop-commander` | 接入 [Desktop Commander 的开源本地 MCP](https://github.com/wonderwhy-er/DesktopCommanderMCP)，无需其专有托管中继 |

```sh
ssmcp plugin search
ssmcp plugin inspect desktop-commander
ssmcp plugin install desktop-commander
ssmcp plugin enable desktop-commander --yes
ssmcp plugin list
ssmcp plugin disable desktop-commander
```

已审核的预设可一键导入并启用配置：`ssmcp plugin install p2mcp --enable`。

安装默认为禁用。启用前请查看实际启动命令、端点和挂载；在线发布端可能自动重新加载启用的配置。按[插件使用指南](docs/plugins.zh-CN.md)独立安装或启动上游依赖，之后从 `/_users/<owner>/<设备名>/desktop-commander` 等路径发现工具。使用 `plugin update` 和 `plugin remove` 管理同一个片段。

**开发与上传插件：** 运行 `ssmcp plugin init my-plugin` 生成清单模板，编辑 JSON，再用 `ssmcp plugin validate ./ssmcp-plugin.json` 验证，并运行 `ssmcp plugin publish ./ssmcp-plugin.json > registry-entry.json` 输出审核用注册条目（仅生成本地数据）。清单可以随项目发布，用户下载后直接导入；也可向[官方插件注册表](plugins/registry.json)提交包含源码来源与清单的 PR，由维护者审核。内置注册表随 SSMCP 版本更新，不自动执行安装脚本或静默拉取任意插件。

[插件管理与清单规范](docs/plugins.zh-CN.md) · [发布端 Schema](plugins/manifest.schema.json) · [服务端 wasmcp 插件](docs/wasmcp-plugins.zh-CN.md) · [wasmcp Schema](plugins/wasmcp-manifest.schema.json) · [官方注册表](plugins/registry.json)。

## 下载与安装

按所需组件选择**最新正式版**。SSMCP 核心、Android 应用、Windows 图形版和衍生项目各自发版，版本号不必相同。

### 桌面、命令行与原生中继

| 平台 / 安装包 | 下载地址 | 安装方式 |
| --- | --- | --- |
| **Windows 图形版 · 完整 MSI（x64）** | [最新发布](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) → `ssmcp-win-<版本>-x64.msi` | 双击为当前用户安装，内置 .NET 桌面运行时与 CLI。 |
| **Windows 图形版 · 轻量 MSI（x64）** | [最新发布](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) → `ssmcp-win-<版本>-x64-light.msi` | 功能及 CLI 与完整版一致；须先装该版本发布说明指定的 [Microsoft .NET Desktop Runtime（x64）](https://dotnet.microsoft.com/download/dotnet)。 |
| Windows 图形版 · 便携 ZIP（x64） | [最新发布](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) → `ssmcp-win-<版本>-x64.zip` | 完整解压后运行 `SSMCP.exe`，内置运行时与 CLI。 |
| Windows CLI / `ssmcpd` | [x64 ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-x86_64-pc-windows-msvc.zip) · [ARM64 ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-aarch64-pc-windows-msvc.zip) | [PowerShell 安装脚本](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1)，或解压使用两个程序。 |
| Linux CLI / `ssmcpd` | [x86_64](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-x86_64-unknown-linux-gnu.tar.gz) · [ARM64](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-aarch64-unknown-linux-gnu.tar.gz) | [Shell 安装脚本](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh)，或解压使用两个程序。 |
| macOS CLI / `ssmcpd` | [Intel](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-x86_64-apple-darwin.tar.gz) · [Apple Silicon](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-aarch64-apple-darwin.tar.gz) | [Shell 安装脚本](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh)，或解压使用两个程序。 |
| Arch Linux | [ssmcp-bin](https://aur.archlinux.org/packages/ssmcp-bin) · [ssmcp](https://aur.archlinux.org/packages/ssmcp) · [ssmcp-git](https://aur.archlinux.org/packages/ssmcp-git) | [AUR 安装命令](#安装-cli)；[核心最新发布](https://github.com/LIghtJUNction/ssmcp/releases/latest) 的 Assets 也提供 x86_64 `ssmcp-bin-*.pkg.tar.zst` 安装包与 `ssmcp-*-aur-recipes.tar.gz` AUR 配方。 |
| 从源码构建 | [核心最新发布](https://github.com/LIghtJUNction/ssmcp/releases/latest) → `ssmcp-*-source.tar.gz` | [Rust 源码构建指南](docs/getting-started.zh-CN.md#从源码构建)，安装两个程序。 |

[Windows 图形版最新发布](https://github.com/LIghtJUNction/ssmcp-win/releases/latest) · [图形版 SHA-256](https://github.com/LIghtJUNction/ssmcp-win/releases/latest/download/SHA256SUMS.txt) · [核心最新发布](https://github.com/LIghtJUNction/ssmcp/releases/latest) · [核心 SHA-256](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/SHA256SUMS)

Windows 图形版的 MSI / ZIP 文件名包含发布版本号，请在最新发布的 **Assets**（资源）中选择对应文件；其他具备固定文件名的包保持最新版本直链。安装前请核对发布的校验和及发布说明中的签名信息。

Windows 图形版与独立 CLI / 原生中继各自发版，图形版内置的客户端版本以发布说明为准。ARM64 可选择原生命令行 ZIP。安装脚本只安装 `ssmcp` 客户端；各平台压缩包内还包含独立服务端 `ssmcpd`。[原生中继部署指南](README.ai.md#run-the-server)。

### Android

| 安装包 | 下载地址 | 安装方式 |
| --- | --- | --- |
| Android 9+ 管理应用（普通模式无需 Root） | [Android 发布列表](https://github.com/LIghtJUNction/ssmcp-android/releases) → `ssmcp-android.apk` | 安装 APK，首次登录前选择普通或 Root 模式。 |
| Android Publisher / CLI 服务扩展 | [Android 发布列表](https://github.com/LIghtJUNction/ssmcp-android/releases) → `ssmcp-service.apk` | 普通模式通常由管理应用引导安装；ARM64 / x86-64。 |
| Magisk / KernelSU · 仅核心（ARM64、Android 8+） | [最新模块 ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-magisk-arm64.zip) | 在 Root 管理器里刷入，重启。 |
| Magisk / KernelSU · 核心 + 管理应用（ARM64、Android 9+） | [最新模块 + APK ZIP](https://github.com/LIghtJUNction/ssmcp/releases/latest/download/ssmcp-magisk-arm64-with-app.zip) | 刷入完整离线包，重启。 |

[Android 配置指南](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md) · [Android 应用更新源](https://github.com/LIghtJUNction/ssmcp-android/blob/main/update.json) · [Root 模块指南](packaging/magisk/README.zh-CN.md)

Android 应用独立发版并支持应用内更新。请先查看上方官方 Android 应用更新源中的 `tag`，在 Android 发布列表打开该标签对应的正式版，再从 Assets 下载所需 APK 及匹配的 `.sha256` 文件。不要把最新核心发布中的 APK 当作最新管理应用。

### 衍生项目与集成

| 项目 | 下载 / 安装 |
| --- | --- |
| **Orca 插件** | [最新发布](https://github.com/LIghtJUNction/ssmcp-orca/releases/latest) · [Orca 安装步骤](#ssmcp-for-orca) |
| **p2mcp** | [最新发布](https://github.com/LIghtJUNction/p2mcp/releases/latest) · [Linux/macOS 安装脚本](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/install.sh) · [AUR](https://aur.archlinux.org/packages/p2mcp) · [使用指南](https://github.com/LIghtJUNction/p2mcp) |
| **SSMCP Worker** | [最新源码发布](https://github.com/LIghtJUNction/ssmcp-worker/releases/latest) · [Cloudflare 部署指南](https://github.com/LIghtJUNction/ssmcp-worker)（无独立二进制） |
| Android MCP 扩展 | [源码与安装指南](https://github.com/LIghtJUNction/android-mcp-extensions)（暂无公开二进制发行版，Android MCP 核心另行分发） |

p2mcp 手动下载：[Linux x86_64](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-x86_64-unknown-linux-musl.tar.gz) · [Linux ARM64](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-aarch64-unknown-linux-musl.tar.gz) · [macOS Intel](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-x86_64-apple-darwin.tar.gz) · [macOS Apple Silicon](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/p2mcp-aarch64-apple-darwin.tar.gz) · [SHA-256](https://github.com/LIghtJUNction/p2mcp/releases/latest/download/SHA256SUMS)。

SSMCP 原生命令行客户端需 Linux 内核 5.8+ 和 glibc 2.35+，或 macOS 12+。新终端找不到 `ssmcp` 时，把 `export PATH="$HOME/.local/bin:$PATH"` 加入 `~/.bashrc` 或 `~/.zshrc`。

安装脚本只装客户端 `ssmcp`，不安装或启动后台服务。中继负责连接你的设备和 AI，已有地址就可以直接用；也可[自建原生中继](README.ai.md#run-the-server)或 Cloudflare Worker。

<a href="docs/getting-started.zh-CN.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-packages.gif" alt="选择对应平台，点击查看安装步骤。" width="100%" /></a>

## SSMCP for Orca

**让 Orca 中的智能体访问你明确授权的设备、文件和 MCP 工具。** [SSMCP for Orca](https://github.com/LIghtJUNction/ssmcp-orca) 是独立开发的原生社区插件，为 Orca 接入托管的 SSMCP MCP 服务。

[![SSMCP for Orca](https://img.shields.io/github/v/release/LIghtJUNction/ssmcp-orca?label=Orca%20plugin&style=flat-square&color=131518)](https://github.com/LIghtJUNction/ssmcp-orca/releases/latest) · [Orca 社区目录](https://orca.dev/plugins/lightjunction/ssmcp-orca) · [插件源码与使用指南](https://github.com/LIghtJUNction/ssmcp-orca)

需要 Orca 1.4.276 或更新版本：

1. 在 Orca 社区插件目录搜索 SSMCP；如需从 Git 安装，请复制[插件最新正式版](https://github.com/LIghtJUNction/ssmcp-orca/releases/latest)的标签，打开 **Settings → Plugins → Add plugin → From a Git URL**，将下方的 `RELEASE_TAG` 替换为该标签：

   ```text
   https://github.com/LIghtJUNction/ssmcp-orca.git#RELEASE_TAG
   ```
2. 确认插件声明的 Streamable HTTP MCP 服务。在 **Settings → MCP servers → From plugins** 找到 SSMCP，完成 OAuth 登录，并选择允许访问的智能体和工作区。
3. 使用 [SSMCP 配置向导](#首次登录与配置) 发布你愿意共享的资源。新建 Orca 智能体会话，让它通过 `ls /_users` 查看已授权设备。

v0.2.x 采用 `trusted-worker` 运行模式，内置 `ssmcp` 与 `ssmcp-api` 双中继并支持可配置多中继列表、**SSMCP Relays** 侧边栏切换面板、状态栏延迟轮切与健康检查；可在侧边栏面板或 **设置 → 插件 → SSMCP** 中直接添加自建 HTTPS `/mcp` 中继。

## 安装 CLI

复制对应平台的整个命令块到终端。只安装 `ssmcp` 客户端，并显示版本。

**Linux / macOS**

```sh
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh
```

**Windows PowerShell**

```powershell
$f = "$env:TEMP\ssmcp-$([guid]::NewGuid()).ps1"; try { irm 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1' -OutFile $f -ErrorAction Stop; & $f } finally { Remove-Item -LiteralPath $f -ErrorAction SilentlyContinue }
```

**Arch Linux（AUR）**

选择下列 AUR 包之一，并执行对应命令。AUR 版本可能滞后于上游，请比较软件包版本和核心最新发布。需要最新官方构建请使用脚本或上方[下载链接](#下载与安装)。

```sh
paru -S ssmcp-bin  # AUR 预编译版本
paru -S ssmcp      # 从源码构建 AUR 打包版本
paru -S ssmcp-git  # 从 Git 构建开发版
```

如果使用 `yay`，将 `paru` 替换为 `yay` 即可。

## 首次登录与配置

**推荐安装后直接在终端运行交互向导。**

```sh
ssmcp setup --lang zh-CN
```

1. 运行 `ssmcp setup` 可在开头选择语言，回车默认英文。输入中继域名和连接名，也可以按 `alice@relay.example.com` 的格式一次填完。支持已有别名、带端口的地址和以 `/mcp` 结尾的 HTTPS 地址。
2. 确认设备名。在 Linux 或 Android 上，可选择 `bash` 等 Shell 并确认挂载路径，例如 `/bash`。默认 `skip` 跳过。**Shell 能以发布进程的身份执行任意命令，还能访问挂载目录外的文件。** 新挂载仅对所选中继生效，权限为只执行 `0100`。已有发布进程可能立即加载它。
3. 选择登录方式，核对中继和挂载清单。选 **1** 登录、保存并在当前终端发布，已有发布进程时可选 **2** 仅登录和保存。首次连接先向管理员核对 TLS 指纹，再输入 `yes`。在已登录的设备上核对设备码，或在浏览器中完成授权。发布期间保持终端打开，按 Ctrl-C 停止。
4. 复制登录后显示的 **MCP Server URL**。在 [ChatGPT 插件](https://developers.openai.com/plugins/deploy/connect-chatgpt) 中点 **+ → 添加自定义 MCP 服务器**，填写名称和描述，粘贴地址，选择 OAuth，核对权限后创建并安装。在新对话中用 `@` 选择插件。工作区须允许自定义服务器，ChatGPT 也要能访问该 HTTPS 地址。其他智能体选择 **Streamable HTTP** 并单独授权，请勿粘贴发布端令牌。
5. 让智能体用 MCP 的 `shell` 工具执行 `ls /_users`。如果设备名是 `laptop`，挂载路径是 `/bash`，可用 `exec /_users/<owner>/laptop/bash -- echo SSMCP_OK` 验证。向导会按你的实际配置打印验证命令、Codex CLI 接入命令和下次启动命令。

重复运行会复用有效授权、设备名和已有 Shell。配置相同时不重写文件，保留其他中继和配置片段。没有后台目标时会记下第一个中继，向导不会安装系统服务。可用 `ssmcp -F ./work.toml setup` 指定配置文件，或用 `ssmcp --interactive` 启动相同向导。

Windows 可在支持仅限所有者会话的中继上选择 PowerShell 或 cmd，下次需要使用提示中的命令明确启动前台终端。macOS 支持登录和发布文件、MCP 服务，原生可执行文件挂载仅支持 Linux 和 Android。[手动配置](#只读分享一个文件) · [后台运行](docs/getting-started.zh-CN.md#后台运行)

### 不停止当前连接地更新

Linux、macOS 和 Windows 原生 CLI 支持：

```sh
ssmcp update --check
ssmcp update
ssmcpd update
```

更新器验证官方发布文件，只替换对应的程序，并保留上一版本。使用 `ssmcp update --rollback` 或 `ssmcpd update --rollback` 离线恢复。运行中的进程重启后才会加载新版。Linux 用户请先[检查重启可能关闭的应用](docs/cli-management.zh-CN.md#重启-systemd-服务前)。Arch 软件包由包管理器更新；Android 模块继续通过模块管理器更新。[更新细节](docs/cli-management.zh-CN.md#原生程序更新)

## 一个聊天框，连接你授权的设备

[观看 SSMCP 介绍视频：用一个聊天框控制我所有设备（抖音）](https://www.douyin.com/video/7720101235069006521)

## SSMCP 的设计创新

**两台设备都回答“正常”，查的是哪一台？** 两台采集机都提供 `status`，也都可能返回 `OK`。值班员要查二号站。假设二号站的设备名是 `lab`，在中继的 MCP `shell` 里，三个动作可以这样写。

```text
read /_users/<owner>/lab/snapshot.txt
read /_users/<owner>/lab/station/reading
exec /_users/<owner>/lab/station/status {}
```

第一行读上次保存的文件，第二行取服务的实时读数，第三行请站点执行检查。**SSMCP 最巧妙的地方，是用一条路径同时指明设备和资源。** 两个站点可以保留各自的工具名。值班员能从请求中直接核对智能体选了哪个站，再从实验服务返回的站点标记核对答复的来源。

**这套接口之所以简洁，关键在于网关只管挂载。** 只想分享快照时，一行挂载配置就够了，无须为文件另写 MCP 服务。采集程序和判断规则仍留在现场。智能体用一个 MCP 入口，已有的 Linux 脚本还能通过 [mcpfs](docs/mcpfs.zh-CN.md) 从本地目录读同一份文件。[设备路由源码](src/tunnel/server/hosts/routing.rs) · [权限检查源码](src/proxy/filesystem.rs)

**同一个内存核心，两个并行出口。** 发布端由 `config.toml` 与 `config.d/*.toml`（含已启用插件）构造唯一的 `PublisherProxy`，再同时供给远端 HTTPS 隧道与可选的本机 Linux `mcpfs` FUSE 挂载。远端发布并不依赖 FUSE，`mcpfs` 只是同一棵实时文件树的本机投影，而非发布上游：

```text
config.toml + config.d/*.toml
             │
             ▼
      PublisherProxy
        ├── tunnel::Client ──▶ HTTPS tunnel ──▶ ssmcpd ──▶ MCP shell
        └── mcpfs::Service ──▶ Linux FUSE   ──▶ ~/MCP (optional)
```

[发布端装配源码](src/client.rs) · [共享代理核心](src/proxy.rs) · [本地/远端 mcpfs](src/client/mcpfs.rs)

[![收录于 Origin Tech](https://origintech.live/badge.svg)](https://origintech.live/products/ssmcp)

<a href="docs/file-transfer.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-transfer.gif" alt="电脑上的 beat.wav 通过中继传到手机，电脑保留原文件。点击查看传输和断点续传示例。" width="100%" /></a>

AI 可以[在设备之间复制文件](#在设备之间复制文件)并核对结果。中继负责授权，同一私有 IPv4 子网内的设备优先尝试经过认证的局域网直传。连接失败时，中继接着传输剩余数据。[命令行自动选路](docs/routing.md) · [分享给别人](docs/access.md)

<a name="配置参考"></a>

## 只读分享一个文件

<a href="examples/quickstart.toml"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-mount.gif" alt="本地 note.txt 映射成只读的 /hello.txt，权限是 0400。点击查看另一份包含多个挂载点的示例。" width="100%" /></a>

先在电脑上建一个空文件夹，在里面新建 `note.txt`，写入 `Hello, SSMCP!`。再把下面的内容保存到同一目录下的 `config.toml`。

```toml
prefix = "${HOSTNAME}"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
```

`${HOSTNAME}` 在发布时解析当前机器的主机名。通用或无效主机名（如 `localhost`）使用本地持久保存的随机别名；也可显式填写设备名。左边的 `/hello.txt` 从本设备的虚拟挂载根目录开始：设备名为 `laptop` 时，默认访问路径是 `/_users/<owner>/laptop/hello.txt`，协商启用只读 FHS 视图后为 `/mnt/laptop/hello.txt`。配置键只写设备内路径，不要写设备名或消费者前缀。`source` 指向配置文件旁边的原文件，`0400` 只允许读取。要换文件，改 `source` 即可。

在终端里进入这个文件夹，先离线试读。

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
```

看到 `Hello, SSMCP!` 就说明配置生效了。`-F` 只为本次命令指定配置文件。运行 `ssmcp config path` 查看默认配置位置，通常是 `~/.config/ssmcp/config.toml`。移动配置文件时，把 `note.txt` 一起移到同一目录，或将 `source` 改为绝对路径。

[挂载目录与 MCP 工具](docs/getting-started.zh-CN.md#添加文件目录与-mcp-连接) · [拆分配置](docs/configuration.d.md) · [文件权限](docs/filesystem.zh-CN.md) · [完整配置参考](README.ai.md#configuration-reference)

### 从命令行管理挂载和资源

直接查看及修改持久配置，无需手工编辑：

```sh
ssmcp mount list
ssmcp mount add /notes /path/to/notes --mode 0500
ssmcp mount set /notes --mode 0700
ssmcp resource list
ssmcp resource ls /notes
ssmcp mount remove /notes
```

新增前请替换为实际目录。管理命令只编辑 TOML；运行中的发布端可能按原有
监听机制重载。主机范围、配置片段、权限模式和资源声明见
[挂载和资源管理](docs/cli-management.zh-CN.md#管理挂载和资源)。

## 让 AI 读到这个文件

<a href="docs/getting-started.zh-CN.md#从-mcp-客户端读取已发布的树"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-read.gif" alt="AI 读取 /_users/<owner>/laptop/hello.txt，收到文件内容。点击查看 MCP 接入示例。" width="100%" /></a>

把 `alice` 换成你的连接名，把下列示例里的 `mcp.example.com` 都换成中继域名。在刚才的目录运行下面的命令。

```sh
ssmcp -F ./config.toml alice@mcp.example.com
```

1. 首次连接时，向中继管理员核对服务器指纹，确认一致后输入 `yes`。按终端提示完成授权，保持终端运行。
2. 在 AI 客户端添加 Streamable HTTP 类型的 MCP 服务，地址填 `https://mcp.example.com/mcp`，再授权它访问这个设备。
3. 让 AI 在中继的 MCP `shell` 中运行 `ls /_users`，查看当前可见的设备。如果找不到设备，先确认发布命令仍在运行。
4. 把 `laptop` 换成实际设备名。用 `ls /_users/laptop` 查看挂载点，再运行 `read /_users/<owner>/laptop/hello.txt`。收到 `Hello, SSMCP!` 才能确认 AI 读到了这个文件。

## 让多个 Agent 协作

在中继的根目录会话中运行 `agent whoami` 查看自己的收件地址。用 `agent list` 查找同一账号、同一中继上的其他 Agent。将示例中的地址换成对方的完整地址，运行 `agent send {"to":"ag-0123456789abcdef0123456789abcdef","text":"Ready"}`。对方下次调用 SSMCP 工具时，结果会附上这条消息。[身份与投递规则](SKILLS.md#coordinate-agents)

## 在设备之间复制文件

电脑保持在线，用同一账号把第二台设备连到同一中继。两端都要使用原生文件系统挂载，源文件要可读，目标目录要可写。Android 服务扩展的配置模板将 `shared` 挂载到 `/files`。

在中继的 MCP 根 `shell` 中用 `ls /_users/my-phone` 查看目标设备的挂载点。请按实际设备名和挂载路径替换示例中的名称，选择尚未使用的目标文件名，再把第二条命令中的 `ID` 换成第一条返回的任务编号。

```text
transfer /_users/<owner>/laptop/hello.txt /_users/<owner>/my-phone/files/hello.txt
transfer status ID
```

最终回执的 `transport` 字段显示传输方式，`lan`、`mixed` 和 `relay` 分别表示全程直传、部分直传和全程中继。`lan_bytes` 是直传字节数。

收到任务编号只说明请求已受理。每次运行 `transfer status ID` 只会显示当时的状态。只要状态仍为 `preparing`、`running` 或 `cancelling`，就稍等片刻再查一次。

- 如果状态为 `paused`，请[查看是否已安排自动重试，或手动续传](docs/file-transfer.md#resume-or-cancel-a-device-copy)。
- 如果状态为 `failed`，请先[根据报错解决问题](docs/file-transfer.md#copy-between-connected-devices)，再重新发起复制。`cancelled` 表示任务已取消，文件未发布。
- 即使进度达到 100%，也可能只写入了临时文件。只有 `complete` 才能确认目标端已核对文件大小和 SHA-256，并将文件写入目标路径。如果目标可读，可用 `read /_users/<owner>/my-phone/files/hello.txt` 核对内容。

## 停止或重新开始共享

按 `Ctrl+C` 停止前台共享。要准备无人值守发布，接着在同一目录运行以下命令。

```sh
ssmcp -F ./config.toml login alice@mcp.example.com
ssmcp -F ./config.toml --background alice@mcp.example.com
```

`login` 只保存授权，随后退出，不开始共享。`--background` 复用已保存的服务器信任和授权，不再交互询问，进程仍占用当前终端。要自动启动，按下方服务说明配置，并使用相同的配置文件、操作系统账号和状态目录。

[后台运行](docs/getting-started.zh-CN.md#后台运行) · [登录与退出](docs/cli-management.zh-CN.md) · [Android 使用指南](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md) · [《共振》短片](https://github.com/LIghtJUNction/ssmcp/releases/tag/promo-resonance-2026-12-10) · [MIT](LICENSE)

## 深入探索

按主题查阅 SSMCP 的架构说明、协议规范与关键源码入口：

| 主题 | 文档与规范 | 核心源码入口 |
| --- | --- | --- |
| **入门与 CLI 管理** | [入门指南](docs/getting-started.zh-CN.md) · [CLI 与配置管理](docs/cli-management.zh-CN.md) · [模块化 `.d/` 配置](docs/configuration.d.md) | [src/config.rs](src/config.rs) · [src/client.rs](src/client.rs) |
| **统一文件树与 mcpfs** | [文件系统与权限](docs/filesystem.zh-CN.md) · [本地与远端 mcpfs 挂载](docs/mcpfs.zh-CN.md) | [src/proxy.rs](src/proxy.rs) · [src/client/mcpfs.rs](src/client/mcpfs.rs) |
| **插件与扩展规范** | [发布端插件与清单规范](docs/plugins.zh-CN.md) · [服务端 `wasmcp` 插件](docs/wasmcp-plugins.zh-CN.md) · [WIT 接口定义](wit/wasmcp/world.wit) | [src/config/plugin.rs](src/config/plugin.rs) · [plugins/registry.json](plugins/registry.json) |
| **文件传输、选路与网络** | [跨设备传输与续传](docs/file-transfer.md) · [命令行自动选路](docs/routing.md) · [Network Fabric](docs/network-fabric.zh-CN.md) | [src/proxy/transfer.rs](src/proxy/transfer.rs) |
| **权限与多账号授权** | [共享与访问控制](docs/access.md) · [工作负载授权（WAG）](docs/workload-authorization.md) | [src/tunnel/server/hosts/routing.rs](src/tunnel/server/hosts/routing.rs) |
| **AI 代理参考手册** | [AI 与中继运维参考](README.ai.md) · [完整命令与恢复手册](SKILLS.md) | [examples/modular.toml](examples/modular.toml) |

## 作者推荐

- [DMIT](https://www.dmit.io/)：作者推荐的自托管中继服务商。DMIT 提供多个地区的 Linux VPS 和网络优化线路，可按设备所在地区选择机房和线路，用来部署 `ssmcpd`。
- [ClouDNS](https://www.cloudns.net/managed-dns/)：推荐用于自托管 SSMCP 中继域名的托管 DNS 服务，支持主 DNS 和辅助 DNS 等选项。
- [LayerFS](https://github.com/Ephemeral-AI-Lab/layerfs)：面向多智能体并行工作的文件系统。每个智能体共享同一份历史，不用复制底层文件就有自己的可写工作区，并可保存检查点、分支、回退或合并。
- [p2mcp](https://github.com/LIghtJUNction/p2mcp)：通过 MCP 把外部 AI 接入 Codex、Claude Code 等编程工具。
- [Awesome MCP List](https://github.com/MobinX/awesome-mcp-list)：按类别整理的 MCP 服务器精选清单。
- [wasmcp](https://github.com/wasmcp/wasmcp)：用 WebAssembly 组件搭建 MCP 服务器。`ssmcpd` 已原生支持通过 `[[tools.wasm]]` 与 `--inspect-wasm` 在沙箱中托管[服务端 `wasmcp` 元工具插件](docs/wasmcp-plugins.zh-CN.md)；也可在本机运行 wasmcp 并将其 `/mcp` 端点[挂载为 `streamable-http` 资源](README.ai.md#configuration-reference)。
- [ssmcp-win](https://github.com/LIghtJUNction/ssmcp-win)：SSMCP 的 Windows 桌面客户端，用于发布本机资源。
- [ssmcp-worker](https://github.com/LIghtJUNction/ssmcp-worker)：可在 Cloudflare Workers 上自行部署的 SSMCP 私有中继。
- [Android MCP](https://github.com/LIghtJUNction/android-mcp)：通过用户授权的插件将手机操作接入 MCP，支持在副屏操作已授权的应用。

## Web 账户与通行密钥

中继 Web 管理端（`/account/admin`）支持一次性邮箱 Magic Link 登录（通过 `GET /auth/email/callback` -> `POST /auth/email/consume` 防预取确认，Resend 投递含配置去空白校验、8s 超时保护与 SHA-256 `Idempotency-Key`），并与 OAuth 及通行密钥（Passkey）绑定共存。
