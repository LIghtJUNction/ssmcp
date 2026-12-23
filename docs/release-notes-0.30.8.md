# SSMCP v0.30.8

## 中文

- 插件管理提供结构化配置查询、安全字段的旧值校验、准确的更新预览，以及基于 SHA-256 指纹的原子审阅安装、更新和启用。清单内容不进入审阅修改命令的进程参数或日志。
- Omarchy、Magisk WebUI 与 Android Manager 使用统一的插件操作契约；旧 CLI 明确限制不支持的操作。已启用表示配置状态，而非服务运行状态。
- Android UNIX 命令行环境是独立的运行时伴侣，与本地 MCP 插件分类管理。MCP 插件不会自动安装第三方软件或执行安装脚本。模块管理器负责伴侣升级。
- Android Manager 0.2.19（31），非 Root 发布端 0.30.8.1（13）。公开指南优化插件信息展示与中英文安装入口。
- 已有挂载、显式发布设备名和账号配置继续保留。该版本未改变中继身份认证、邮箱登录或生产部署。

## English

- Typed plugin settings, compare-and-set changes, accurate update previews, and atomic SHA-256 fingerprint-reviewed install, update and activation. Reviewed manifest content is excluded from mutation arguments and diagnostics.
- Unified plugin operations in Omarchy, Magisk WebUI and Android Manager, with explicit legacy-CLI capability checks. Enabled configuration does not assert that a service is running.
- The Android UNIX environment is a platform-specific runtime companion, separate from local MCP resource plugins. The module manager owns runtime updates; plugin management does not install or execute third-party packages or scripts automatically.
- Android Manager 0.2.19 (31), non-root publisher 0.30.8.1 (13). Simplified bilingual public guide and plugin catalog.
- Existing mounts, explicit publisher names and account configuration are retained. This release does not change relay authentication, email login or production deployment.
