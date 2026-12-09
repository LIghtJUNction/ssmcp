# SSMCP v0.18.2 发布、配置目录与设备升级验证

记录日期：2026-12-09（Asia/Taipei）。正式版本为 [v0.18.2](https://github.com/LIghtJUNction/ssmcp/releases/tag/v0.18.2)，冻结源码为 `6493b0ef2af1a074a5883ac71b2fdfffd7b81c46`。后续文档与 AUR 配方提交保持该标签不变。

## 发布验证

| 验证项 | 结果 | 证据 |
| --- | --- | --- |
| 本地 Rust 全目标回归 | 156 项通过、0 项失败、1 项原有忽略 | 同一运行实现的本地日志；正式 Linux 构建得到相同结果 |
| 格式与静态检查 | `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings` 通过 | 本地完整门禁 |
| 六个原生平台 | Linux、macOS、Windows 的 x64 / ARM64 构建和原生验收全部通过 | [正式构建](https://github.com/LIghtJUNction/ssmcp/actions/runs/48296325416) |
| 公开安装器 | 六个平台均从公开发布安装明确的 0.18.2，含带空格的安装路径 | [安装验证](https://github.com/LIghtJUNction/ssmcp/actions/runs/48297793567) |
| Android 模块 | 同一冻结源码构建，ZIP 和实际运行程序摘要一致 | [正式清单](https://github.com/LIghtJUNction/ssmcp/releases/download/v0.18.2/RELEASE-MANIFEST.json) |
| 发布资产 | 18 份文件完成大小、SHA-256、构建身份核对，已提升 latest | 正式清单与公开发布 |

Linux 的唯一忽略项是原有 `android_menu_tls_preflight`，需要专用受控 TLS peers。macOS 两个平台各有 117 项单元测试通过，Windows 两个平台各有 114 项通过；各平台的 16 项原生 smoke 验收全部通过。

`v0.18.0`、`v0.18.1` 仅保留不可变候选标签，未发布 GitHub Release。候选验证发现旧 Python 对相对临时目录的处理差异，最终测试夹具统一转为绝对路径。发布 v0.18.2 前还强制模拟了相对临时目录行为，完整 HTTPS 链路通过；没有放宽运行时路径校验。

## 配置目录验收

[配置目录说明](configuration.d.md) 定义 `config.toml` 与相邻 `config.d/` 的关系。主文件先读，随后按文件名读取直接子级的非隐藏普通 `*.toml` 文件。相对路径均以主配置目录为基准。重复显式字段报告冲突来源；同一 host 的不同字段可分散声明，命名 resource 保持完整定义。

回归覆盖片段排序与过滤、主文件和片段冲突、来源定位、imports 顺序、host 字段合并、相对路径、片段增删改名和无效配置保留最后有效挂载。编辑器按组合结果校验，保存主文件时保留独立片段。

系统级 systemd 服务通过启动前快照读取主文件和片段。四台服务器的 `config.d` 和私有运行目录均为 `0700`，运行时快照实际存在。修改系统服务配置后需重启相应服务；普通发布端与 Magisk 对挂载变化使用现有热重载机制。

Magisk 启动、Action 菜单和命名逻辑同步支持片段。身份确认绑定主文件及片段快照；配置变化后不沿用旧确认。`tests/magisk-startup.py` 和菜单测试通过，手机实际 `--check-config` 也通过。

## 在线升级

| 设备 | 发布客户端 | 其他组件 | 配置目录 |
| --- | --- | --- | --- |
| light | 0.18.2 | `ssmcp-bin 0.18.2-1`；Omarchy 插件 0.18.2 | `~/.config/ssmcp/config.d/` |
| PHK110 | 0.18.2 | Magisk `v0.18.2` / `versionCode=1802` | `/data/adb/ssmcp/config.d/` |
| archczy | 0.18.2 | 独立接收端 0.18.2 | `/etc/ssmcp/config.d/` |
| arch-dmit | 0.18.2 | 独立接收端 0.18.2 | `/etc/ssmcp/config.d/` |
| dmit-ubuntu | 0.18.2 | systemd 发布服务 | `/etc/ssmcp/config.d/` |
| r-server91073-g1u | 0.18.2 | systemd 发布服务 | `/etc/ssmcp/config.d/` |

六个在线发布客户端与两个独立接收端均核对实际运行的 `/proc/PID/exe` 版本和 SHA-256，并通过升级后的 MCP 连接再次调用。接收端使用原有独立配置、锁和更新机制，[更新工作流](https://github.com/LIghtJUNction/meter/actions/runs/48299170489) 的离线检查及两个环境全部成功。之后只迁移对应发布服务的 systemd 单元，以启用私有配置快照。

手机通过模块进程切换完成升级，没有整机重启。两个实际运行程序与正式 Android 二进制一致；状态 connected，无待激活模块或回滚。7 个配置、OAuth、trust 文件的摘要、大小及权限与升级前逐项一致。服务器和桌面保留现有配置；部署副本与测试文件已按固定路径和摘要清理，设备保留小型安装回执。

AUR 的源码包、二进制包均已更新为 0.18.2-1，公开 `.SRCINFO`、HTTPS Git head 与既有干净工作区一致：

- [ssmcp：8748317d55dfeac6e377cb40540b01f66f4040db](https://aur.archlinux.org/cgit/aur.git/commit/?h=ssmcp&id=8748317d55dfeac6e377cb40540b01f66f4040db)
- [ssmcp-bin：04e91c757b8bdfd325a6b9d429bd6c145a77fc18](https://aur.archlinux.org/cgit/aur.git/commit/?h=ssmcp-bin&id=04e91c757b8bdfd325a6b9d429bd6c145a77fc18)

## 设备间传输

本版沿用已有 `transfer` 能力，并用真实设备验收。文件正文由源发布端经 SSMCP 接收端流式转发到目标发布端，不经过当前模型虚拟机，不放入 MCP JSON。控制调用仅返回任务、进度和校验信息；这条路径仍使用 SSMCP 接收端，不宣称绕过接收端的点对点直连。

| 路径 | 实际文件 | 结果 |
| --- | --- | --- |
| light → PHK110 | 正式 Magisk ZIP，2,113,313 字节 | complete；手机落盘 SHA-256 与正式清单一致，随后用于实际安装 |
| light → 两台发布服务器 | 两份正式客户端及发布清单 | complete；落盘、运行程序与正式清单一致 |
| PHK110 → light | 手机生成的 65,536 字节随机测试文件 | 原文件重试一次后 complete；两端大小、SHA-256 一致，测试文件已清理 |

手机反向传输第一次在源文件准备阶段被完整性保护拒绝，原始错误为 `download preparation: file changed while preparing download`，传输字节数为 0。现有错误没有记录具体哪个字段变化，底层原因未确定。原文件未改写，重试一次成功；后续两端验证均得到 SHA-256 `e22f8d261e2b8186c2bda06e91c40664b6e5c59ed4e2dcd6e7e3460d0a6688e3`。本次没有弱化文件身份或 `ctime` 校验，也没有把一次失败定性为持续性 Android 文件系统问题。

正式 Linux 集成另覆盖 17 MiB 双向二进制复制、真实发布端中断后的续传、中文及空格路径、默认不覆盖、取消和跨账号隔离。使用方式与恢复条件见[设备互传文档](file-transfer.md#copy-between-connected-devices)。

机器可读的公开结果见 [0.18.2-config-d-verification.json](releases/0.18.2-config-d-verification.json)。公开记录不包含配置内容、凭据摘要或 trust 文件内容。
