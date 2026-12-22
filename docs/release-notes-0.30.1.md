# SSMCP v0.30.1

- Device roots use the relay’s read-only `_skills` catalog. Publishers now identify a separate local `/$$skills` directory in mount diagnostics. Explicit shares remain accessible until their owner removes them. [Migration instructions](https://github.com/LIghtJUNction/ssmcp/blob/v0.30.1/docs/getting-started.md).
- Desktop editor suggestions use ordinary project directories. Android examples distinguish current device roots from older shared views.
- Desktop media refresh and Android storage scan retries improve visibility of newly written files. MCP shell tool annotations describe command effects.
- Includes the unchanged signed Android manager 0.2.12 and the updated ARM64 publisher.

## 中文

设备技能目录统一使用 `_skills`。发布端会提示单独配置的旧挂载 `/$$skills`，[迁移说明](https://github.com/LIghtJUNction/ssmcp/blob/v0.30.1/docs/getting-started.zh-CN.md)介绍如何撤销共享并保留本地文件。更新桌面配置补全和安卓示例，改善文件写入后的媒体刷新。安卓发布端升级至 0.30.1，管理应用沿用已签名的 0.2.12。
