# SSMCP v0.30.29

## 中文

- **修复 ARM64 `background-multi` 启动竞态**：合入 `tests/background-multi.py` 的 `CountingProxy.stable_count()` 稳定窗口调整（`0.6s → 1.5s`，总超时 `6s → 10s`，提交 `d2443374`），消除 ARM64 发布流水线反复命中的 `(9, 10)` 竞态。
- **包含 v0.30.28 全部改进**：Magisk 看门狗 `supervisor_alive()` + `publisher_alive()` 双活检测、`status.json`/`service.log` 符号链接防护与持续 `partial` 120s 宽限期自愈（`8e41d481`），`receive-file` 外网 HTTPS 瞬时重试测试修复（`78dc0c50`），以及独立 `agent-hub` wasmcp 插件合约草案（`8a726497`）。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.29（versionCode 3029）。

## English

- **Fixed ARM64 `background-multi` startup race**: Includes the widened `CountingProxy.stable_count()` settle window (`0.6s → 1.5s`, timeout `6s → 10s`, commit `d2443374`) to eliminate the recurring `(9, 10)` race on ARM64 release builds.
- **Includes all v0.30.28 improvements**: Magisk watchdog dual liveness (`supervisor_alive()` + `publisher_alive()`), symlink guards and rotation for `status.json`/`service.log`, sustained `partial` 120s grace-period self-healing (`8e41d481`), transient HTTPS retry hardening in `receive-file` tests (`78dc0c50`), and the standalone `agent-hub` wasmcp plugin contract draft (`8a726497`).

Aligned versions: CLI/server/Magisk/Omarchy v0.30.29 (versionCode 3029).
