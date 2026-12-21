# SSMCP

<img src="website/ssmcp-logo.svg" alt="SSMCP 产品标志" width="88" height="88">

<!-- readmeter:views -->
![README](https://github.com/LIghtJUNction/gh-readmeter/releases/download/portfolio-readmeters/repo-1459020791.gif)![README views (estimated)](https://img.shields.io/github/downloads/LIghtJUNction/gh-readmeter/portfolio-readmeters/repo-1459020791.gif.svg?label=README+%E6%9F%A5%E7%9C%8B%E6%AC%A1%E6%95%B0%EF%BC%88%E4%BC%B0%E7%AE%97%EF%BC%89&style=flat-square&labelColor=24292f&color=087f70&displayAssetName=false)
<!-- /readmeter:views -->

[English](README.md) · **简体中文** · [CLI 安装](#安装-cli) · [下载](#下载与安装) · [交互配置](#首次登录与配置) · [给 AI 的操作手册](README.ai.md) · [复现实验](#复现实验)

**SSMCP（Secure Sharing MCP）是可自建的模型上下文协议（MCP）网关和命令行客户端。** AI 客户端通过一个地址访问你在不同设备上指定的文件、命令和本地 MCP 服务。[快速入门](https://ssmcp.lmm.best/guide/zh)

*SSMCP Shares Mounted Capabilities with Permission.* 只共享你挂载并授权的能力。

通过 SSMCP，你可以从手机查看项目、在设备之间传文件，或通过 [p2mcp](https://github.com/LIghtJUNction/p2mcp) 继续电脑上的 Codex 或 Claude Code 会话。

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

## 首次登录与配置

**推荐安装后直接在终端运行交互向导。**

```sh
ssmcp setup --lang zh-CN
```

1. 运行 `ssmcp setup` 可在开头选择语言，回车默认英文。输入中继域名和连接名，也可以按 `alice@relay.example.com` 的格式一次填完。支持已有别名、带端口的地址和以 `/mcp` 结尾的 HTTPS 地址。
2. 确认设备名。在 Linux 或 Android 上，可选择 `bash` 等 Shell 并确认挂载路径，例如 `/bash`。默认 `skip` 跳过。**Shell 能以发布进程的身份执行任意命令，还能访问挂载目录外的文件。** 新挂载仅对所选中继生效，权限为只执行 `0100`。已有发布进程可能立即加载它。
3. 选择登录方式，核对中继和挂载清单。选 **1** 登录、保存并在当前终端发布，已有发布进程时可选 **2** 仅登录和保存。首次连接先向管理员核对 TLS 指纹，再输入 `yes`。在已登录的设备上核对设备码，或在浏览器中完成授权。发布期间保持终端打开，按 Ctrl-C 停止。
4. 复制登录后显示的 **MCP Server URL**。在 [ChatGPT 插件](https://developers.openai.com/plugins/deploy/connect-chatgpt) 中点 **+ → 添加自定义 MCP 服务器**，填写名称和描述，粘贴地址，选择 OAuth，核对权限后创建并安装。在新对话中用 `@` 选择插件。工作区须允许自定义服务器，ChatGPT 也要能访问该 HTTPS 地址。其他智能体选择 **Streamable HTTP** 并单独授权，请勿粘贴发布端令牌。
5. 让智能体用 MCP 的 `shell` 工具执行 `ls /_hosts`。如果设备名是 `laptop`，挂载路径是 `/bash`，可用 `exec /_hosts/laptop/bash -- echo SSMCP_OK` 验证。向导会按你的实际配置打印验证命令、Codex CLI 接入命令和下次启动命令。

重复运行会复用有效授权、设备名和已有 Shell。配置相同时不重写文件，保留其他中继和配置片段。没有后台目标时会记下第一个中继，向导不会安装系统服务。可用 `ssmcp -F ./work.toml setup` 指定配置文件，或用 `ssmcp --interactive` 启动相同向导。

Windows 可在支持仅限所有者会话的中继上选择 PowerShell 或 cmd，下次需要使用提示中的命令明确启动前台终端。macOS 支持登录和发布文件、MCP 服务，原生可执行文件挂载仅支持 Linux 和 Android。[手动配置](#只读分享一个文件) · [后台运行](docs/getting-started.zh-CN.md)

### 不停止当前连接地更新

从 v0.29.2 开始，Linux、macOS 和 Windows 原生 CLI 支持：

```sh
ssmcp update --check
ssmcp update
ssmcpd update
```

更新器验证官方发布文件，只替换对应的程序，并保留上一版本。使用 `ssmcp update --rollback` 或 `ssmcpd update --rollback` 离线恢复。运行中的进程保留旧映像，稍后再重启以启用新版。Arch 软件包由包管理器更新；Android 模块继续通过模块管理器更新。[更新细节](docs/cli-management.zh-CN.md#原生程序更新)

## 一个聊天框，连接你授权的设备

[观看 SSMCP 介绍视频：用一个聊天框控制我所有设备（抖音）](https://www.douyin.com/video/7720101235069006521)

## SSMCP 的设计创新

**两台设备都回答“正常”，查的是哪一台？** 两台采集机都提供 `status`，也都可能返回 `OK`。值班员要查二号站。假设二号站的设备名是 `lab`，在中继的 MCP `shell` 里，三个动作可以这样写。

```text
read /_hosts/lab/snapshot.txt
read /_hosts/lab/station/reading
exec /_hosts/lab/station/status {}
```

第一行读上次保存的文件，第二行取服务的实时读数，第三行请站点执行检查。**SSMCP 最巧妙的地方，是用一条路径同时指明设备和资源。** 两个站点可以保留各自的工具名。值班员能从请求中直接核对智能体选了哪个站，再从实验服务返回的站点标记核对答复的来源。

**这套接口之所以简洁，关键在于网关只管挂载。** 只想分享快照时，一行挂载配置就够了，无须为文件另写 MCP 服务。采集程序和判断规则仍留在现场。智能体用一个 MCP 入口，已有的 Linux 脚本还能通过 [mcpfs](docs/mcpfs.zh-CN.md) 从本地目录读同一份文件。[设备路由源码](src/tunnel/server/hosts/routing.rs) · [权限检查源码](src/proxy/filesystem.rs) · [复现实验](#复现实验)

[![收录于 Origin Tech](https://origintech.live/badge.svg)](https://origintech.live/products/ssmcp)

<a href="docs/file-transfer.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-transfer.gif" alt="电脑上的 beat.wav 通过中继传到手机，电脑保留原文件。点击查看传输和断点续传示例。" width="100%" /></a>

AI 可以[在设备之间复制文件](#在设备之间复制文件)并核对结果。中继负责授权，同一私有 IPv4 子网内的设备优先尝试经过认证的局域网直传。连接失败时，中继接着传输剩余数据。[命令行自动选路](docs/routing.md) · [分享给别人](docs/access.md)

## 下载与安装

<a href="docs/getting-started.zh-CN.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-packages.gif" alt="Android 选 APK，Windows 图形版选 ZIP，Linux 和 macOS 用 install.sh。点击查看分平台安装步骤。" width="100%" /></a>

| 你想做什么 | 选这个 |
| --- | --- |
| Android 9+ 管理设备 | [下载 0.2.12 APK](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.30.0/ssmcp-android.apk)，首次登录前选择运行方式。 |
| Android 首次启动 | 普通模式安装 [CLI 服务扩展](apps/ssmcp-android/README.md#本机服务)，或授权 Root 并识别已刷入的 [Magisk 或 KernelSU 模块](packaging/magisk/README.md)。 |
| Windows 图形版 | [下载 x64 版](https://github.com/LIghtJUNction/ssmcp-win/releases/latest)，完整解压 ZIP，运行 `SSMCP.exe`。 |
| Windows 命令行 | x64 和 ARM64 都可按 [PowerShell 安装步骤](docs/getting-started.zh-CN.md#windows-powershell) 运行 `install.ps1`。 |
| Linux / macOS | 运行上方的 CLI 安装命令，脚本自动选择 x86_64 或 ARM64。Arch 用户也可以运行 `paru -S ssmcp-bin`。 |

运行上方的 [CLI 安装命令](#安装-cli)。

Linux 需要内核 5.8+ 和 glibc 2.35+，macOS 需要 12+。新终端找不到 `ssmcp` 时，把 `export PATH="$HOME/.local/bin:$PATH"` 加入 `~/.bashrc` 或 `~/.zshrc`。

安装脚本只装客户端 `ssmcp`，不安装或启动后台服务。中继负责连接你的设备和 AI，已有地址就可以直接用。想自建中继，可选 [Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) 或下载 [包含服务端 `ssmcpd` 的压缩包](https://github.com/LIghtJUNction/ssmcp/releases/latest)，按[部署指南](README.ai.md#run-the-server)配置。

<a name="配置参考"></a>

## 只读分享一个文件

<a href="examples/quickstart.toml"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-mount.gif" alt="本地 note.txt 映射成只读的 /hello.txt，权限是 0400。点击查看另一份包含多个挂载点的示例。" width="100%" /></a>

先在电脑上建一个空文件夹，在里面新建 `note.txt`，写入 `Hello, SSMCP!`。再把下面的内容保存到同一目录下的 `config.toml`。

```toml
publisher_name = "laptop"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
```

`laptop` 是设备名。左边的 `/hello.txt` 是这台设备上的挂载路径，`source` 指向配置文件旁边的原文件，`0400` 只允许读取。要换文件，改 `source` 即可。

在终端里进入这个文件夹，先离线试读。

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
```

看到 `Hello, SSMCP!` 就说明配置生效了。`-F` 只为本次命令指定配置文件。运行 `ssmcp config path` 查看默认配置位置，通常是 `~/.config/ssmcp/config.toml`。移动配置文件时，把 `note.txt` 一起移到同一目录，或将 `source` 改为绝对路径。

[挂载目录与 MCP 工具](docs/getting-started.zh-CN.md#添加文件目录与-mcp-连接) · [拆分配置](docs/configuration.d.md) · [文件权限](docs/filesystem.zh-CN.md) · [完整配置参考](README.ai.md#configuration-reference)

## 让 AI 读到这个文件

<a href="docs/getting-started.zh-CN.md#从-mcp-客户端读取已发布的树"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-read.gif" alt="AI 读取 /_hosts/laptop/hello.txt，收到文件内容。点击查看 MCP 接入示例。" width="100%" /></a>

把 `alice` 换成你的连接名，把下列示例里的 `mcp.example.com` 都换成中继域名。在刚才的目录运行下面的命令。

```sh
ssmcp -F ./config.toml alice@mcp.example.com
```

1. 首次连接时，向中继管理员核对服务器指纹，确认一致后输入 `yes`。按终端提示完成授权，保持终端运行。
2. 在 AI 客户端添加 Streamable HTTP 类型的 MCP 服务，地址填 `https://mcp.example.com/mcp`，再授权它访问这个设备。
3. 让 AI 在中继的 MCP `shell` 中运行 `ls /_hosts`，查看当前可见的设备。如果找不到设备，先确认发布命令仍在运行。
4. 把 `laptop` 换成实际设备名。用 `ls /_hosts/laptop` 查看挂载点，再运行 `read /_hosts/laptop/hello.txt`。收到 `Hello, SSMCP!` 才能确认 AI 读到了这个文件。

## 让多个 Agent 协作

在中继的根目录会话中运行 `agent whoami` 查看自己的收件地址。用 `agent list` 查找同一账号、同一中继上的其他 Agent。将示例中的地址换成对方的完整地址，运行 `agent send {"to":"ag-0123456789abcdef0123456789abcdef","text":"Ready"}`。对方下次调用 SSMCP 工具时，结果会附上这条消息。[身份与投递规则](SKILLS.md#coordinate-agents)

## 在设备之间复制文件

电脑保持在线，用同一账号把第二台设备连到同一中继。两端都要使用原生文件系统挂载，源文件要可读，目标目录要可写。Android 服务扩展的配置模板将 `shared` 挂载到 `/files`。

在中继的 MCP 根 `shell` 中用 `ls /_hosts/my-phone` 查看目标设备的挂载点。请按实际设备名和挂载路径替换示例中的名称，选择尚未使用的目标文件名，再把第二条命令中的 `ID` 换成第一条返回的任务编号。

```text
transfer /_hosts/laptop/hello.txt /_hosts/my-phone/files/hello.txt
transfer status ID
```

最终回执的 `transport` 字段显示传输方式，`lan`、`mixed` 和 `relay` 分别表示全程直传、部分直传和全程中继。`lan_bytes` 是直传字节数。

收到任务编号只说明请求已受理。每次运行 `transfer status ID` 只会显示当时的状态。只要状态仍为 `preparing`、`running` 或 `cancelling`，就稍等片刻再查一次。

- 如果状态为 `paused`，请[查看是否已安排自动重试，或手动续传](docs/file-transfer.md#resume-or-cancel-a-device-copy)。
- 如果状态为 `failed`，请先[根据报错解决问题](docs/file-transfer.md#copy-between-connected-devices)，再重新发起复制。`cancelled` 表示任务已取消，文件未发布。
- 即使进度达到 100%，也可能只写入了临时文件。只有 `complete` 才能确认目标端已核对文件大小和 SHA-256，并将文件写入目标路径。如果目标可读，可用 `read /_hosts/my-phone/files/hello.txt` 核对内容。

## 停止或重新开始共享

按 `Ctrl+C` 停止前台共享。要准备无人值守发布，接着在同一目录运行以下命令。

```sh
ssmcp -F ./config.toml login alice@mcp.example.com
ssmcp -F ./config.toml --background alice@mcp.example.com
```

`login` 只保存授权，随后退出，不开始共享。`--background` 复用已保存的服务器信任和授权，不再交互询问，进程仍占用当前终端。要自动启动，按下方服务说明配置，并使用相同的配置文件、操作系统账号和状态目录。

[后台运行](docs/getting-started.zh-CN.md#后台运行) · [登录与退出](docs/cli-management.zh-CN.md) · [Android 使用指南](apps/ssmcp-android/README.md) · [开源论文 v1.1 + 2026-12-21 复现补充](paper/README.md) · [论文 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v1.1/ssmcp-paper.pdf) · [《共振》短片](https://github.com/LIghtJUNction/ssmcp/releases/tag/promo-resonance-2026-12-10) · [MIT](LICENSE)

## 复现实验

**验证只读挂载，既要看它拒绝了什么，也要看放开权限后能否写入。** 在同一份可写文件上，只改挂载配置中的一位数字，原来的追加请求就有了不同结果。下面三项都能在本机复查。

| 想验证什么 | 具体操作 | 可以核对的结果 |
| --- | --- | --- |
| 只读限制是否生效 | 对同一份 4 字节文件，先用 `0400`，再用 `0600` 读取并追加 | 两次都能读。第一次追加被拒，原件仍为 4 字节。第二次只追加 4 字节，原件变为 8 字节。[写入检查](src/proxy/shell.rs) |
| 配置正确时，同名工具能否选对站点 | 在两个本地模拟站点间切换，分别读文件、读资源、调工具 | [E7 原始记录](paper/mounts.json)中 180 次返回均与选定站点一致。另将 A 站文件与 B 站服务组合，三次调用都成功，来源却是 A、B、B |
| 文件相同，交班决定会不同吗 | 对 15 对相同输入，比较只查编号和同时核对编号、结论及条数这两种规则 | [E6 记录](paper/identity.json)中 15 对最终文件相同。只查编号会误确认其中 6 次，联合核对将其交给人员复核 |

挂载限制只约束这条访问路径。授权给其他程序的权限要单独检查。站点标记由实验服务生成，交班规则由调用方执行。[论文](paper/ssmcp-paper.md)对 14 项安全约束逐条列出依据，其中 10 项已实现，3 项部分落实，1 项仍属拟议。[查看复核记录](paper/review.md)

**第一步，复算公开数据。** 在[含复算脚本的项目源码](https://github.com/LIghtJUNction/ssmcp/tree/e872c6da8678ae509d7c54a9afed4237cd96ad56)根目录运行。只用 Python 3.11 或更高版本的标准库，无需登录、联网或安装 SSMCP。

```sh
python3 paper/reproduce.py
```

脚本在第一行打印结果目录。新的独立批次已提交到 `paper/reproductions/2026-12-21/`，可运行 `python3 paper/check_reproduction_batch.py paper/reproductions/2026-12-21` 核验 357 条记录。`archive/` 中的 9 份 CSV 应与 [paper-v1.1 发行数据](https://github.com/LIghtJUNction/ssmcp/releases/tag/paper-v1.1)逐字节一致。脚本也会校验 E0 至 E3 的归档，重建历史环境的步骤见[分版本说明](paper/README.md#复现历史批次)。

**第二步，采集新数据。** 在 Linux x86_64 上准备 `/usr/bin/python3`，从同一项目根目录运行下面的命令。只解出 [v0.27.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.27.2) 的客户端，校验压缩包及程序摘要，保留系统已安装的版本。

```sh
(
  set -eu
  bin_dir=$(mktemp -d)
  trap 'rm -f -- "$bin_dir/cli.tar.gz" "$bin_dir/ssmcp" && rmdir -- "$bin_dir"' EXIT
  url=https://github.com/LIghtJUNction/ssmcp/releases/download/v0.27.2
  curl -fLsS "$url/ssmcp-x86_64-unknown-linux-gnu.tar.gz" -o "$bin_dir/cli.tar.gz"
  echo "3db26ce63f91cdcaefe8ff082c70237213794b6c0a29978ff9070226e6f89a10  $bin_dir/cli.tar.gz" | sha256sum -c -
  tar -xzf "$bin_dir/cli.tar.gz" -C "$bin_dir" ssmcp
  python3 paper/reproduce.py --ssmcp "$bin_dir/ssmcp" --batches 5
)
```

E4、E5、E6 分别执行 72、60、45 次，`measured/` 中对应的 7 份表应与发行数据一致。E7 每批预热后执行 180 次，共 5 批。核对 `medians.csv` 中各批的本机耗时，查看 `controls.json` 中的权限与站点对照。计时包括进程启动，未经过中继。两项对照均单独计数。

[从空目录开始的完整步骤](paper/README.md#从空目录复现实验) · [在线读回实验](paper/README.md#在线读回两个版本) · [实例首页](https://ssmcp.lmm.best/) · [MCP 接入地址](https://ssmcp.lmm.best/mcp)

## 作者推荐

- [LayerFS](https://github.com/Ephemeral-AI-Lab/layerfs)：面向多智能体并行工作的文件系统。每个智能体共享同一份历史，不用复制底层文件就有自己的可写工作区，并可保存检查点、分支、回退或合并。
- [p2mcp](https://github.com/LIghtJUNction/p2mcp)：通过 MCP 把外部 AI 接入 Codex、Claude Code 等编程工具。
- [Awesome MCP List](https://github.com/MobinX/awesome-mcp-list)：按类别整理的 MCP 服务器精选清单。
- [wasmcp](https://github.com/wasmcp/wasmcp)：用 WebAssembly 组件搭建 MCP 服务器。想通过 SSMCP 分享工具，可在本机运行 wasmcp，把它的 `/mcp` 端点[挂载为 `streamable-http` 资源](README.ai.md#configuration-reference)。
- [ssmcp-win](https://github.com/LIghtJUNction/ssmcp-win)：SSMCP 的 Windows 桌面客户端，用于发布本机资源。
- [ssmcp-worker](https://github.com/LIghtJUNction/ssmcp-worker)：可在 Cloudflare Workers 上自行部署的 SSMCP 私有中继。
- [Android MCP](https://github.com/LIghtJUNction/android-mcp)：通过用户授权的插件将手机操作接入 MCP，支持在副屏操作已授权的应用。
