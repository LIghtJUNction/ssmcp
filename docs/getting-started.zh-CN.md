# 入门指南

[English](getting-started.md) · [README 与配置参考](../README.zh-CN.md)

SSMCP 通过 HTTPS 接收端发布你电脑上的资源。先在存放文件和运行 MCP 服务的电脑上安装客户端，再授权连接接收端。本指南会发布一个文本文件、一个文件夹和一个空的 Meta 目录，不需要额外启动本地服务器。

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
curl --proto '=https' --tlsv1.2 -fsSLo install.sh \
  https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh
sh install.sh --version latest
export PATH="$HOME/.local/bin:$PATH"
ssmcp --version
```

默认目录是 `~/.local/bin`。把 `export PATH` 那一行加入当前 shell 的启动文件，例如 `~/.zshrc` 或 `~/.bashrc`，新终端就能直接运行 `ssmcp`。安装器会为 Apple Silicon 选择原生版本，包括从 Rosetta shell 启动的情况。

需要指定版本或安装目录时：

```sh
sh install.sh --version v0.12.17 --dir "$HOME/.local/bin"
```

如需同时固定安装脚本本身的版本，把下载地址中的 `releases/latest/download/install.sh` 改为 `releases/download/v0.12.17/install.sh`。

### Windows PowerShell

使用 PowerShell 7，或配有 .NET Framework 4.7.2 及以上版本的 Windows PowerShell。

```powershell
$ssmcpInstaller = Join-Path $env:TEMP 'ssmcp-install.ps1'
Invoke-WebRequest -UseBasicParsing -OutFile $ssmcpInstaller -Uri `
    'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File $ssmcpInstaller -Version latest
$ssmcpExe = Join-Path $env:LOCALAPPDATA 'ssmcp\bin\ssmcp.exe'
& $ssmcpExe --version
```

安装器会把 `%LOCALAPPDATA%\ssmcp\bin` 加入用户 `PATH`。打开新终端后即可直接输入 `ssmcp`。上面的验证使用完整路径，因为子进程中的安装器无法更新父终端的环境变量。`-ExecutionPolicy Bypass` 只作用于这次 PowerShell 进程。若 Windows PowerShell 的 .NET 版本不满足要求，请把安装命令中的程序改为 `pwsh.exe`。

使用 `-Version v0.12.17` 指定版本，使用 `-InstallDir 'C:\Tools\ssmcp'` 指定其他目录，并同步修改 `$ssmcpExe`。`-NoModifyPath` 会保留现有 `PATH`。如需同时固定安装脚本版本，把下载地址改为 `releases/download/v0.12.17/install.ps1`。

Arch 用户可选 AUR 源码包 `ssmcp` 或预编译包 `ssmcp-bin`。Android 请看独立的 [Magisk 指南](../packaging/magisk/README.md)。在源码目录运行 `cargo install --path . --locked` 会安装两个 Rust 程序，不会安装服务单元。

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

## 发布本地演示资源

[示例配置](../examples/quickstart.toml) 随当前源码提供。下面的命令下载 `main` 上的最新示例，其中相对路径的文件和目录挂载也适用于发布版 `0.12.17`。若要固定某次源码版本，可把下载地址中的 `main` 换成对应提交 ID。

选择对应系统的命令。每组命令都会创建单独的演示目录，保留你平时使用的配置。

### Linux 和 macOS

```sh
ssmcp_demo_dir="$HOME/ssmcp-demo-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$ssmcp_demo_dir/demo-shared"
curl --proto '=https' --tlsv1.2 -fsSLo "$ssmcp_demo_dir/config.toml" \
  https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/examples/quickstart.toml
printf 'Hello from SSMCP\n' > "$ssmcp_demo_dir/demo-hello.txt"
printf 'A shared note\n' > "$ssmcp_demo_dir/demo-shared/note.txt"
ssmcp -F "$ssmcp_demo_dir/config.toml" your-name@mcp.example.com
```

### Windows PowerShell

```powershell
$ssmcpDemoDir = Join-Path $env:USERPROFILE ('ssmcp-demo-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
$ssmcpSharedDir = Join-Path $ssmcpDemoDir 'demo-shared'
[IO.Directory]::CreateDirectory($ssmcpSharedDir) | Out-Null
$ssmcpDemoConfig = Join-Path $ssmcpDemoDir 'config.toml'
Invoke-WebRequest -UseBasicParsing -OutFile $ssmcpDemoConfig -Uri `
    'https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/examples/quickstart.toml'
