# SSMCP v0.13.2（未发布候选）

> **状态：未发布。** v0.13.2 的 [Windows 原生构建检查](https://github.com/LIghtJUNction/ssmcp/actions/runs/47872397345)在 x86-64、ARM64 两个任务中因只读目录测试的清理步骤失败，未达到正式发布条件。冻结的 `v0.13.2` tag 保持不变，相关修正见 [v0.13.3](release-notes-0.13.3.md)。以下保留当时的功能说明及 Linux 本机验证记录，不代表 v0.13.2 已发布或通过全部平台检查。

本版汇总 v0.12.20 之后的资源访问、多站后台发布、Android 模块和 Omarchy 更新。v0.13.0、v0.13.1 保留为原有 Android 预览版本。

## 用户资源与访问权限

- 新增 `/_users` 用户资源入口，可通过明确的用户、设备和资源路径共享内容。
- 支持 Linux 风格权限、指定用户共享和口令锁。公开连接名只影响名称可见性，资源访问仍单独检查权限。
- 挂载可设置 `read_only`，只读上限同时约束子挂载；分享权限和口令解锁不会放宽这个限制。
- 分享、修改权限和口令操作通过本站登录页面完成人工确认，口令不经过 agent 的工具参数。

配置与使用方法见[资源访问指南](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/docs/access.md)。账号页面和人工确认需要配套部署的 Meter。

## 多站后台发布与设备管理

`background.targets` 支持由一个进程同时发布到多个接收端。每个目标独立维护授权、连接池、挂载重载和重试；某个站点离线或重启时，其余站点继续工作。原有单目标 `background.target` 配置继续可用。

Android 模块按手机型号生成并保存默认设备名，保留自定义名称。Action 菜单提供配置、状态、服务器信任、启动和升级操作，并区分全部连接、部分连接和全部断开。

Omarchy 编辑器更新后端路径选择、TOML 编辑与提示、全部目标展示，以及只读状态的查看和修改。系统级配置编辑继续通过 Polkit 授权。

## 会话与连接修复

会话名额用尽时，接收端回收该用户最久未使用的空闲会话，保护正在执行、排队及其他用户的会话。[会话名额回归](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/src/tunnel/server/access.rs)还覆盖已保存上下文及其账号、客户端绑定。

修复复用 HTTP 通道空闲约 30 秒后被发布端关闭的问题。调整仅作用于内部已认证的发布端隧道，公网入口的超时设置保持不变。[连接回归](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/src/proxy.rs)使用同一个 HTTP 连接，实际等待 31 秒后再次请求。完全中断的操作不会自动重放。

### 活跃命令保留原会话状态

未接入 Meter 的接收端现在为自己处理的目录和跨设备命令续期。命令执行期间持续维护目录会话的活动时间；已绑定到发布端的根会话则通过原通道、原 MCP 会话，在限定时间内尝试标准 `ping`，保留原工作目录及 `enter` / `exit` 的返回状态。

续期只覆盖正在执行的命令：完成时记录最后活动时间并停止，取消时也随之结束，不留下空闲会话的后台定时保活。错误账号或端点不能借此续期，也不会创建替代会话或重放真实工具操作。真正空闲的会话仍按原规则过期。

[会话活动回归](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/src/tunnel/server/hosts/ttl_tests.rs)覆盖活动续期、账号和端点隔离、无响应发布端及空闲过期。[长操作回归](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/src/tunnel/server/hosts/ttl_tests/long.rs)分别将受控时钟推进 **390 秒**和 **3690 秒**，让尚未完成的工具调用跨过五分钟和一小时阈值。两项测试在旧实现上失败，修复后通过：命令完成后保留原工作目录和返回状态，工具只执行一次，后续真正空闲时仍会过期。这是模拟时间回归，不是持续一小时的实机运行记录。

## 安装与升级

原生平台包提供 `ssmcp` 发布端和 `ssmcpd` 接收端；Linux 包另附 systemd 与 Omarchy 文件。按操作系统及架构选择下载，使用本页 `SHA256SUMS` 校验；`RELEASE-MANIFEST.json` 记录源码与产物来源。

Android 使用 `ssmcp-magisk-arm64.zip`，versionCode 为 **1302**。在模块管理器中覆盖安装并重启，再打开 Action 检查配置、信任和连接状态。普通升级保留配置、登录和已批准的服务器身份，无需重新初始化。

账号、OAuth、网页文档和计费由独立项目 [Meter](https://github.com/LIghtJUNction/meter) 部署，SSMCP 平台包不包含 Meter 二进制。启用相关资源访问页面时，需要配套版本的接收端与 Meter；升级顺序见资源访问指南。

## 验证范围

Linux 主机上的格式检查与 Clippy 检查通过。常规 Rust 测试 **98 项通过、0 项失败**，包含本轮 10 项会话续期回归；另 1 项需要受控 TLS 对端的测试在常规批次中忽略，已由专用夹具在两个场景中分别运行通过。同一 HTTP 连接的 31 秒空闲回归使用真实等待，其余长会话阈值测试使用受控时钟。

本版二进制的以下协议夹具均已在 Linux 主机通过：

- [可移植协议](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/portable-smoke.py)：发布端、接收端和本地资源的端到端操作。
- [服务器信任](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/server-trust.py)：批准服务器身份前不发送 HTTP 请求。
- [LAN](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/lan-tunnel.py)：账号隔离、身份固定、挂载和即时撤销。
- [HTTPS](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/https-tunnel.py)：发布、导入、流式响应、Meta、CLI 和技能挂载，以及接收端重启后的恢复与中断操作不重放。
- [后台多目标](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/background-multi.py)：目标独立恢复、挂载重载及接收端重启；12 个顺序请求的发布端 TCP 连接计数保持 **3 → 3**。

Android 的[单元与设备配置测试](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/src/client/android.rs)、[菜单与授权测试](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/src/client/android-menu-tests.rs)、[启动与升级夹具](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/magisk-startup.py)、[菜单恢复夹具](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/magisk-menu.js)和[受控 TLS 信任夹具](https://github.com/LIghtJUNction/ssmcp/blob/v0.13.2/tests/magisk-trust.py)已在 Linux 主机通过。

六平台原生构建与固定版本安装器检查的流程、范围和运行记录见[平台验证记录](https://github.com/LIghtJUNction/ssmcp/blob/main/docs/platforms.md)，请按源码提交与工作流链接核对具体运行。

准备本版时，ADB 未列出连接设备。**root 手机上的安装、开机、息屏和网络切换生命周期尚未验证**；平台构建与主机测试不表示这些实机检查已经完成。
