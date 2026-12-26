# 入门指南

[English](getting-started.md) · [快速入门](../README.zh-CN.md) · [配置参考](../README.ai.md#configuration-reference)

**SSMCP（Secure Sharing MCP）**：只共享你挂载并授权的能力。

*SSMCP Shares Mounted Capabilities with Permission.*

SSMCP 把本地来源组织成一棵只有文件、目录和权限位的树。先在本机通过 shell 读取，再登录接收端发布相同路径。在线只需一个 shell 工具，Linux 还可通过 FUSE 挂载本地或远端树。本指南使用对应版本的客户端与接收端。

## 安装客户端

[发布页](https://github.com/LIghtJUNction/ssmcp/releases/latest) 提供以下原生安装包：

| 系统 | 架构 | 安装器 |
| --- | --- | --- |
| Linux，glibc 2.35 及以上 | x86_64、ARM64 | `install.sh` |
| macOS | Intel、Apple Silicon | `install.sh` |
| Windows | x64、ARM64 | `install.ps1` |

安装脚本**只安装 `ssmcp` 客户端**。它会使用发布版的 `SHA256SUMS` 校验压缩包，并在安装前运行下载程序的 `--version`。脚本不会安装 `ssmcpd`、创建后台服务，也不会安装挂载资源依赖的程序。发布压缩包中同时包含两个程序。

### Linux 和 macOS

```sh
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh
```

默认装到 `~/.local/bin`，无需 sudo。脚本不改 shell 配置；若该目录尚未加入 PATH，可直接运行 `~/.local/bin/ssmcp`，或把这个目录加入 PATH。安装器会为 Apple Silicon 选择原生版本，包括从 Rosetta shell 启动的情况。

旧目录 `~/.local/opt/ssmcp/bin` 不会被改动。如果它排在 PATH 前面，安装器会提示新程序的位置；准备切换时再调整 PATH。

需要指定版本或安装目录时，可向同一个脚本传入参数：

```sh
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh | sh -s -- --version v0.20.0 --dir "$HOME/.local/bin"
```

如需同时固定安装脚本本身的版本，把下载地址中的 `releases/latest/download/install.sh` 改为 `releases/download/v0.20.0/install.sh`。

### Windows PowerShell

使用 PowerShell 7，或配有 .NET Framework 4.7.2 及以上版本的 Windows PowerShell。

```powershell
$f = "$env:TEMP\ssmcp-$([guid]::NewGuid()).ps1"; try { irm 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1' -OutFile $f -ErrorAction Stop; & $f } finally { Remove-Item -LiteralPath $f -ErrorAction SilentlyContinue }
```

请以普通用户身份在当前 PowerShell 运行。脚本只把 CLI 安装到 %LOCALAPPDATA%\ssmcp\bin，并让当前和新终端都能运行 ssmcp。PowerShell 仍会遵守组织的脚本策略；如果被阻止，请向管理员获取批准的安装方式。

使用 `-Version v0.20.0` 指定版本，使用 `-InstallDir 'C:\Tools\ssmcp'` 指定其他目录。`-NoModifyPath` 会保留现有 `PATH`。如需同时固定安装脚本版本，把下载地址改为 `releases/download/v0.20.0/install.ps1`。

Arch 用户可选 AUR 源码包 `ssmcp` 或预编译包 `ssmcp-bin`。Android 请先看[管理应用指南](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md)：普通模式安装 CLI 服务扩展（不会写入 Termux），Root 模式授权并识别事先刷入的 [Magisk / KernelSU 模块](../packaging/magisk/README.md)。在源码目录运行 `cargo install --path . --locked` 会安装两个 Rust 程序，不会安装服务单元。

### 从源码构建

通过 [rustup 安装 Rust](https://www.rust-lang.org/tools/install)。仓库固定使用 Rust 1.100.0。Linux 需要 C 编译器与 libc 开发文件；macOS 需要 Xcode Command Line Tools（`xcode-select --install`）；Windows 需要 MSVC C++ 构建工具和 Windows SDK。运行 Cargo 时，rustup 会选择仓库指定的工具链。

```sh
git clone https://github.com/LIghtJUNction/ssmcp.git
cd ssmcp
cargo install --path . --locked
```

Cargo 把两个程序安装到自己的 bin 目录（`~/.cargo/bin` 或 `%USERPROFILE%\.cargo\bin`）。若 rustup 尚未配置，把该目录加入 `PATH`。服务单元需要单独安装。

Windows 下继续操作前，先选择 Cargo 安装的客户端：

```powershell
$ssmcpExe = Join-Path $env:USERPROFILE '.cargo\bin\ssmcp.exe'
& $ssmcpExe --version
```

这里使用 Cargo 的默认安装路径。如果自定义了安装根目录，请改用 Cargo 输出的可执行文件路径。


## 先在本地试用文件树

若希望保留已有配置、先使用最小的普通文件挂载，请参见[文件优先](file-first.zh-CN.md)。

[示例配置](../examples/quickstart.toml) 使用 0.20.0 的 `source`、`mode` 语法。下面会创建独立的演示目录，并下载对应发布版的示例。从源码目录操作时，也可直接复制其中的 `examples/quickstart.toml`。

### Linux 和 macOS

```sh
ssmcp_demo_dir="$HOME/ssmcp-demo-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$ssmcp_demo_dir/demo-shared"
curl --proto '=https' --tlsv1.2 -fsSLo "$ssmcp_demo_dir/config.toml" \
  https://raw.githubusercontent.com/LIghtJUNction/ssmcp/v0.20.0/examples/quickstart.toml
printf 'Hello from SSMCP\n' > "$ssmcp_demo_dir/demo-hello.txt"
printf 'A shared note\n' > "$ssmcp_demo_dir/demo-shared/note.txt"
ssmcp -F "$ssmcp_demo_dir/config.toml" shell 'ls /'
ssmcp -F "$ssmcp_demo_dir/config.toml" shell 'read /demo/hello.txt'
```

### Windows PowerShell

```powershell
$ssmcpDemoDir = Join-Path $env:USERPROFILE ('ssmcp-demo-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
$ssmcpSharedDir = Join-Path $ssmcpDemoDir 'demo-shared'
[IO.Directory]::CreateDirectory($ssmcpSharedDir) | Out-Null
$ssmcpDemoConfig = Join-Path $ssmcpDemoDir 'config.toml'
Invoke-WebRequest -UseBasicParsing -OutFile $ssmcpDemoConfig -Uri `
    'https://raw.githubusercontent.com/LIghtJUNction/ssmcp/v0.20.0/examples/quickstart.toml'
$ssmcpUtf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $ssmcpDemoDir 'demo-hello.txt'), "Hello from SSMCP`n", $ssmcpUtf8)
[IO.File]::WriteAllText((Join-Path $ssmcpSharedDir 'note.txt'), "A shared note`n", $ssmcpUtf8)
if (-not (Get-Variable ssmcpExe -ErrorAction SilentlyContinue)) {
    $ssmcpExe = (Get-Command ssmcp -CommandType Application -ErrorAction Stop).Source
}
& $ssmcpExe -F $ssmcpDemoConfig shell 'ls /'
& $ssmcpExe -F $ssmcpDemoConfig shell 'read /demo/hello.txt'
```

`UTF8Encoding($false)` 在 Windows PowerShell 和 PowerShell 7 中都写入不带 BOM 的 UTF-8 文件。示例保留安装步骤选定的程序；在新终端中则从 `PATH` 查找 `ssmcp`。

本地 `shell` 执行完[单条操作、命令链或脚本](filesystem.zh-CN.md)后退出，不登录、不建立发布连接，也不要求接收端在线。操作有结构化数据时，CLI 直接输出该 JSON 对象；否则输出原始结果。

| 路径 | 来源 | 操作 |
| --- | --- | --- |
| `/demo/hello.txt` | `demo-hello.txt` | 读取一个文件 |
| `/demo/shared` | `demo-shared` | 列目录并访问其中的文件 |
| `/empty` | 不填写来源 | 列出空的虚拟目录 |

相对来源以 `config.toml` 所在目录为基准；`/demo` 自动形成上级目录。本地来源会自动识别成文件或目录。`mode` 限制指定节点的权限，不递归改变子文件权限：目录的 `w+x` 控制创建和原子替换，子文件自身的 `w` 控制其写入与追加。

Linux 下还可以不登录就挂载这棵演示树：

```sh
ssmcp -F "$ssmcp_demo_dir/config.toml" mount "$ssmcp_demo_dir/local"
```

进程运行期间，在另一终端先把 `ssmcp_demo_dir` 设为上面创建的演示目录绝对路径，再执行 `cat "$ssmcp_demo_dir/local/demo/hello.txt"` 即可读回文件。挂载需要 `/dev/fuse`、`fusermount3` 和 Bash。安装要求、远端挂载与支持的写入行为见[文件系统指南](mcpfs.zh-CN.md)。

## 登录、枚举身份与发布

把 `your-name@mcp.example.com` 换成配置的连接名和接收端。先保存授权，再启动发布：

```sh
ssmcp -F "$ssmcp_demo_dir/config.toml" login your-name@mcp.example.com
ssmcp auth list
ssmcp -F "$ssmcp_demo_dir/config.toml" your-name@mcp.example.com
```

在上面的 PowerShell 演示终端中使用：

```powershell
& $ssmcpExe -F $ssmcpDemoConfig login your-name@mcp.example.com
& $ssmcpExe auth list
& $ssmcpExe -F $ssmcpDemoConfig your-name@mcp.example.com
```

首次连接先核实显示的[服务器公钥指纹](../README.ai.md#server-identity)，再按终端提供的网址和设备短码完成授权。`login` 保存授权后退出；`--device-code` 明确选择设备授权，`--browser` 请求浏览器回调流程。直接运行 `ssmcp user@server` 仍然可以完成登录并开始发布。

`auth list` 读取本机保存的身份与登录历史，包含已经退出的记录，不会查询服务器或其他设备是否在线。需要机器可读结果时使用 `auth list --json`。

要停止使用某个已保存身份，在另一终端执行：

```sh
ssmcp -F ./config.toml logout your-name@mcp.example.com
ssmcp auth list --json
ssmcp -F ./config.toml auth forget your-name@mcp.example.com
```

指定包含该目标的配置，或直接使用 `user@server`。`logout` 删除本机 OAuth 凭据，并停止本版本中使用相同身份的发布进程。共享同一凭据记录的入口会一起退出。历史保留到 `auth forget`；仍有凭据的记录需要先退出，才能删除历史。`logout --all`、`auth forget --all` 分别作用于全部本地记录，不注销其他设备，也不删除挂载配置。

## 从 MCP 客户端读取已发布的树

添加 Streamable HTTP MCP 地址 `https://mcp.example.com/mcp`，授权能够消费这棵树的账号。把命令放在 `shell` 工具的 `command` 参数里。使用托管中继时，先运行 `ls /_users/<owner>`（旧 `ls /_users` 已弃用），把 `read /_users/<owner>/laptop/demo/hello.txt` 中的 `laptop` 换成实际设备名。下面其他演示路径也要加上同样的设备前缀。详见[设备发现](../README.ai.md#discover-the-device)。

如果直接连接单个发布端，演示文件树就在根目录，使用下面的请求。

```json
{"command":"read /demo/hello.txt"}
```

| 命令 | 结果 |
| --- | --- |
| `ls /` | 列出根目录，包含 `demo`、`empty` |
| `stat /demo/hello.txt` | 返回文件类型与 mode |
| `read /demo/hello.txt` | 读到 `Hello from SSMCP` |
| `ls /demo/shared` | 列出 `note.txt` |
| `read /demo/shared/note.txt` | 读到 `A shared note` |
| `cd /demo`，再执行 `pwd` | 修改并显示会话目录 |
| `ls /empty` | 列出空目录 |

这些是文件系统 shell 的操作，可以从 MCP 工具或 `ssmcp shell` 发送，不会在操作系统中额外安装名为 `read`、`exec` 的独立程序。消费远端树时，发布进程需要保持在线。

Linux 终端可以显式使用消费者令牌：

```sh
ssmcp shell --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN 'read /demo/hello.txt'
ssmcp mount "$HOME/RemoteMCP" --remote https://mcp.example.com/mcp \
  --token-env SSMCP_MCP_TOKEN
```

先把 `SSMCP_MCP_TOKEN` 设为有权使用该 MCP 入口的 access token；[文件系统指南](mcpfs.zh-CN.md#使用在线-shell)提供输入示例。发布端登录凭据不会被复用为消费者凭据。远端挂载保留路径，因此演示文件位于 `$HOME/RemoteMCP/demo/hello.txt`。

## 添加文件、目录与 MCP 连接

`source` 填写本地路径，或以 `resource:` 明确引用已登记的 MCP 连接；需要权限上限时再指定 `mode`：

```toml
[mounts]
"/docs" = { source = "./docs", mode = "0755" }
"/skills" = "./skills"
"/empty" = { mode = "0555" }
"/notes" = "resource:/services/notes"

[resources."/services/notes"]
url = "http://127.0.0.1:3000/mcp"
```

使用前创建本地来源并启动 HTTP MCP 服务；已有 TOML 表时合并条目。stdio 资源保留原有 `command`、`args` 定义，SSMCP 在需要后端时启动它。导入配置与上游凭据设置见[配置参考](../README.ai.md#configuration-reference)。

如果 notes 服务公布 `search` 工具，对应路径就是 `/notes/search`。`read /notes/search` 读取说明与输入定义，`exec /notes/search {"query":"plan"}` 执行它。技能目录使用同样的文件操作，例如 `read /skills/review/SKILL.md`。

原生程序的 `exec` 在提供该命名空间的电脑上运行。从 FUSE 读取并执行原生程序字节时，则由挂载电脑的内核运行；需要在远端发布机器执行时使用 `ssmcp shell --remote … 'exec …'`。FUSE 中的 MCP 可执行文件使用 mcpfs 包装与共同的远端执行后端。[执行对照表](mcpfs.zh-CN.md#读取执行与权限位)说明了字节/参数定义的呈现，以及原生 FUSE 执行需要读权限的原因。

Windows 的 stdio 定义需要使用兼容的程序与路径。已有 Node MCP 定义使用 `command = "npx.cmd"`，保留服务要求的参数列表。Rust 查找程序时可以省略 `.exe`，[其他后缀需要明确填写](https://doc.rust-lang.org/std/process/struct.Command.html#method.new)。由 PowerShell 承载的 MCP 服务以 `powershell.exe` 或 `pwsh.exe` 为 `command`，把 `-NoProfile`、`-File` 和脚本路径分别填入参数。

Windows TOML 路径可使用正斜杠，例如 `"C:/Users/Alice/Documents"`，也可用单引号保留反斜杠，例如 `'C:\Users\Alice\Documents'`。后台任务不加载交互 shell 配置；用户目录中的 Node、Python 建议使用绝对路径。

接收端的 `SSMCP_TOKEN_KEY` 保留在服务器上，上游 MCP 凭据属于对应连接配置，消费者 access token 属于消费客户端。接收端搭建见[部署指南](commercial.md)。


## 配置与环境变量

| 位置 | Linux / macOS | Windows |
| --- | --- | --- |
| 默认配置 | `$HOME/.config/ssmcp/config.toml` | `%USERPROFILE%\.config\ssmcp\config.toml` |
| 资源环境变量 | 所选配置同目录的 `ssmcp.env` | 相同 |
| 已保存的 OAuth 授权 | `$HOME/.local/state/ssmcp/oauth` | `%USERPROFILE%\AppData\Local\ssmcp\oauth` |
| 受信任的服务器身份 | `$HOME/.local/state/ssmcp/known_servers.json` | `%USERPROFILE%\AppData\Local\ssmcp\known_servers.json` |
| `~/` 使用的家目录 | `HOME` | `USERPROFILE` |

系统服务、接收端、Magisk 的位置与桌面用户配置不同，请查[路径对照](configuration.d.md#paths-and-loading-order)。远程 `/_users/<owner>/DEVICE/挂载名`（旧 `/_users/<owner>/DEVICE/挂载名`）不是该设备的系统绝对路径。

`-F FILE` 明确指定配置文件。非空的 `XDG_CONFIG_HOME` 会把默认配置改为该目录下的 `ssmcp/config.toml`。绝对路径的 `XDG_STATE_HOME` 会把授权状态和服务器信任分别放在该目录下的 `ssmcp/oauth` 与 `ssmcp/known_servers.json`。Windows 默认配置在 `.config`，默认授权状态在 `AppData\Local`。

在 `ssmcp.env` 中每行写一条 `NAME=value`，在支持的 TOML 设置中用 `${NAME}` 或 `${NAME:-默认值}` 引用。进程环境变量优先。Unix 下含有凭据的文件使用 `chmod 600`；Windows 下通过文件权限限制为发布账号可访问。

主配置和其有序 `.d` 片段变更会触发挂载重载；`config list` 可查看生效条目与来源。修改连接身份、端口、CA 或服务进程环境时应重启连接。使用 systemd 保护凭据的系统服务也需要重启，才能读取更新后的凭据。

### 修改、扫描与生成配置

配置操作各自独立，不登录、不启动发布进程、不扫描网络，也不执行发现的程序：

```sh
ssmcp -F ./config.toml config path
ssmcp -F ./config.toml config list
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml config get /mounts/~1notes
ssmcp -F ./config.toml config set /mounts/~1notes '{ source = "./notes", mode = "0755" }'
ssmcp -F ./config.toml config add /mounts/~1skills ./skills --string
ssmcp -F ./config.toml config unset /mounts/~1skills
```

添加示例来源前，先在配置文件旁创建 `notes`、`skills` 目录。键使用 JSON Pointer：键名中的 `/` 写成 `~1`，所以 `/mounts/~1notes` 选择名为 `/notes` 的挂载。值按 TOML 字面量解析，`--string` 改为普通字符串。`add` 拒绝覆盖已有键，`set` 设置或替换，`unset` 在键已经不存在时仍成功。

修改会校验结果，在锁内原子替换所属配置文件。已有条目在其原来源文件中修改，包括配置片段；`--fragment NAME.toml` 可明确选择片段。每次调用完成一次文件更新，多次调用不构成跨文件事务。

设备根目录同时出现 `$$skills` 和 `_skills` 时，后者由中继提供。先在发布设备执行 `ssmcp config get '/mounts/~1$$skills'`。如果确认无需继续共享该本地目录，执行 `ssmcp config unset '/mounts/~1$$skills'`。这会撤销所有使用该全局挂载的中继上的共享，保留本地文件。若挂载只属于某个中继，请检查对应的 `[hosts."user@relay".mounts]`。单引号可避免 Shell 展开 `$$`。

发现并导入已有 MCP 定义：

```sh
ssmcp config scan
ssmcp config scan ./existing-mcp.json
ssmcp config generate --source ./existing-mcp.json --mount --output ./generated.toml
ssmcp -F ./generated.toml config validate
ssmcp -F ./generated.toml shell 'ls /'
```

把 `existing-mcp.json` 换成实际已有的文件。不指定路径时，`scan` 检查已知的本地 MCP 配置位置并返回 JSON。`generate` 生成指向来源文件的 TOML 引用，不复制凭据。`--mount` 启用导入项；不传时只登记导入，不自动挂载。`--output` 原子创建新文件，目标已经存在时需显式 `--force` 才能替换；省略 `--output` 会把 TOML 打到标准输出，便于检查。

Linux 仍提供需要比较并保存时使用的 JSON 编辑接口：`config read` 返回原 TOML 的 JSON 字符串，`config save` 从标准输入接收 `{"original":…, "contents":…}`，并在检测到并发修改时拒绝覆盖。`config mount`、`config resource` 也接收 JSON 请求；完整接口见 `ssmcp config --help`，输出和退出码见[命令行行为](../README.ai.md#command-line-behavior)。


## 后台运行

先用后台任务将使用的系统账号、配置文件和状态目录运行 `ssmcp login`，建立服务器信任并保存授权。`--background` 复用这些状态，不进行交互确认或登录，也不会自行脱离终端；由操作系统的服务管理器维持运行。一个目标已有前台发布进程时，先停止该进程再启动对应的后台任务。

### Linux

按 [systemd 说明](../README.ai.md#background-publishing) 配置。AUR 包附带服务单元，仅运行 `install.sh` 安装客户端不会提供这些单元。systemd 集成和 Omarchy 插件属于 Linux 功能；原子配置命令与本地 shell 不依赖服务管理器。

### macOS：LaunchAgent

先创建 `~/Library/LaunchAgents` 和 `~/Library/Logs`。把下面内容保存为 `~/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist`，并把每个示例路径及接收端改成实际值。使用绝对路径，plist 不会展开 `~` 或 shell 变量。

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.github.lightjunction.ssmcp</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/Alice/.local/bin/ssmcp</string>
    <string>-F</string>
    <string>/Users/Alice/.config/ssmcp/config.toml</string>
    <string>--background</string>
    <string>your-name@mcp.example.com</string>
  </array>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>/Users/Alice/Library/Logs/ssmcp.log</string>
  <key>StandardErrorPath</key><string>/Users/Alice/Library/Logs/ssmcp-error.log</string>
</dict>
</plist>
```

```sh
plutil -lint "$HOME/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist"
launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist"
launchctl print "gui/$(id -u)/io.github.lightjunction.ssmcp"
```

用 `launchctl bootout "gui/$(id -u)" "$HOME/Library/LaunchAgents/io.github.lightjunction.ssmcp.plist"` 停止当前任务。不再需要登录时加载它，可移除这份 plist。用户 LaunchAgent 随用户登录运行，退出登录后不会继续；系统级服务有不同的生命周期。参见 [Apple 的 launchd 指南](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)。

如果前台授权使用了自定义 `XDG_STATE_HOME`，请在 plist 的 `EnvironmentVariables` 中设置相同值。挂载程序使用绝对路径，避免依赖交互 shell 的启动配置。

### Windows：任务计划程序

打开**任务计划程序 → 创建任务**，设置以下字段：

| 字段 | 值 |
| --- | --- |
| 名称 | `SSMCP` |
| 账号 | 完成前台授权的账号；仅在该用户登录时运行 |
| 触发器 | 指定用户登录时 |
| 操作：程序 | 已安装 `ssmcp.exe` 的完整路径 |
| 操作：参数 | `-F "C:\Users\Alice\.config\ssmcp\config.toml" --background your-name@mcp.example.com` |
| 操作：起始于 | 实际配置目录，不加引号 |
| 设置 | 取消最长运行时间限制；已有实例运行时不启动新实例 |
| 失败后重启 | 每隔 1 分钟重启，最多 3 次，以便从登录时短暂的网络延迟中恢复 |

替换示例中的账号、路径和接收端。如需使用电池时继续运行，在**条件**中允许电池供电。保存后选择**运行**，检查任务状态为**正在运行**。停止并取消后续自动启动时，先**禁用**再**结束**。遇到连接错误，停止任务，在终端运行同一条命令读取输出。

未指定工作目录时，任务计划程序[默认从 `System32` 运行](https://learn.microsoft.com/en-us/powershell/module/scheduledtasks/new-scheduledtaskaction)，[默认最长运行时间为三天](https://learn.microsoft.com/en-us/powershell/module/scheduledtasks/new-scheduledtasksettingsset)。请明确设置上述路径和运行条件。自定义授权状态所需的环境变量也要提供给计划任务进程。

## 升级与验证

停止后台任务，重新运行安装器，检查 `ssmcp --version`，再启动任务。可以通过版本参数选择指定发布版。安装过程替换程序，保留配置和已保存授权。Windows 下应先停止正在运行的客户端，再替换程序文件。

找不到命令时，检查安装目录和 `PATH`。挂载失败时，在发布机器上单独运行上游程序，并检查配置中的路径、后缀和参数。后台缺少授权时，用相同账号和状态目录完成一次前台授权。

安装或升级后，再执行本地与在线的演示文件读回。[账号/配置 CLI 集成测试](../tests/auth-cli.py)覆盖身份和配置操作，[文件系统测试](../tests/mcpfs.py)覆盖离线、本地、远端路径及 FUSE 行为。源码验证与各平台构建入口见[开发验证](../README.ai.md#development)和[原生构建工作流](../.github/workflows/release.yml)。
