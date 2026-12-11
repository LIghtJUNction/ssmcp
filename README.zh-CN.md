# SSMCP

[English](README.md) · **简体中文** · [下载](#下载与安装) · [配置](#只读分享一个文件) · [给 AI 的操作手册](README.ai.md)

**让 AI 读你指定的文件、调用你选定的工具。** 通过 SSMCP，你可以从手机查看项目、在设备之间传文件，或通过 [p2mcp](https://github.com/LIghtJUNction/p2mcp) 接着用电脑上的 Codex 和 Claude Code。

<a href="docs/file-transfer.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-transfer.gif" alt="电脑上的 beat.wav 通过中继传到手机，电脑保留原文件。点击查看传输和断点续传示例。" width="100%" /></a>

想把录音从电脑发到手机？用同一账号把两台设备连到同一中继。在电脑上共享可读的录音，在手机上共享可写的目录，就能让 AI 发起传输、查看进度。[文件传输](docs/file-transfer.md) · [自动选路](docs/routing.md) · [分享给别人](docs/access.md)

## 下载与安装

<a href="docs/getting-started.zh-CN.md"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-packages.gif" alt="Android 选 APK，Windows 图形版选 ZIP，Linux 和 macOS 用 install.sh。点击查看分平台安装步骤。" width="100%" /></a>

| 你想做什么 | 选这个 |
| --- | --- |
| Android 9+ 管理设备 | [下载管理应用 APK](https://github.com/LIghtJUNction/ssmcp/releases/download/android-v0.2.4/ssmcp-android.apk)，填入中继地址并登录。无需 root。 |
| 共享手机文件 | 在管理应用的「本机服务」里安装 [ARM64 服务扩展](apps/ssmcp-android/README.md#本机服务可选)，可共享 `shared`、`inbox` 和 `notes`。已有 [Magisk 模块](packaging/magisk/README.md) 也可以直接管理。 |
| Windows 图形版 | [下载 x64 版](https://github.com/LIghtJUNction/ssmcp-win/releases/latest)，完整解压 ZIP，运行 `SSMCP.exe`。 |
| Windows 命令行 | x64 和 ARM64 都可按 [PowerShell 安装步骤](docs/getting-started.zh-CN.md#windows-powershell) 运行 `install.ps1`，再打开一个终端。 |
| Linux / macOS | 运行下方命令，脚本自动选择 x86_64 或 ARM64。Arch 用户也可以运行 `paru -S ssmcp-bin`。 |

```sh
curl -fsSLo install.sh https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh
sh install.sh
export PATH="$HOME/.local/bin:$PATH"
ssmcp --version
```

Linux 需要内核 5.8+ 和 glibc 2.35+，macOS 需要 12+。新终端找不到 `ssmcp` 时，把上面的 `export` 行加入 `~/.bashrc` 或 `~/.zshrc`。

安装脚本只装客户端 `ssmcp`，不安装或启动后台服务。中继负责连接你的设备和 AI，已有地址就可以直接用。想自建中继，可选 [Cloudflare Worker](https://github.com/LIghtJUNction/ssmcp-worker) 或下载 [包含服务端 `ssmcpd` 的压缩包](https://github.com/LIghtJUNction/ssmcp/releases/latest)，按[部署指南](README.ai.md#run-the-server)配置。

<a name="配置参考"></a>

## 只读分享一个文件

<a href="examples/quickstart.toml"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-mount.gif" alt="本地 note.txt 映射成只读的 /hello.txt，权限是 0400。点击查看文件和目录的配置示例。" width="100%" /></a>

先在电脑上建一个空文件夹，在里面新建 `note.txt`，写入 `Hello, SSMCP!`。再把下面的内容保存到同一目录下的 `config.toml`。

```toml
publisher_name = "laptop"

[mounts]
"/hello.txt" = { source = "note.txt", mode = "0400" }
```

`laptop` 是设备名。左边的 `/hello.txt` 是 AI 看到的路径，`source` 指向配置文件旁边的原文件，`0400` 只允许读取。要换文件，改 `source` 即可。

在终端里进入这个文件夹，先离线试读。

```sh
ssmcp -F ./config.toml config validate
ssmcp -F ./config.toml shell 'read /hello.txt'
```

看到 `Hello, SSMCP!` 就说明配置生效了。`-F` 只为本次命令指定配置文件。日常使用可把配置放到 `ssmcp config path` 显示的默认位置，通常是 `~/.config/ssmcp/config.toml`。

[挂载目录与 MCP 工具](docs/getting-started.zh-CN.md#添加文件目录与-mcp-连接) · [拆分配置](docs/configuration.d.md) · [文件权限](docs/filesystem.zh-CN.md) · [完整配置参考](README.ai.md#configuration-reference)

## 让 AI 读到这个文件

<a href="docs/getting-started.zh-CN.md#从-mcp-客户端读取已发布的树"><img src="https://github.com/LIghtJUNction/ssmcp/releases/download/readme-guide-2026-12-11/ssmcp-read.gif" alt="AI 读取 /_hosts/laptop/hello.txt，收到文件内容。点击查看 MCP 接入示例。" width="100%" /></a>

把 `alice` 换成你的连接名，把两处 `mcp.example.com` 换成中继域名。在刚才的目录运行下面的命令。

```sh
ssmcp -F ./config.toml alice@mcp.example.com
```

1. 首次连接时，向中继管理员核对服务器指纹，确认一致后输入 `yes`。按终端提示完成授权，保持终端运行。
2. 在 AI 客户端添加 Streamable HTTP 类型的 MCP 服务，地址填 `https://mcp.example.com/mcp`，再授权它访问这个设备。
3. 对 AI 说「请用 SSMCP 读取 laptop 上的 /hello.txt」。收到 `Hello, SSMCP!` 就接通了。

用完按 `Ctrl+C` 停止本次共享。找不到设备时，先确认发布命令仍在运行，再让 AI 用 `ls /_hosts` 查看实际设备名。

要准备无人值守的发布进程，先停止前台发布，再在同一目录运行：

```sh
ssmcp -F ./config.toml login alice@mcp.example.com
ssmcp -F ./config.toml --background alice@mcp.example.com
```

`login` 只保存授权，随后退出，不开始共享。`--background` 复用已保存的服务器信任和授权，不再交互询问，进程仍占用当前终端。要自动启动，按下方服务说明配置，并使用相同的配置文件、操作系统账号和状态目录。

[后台运行](docs/getting-started.zh-CN.md#后台运行) · [登录与退出](docs/cli-management.zh-CN.md) · [Android 使用指南](apps/ssmcp-android/README.md) · [项目论文](paper/README.md) · [《共振》短片](https://github.com/LIghtJUNction/ssmcp/releases/tag/promo-resonance-2026-12-10) · [MIT](LICENSE)
