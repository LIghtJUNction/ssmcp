# SSMCP v0.30.28

## 中文

- **Magisk 看门狗双活检测与持续 `partial` 自愈**：更新 `packaging/magisk/src/ssmcp/watchdog.sh`（`8e41d481`），增加 `supervisor_alive()` + `publisher_alive()` 双活检查、`status.json`/`service.log` 符号链接防护及日志轮转；拆分 `connected` / `partial`（12 次 × 10s = 120s 宽限期后触发重启自愈）/ 其他异常（6 次后重启）三态分级与 10s–120s 指数退避。
- **稳定性与合约改进**：包含 `receive-file` 外部 HTTPS 瞬态重试测试修复（`78dc0c50`）与独立 `agent-hub` wasmcp 插件合约草案（`8a726497`）。

统一版本：CLI/服务端/Magisk/Omarchy v0.30.28（versionCode 3028）。

## English

- **Magisk watchdog dual liveness & sustained `partial` self-healing**: Updated `packaging/magisk/src/ssmcp/watchdog.sh` (`8e41d481`) with `supervisor_alive()` + `publisher_alive()` checks, symlink guards and rotation for `status.json`/`service.log`, and three-state handling (`connected`, `partial` with a 12 × 10s = 120s grace period before restarting, and unhealthy states restarting after 6 checks) with 10s–120s exponential backoff.
- **Reliability & contract updates**: Includes transient HTTPS retry hardening in `receive-file` tests (`78dc0c50`) and the standalone `agent-hub` wasmcp plugin contract draft (`8a726497`).

Aligned versions: CLI/server/Magisk/Omarchy v0.30.28 (versionCode 3028).
