# SSMCP v0.30.13

## 中文
- 新增接收端独立工具调用计数支持（#261）。默认关闭；仅兼容的 standalone Meter 和接收端同时显式启用时记录已接受的外部 MCP 调用次数，不代表执行成功，内部子调用不重复计数。不修改权限、字节流量计费或旧配置，历史调用不估算。
- Linux 式虚拟路径新增显式、只读的 FHS 预览协议（#265）：在接收端显式启用相应配置并完成协商后，可进行受授权的目录浏览、元数据及有限文件读取。默认保持旧版布局；写入、执行和其他完整新版布局能力不在此次预览范围内。
- Omarchy 管理器保留统一插件与资源管理更新（#259）；现有设备、挂载和权限配置不自动改动。
- 新增可选 Android UNIX 下载运行时（#263）：独立 ARM64 Companion 提供 curl、aria2c 与 CA 证书；需显式安装启用，保留旧版基础环境及原有权限。已完成实际 ARM64 TLS 测试。
- 核心/Magisk 0.30.13、Android Manager 0.2.24 (36)、非 Root Companion 0.30.13.1 (18) 候选同源构建；实际发布资产及哈希验证后更新对应 feed。新版通知界面 (#262) 不包含在此范围。

## English
- Added independently gated receiver-side tool-call admission statistics (#261). Disabled by default. A compatible standalone Meter and receiver must both explicitly enable counting. Counts represent accepted external MCP requests, not successful executions; internal calls do not add counts. Existing permissions, byte billing, and configurations remain unchanged; historical calls are not estimated.
- Added an explicitly negotiated read-only Linux-style FHS preview (#265). When the receiver's relevant flags are enabled, authorized directory listing, metadata, and bounded file reads can use the preview. Default legacy layout stays unchanged; modifying/executing operations and full FHS layout are outside this preview.
- Includes the Omarchy resource and plugin management updates (#259), preserving existing devices, mounts, and permissions.
- Added the optional Android UNIX download runtime (#263): a separately installed ARM64 companion provides curl, aria2c, and CA certificates. Explicit installation and activation are required; the legacy base environment and existing permissions are preserved. Tested on actual ARM64 with TLS.
- Candidate versions: core/Magisk 0.30.13, Android Manager 0.2.24 (36), non-root Companion 0.30.13.1 (18), built from the same source. Feed updates follow actual artifact and hash verification. The unverified native notification UI (#262) is excluded.
