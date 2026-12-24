# SSMCP v0.30.16

## 中文

- 本机 Android/Magisk 工作台采用真实四页导航：首页、连接、插件和设置；连接状态与登录请求独立呈现，配置及日志沿用原有本地操作。
- 插件目录区分清单、来源、配置启用及实际运行状态。已安装预设使用审核确认后的启用/禁用开关和受支持的类型化设置；Omarchy 面板同步配置状态及清单来源术语。
- 文件优先配置是可选示例，不覆盖旧配置，不自动迁移目录。设备相对路径、JSON Pointer、规范化冲突及现有只读 FHS 能力均有明确说明；Android 中继技能目录展示为 `skills`，规范路径 `/_skills` 保持不变。
- 本机状态区分隧道连接与操作结果；结构化配置编辑在提交锁内复核完整版本，避免陈旧片段写回。FHS 只读读取继续使用实时授权路径；服务日志读取要求私密普通文件。增加既有 TLS 信任边界回归门禁。
- 中英文 SPEC 与迁移指南区分当前功能、只读预览和未来自选发布前缀设计。本文不新增远程写入/执行接口、权限扩大、自动迁移、自动授权或设备控制。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.16；Manager 0.2.27（39）；配套 Publisher 0.30.16.1（21）。实际安装及更新由通过门禁的正式发布资产决定。

## English

- Native-style four-page local Android/Magisk workbench: Home, Connections, Plugins and Settings; existing local management, approval and login flows are preserved.
- Installed reviewed presets show authoritative configuration switches and supported typed settings; manifest version, source and runtime readiness are distinct. Omarchy uses matching configuration vocabulary.
- Optional file-first example preserves existing configuration. Device-relative paths, JSON Pointer, canonical conflicts and negotiated read-only FHS are documented; Android displays the existing relay catalog as `skills` without changing `/_skills`.
- Local status separates tunnel connectivity from request outcomes. Structured config edits revalidate the complete revision under the commit lock; FHS reads remain on the live authorization path and local service logs require private regular files. Existing TLS trust fixtures join normal CI.
- Bilingual SPEC and migration notes separate current behavior, read-only preview and proposed user-chosen publication prefixes. No automatic migration, new remote write/execution surface, grants or device controls are introduced.

Aligned versions: CLI/server/Magisk/Omarchy v0.30.16; Manager 0.2.27 (39); Publisher 0.30.16.1 (21). Normal release gates and verified assets determine update availability.

Source provenance: reviewed stable v0.30.15 commit `3accf63561c92eb53907b89666c123e00bcf0772` and reviewed integration `c7ccd7bec5cd6aa8db97d171631de533782e9ada`.
