# SSMCP 0.30.77

- **隧道稳定性与防断连加固**：双端统一开启 `SO_KEEPALIVE` + `TCP_NODELAY`（Unix `idle=30s` / `interval=10s` / `probes=3`）；修复 `bridge_with_meter` 收到 `Ping` 后未主动 flush `Pong` 导致空闲出向超时的问题；服务端空闲隧道改为双向 `Ping` 心跳；所有心跳定时器改用 `MissedTickBehavior::Delay`；`PEER_TIMEOUT` 调整为 `90s`、活跃写入超时独立为 `WRITE_TIMEOUT = 30s`；健康断连快速重连阈值调整为 `15s`。
- **连接池老化淘汰与零锁中毒 Panic**：`keepalive::Pool` 新增 `MAX_IDLE_HTTP_AGE`（50s）自动淘汰陈旧空闲连接，避免复用到半开管道导致 502；全仓运行时锁全面迁移至 `lock_unpoisoned()` / `write_unpoisoned()`。
- **服务端生命周期与观测**：支持优雅停机连接排空、`GET /readyz`、`SIGHUP` TLS 证书热重载（fail-closed）与原子指标汇总。
- **可选协议增强（100% 向后兼容）**：
  - 新增 `GET /.well-known/ssmcp-identity`（叶证书 SHA-256 指纹）与客户端 `direct_route` 有序路由回退/后台预检热切状态机。
  - 新增 Ed25519 `DPoP` 持有证明校验与一次性 `BootstrapRegistry`（`/mcp`、`/tunnel` 自动校验可选 `DPoP` 头）。
  - `agent send` / `agent_inbox` 支持单调递减的 `DelegationScope` 权限收敛与链式防提权。
  - 新增 `#fragment` 零服务端留痕配对链接模块 `pairing`、SSRF 防护与 HMAC 签名的异步事件中心 `events`，`wait_event` 支持可选 `notify_topic`。
