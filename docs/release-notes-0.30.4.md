# SSMCP v0.30.4

- Named, versioned plugin configuration fragments with reviewed, explicit activation and updates.
- Built-in p2mcp and Desktop Commander presets, manifest schema and bilingual plugin catalog.
- Plugin management in the Magisk Action menu and Android manager (0.2.15); the included non-root publisher companion targets core 0.30.4.
- The optional [SSMCP Unix Runtime companion](https://github.com/LIghtJUNction/ssmcp-android-unix) independently updates Bash, BusyBox, jq and ripgrep. The main module retains a complete bundled fallback.
- Release the Android control lock when the operation ends, including when a concurrently forked process temporarily retains the same open file description. Independent operations remain mutually exclusive.
- Upgrades preserve existing publisher configuration, identities, routing and authorization. Legacy authenticated or host-specific mounts are not overwritten by plugin installation.

## 中文

- 插件配置独立版本、清单审阅、默认禁用安装、明确启用及更新。
- 内置 p2mcp、Desktop Commander 官方预设和中英文插件目录。
- Magisk 操作菜单、Android 管理应用（0.2.15）支持插件管理，非 Root 发布端组件对应核心 0.30.4。
- Unix 环境插件可独立更新 Bash、BusyBox、jq、ripgrep；主模块保留完整内置回退。
- 修复 Android 控制文件锁在并发子进程暂留同一文件描述时未及时释放的问题，保持操作互斥。
- 升级保留原有配置、身份、路由及授权；插件安装不覆盖原有冲突挂载。
