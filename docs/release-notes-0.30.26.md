# SSMCP v0.30.26

## 中文

- **新增 Magisk 独立看门狗脚本 `watchdog.sh`**：将手机端轻量级看门狗纳入 `packaging/magisk/src/ssmcp/watchdog.sh`（安装时赋权 `0755`）。基于 `supervisor.pid`（含进程出生时间戳校验）检测监督进程是否存活，仅在连续 3 次缺失时调用 `control.sh start`，尊重 `paused`、`watchdog.paused` 及模块 `disable`/`remove` 标记，带防符号链接检查、`flock` 单例锁、64KB 日志轮转与 10–120 秒指数退避。
- **HTTP 挂载配置校验**：拒绝在 HTTP/streamable-http 挂载上误用主机级 `token_env` / `token_file` 字段并给出迁移提示。
- **文档与可靠性同步**：同步 Orca v0.2.1 兼容性、CLI `wasmcp` 文档、Magic Link Resend 超时保护与幂等键说明。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.26（versionCode 3026）。

## English

- **Added standalone Magisk watchdog (`watchdog.sh`)**: Bundled `packaging/magisk/src/ssmcp/watchdog.sh` (installed with mode `0755`). Monitors `supervisor.pid` (including process start-time verification) and restarts via `control.sh start` only after 3 consecutive absences, respecting `paused`, `watchdog.paused`, and module `disable`/`remove` flags, with symlink guards, `flock` singleton locking, 64KB log rotation, and 10–120s exponential backoff.
- **HTTP mount configuration validation**: Rejects host-style `token_env` / `token_file` fields on HTTP/streamable-http mounts with actionable guidance.
- **Docs and reliability updates**: Synced Orca v0.2.1 compatibility notes, CLI `wasmcp` docs, and Resend timeout guard / idempotency key notes for Magic Link.

Aligned versions: CLI/server/Magisk/Omarchy v0.30.26 (versionCode 3026).
