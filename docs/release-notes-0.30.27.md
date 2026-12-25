# SSMCP v0.30.27

## 中文

- **修复多中继后台测试竞态**：合并 `tests/background-multi.py` 代理连接稳定等待窗口放宽修复（`f8f271d1`），消除 ARM64 发布流水线 `Exercise freshly built native binaries` 的 `(9, 10)` 竞态。
- **集中化 `rustls` ring provider 与 Clippy 清理**：统一初始化入口并清除跨模块 Clippy 告警（`d42eca0f`）。
- **包含 v0.30.26 全部变更**：Magisk 独立看门狗脚本 `packaging/magisk/src/ssmcp/watchdog.sh`、HTTP 挂载配置校验及文档同步。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.27（versionCode 3027）。

## English

- **Fixed multi-relay background test race**: Includes the widened proxy connection settle window in `tests/background-multi.py` (`f8f271d1`) to resolve the `(9, 10)` race in ARM64 release verification.
- **Centralized `rustls` ring provider and Clippy cleanup**: Consolidated provider initialization and resolved Clippy warnings across client/proxy/tunnel modules (`d42eca0f`).
- **Includes all v0.30.26 changes**: Standalone Magisk `watchdog.sh`, HTTP mount config validation, and documentation updates.

Aligned versions: CLI/server/Magisk/Omarchy v0.30.27 (versionCode 3027).
