# SSMCP v0.30.25

## 中文

- **彻底移除云端上下文与内置虚拟手册**：移除托管中继云端上下文（`cloud.rs`、虚拟 `/AGENTS.md`、`/SKILLS.md`、`/_skills`、`/_users/me/AGENTS.md`、`/_hosts/DEVICE/AGENTS.md` 与 MCP `instructions` 注入）及本地静态手册拦截，根目录仅展示用户实际挂载的资源，且允许用户自由挂载自己的 `AGENTS.md` / `SKILLS.md`。
- **最新配置规范与兼容告警**：支持顶层及主机级最小 `prefix = "/<device>"`（或 `prefix = "${HOSTNAME}"`）配置字段，替换已弃用的 `publisher_name`；`--check-config` 及运行时输出结构化兼容告警与迁移截止版本（`v0.32.0` / `2027-03-31`）。移除已废弃的 FHS/虚拟布局路径约定。
- **服务端可配置顶层工具注册表**：将 `shell`、`receive_file`、`wait_event` 顶层 MCP 工具解耦至可配置工具注册表，支持独立启用、重命名、描述覆写与 root-only 策略控制；内置 `wait_event` 事件监听工具。
- **性能与连接稳定性提升**：提升服务端与客户端隧道、保活及 CLI 并发上限；服务端启用 `TCP_NODELAY`、快速跳过失效连接池并周期性回收空闲映射；复用 LZ4 压缩缓冲区与去重编码器；客户端空闲隧道重连加入抖动（jitter）以降低同步重连尖峰；发布端冲突退避保护。
- **共享界面与 Android/Magisk 优化**：共享 Web UI 对齐四栏布局并将 Files 标签重命名为 Resources；增强 Android/Magisk 插件界面（KernelSU 元数据、挂载路径、配置编辑）；`ssmcp-android` 独立拆分至 `LIghtJUNction/ssmcp-android` 仓库；升级至 Rust 1.101.0 工具链。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.25（versionCode 3025）。

## English

- **Removed cloud context and built-in virtual manuals**: Removed relay cloud context (`cloud.rs`, virtual `/AGENTS.md`, `/SKILLS.md`, `/_skills`, `/_users/me/AGENTS.md`, `/_hosts/DEVICE/AGENTS.md`, and injected MCP `instructions`) as well as built-in static guide interception. Roots now expose only mounted resources and users are free to mount their own `AGENTS.md` / `SKILLS.md`.
- **Latest configuration specification and compatibility warnings**: Added minimal top-level and per-host `prefix = "/<device>"` (or `prefix = "${HOSTNAME}"`) configuration replacing deprecated `publisher_name`, with structured compatibility warnings and sunset metadata (`v0.32.0` / `2027-03-31`). Removed obsolete FHS/virtual layout conventions across core, Android, and tests.
- **Configurable server tool registry**: Decoupled top-level MCP tools (`shell`, `receive_file`, `wait_event`) into a configurable `ToolRegistry` supporting independent enablement, naming, descriptions, and root-only gating; added built-in `wait_event` tool.
- **Performance and connection reliability**: Raised server/client tunnel, keepalive, and CLI concurrency limits; enabled `TCP_NODELAY`, fast-skip for dead pooled connections, and idle map reaping/shrinking; deduplicated LZ4 frame encoding with `BytesMut` reuse; added reconnect jitter across idle tunnel channels and publisher conflict backoff.
- **Share UI and Android/Magisk improvements**: Updated share Web UI layout and renamed the Files tab to Resources; enhanced Android/Magisk plugin UI with KernelSU metadata, mount paths, and config editing; extracted `ssmcp-android` to standalone `LIghtJUNction/ssmcp-android`; updated pinned Rust toolchain to 1.101.0.

Aligned versions: CLI/server/Magisk/Omarchy v0.30.25 (versionCode 3025).
