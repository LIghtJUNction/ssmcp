# SSMCP v0.30.3

- Plugin management for named, versioned configuration drop-ins, with explicit activation and reviewed updates.
- Built-in p2mcp and Desktop Commander presets, manifest schema, and bilingual plugin catalog.
- Android management source and the Magisk Action menu support reviewed plugin configuration; the updated signed Android manager is version 0.2.14.
- Existing publisher configuration, identities, routing and authorization remain unchanged by a binary upgrade. Legacy authenticated or host-specific mounts are not overwritten by plugin installation.

## 中文

- 插件管理支持独立版本、审阅清单、默认禁用安装、明确启用和更新。
- 内置 p2mcp 与 Desktop Commander 官方预设，提供中英插件目录、清单规范。
- Magisk 操作菜单增加插件管理；Android 管理应用更新为 0.2.14。
- 升级保留原有发布端配置、身份、路由及授权；有冲突的旧挂载不会被插件安装覆盖。

- The optional [SSMCP Unix Runtime companion](https://github.com/LIghtJUNction/ssmcp-android-unix) allows independent updates to Bash, BusyBox, jq and ripgrep. The primary module keeps a complete bundled fallback; original policy, authentication and data remain intact.
- Magisk 增加可独立更新的 Unix 环境插件，保留完整内置回退；原配置和授权策略不变。
