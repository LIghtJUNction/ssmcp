# SSMCP v0.30.7

## 中文

- 新配置使用 `publisher_name = "${HOSTNAME}"`，发布时解析本机主机名；无效或通用主机名使用私有本地持久随机别名。既有显式设备名与旧版未命名配置保持兼容。
- 登录授权、发布隧道和临时文件分享使用同一真实设备名。同一中继上的不同账号保持各自的身份与路由。
- Magisk/KernelSU 管理界面整理了 UNIX 命令行环境插件、MCP 插件及其配置入口；Omarchy 支持经审核的插件管理操作。
- Android 登录支持设备码、手机 App 审批与浏览器 OAuth。管理应用 0.2.18 对应非 Root 发布端 0.30.7.1。
- 发布名重复时显示明确 HTTP 409 提示，请选择不同名称或停止自己原有的发布进程。

旧版本回滚：已有显式设备名不变。旧二进制不识别新增占位符；如需回滚新配置，请先将该占位符替换成中继实际列出的设备名，并保留 SSMCP 本地身份状态。

## English

- New configurations use `publisher_name = "${HOSTNAME}"`, resolved when publishing. Generic or invalid hostnames use a privately persisted random alias. Explicit names and legacy unnamed configurations remain compatible.
- The authorization label, tunnel name and temporary file references use the resolved identity. Accounts on the same relay retain independent identity and routing.
- The rooted Android manager organizes the UNIX environment and MCP plugin configuration; Omarchy supports reviewed plugin management actions.
- Android sign-in exposes device code, mobile-app approval, and browser OAuth. Manager 0.2.18 pairs with the non-root publisher 0.30.7.1.
- Name conflicts report HTTP 409 with guidance to choose a unique name or stop your own previous publisher.

Rollback: Older binaries cannot parse the new placeholder. Before rolling back a new configuration, substitute the actual name shown by the relay and preserve local identity state.