$ssmcpUtf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $ssmcpDemoDir 'demo-hello.txt'), "Hello from SSMCP`n", $ssmcpUtf8)
[IO.File]::WriteAllText((Join-Path $ssmcpSharedDir 'note.txt'), "A shared note`n", $ssmcpUtf8)
if (-not (Get-Variable ssmcpExe -ErrorAction SilentlyContinue)) {
    $ssmcpExe = (Get-Command ssmcp -CommandType Application -ErrorAction Stop).Source
}
& $ssmcpExe -F $ssmcpDemoConfig your-name@mcp.example.com
```

`UTF8Encoding($false)` 在 Windows PowerShell 和 PowerShell 7 中都会写入不带 BOM 的 UTF-8 文件。

演示会保留安装步骤选定的 `$ssmcpExe`。新终端会从 `PATH` 查找；如果要使用某个特定安装版本，请先把 `$ssmcpExe` 设为该程序的完整路径，再运行这段命令。

把 `your-name@mcp.example.com` 换成你的连接名和接收端。首次连接时先核实并确认显示的[服务器公钥指纹](../README.zh-CN.md#服务器身份)，再用已登录的手机或电脑打开终端显示的验证网址，输入设备短码并确认，保持发布进程运行。新版服务端默认使用设备码，也可显式指定 `--device-code`。示例提供两个只读资源和一个空的 Meta 目录：

| 挂载路径 | 本地来源 | 用途 |
| --- | --- | --- |
| `/demo/hello.txt` | `demo-hello.txt` | 读取单个文本文件 |
| `/demo/shared` | `demo-shared` | 浏览文件夹并读取文件 |
| `/empty` | `meta` | 浏览空目录 |

相对路径以 `config.toml` 所在目录为基准，因此可以从任何终端目录启动。上一级 `/demo` 目录会自动形成。

## 从 MCP 客户端读回演示文件

添加 Streamable HTTP MCP 地址 `https://mcp.example.com/mcp`，使用发布时的同一账号授权。这里的 Meta MCP 提供名为 `shell` 的工具；把下面每条命令作为其 `command` 参数传入。

| 命令 | 预期结果 |
| --- | --- |
| `ls` | 根目录包含 `demo` 和 `empty` |
| `read /demo/hello.txt` | `Hello from SSMCP` |
| `ls /demo/shared` | 包含 `note.txt` |
| `read /demo/shared/note.txt` | `A shared note` |
| `ls /empty` | 空目录 |

例如调用 `shell` 时传入 `{"command":"read /demo/hello.txt"}`。这些命令属于 Meta MCP，请在 MCP 工具中执行。使用挂载期间，发布进程需要保持在线。

## 添加自己的资源

[配置参考](../README.zh-CN.md) 包含 HTTP MCP、stdio MCP、CLI、技能和文件挂载。已有 TOML 表时，把条目合并进去，不要重复添加 `[mounts]`。本地 HTTP MCP 服务需要预先运行；stdio 服务由 SSMCP 在客户端初始化时启动。

