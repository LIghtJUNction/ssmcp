<div align="center">
  <img src="https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/website/ssmcp-icon.png" alt="SSMCP 标志" width="152" height="152">
  <h1>SSMCP（KernelSU / Magisk 模块）</h1>

<!-- readmeter:views -->
![README](https://github.com/LIghtJUNction/gh-readmeter/releases/download/portfolio-readmeters/repo-1459020791.gif)![README views (estimated)](https://img.shields.io/github/downloads/LIghtJUNction/gh-readmeter/portfolio-readmeters/repo-1459020791.gif.svg?label=README+%E6%9F%A5%E7%9C%8B%E6%AC%A1%E6%95%B0%EF%BC%88%E4%BC%B0%E7%AE%97%EF%BC%89&style=flat-square&labelColor=24292f&color=087f70&displayAssetName=false)
<!-- /readmeter:views -->
[![最新版本](https://img.shields.io/github/v/release/LIghtJUNction/ssmcp?style=flat-square&labelColor=24292f&color=087f70)](https://github.com/LIghtJUNction/ssmcp/releases/latest)
[![许可证](https://img.shields.io/github/license/LIghtJUNction/ssmcp?style=flat-square&labelColor=24292f&color=2563eb)](https://github.com/LIghtJUNction/ssmcp/blob/main/LICENSE)
![Root 支持](https://img.shields.io/badge/KernelSU_%7C_Magisk-arm64--v8a-087f70?style=flat-square&labelColor=24292f)
![Android](https://img.shields.io/badge/Android-8.0%2B-3ddc84?style=flat-square&labelColor=24292f&logo=android&logoColor=white)

[English](https://github.com/LIghtJUNction/ssmcp/blob/main/packaging/magisk/README.md) · **简体中文** · [GitHub 主页](https://github.com/LIghtJUNction/ssmcp) · [快速入门](https://ssmcp.lmm.best/guide/zh)

</div>

> **一个 KernelSU / Magisk 模块：将你的 Android 手机接入 SSMCP 中继服务器，让 AI Agent 只需通过一个 MCP 服务入口，就能直接操作你的手机，并调用手机上运行的其他本地 MCP 服务器。**

- **通过一个 MCP 入口操作手机：** 手机主动出站连接中继服务器，无需公网 IP 或开放端口，即可向 AI Agent 安全开放授权目录、Bash/sudo 命令行和常用工具。
- **聚合手机上的其他 MCP 服务器：** 通过 `config.d` 插件机制，把本机运行的其他 MCP 服务（如 `p2mcp` 或自定义 stdio/HTTP MCP 服务）统一接入同一个中继入口。
- **权限可控、双端开源：** 显式挂载权限、TLS 服务器指纹核验、逐中继设备码登录、可选生物识别/锁屏密码 `sudo` 审批，以及本机「操作」网页管理菜单。

## 选择安装包

为你的 `arm64-v8a` 手机选择一个 ZIP 刷入。两个版本模块 ID 均为 `ssmcp`，首次使用说明保存在 `/data/adb/ssmcp/FIRST-RUN.txt`。

| 安装包 | 最低系统 | 包含内容 |
| --- | --- | --- |
| `ssmcp-magisk-arm64.zip`（默认） | Android 8+ | 仅安装核心发布端与内置 Unix 工具，不含 APK。 |
| `ssmcp-magisk-arm64-with-app.zip` | Android 9+ | 同时离线为主用户安装 [SSMCP 管理应用](https://github.com/LIghtJUNction/ssmcp-android/blob/main/README.md)。 |

带应用版本会在刷入时请求 Android 安装 APK；若在 Recovery 离线环境下刷入，则顺延到下次开机后安装。若设备已安装同版本或更新版本应用，会保留现有应用；若签名冲突，Android 会拒绝覆盖，安装器不会卸载原有应用，且应用安装失败不影响核心模块使用。

两个版本各自维护独立的更新源，刷入另一个 ZIP 即可切换。切换回仅核心版或卸载模块时，管理应用及其数据会保留在手机中，可在系统设置中单独卸载。管理应用无需 Root 运行，可独立检查更新。

## 安装或检查 Android 应用

在 Magisk 或 KernelSU 中打开**操作 → 安装或检查应用**（交互式终端菜单为选项 7）。仅打开菜单不会自动联网检查更新。

- 若主用户已安装 `app.ssmcp.relay`，该按钮会读取[已发布的版本元数据](https://github.com/LIghtJUNction/ssmcp-android/blob/main/update.json)并比较版本号；即使有更新也不会覆盖现有 APK，请在 SSMCP 应用内的**应用更新**中升级。
- 若未安装应用，该按钮会下载对应 GitHub Release，校验文件大小与 SHA-256 后请求 Android 为用户 0 安装，并在确认安装版本后报告成功，不在磁盘残留 APK。
- 若系统无法确认包状态或网络检查失败，解决后重试即可，不影响发布端继续运行。

## 配置发布端

1. 打开**操作 → 编辑配置**，取消 `[background]` 注释，使用 `name@host` 格式填写 `target`，或用 `targets` 列表配置多个中继服务器并保存。
2. 点击**启动服务**。对于每个新服务器，菜单会显示主机、端口与 TLS 公钥指纹；与服务运营方核对无误后点击**信任并继续**并再次确认身份。若服务发现指向独立中继节点，需分别核验。
3. 对状态为**待登录**的中继，按页面提示完成设备码登录、手机 App 审批或浏览器 OAuth，完成后返回查看在线数量。未暂停时，发布端会随系统开机自启。

### 设备码登录

在「操作」菜单中，每个待登录的中继会单独显示设备码、手机 App 审批、浏览器 OAuth 三种方式，按已验证的中继 OAuth discovery 能力启用。手机审批只适用于已绑定连接名的发布账户（publish scope），需要在此前已授权的 SSMCP Android App 中核对请求；系统通知取决于通知权限与后台轮询，不能保证实时。浏览器 OAuth 使用本地 PKCE 回调，须在本机浏览器打开。已有有效授权的中继继续在线，切换方式仅重试本行，其他连接不受影响。

每个待登录的中继会单独显示设备码、有效时间和登录链接。点该行的登录链接，核对设备名和短码后确认。如果网页要求手动输入，请回到原标签页点「复制设备码」。只支持网页登录的中继会直接显示入口。

点「换一个码」或「重试」只影响当前中继。重新打开菜单后，可点「检查登录」继续配置离线的中继。保存配置会取消待确认的授权和服务器指纹。修改中继列表后，请停止并重新启动服务。参见[设备码登录说明](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/device-login.md)。

### Bash 与 sudo

打开模块的**操作 → 插件 → Unix 命令行环境 → 配置**，可直接编辑 `/data/adb/ssmcp/shell.toml`。默认挂载 `/bash`，兼容入口 `/bin/sh` 也指向内置 Bash。

```sh
exec /_users/<owner>/my-phone/bash -- id -u; sudo id -u; id -u
```

普通命令默认以 UID 9999 运行。**默认策略 `auth = "none"` 允许能执行该 Shell 的调用方通过 `sudo` 免验证运行任意 root 命令。** 如需逐次在手机上审批提权命令，请在共享前启用验证：

```toml
path = "/data/local/ssmcp/bin:/system/bin:/system/xbin:/vendor/bin"
auth = "device"
nopasswd = [
    ["/system/bin/id", "-u"],
    ["/system/bin/getprop", "ro.build.version.release"],
]
```

| `auth` | 行为 |
| --- | --- |
| `none` | 每次显式 `sudo` 免确认直接执行（出厂默认）。 |
| `device` | 需要强生物识别或系统锁屏凭据。 |
| `biometric` | 仅允许强生物识别（如指纹）。 |
| `credential` | 仅允许系统 PIN、图案或密码。 |
| `deny` | 拒绝所有 `sudo` 请求（包括免密规则）。 |

使用 `none` 或 `deny` 时，只装模块即可。启用验证后，打开或保存「Bash 与 sudo」配置会检查本机应用；验证需要 Android 11 及以上与 0.2.7 及以上管理应用（Root 模式）。每条 `nopasswd` 规则按程序绝对路径和全部参数精确匹配，不做通配展开；设为 `deny` 后免密规则也会停用。

运行 `ssmcp-doctor` 可离线检查当前身份、目录写入权限和常用命令路径（全程无需 root，`--json` 输出机器可读结果）。内置 `jq`、`rg`、`tree` 等常用工具。Bash 默认使用 `umask 077`，个人脚本可放在 `~/.local/bin`（排在默认 PATH 末尾，不在 `sudo` 搜索路径内）。

### 维护与临时目录

每条 `sudo` 命令都有位于 `/data/adb/ssmcp/run` 下的独立 `$TMPDIR`，命令结束后自动清理。若手动更新需要跨发布端重启，请以 root 执行 `/data/adb/modules/ssmcp/control.sh update-begin` 并记录返回路径 `work`，将候选程序与回滚文件放在其中；确认更新或回滚完成后执行 `/data/adb/modules/ssmcp/control.sh update-finish "$work"`。正常通过模块管理器刷入更新无需手动执行这些命令。

### 设备名与多中继

新配置默认使用 `prefix = "${HOSTNAME}"`（旧版 `publisher_name` 已弃用，将于 `v0.32.0` / `2027-03-31` 移除），在发布时动态解析主机名；遇到 `localhost` 等通用主机名时会生成并持久化稳定的随机设备名（保存在 `/data/adb/ssmcp/.local/state/ssmcp/device-identity/publisher-name`）。

```toml
prefix = "${HOSTNAME}"

[background]
targets = ["alice@first.example", "alice@second.example", "alice@third.example"]
```

多个中继彼此独立维护信任指纹、登录授权、挂载与重连状态，单点故障时其余线路仍可继续工作。

### 分段配置（`config.d`）

模块会自动创建权限为 `0700` 的 `/data/adb/ssmcp/config.d/` 目录并在升级时保留内容。将自定义配置放进 `10-tools.toml` 这类常规 `*.toml` 文件中，按文件名顺序在主 `config.toml` 之后加载；重命名为 `.toml.disabled` 即可停用。挂载变更会自动热重载；连接目标或 `prefix` 变更后需重启服务。

```sh
/data/adb/modules/ssmcp/bin/ssmcp -F /data/adb/ssmcp/config.toml --check-config
```

完整规则见[分段配置说明](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/configuration.d.md)。

## 服务器身份核验

「操作」菜单在显示公钥指纹前先执行标准 TLS 证书与主机名验证。未知服务器会在发送任何 HTTP 请求或凭据前被拦截。开机自启与断线重连不会自动信任未知密钥；已确认的指纹保存在 `/data/adb/ssmcp/.local/state/ssmcp/known_servers.json`（权限 `0600`）。

若已核实服务器更换密钥，可在 root 终端移除旧指纹后重新打开菜单确认新指纹：

```sh
XDG_STATE_HOME=/data/adb/ssmcp/.local/state \
  /data/adb/modules/ssmcp/bin/ssmcp trust remove HOST:PORT 'SHA256:EXACT_OLD_FINGERPRINT'
```

## 操作菜单

点击模块「操作」会打开绑定在随机回环端口上的本地网页菜单（支持简体中文与英文，也可在交互式 root 终端直接运行 `action.sh`，可通过 `SSMCP_LANG=zh-CN` 或 `SSMCP_LANG=en` 覆盖语言）。

- **重新初始化**会停止发布端并清空 `/data/adb/ssmcp` 下的自定义配置、信任指纹、登录授权和日志，恢复默认文件与空的 `config.d`。
- 服务日志位于 `/data/adb/ssmcp/service.log`（含 2 份轮转日志，单文件上限 256 KiB），本地菜单可实时查看。

## 操作菜单中的插件

在模块「操作」的本地认证网页展开「插件」：刷新内置 `p2mcp` 和 Desktop Commander 预设，检查实际命令或端点，先安装为禁用配置，再明确确认启用或更新。启用只接受与已审核预设相同的现有清单。禁用或移除仅修改 `/data/adb/ssmcp/config.d` 中的配置，不卸载外部程序。自定义清单由所有者在本地特权 CLI 中独立审核管理。不会自动安装依赖；配置启用不代表服务就绪。Magisk 发布端具有特权，stdio 进程可能继承发布端权限和环境，**并非沙箱**。请独立验证依赖来源，只启用可信程序。参见[插件指南](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/plugins.md)。

## 独立 Unix 环境插件

Bash、BusyBox、jq 和 ripgrep 可通过独立的 [SSMCP Unix Runtime](https://github.com/LIghtJUNction/ssmcp-android-unix) Magisk 环境插件更新。主模块保留完整的内置环境，仅使用显式安装、未禁用、ABI 版本兼容、属主与文件权限检查通过的插件。禁用或卸载环境插件后重启，主模块即恢复使用自身内置工具。环境插件不包含 sudo 包装器、发布端服务、凭据和授权配置；原有主目录、登录、挂载与 sudo 策略保持不动。这套环境插件与 schema-1 MCP 插件清单是两种独立机制。

「插件」面板单列 Unix 命令行环境与 MCP 预设，刷新时比较实际部署的四个工具文件、内置备用环境及兼容独立插件。独立插件发布页用于人工审核 ZIP 和校验值，通过 Magisk/KernelSU 模块管理器安装或更新；网页不下载、不自动安装。Unix 卡片内的「配置」直接打开原有 `/data/adb/ssmcp/shell.toml`。

### 可选手机本地下载

独立安装并审核的 ARM64 Unix 运行环境可提供 `curl`、`aria2c` 与固定 CA 证书集合。主模块仅在运行环境启用并完整通过文件所有者、类型、权限和链接检查后提供这三个文件；旧版、缺失或禁用的运行环境保持基础工具不变。安装器保留用户文件，并在禁用时移除自身创建的链接。请使用现有的普通 shell、已经授权的下载来源和可写目标路径，下载后核对文件来源和哈希值。本地下载消耗手机 Wi-Fi 或移动网络流量，节省中继流量；之后跨中继读取文件仍计入中继流量。网络权限、挂载和 sudo 策略保持不变。

## 断线恢复与升级

发布端会自动重试网络抖动、DNS 临时失败、中继重启与网络切换（退避间隔 2→4→8→16→30 秒）。模块状态依次显示**连接中**、**部分已连接**与**已连接**。日常网络波动无需重新初始化。

覆盖刷入新版本 ZIP 会保留配置、信任记录与登录状态，重启后生效。无重启热更新方案见 [Android 无重启更新指南](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/android-no-reboot-update.md)。

## 构建

构建步骤、依赖校验与主机侧测试（`make test-magisk`）请参见英文文档的 [Build 章节](https://github.com/LIghtJUNction/ssmcp/blob/main/packaging/magisk/README.md#build)。
