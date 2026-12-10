# SSMCP

<!-- github-gif-gallery:start -->

<a href="https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.mp4"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.gif" alt="SSMCP 配置变成立体挂载接口：电脑、手机和服务器上的 ssmcp 通过 HTTPS 接入 ssmcpd MCP 网关。点击打开 36 秒有声完整版。" width="100%" /></a>

<!-- github-gif-gallery:end -->

[打开或下载 36 秒有声完整版](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.mp4) · [静态海报](https://github.com/LIghtJUNction/ssmcp/releases/download/promo-config-to-infrastructure-v3/ssmcp-config-to-infrastructure-v3.png) · [制作源码](docs/promo/config-to-infrastructure-v3/)

SSMCP 用来挂载和转发 MCP 服务，提供两个独立命令。

- `ssmcp` 读取本机资源，并直接通过 HTTPS 发布到目标机器。
- `ssmcpd` 在接收端独立运行，验证发布端和 MCP 客户端的令牌，接收挂载并转发请求。

独立项目 **Meter** 为本文的部署提供 GitHub 登录、账号和 OAuth 授权，商业部署还可使用它处理 Waffo 订单与流量额度。[接收端与 OAuth 部署指南](docs/commercial.md)

[English](README.md) · 简体中文

挂载支持只读参数；托管账号可以按 Linux 风格权限共享文件、目录和 MCP，并设置口令锁。需要人确认或输入口令时，服务器返回本站链接。参见[用户资源、访问权限与人工确认](docs/access.md)。

**想让你的 AI 控制你电脑上的 Codex 或 Claude Code 吗？** 使用 [p2mcp](https://github.com/LIghtJUNction/p2mcp) 吧！通过 `p2mcp wrap codex` 或 `p2mcp wrap claude` 启动本地 harness，再通过 SSMCP 接入你的 AI。

## 本地 MCP 文件系统（Linux）

添加 `[mcpfs]`，设置 `directory = "~/MCP"`，即可在继续 HTTPS 转发的同时，把 MCP 工具、资源和技能挂载到本地目录。多个后台目标通过 `target` 明确选择主机别名。文件系统与工具执行助手内置于 SSMCP，系统提供 FUSE 3 和 Bash。详见[配置与使用](docs/mcpfs.zh-CN.md)。

## 为 Agent 工作负载授权

Meter 与 SSMCP 支持 Workload Authorization Grant（WAG）互联网草案 -02。管理员登记可信工作负载身份提供方后，动态创建的 Agent 可用签名断言换取短期 MCP 访问令牌，无需逐个注册 OAuth 客户端。每个工作负载保留独立身份和会话；设备、路径、操作权限与既有资源规则共同执行，后续请求重新检查当前策略。

此功能默认关闭，需要同时更新 Meter 和接收端，并明确配置发行者与租户信任。参见[工作负载授权接入指南](docs/workload-authorization.md)。

## 传输大文件

ChatGPT 也可通过独立的根 MCP 工具 `receive_file` 发送会话或 Library 中已选择的文件。SSMCP 接收端主动下载平台提供的 HTTPS 文件引用，再投递到已授权的设备挂载目录，无需模型沙箱直连或设备端口映射。此工具需要两端均升级到 v0.17.0。

在根 MCP shell 中调用 `transfer 源路径 目标路径`，即可在自己已连接的设备之间复制已挂载的文件。接收端复用现有设备连接流式传输，并立即返回后台任务编号；用 `transfer status ID` 查看结果，中断后用 `transfer resume ID` 继续。目标文件通过长度和 SHA-256 校验后才会正式出现，默认保护已有文件。

文件位于 HTTP 客户端所在机器时，仍可用 `upload` 或 `download` 申请短期 HTTPS 链接。两种方式均支持最大 8 GiB 的单文件，并继续检查原始授权和文件访问权限。

[配置、传输与恢复示例](docs/file-transfer.md)

## 安装客户端

Linux 和 macOS：

```sh
curl -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
ssmcp --version
```

Windows PowerShell：

```powershell
& ([scriptblock]::Create((irm 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1')))
ssmcp --version
```

| 系统 | 发布包架构 | 默认安装目录 |
| --- | --- | --- |
| Linux，glibc 2.35+ | x86_64、ARM64 | `~/.local/bin` |
| macOS | Intel、Apple Silicon | `~/.local/bin` |
| Windows | x86_64、ARM64 | `%LOCALAPPDATA%\ssmcp\bin` |

安装器校验压缩包后安装客户端。[GitHub Releases](https://github.com/LIghtJUNction/ssmcp/releases/latest) 同时提供接收端程序。Arch 用户可选择 AUR 源码包 `ssmcp` 或官方预编译包 `ssmcp-bin`；Android 使用 [Magisk 模块](packaging/magisk/README.md)。

**首次连接：**按照 [Linux、macOS、Windows 入门教程](docs/getting-started.zh-CN.md)，用同一份[示例配置](examples/quickstart.toml)发布本地文件和目录，再通过 MCP 读回。教程包含固定版本安装、源码构建、路径规则、后台运行和升级。[平台验证记录](docs/platforms.md)说明原生测试范围。

## 命令行行为

`ssmcp --help`（`-h`）和 `ssmcp --version`（`-V`）把结果写到标准输出，成功退出，不读取配置文件。这两个选项也可以放在 `-F FILE` 后面；指定文件不存在或 TOML 格式错误时，仍可查看帮助和版本。

```sh
ssmcp -F path/to/config.toml --help
ssmcp -F path/to/config.toml --version
```

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功，包括查看帮助和版本。 |
| `2` | 命令行用法错误，例如未知选项或缺少参数。 |
| `1` | 配置、输入数据或运行时失败。 |

SSMCP 先检查命令行格式，再加载配置。用法错误和运行诊断写到标准错误。`ssmcp config` 的查询、增删改、扫描和校验结果使用 JSON；`config path` 输出路径，`config generate` 输出 TOML。原有 `config save` 成功时没有标准输出，编辑器输入约定见[配置 JSON 输入](docs/getting-started.zh-CN.md#用-json-更新配置)。

## 登录与配置速查

`login` 保存授权后返回终端；原有 `ssmcp 用户名@服务器` 继续负责登录并发布。`auth list` 查看本机的登录记录与退出历史，`logout` 清除指定记录的本地凭据。

```sh
ssmcp login your-name@mcp.example.com
ssmcp auth list
ssmcp config set publisher_name laptop --string
ssmcp config scan
ssmcp config generate --source codex --output ./candidate.toml
ssmcp -F ./candidate.toml config validate
ssmcp logout your-name@mcp.example.com
```

配置增删改、`.d` 来源定位、按 ID 退出、JSON 输出和候选配置的启用方式见[登录、退出与原子化配置命令](docs/cli-management.zh-CN.md)。扫描只读本地来源；生成只写文件引用，默认 `mount = false`，需要自动挂载时明确添加 `--mount`。

## 配置参考

可将模块配置放入 `config.toml` 旁的 `config.d/*.toml`；`-F` 指定的文件使用同名 `.d` 目录。运行 `ssmcp --check-config` 检查组合配置。加载顺序、冲突规则和重载方式见[模块化配置](docs/configuration.d.md)，完整示例见 [modular.toml](examples/modular.toml)。

Linux/macOS 的默认配置是 `~/.config/ssmcp/config.toml`，Windows 是 `%USERPROFILE%\.config\ssmcp\config.toml`。`XDG_CONFIG_HOME` 可覆盖配置根目录，`ssmcp -F FILE` 可明确指定文件。下面的 HTTP 示例使用本机 4100 端口上的 MCP 服务。

```toml
# 取消一整块注释即可按前缀挂载已有的服务器，路径和前缀都可以自行修改。
#
# Codex → /mcp/codex/…
# [[imports]]
# path = "~/.codex/config.toml"
# prefix = "/codex"
# mount = true
#
# Claude Code → /mcp/claude/…
# [[imports]]
# path = "~/.claude.json"
# prefix = "/claude"
# mount = true
#
# Pi → /mcp/pi/…
# [[imports]]
# path = "~/.pi/agent/mcp.json"
# prefix = "/pi"
# mount = true
#
# Pi MCP Adapter → /mcp/pi-adapter/…
# [[imports]]
# path = "~/.pi/agent/mcp-adapter.json"
# prefix = "/pi-adapter"
# mount = true
#
# Gemini CLI → /mcp/gemini/…
# [[imports]]
# path = "~/.gemini/settings.json"
# prefix = "/gemini"
# mount = true
#
# Cursor → /mcp/cursor/…
# [[imports]]
# path = "~/.cursor/mcp.json"
# prefix = "/cursor"
# mount = true
#
# Shared MCP → /mcp/shared/…
# [[imports]]
# path = "~/.config/mcp/mcp.json"
# prefix = "/shared"
# mount = true

# 定义本机的 HTTP MCP 服务，资源名为 /local/notes。
[resources."/local/notes"]
url = "http://127.0.0.1:4100/mcp"

# 也可以定义 stdio 服务，首次 MCP 初始化才会启动进程。
# [resources."/local/tools"]
# command = "python3"
# args = ["notes_server.py"]
# cwd = "./tools"

# 左边是接收端账号 MCP 根下的路径，/notes 的访问地址是 /mcp/notes。
# 右边引用发布机器的资源，格式为 resource:<资源名>。
# 左边写 "/" 可以直接挂到 /mcp。
[mounts]
"/notes" = "resource:/local/notes"
# "/codex-notes" = "resource:/codex/notes"
# 取消注释即可把已安装的命令行工具发布到 /mcp/bin/!<名称>。
# "/bin/!zrun" = "!zrun" # Execute shell commands efficiently.
# "/bin/!bash" = "!bash"
# "/bin/!zsh" = "!zsh"
# "/bin/!ssh" = "!ssh"
# "/bin/!python3" = "!python3"
# "/bin/!system-python" = "!/usr/bin/python3"
# 把本地技能目录发布到 /mcp/skills/$skill_a。
# "/skills/$skill_a" = "~/.agents/skills/skill_a"
# 把目录里的所有技能发布到 /mcp/skills/$$skills_a/<名称>。
# "/skills/$$skills_a/" = "~/.agents/skills"

# 原生挂载发布端的文件或文件夹。
# "/files/notes.txt" = "file:~/Documents/notes.txt"
# "/files/project" = "dir:~/Documents/project"
```

直接运行 `ssmcp 连接名@mcp.example.com`，首次连接时先核实服务器身份，再在浏览器授权；命令会保存授权并自动继续发布。挂载资源所需的环境变量放在发布端的 `ssmcp.env`。

发布会话在线时，在支持 OAuth 的 MCP 客户端添加 `https://mcp.example.com/mcp/notes`，并用同一个账号授权。

连接成功后会显示发布机器的主机名、接收地址和各类型的挂载数量。

```text
laptop -> https://mcp.example.com/mcp (your-name) | MCP 1 · Meta MCP 1 · Skill 0 · Skills 0 · CLI2MCP 0
```

旧配置里的 `"/local/notes"` 也可以继续使用。

导入和定义只登记资源。比如 Codex 中叫 `notes` 的服务，使用前缀 `/codex` 后，资源名是 `/codex/notes`。在 `[mounts]` 或主机的 `mounts` 里引用它，才会提供相应的 MCP 访问路径。

导入支持 TOML 的 `mcp_servers` 表，以及 JSON 的 `mcpServers` 和 `servers` 对象。相对导入路径以 SSMCP 配置文件为基准。相同资源名按导入顺序取最后一份，手写资源优先。同一目标下，配置中首先声明的挂载占用路径。后续重复挂载会被跳过，日志会列出双方来源。路径末尾有无斜杠视为同一路径。

设置 `mount = true` 后，导入的服务按名字挂到指定前缀下。SSMCP 启动时只读配置登记，首次访问时才加载传输。stdio 会话空闲五分钟后自动回收进程，即使事件流仍然打开。回环 HTTP 服务由上游自行管理。

挂载值以 `!` 开头时，SSMCP 在发布端执行对应的命令行程序。程序名从发布端的 `PATH` 查找，`!./bin/formatter` 这类相对路径以 SSMCP 配置目录为基准。每个 CLI 挂载提供一个工具，接收可选的字符串数组 `args`，返回标准输出、标准错误和退出码。例如，调用 `zrun` 可传入 `{"args":["run","printf hello"]}`。

挂载路径的最后一段以 `$` 开头时，右边填写发布端的技能目录。支持绝对路径、相对配置文件的路径，以及以发布账号家目录为基准的 `~/` 路径。`read` 工具默认读取 `SKILL.md`，也可以通过相对 `path` 读取目录中的其他文本文件。

最后一段以 `$$` 开头时，挂载的是一个 Meta 目录。发布端启动时，自动将含有 `SKILL.md` 的非隐藏直属子目录按目录名挂载。发现的技能按批量挂载声明的位置占用各自路径。

## 定义资源和环境变量

| 传输 | 配置 |
| --- | --- |
| `stdio` | 用 `command` 指定程序，`args` 传参数，`cwd` 指定工作目录。用 `env` 设置子进程的变量，或用 `env_vars` 按名字传递已有变量。 |
| `streamable-http` | 用 `url` 指定回环地址。用 `headers` 配请求头，或用 `env_http_headers` 把环境变量映射到请求头。上游需要 Bearer 令牌时，可用 `bearer_token_env_var` 或 `bearer_token_file`。 |

首次访问时才准备传输。stdio 在 MCP 初始化时启动子进程。Streamable HTTP 连接独立运行的上游，也转发其 SSE 流。手写资源的相对路径和工作目录以当前 TOML 文件为基准，导入资源则以原配置文件为基准。

| 启动方式 | 环境变量文件 |
| --- | --- |
| 普通前台启动或用户级服务 | `$XDG_CONFIG_HOME/ssmcp/ssmcp.env`，默认是 `~/.config/ssmcp/ssmcp.env` |
| 前台使用 `-F FILE` | `FILE` 同目录的 `ssmcp.env` |
| 系统级服务 | `/etc/ssmcp/ssmcp.env` |

每行写一个 `NAME=value`，文件权限设为 `0600`。值有空格时可用引号包起来。TOML 用 `${NAME}` 引用变量，用 `${NAME:-默认值}` 为未设置的变量提供回退值。从终端启动时，已导出的变量优先于文件值。修改后重启发布端。

## 用 Meta MCP 浏览挂载

通过 OAuth 授权连接 `https://<接收端>/mcp`。根目录和嵌套挂载形成的各级目录都会自动提供内置 Meta MCP。把挂载值写成 `"meta"` 可以创建空目录。路径上已有显式资源时，使用该资源。自定义 Meta MCP 也可以作为普通资源挂载。

```toml
[mounts]
# SSMCP 自动提供 /mcp、/mcp/dev 和 /mcp/dev/tools。
"/dev/tools/notes" = "resource:/local/notes"
# 这个空目录也能通过 /mcp/dev/empty 连接。
"/dev/empty" = "meta"
```

Meta MCP 只提供 `shell` 一个工具。在 `command` 参数中传入一条命令。

先在资源树根目录执行 `read /SKILLS.md`，读取内置的只读使用说明。内容涵盖设备选择、工具调用、文件操作、上下文恢复和技能挂载，无需配置挂载，发布端离线时也可读取。`/SKILLS.md` 及其子路径保留给这份说明。

| 命令 | 用途 |
| --- | --- |
| `help` | 查看帮助。 |
| `ls [路径]` | 列出目录当前层，或查看文件信息。省略路径时列出当前目录。 |
| `read [路径]` | 读取挂载的 UTF-8 文本。 |
| `edit {"path":"/files/notes.txt","old_text":"draft","new_text":"修改后"}` | 局部修改文件中唯一匹配的文本。 |
| `write {"path":"/files/notes.txt","text":"新内容"}` | 覆盖现有文件。 |
| `create {"path":"/files/project/new.txt","text":"你好"}` | 在挂载的文件夹中创建文件，遇到同名文件时报错。 |
| `cd [路径]` | 切换目录，`cd ..` 回到上一级，`cd` 回到会话的根。 |
| `chroot <路径>` | 把目录设为会话的新根，从此以该目录为绝对路径的起点。 |
| `exec [路径]` | 选中挂载的 MCP 并返回工具定义。目标是内置 Meta 目录时直接进入，省略路径时清除选中的 MCP。 |
| `call <工具名> [JSON 对象]` | 调用当前选中的 MCP 工具。 |
| `call /挂载路径 <工具名> [JSON 对象]` | 直接调用挂载的 MCP，原样返回工具结果。 |

文件和文件夹会显示修改时间（Unix 秒）和权限。文件名含空格时可以写成 `read {"path":"/files/project/my notes.txt"}`。单个文件读写上限为 256 KiB。二进制文件读取时加 `"encoding":"base64"`，使用 `write` 或 `create` 时可用 `base64` 字段代替 `text`。`edit` 要求原文在文件中恰好出现一次，重复时请带上上下文。将 `new_text` 设为空字符串可以删除该片段。原生挂载占用整个子树，与显式挂载路径重叠时先配置的生效。若只开放读取，可以定义资源的 `type = "file"` 或 `type = "directory"`，设置 `path` 和 `read_only = true`，再通过 `resource:/...` 挂载。Meter 登录后可在「挂载资源」浏览文件夹和预览文本。

已知工具名时，可以用 `call /dev/tools/notes read_note {"id":"42"}` 一次完成调用。绝对挂载路径以当前 shell 的根为起点。每次直接调用都会打开并关闭自己的下游 MCP 会话，保持当前目录和选择不变，也不会创建 shell 上下文；客户端每次新建 MCP 会话时仍可使用。对 stdio 挂载，每次调用都会启动并结束下游进程。

需要查看工具定义或在多次调用之间保留下游会话时，先执行 `exec /dev/tools/notes`，再执行 `call read_note {"id":"42"}`。根目录、当前目录和选中的 MCP 按会话保存。账号没有发布端在线时，接收端照常验证令牌并初始化 `/mcp`，根目录仍提供内置的 `SKILLS.md`。在这个视图初始化的会话可以重新连接查看后来上线的挂载。

用 `enter /bash` 进入一层并保留当前目录与选择，再用 `exit` 返回。 `exec /bash` 会替换当前层的选择。

如果客户端每次调用都创建一个新的 MCP 会话，而你需要续接先前的选择或目录状态，可用 `exec`、`enter`、`cd` 或 `chroot` 返回的 `context`。例如执行 `enter /bash` 后，运行 `resume <context> call bash {"args":["-c","printf hello"]}`，最后用 `resume <context> exit` 返回。上下文限同一端点使用，空闲五分钟后过期。

可以直接运行 `ssmcp 用户名@服务器`，默认使用 HTTPS 443 端口，并发布全局 `[mounts]` 中的挂载。需要别名、自定义端口或主机专用挂载时，再添加主机配置。

## 服务器身份

SSMCP 在发送 HTTP 请求和发布凭据前，先验证 TLS 证书链、主机名和有效期，再核对对端证书公钥（SPKI）的 SHA-256 指纹。首次前台连接会显示准确的主机、端口和指纹。向服务器管理员核对后，输入完整的 `yes` 保存身份。之后公钥一致时自动连接；公钥变化时显示新旧指纹并阻断。使用同一公钥续签证书不会改变身份。

每个 HTTPS 主机和端口分别建立信任，包括发现流程委托的地址和中继。`--background` 和重定向输入不会批准未知服务器。Android 的 Action 菜单会显示实际观察到的身份，每个地址都需要明确选择「信任并继续」。无人值守客户端应先核实具体身份，再用与发布进程相同的系统账号和状态目录明确添加：

```sh
ssmcp trust list
ssmcp trust add mcp.example.com:443 'SHA256:VERIFIED_BASE64_FINGERPRINT'
```

把示例指纹替换为核实过的完整值。同一公钥重复添加不会改变记录，其他公钥不能覆盖已有记录。确认服务器换钥后，先执行 `ssmcp trust remove HOST:PORT 'SHA256:EXACT_OLD_FINGERPRINT'` 移除准确的旧身份，再单独批准新公钥。指纹记录不会绕过 CA、主机名或证书有效期检查；已保存的 OAuth 凭据也不能证明服务器公钥身份。

记录位于 `$XDG_STATE_HOME/ssmcp/known_servers.json`，Linux/macOS 默认是 `~/.local/state/ssmcp/known_servers.json`，Windows 默认是 `%USERPROFILE%\AppData\Local\ssmcp\known_servers.json`。Unix 文件权限为 `0600`，更新使用文件锁和原子替换。Android Action 菜单与后台发布端共用 `/data/adb/ssmcp/.local/state/ssmcp/known_servers.json`。手动管理模块信任时，设置 `XDG_STATE_HOME=/data/adb/ssmcp/.local/state`。

## 发布授权

如果中继已[接入 Meter](docs/commercial.md)，选一个可用的连接名，或使用账号页上已有的名称，直接连接：

```sh
ssmcp user@mcp.example.com
```

也可以使用已配置的别名，例如 `ssmcp work`。服务器身份受信任后，新版接收端会显示设备短码。在已登录的手机或电脑上打开终端给出的验证网址，核对短码和设备后确认，发布进程会自动继续。之后连接时会复用并刷新已保存的凭据。

运行 `ssmcp --device-code 连接名@mcp.example.com` 可明确使用设备码登录；`--browser` 选择原有本机浏览器回调。普通连接在旧版服务端使用原有授权流程。设备码需要同时更新 Meter，详见[设备码登录](docs/device-login.md)。

远端 MCP 客户端添加 HTTPS 挂载地址，再用同一个 GitHub 账号登录。以 Codex 为例：

```sh
codex mcp add notes --url https://mcp.example.com/mcp/notes
```

如果 Codex 没有自动提示授权，执行 `codex mcp login notes`。

启用 systemd 发布服务前，用运行服务的系统用户执行连接命令并在浏览器授权。连通后退出前台发布进程，后台服务会复用已保存的授权。

## 后台发布

本节介绍 Linux systemd；macOS launchd 和 Windows 任务计划程序见[多系统教程](docs/getting-started.zh-CN.md)。`--background` 要求服务器身份已受信任，并复用已保存的授权，由系统服务管理器负责持续运行进程。

Linux 用 systemd 管理发布端。AUR 的 `ssmcp` 和 `ssmcp-bin` 都包含系统级、用户级的 `ssmcp.service`，以及接收端的 `ssmcpd.service`。源码安装可用 `sudo make install-systemd`。

在发布端配置中指定一个已定义的主机别名或 `user@host`。

```toml
[background]
# 填写 [hosts] 中某台主机的别名或完整的 user@host。
target = "dev"
```

每个发布服务可选择以下运行方式。

- **用户级**适合使用当前账号的本地 MCP 服务。配置在 `$XDG_CONFIG_HOME/ssmcp/config.toml`，默认是 `~/.config/ssmcp/config.toml`。把上游所需的环境变量写进同目录的 `ssmcp.env`，权限设为 `0600`。运行 `systemctl --user enable --now ssmcp.service`。如需退出登录后继续运行，可启用 `loginctl enable-linger "$USER"`。
- **系统级**适合开机后独立运行。配置在 `/etc/ssmcp/config.toml`，环境文件在 `/etc/ssmcp/ssmcp.env`，两者可设为仅 root 可读的 `0600`。相对路径以 `/etc/ssmcp` 为基准，导入文件、CA 和 stdio 程序须允许服务账号读取或执行。服务的 HOME 为 `/var/lib/ssmcp`。运行 `sudo systemctl enable --now ssmcp.service`。

前台发布端、用户级服务和 Android 发布端在保存 TOML 配置后会自动重载挂载。发布端保留中继连接，正在处理的请求可以继续完成。未改变的挂载会保留已有 Meta MCP 和 stdio 会话；替换的资源需要重新初始化。配置加载失败时会记录错误，并继续使用上一次的挂载。

修改发布目标、端口或 CA 后需要重启。系统级服务在启动时读取 systemd 提供的受保护凭据，修改配置后需要重启。单独修改导入文件或 `ssmcp.env` 后也需要重启。环境文件每行写一条 `NAME=value`。用 `journalctl --user -u ssmcp.service -f` 或 `sudo journalctl -u ssmcp.service -f` 查看发布地址和重载日志。

配置了别名 `dev` 后，可运行 `systemctl --user start ssmcp@dev.service` 来启动模板实例。实例名会直接作为发布目标。完整地址或需要转义的别名，可先生成 unit 名。

```sh
unit=$(systemd-escape --template=ssmcp@.service 'alice@example.com')
systemctl --user start "$unit"
```

系统级对应 `sudo systemctl start "$unit"`，使用系统级配置里的别名或地址。切换同一个账号前，先停止原来的发布服务。

同一账号可以同时发布多台设备，托管服务按账号合计流量。在根 MCP 的 shell 中运行 `ls /_hosts` 查看在线设备，运行 `ls /_hosts/DEVICE` 查看设备挂载。用 `call /_hosts/DEVICE/MOUNT TOOL {}` 一次调用已知工具；这种带设备路径的直接调用需要接收端和发布端都支持。需要查看工具定义或保留选择时，用 `exec /_hosts/DEVICE/MOUNT` 选择 MCP，再将返回的上下文填入 `resume CONTEXT call TOOL {}` 调用工具。也可通过 `/mcp/_hosts/DEVICE` 直接连接设备。在设备的 `[hosts."user@server"]` 配置中设置 `publisher_name`，重启后仍使用同一路径。

Omarchy 插件支持两种作用域的状态、启停、模板实例选择、实时日志和 TOML 配置编辑。停止时也会关闭该单元的自动启动。AUR 安装后可把 `/usr/share/ssmcp/omarchy` 的内容复制到 `~/.config/omarchy/plugins/io.github.lightjunction.ssmcp/`，然后运行 `omarchy plugin enable io.github.lightjunction.ssmcp`。系统级编辑通过 Polkit 授权。自定义 unit 或 drop-in 配置的路径以 `systemctl cat ssmcp.service` 为准。

左键点击 Omarchy 的 SSMCP 图标打开挂载管理，右键打开发布服务列表。可以把 `/codex/` 等本机目录中的资源拖到接收端树上。`/dev/` 这样的别名指向 `/mcp.example.com:443/`。右键接收端目录可创建 MCP、CLI、Skill、Skills 或目录挂载。点击 **TOML** 可切换到文本编辑。 插件默认使用英文。把 Omarchy 界面语言设为简体中文后，插件也会切换。 右键左栏空白处可登记本机资源，拖到右栏后才会创建挂载。实时日志会合并重复消息并显示次数。

### 一个后台连接多个服务器

将 `target` 改为 `targets` 列表，即可由一个进程同时发布到多个接收端：

```toml
publisher_name = "my-device"

[background]
targets = ["primary", "secondary"]

[hosts."alice@first.example"]
alias = "primary"

[hosts."alice@second.example"]
alias = "secondary"
```

先分别完成每个接收端的身份确认和登录，再运行一次 `ssmcp --background` 或常规 `ssmcp.service`。每个目标单独维护授权、连接池和重试。某站首次连接失败、DNS 暂时不可用或重启时，其余站点继续工作。失败后的重试间隔从 2 秒逐步增加，最长 30 秒。

`target` 与非空 `targets` 列表只能选择一种；同一个地址与其别名也不能重复填写。目标列表和连接参数改动后需要重启，各目标的挂载仍可独立自动重载。顶层 `publisher_name` 为所有接收端设置稳定设备名，各主机内的同名字段可单独覆盖。

Android 模块首次使用手机机型生成设备名，保存到 `publisher_name`，后续保留自定义名称。状态会列出各站连接情况，区分部分连接与全部断开。

接收端会在已有 WSS 通道上复用已完成响应的 HTTP 连接。每台设备最多保留两条可复用连接，另有两条备用通道。已中断的请求不会自动重放。

## 运行服务器

在接收端用 systemd 管理 `ssmcpd`。从源码安装时，先用普通用户构建，再安装二进制和服务单元。

```sh
make build
sudo make install-built install-systemd
```

若已通过软件包把二进制装到 `/usr/bin`，而软件包还未附带服务单元，可在源码目录运行 `sudo make install-systemd PREFIX=/usr`。

把以下配置写入 `/etc/ssmcpd/tunnel.toml`，并把证书链和私钥放到配置指定的位置。

```sh
sudo mkdir -p /etc/ssmcpd
sudoedit /etc/ssmcpd/tunnel.toml
```

```toml
[server]
# MCP 请求和发布隧道共用这一个 HTTPS 监听地址。
listen = "0.0.0.0:443"
# TLS 证书链和私钥的 PEM 文件路径。
cert = "/etc/ssmcpd/fullchain.pem"
key = "/etc/ssmcpd/privkey.pem"
# 服务端签发和验证账号令牌的密钥，存放在这个环境变量中。
token_key_env = "SSMCP_TOKEN_KEY"

[meter]
listen = "127.0.0.1:18444"
key_env = "METER_INTERNAL_KEY"
public_url = "https://mcp.example.com"
```

第一次配置时生成签名密钥。systemd 从仅 root 可读的 `/etc/ssmcpd/ssmcpd.env` 加载它。下面的命令会保留已有文件。

```sh
sudo sh -c 'umask 077; set -C; key=$(openssl rand -hex 32) && printf "SSMCP_TOKEN_KEY=%s\n" "$key" > /etc/ssmcpd/ssmcpd.env'
```

启动接收端前，按 [Meter 部署指南](docs/commercial.md) 配置 OAuth，并为两个服务设置相同的 `METER_INTERNAL_KEY`。

启用并立即启动服务。

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now ssmcpd.service
systemctl status ssmcpd.service
```

用 `journalctl -u ssmcpd.service -f` 查看日志。修改服务配置或环境文件后，运行 `sudo systemctl restart ssmcpd.service` 使其生效。

### 局域网部署

局域网接收端可以用本地账号。接收机的 `$(hostname -s).local` 由系统的 mDNS 服务解析。接收端证书必须包含这个名称，客户端使用签发它的私有 CA。下面以 `workstation.local` 为例：

```toml
[server]
listen = "192.168.1.20:443"
cert = "workstation.pem"
key = "workstation.key"

[lan]
accounts_dir = "lan-accounts"
```

将 `listen` 改为接收机实际的局域网地址。省略 `public_url` 时，接收端从短主机名和监听端口生成 HTTPS 地址。使用其他名称时可显式设置 `public_url = "https://workstation.local"`。局域网和 OAuth 模式分别使用各自的接收端实例和配置。

以运行接收端的系统用户管理账号。默认 systemd 服务下使用 `sudo`：

```sh
sudo ssmcpd accounts add username
sudo ssmcpd accounts list
sudo ssmcpd accounts revoke username
```

`add` 输出一次账号令牌。把令牌私下交给该账号的客户端，保存为仅用户本人可读的文件。接收端保存令牌的哈希。撤销账号后，旧令牌无法发起新的挂载或发布请求。

在客户端的 `config.toml` 中绑定目标、CA 和令牌文件：

```toml
[hosts."username@workstation.local"]
ca_file = "lan-ca.pem"
lan_token_file = "workstation.token"
```

在另一台设备上运行 `ssmcp username@workstation.local`。接收机本机可运行 `ssmcp "username@$(hostname -s).local"`。首次连接仍需核对服务端公钥指纹。MCP 客户端使用同一 HTTPS 地址的 `/mcp`，并以 Bearer 认证提供本地账号令牌。

## MCP 资源

- [Awesome MCP Servers](https://github.com/punkpeye/awesome-mcp-servers) 是社区维护的 MCP 服务目录，可以从中找到适合在本机运行并通过 SSMCP 发布的服务。

### 用 p2mcp + SSMCP 接入 Codex 或 Claude Code

在运行 Codex 或 Claude Code 的机器上运行 p2mcp 和 SSMCP。在 `~/.config/p2mcp/p2mcp.toml` 里启用下面的本地 MCP 监听，并保留对应的模型配置。[p2mcp 配置示例](https://github.com/LIghtJUNction/p2mcp/blob/main/p2mcp.example.toml)

```toml
[mcp]
host = "127.0.0.1"
port = 7330
```

在 `~/.config/ssmcp/config.toml` 添加资源。已有 `[mounts]` 时，把挂载条目加到现有表里。

```toml
[resources."/local/p2mcp"]
url = "http://127.0.0.1:7330/mcp"

[mounts]
"/p2mcp" = "resource:/local/p2mcp"
```

启动 p2mcp 服务，再运行 `ssmcp your-name@mcp.example.com` 发布。在外部 AI 中添加 Streamable HTTP MCP 地址 `https://mcp.example.com/mcp/p2mcp`，用发布时的账号登录。调用 `list_models` 可确认接入。在 SSMCP 根 shell 中运行 `call /p2mcp list_models {}`，也能通过同一挂载一次完成调用。用 `p2mcp wrap codex` 启动本机的 Codex。[Claude Code 配置](https://github.com/LIghtJUNction/p2mcp#接入-harness)

## 开源论文

**面向工具调用的智能体系统安全设计与实现——以 SSMCP 为例**

作者：**lightjunction** · 开源论文修订稿 **v0.4 · 2026-12-09**

[Markdown 正文](paper/ssmcp-paper.md) · [Typst 排版](paper/ssmcp-paper.typ) · [构建与复现方法](paper/README.md) · [修订审查](paper/review.md)

论文从安全工程视角研究智能体工具调用，采用 STPA 贯通损失、危险状态、不安全控制行为、致因场景与安全约束。SSMCP 作为控制分配与实现案例，说明远程 MCP 转发和本地 mcpfs 如何共享执行检查，以及多目标变更时如何协调挂载所有权。

历史实现基线为 **0.12.19 / a741509**，[原始验证记录](paper/validation.json)包含 **30 项 Rust 测试通过、1 项忽略、4 组集成夹具通过**。原生 mcpfs 增量实现固定在 **5e67c3b**，完成 **111 项库级测试通过、1 项忽略**及真实 FUSE/TLS 双目标切换验证；[增量记录](docs/validation/mcpfs-2026-12-08.json)列出命令、环境和二进制摘要。运行实验使用受控客户端与工具，智能体决策和任务语义作为系统设计责任进行分析。

v0.4 新增 WAG -02 的工作负载身份、权限范围、会话续期和撤销分析。[E2 记录](docs/validation/wag-2026-12-09.json)固定 SSMCP 与 Meter 的源码提交：Meter 109 项、SSMCP 127 项测试通过（另有 1 项忽略），16 组 WAG 与 14 组既有资源访问检查通过。这些是隔离环境中的功能验证，真实 Anthropic beta 互操作尚未联调。

可直接阅读[论文 v0.4 PDF，共 30 页](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.4/ssmcp-paper.pdf)，或从 Markdown 正文重建。此前以聚合网关为主题的文稿保留为[历史 v0.2 PDF](https://github.com/LIghtJUNction/ssmcp/releases/download/paper-v0.2/ssmcp-paper.pdf)。

论文正文、原创图表与生成 PDF 采用 [CC BY 4.0](paper/LICENSE)。Git 保存可编辑源文件；软件和第三方组件分别遵循对应许可证。

### Citation

> lightjunction. 面向工具调用的智能体系统安全设计与实现——以 SSMCP 为例. 开源论文修订稿 v0.4，2026-12-09.

机器可读引用信息：[CITATION.cff](CITATION.cff) · [BibTeX](paper/citation.bib)。

## 开发验证

`cargo test --locked` 运行 Rust 测试。`make test` 还会使用 Python 和 OpenSSL 夹具运行跨平台 MCP 检查与完整 Linux HTTPS 测试。发布工作流在六种原生架构上运行 `tests/portable-smoke.py`，并实际执行各平台的已发布客户端安装器。[测试命令与覆盖范围](docs/platforms.md)

[软件：MIT 许可证](LICENSE) · [论文：CC BY 4.0](paper/LICENSE)
