# SSMCP v0.30.9

## 中文

- Android Manager 0.2.20（32）新增本机模块流量统计：本机中继传输有效负载当月总量、上传/下载以及各配置连接标签，支持中英文、UTC 自然月和时间戳。
- 计数基于发布端实际中继 WebSocket 二进制负载（压缩后），账号配额、运营商流量、TLS/WS控制、握手与直连 LAN 分开。
- 私有持久化有界、原子检查点、独占写锁与正常停止限时补存；时间断层独立隔离，时钟校正/存储延迟/旧模块通过受限或不可用状态明确提示。
- 核心 0.30.9 与普通模式发布端 0.30.9.1（14）同步构建；本机统计目前仅适用于 Root 模块发布端。

## English

- Android Manager 0.2.20 (32) provides month-to-date device-local relay binary payload totals, upload/download and configured connection labels in the local Root module screen, with UTC dates and bilingual labels.
- Counts measured publisher relay WebSocket binary payload after compression, separately from account quotas, carrier data, TLS/control/handshake overhead and direct LAN.
- Bounded private atomic checkpoints, exclusive writer lock and bounded shutdown flush; clock gaps are quarantined, and clock corrections, storage staleness and older modules are shown honestly.
- Core 0.30.9 and non-root publisher 0.30.9.1 (14) are rebuilt together. The local traffic view currently covers the Root module publisher only.
