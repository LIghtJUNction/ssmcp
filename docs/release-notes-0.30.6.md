# SSMCP v0.30.6

## 中文

- 本轮包含未正式发布的 0.30.5 功能；固定内置技能文档使用 LF，保证 Windows、Linux 和 macOS 构建的内容、文件大小及 UTF-8 范围读取一致。

- 原生中继支持同一中继的多个 OAuth 消费账号：独立本地身份配置、服务端身份校验、独立凭据和显式路由选择。仅支持旧版接口的中继及 Worker 仍使用旧版单账号模式。
- Android 管理应用 0.2.17 可区分同一中继下的账号；非 Root 发布端 0.30.6.1 对应核心 0.30.6。
- Magisk 操作界面采用简洁暖纸风格，自动跟随系统语言与明暗主题，可手动覆盖。
- 插件目录新增 Unix Runtime，显示实际运行环境、内置回退、独立组件版本及匹配状态。Bash、BusyBox、jq、ripgrep 可通过[独立模块](https://github.com/LIghtJUNction/ssmcp-android-unix/releases/latest)更新；sudo 与诊断助手继续由主模块管理。
- 升级保留现有配置、账号及授权；旧中继兼容模式不自动提升权限。

## English

- Includes the unpublished 0.30.5 changes and fixes LF checkout for embedded skill documents, preserving identical content, sizes and UTF-8 ranges on Windows, Linux and macOS.

- Native relays support multiple OAuth consumer accounts on one relay through distinct local profiles, server identity checks, separate credentials and explicit route selection. Older receivers and Workers without identity support retain the legacy single-account mode.
- Android manager 0.2.17 distinguishes accounts on the same relay; non-root publisher 0.30.6.1 targets core 0.30.6.
- The Magisk menu has a compact editorial design, automatic system language and color scheme, and explicit overrides.
- The Unix Runtime plugin catalog exposes actual tools, bundled fallback, companion version and matching status. Bash, BusyBox, jq and ripgrep can be updated through the [independent companion](https://github.com/LIghtJUNction/ssmcp-android-unix/releases/latest); sudo and the diagnostic helper remain managed by the core module.
- Upgrades preserve existing configuration, accounts and authorization; compatibility mode does not elevate privileges.