程序在发布机器上执行。导入 Linux 配置后，需要为 Windows 调整程序和路径。Windows 上已有的 Node MCP 配置应使用 `command = "npx.cmd"`，并保留该服务器原来的参数列表。Rust 查找程序时可以省略 `.exe`，[其他后缀需要明确写出](https://doc.rust-lang.org/std/process/struct.Command.html#method.new)。

PowerShell 脚本应以 `powershell.exe` 或 `pwsh.exe` 为 `command`，再把 `-NoProfile`、`-File` 和脚本路径分别放入 `args`。后台任务不会加载交互 shell 配置；依赖用户目录中的 Node 或 Python 时，建议使用程序的绝对路径。

TOML 中的 Windows 路径可使用正斜杠，例如 `"C:/Users/Alice/Documents"`，或用单引号保留反斜杠，例如 `'C:\Users\Alice\Documents'`。`command` 只写程序，参数分别写进 `args`。

发布连接使用接收端的 OAuth 服务。`bearer_token_env_var` 和 `bearer_token_file` 用于本机上游 MCP 服务的凭据。接收端的 `SSMCP_TOKEN_KEY` 保留在服务器上。旧的 `ssmcpd token` 和 `token-publisher` 命令已移除；接收端配置请看[部署指南](commercial.md)。

## 配置与环境变量

| 位置 | Linux / macOS | Windows |
| --- | --- | --- |
| 默认配置 | `$HOME/.config/ssmcp/config.toml` | `%USERPROFILE%\.config\ssmcp\config.toml` |
| 资源环境变量 | 所选配置同目录的 `ssmcp.env` | 相同 |
| 已保存的 OAuth 授权 | `$HOME/.local/state/ssmcp/oauth` | `%USERPROFILE%\AppData\Local\ssmcp\oauth` |
| 受信任的服务器身份 | `$HOME/.local/state/ssmcp/known_servers.json` | `%USERPROFILE%\AppData\Local\ssmcp\known_servers.json` |
| `~/` 使用的家目录 | `HOME` | `USERPROFILE` |

Windows 本地资源的 `~/` 修复已进入当前源码。使用发布版 0.12.17 时，在原生 PowerShell 下为文件和技能挂载填写绝对路径；上面的相对路径演示适用于该发布版。

`-F FILE` 明确指定配置文件。非空的 `XDG_CONFIG_HOME` 会把默认配置改为该目录下的 `ssmcp/config.toml`。绝对路径的 `XDG_STATE_HOME` 会把授权状态和服务器信任分别放在该目录下的 `ssmcp/oauth` 与 `ssmcp/known_servers.json`。Windows 默认配置在 `.config`，默认授权状态在 `AppData\Local`。

在 `ssmcp.env` 中每行写一条 `NAME=value`，在支持的 TOML 设置中用 `${NAME}` 或 `${NAME:-默认值}` 引用。进程环境变量优先。Unix 下含有凭据的文件使用 `chmod 600`；Windows 下通过文件权限限制为发布账号可访问。

前台和用户管理的后台进程会在保存主 TOML 后自动重载挂载。修改目标地址、端口、CA、导入文件或 `ssmcp.env` 后需要重启。Linux 系统服务使用 systemd 保护凭据时，配置修改后也需要重启。

### 用 JSON 更新配置

Linux 上，`ssmcp config read` 将用户配置作为 JSON 字符串返回；文件不存在时返回 `null`。`ssmcp config save < update.json` 接收包含 `original` 和 `contents` 的对象：`original` 使用 `read` 返回的原值，`contents` 填入新的 TOML 文本。如果文件在读取后被改动，保存会失败。在命令末尾加 `--system` 可选择 `/etc/ssmcp/config.toml`；否则使用默认的用户配置路径。

配置文件尚不存在时，`update.json` 可以写成：

```json
{
  "original": null,
  "contents": "[mounts]\n"
}
```

`config save`、`config mount` 和 `config resource` 每次从标准输入读取一个 JSON 请求，支持紧凑格式和格式化的多行 JSON。写入方保持标准输入打开时，在 JSON 最后一行后发送换行并刷新缓冲区；SSMCP 收到完整请求后就会处理，不等待 EOF。输入到达 EOF 时，末尾可以没有换行。

整个请求的上限为 14 MiB + 1 KiB，按所有行累计，包含 JSON 转义和空白；保存后的 TOML 文件上限为 1 MiB。JSON 格式错误、到达 EOF 时请求仍不完整或请求超限，都会向标准错误写入诊断，并以 `1` 退出。保存成功返回 `0`，不写标准输出。其他输出与退出码约定见[命令行行为](../README.zh-CN.md#命令行行为)。

## 后台运行

先用后台任务将使用的系统账号、配置文件和状态目录建立服务器信任，并完成一次前台授权。启动后台任务前，停止对应的前台发布进程。`--background` 要求服务器身份已受信任，复用已保存授权，不进行交互确认或登录，不会让进程自行脱离终端；由操作系统的服务管理器维持运行。

### Linux

按 [systemd 说明](../README.zh-CN.md#后台发布) 配置。AUR 包附带服务单元，仅运行 `install.sh` 安装客户端不会提供这些单元。`ssmcp config`、systemd 集成和 Omarchy 插件属于 Linux 功能。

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

安装或升级后，再执行一次演示文件读回。源码验证见 [开发验证](../README.zh-CN.md#开发验证) 和[原生构建工作流](../.github/workflows/release.yml)。原生构建、单元测试和本机回环协议测试分别对应这些检查，不包含真实浏览器 OAuth 或后台任务的登录、注销行为；这些交互应在实际使用的机器上验证。
