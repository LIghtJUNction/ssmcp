# SSMCP 0.30.74

- **MCP 会话稳定性修复**：将 `src/proxy/shell.rs` 的会话空闲回收超时（`IDLE_TIMEOUT`）从 5 分钟对齐至 60 分钟（与中继 `ROOT_SESSION_IDLE` 一致），修复空闲超过 5 分钟后返回 `404` 导致客户端报 `MCP session with server terminated` 的问题。
- **单用户会话上限与淘汰**：将单用户 `SESSION_LIMIT` 从 `64` 提升至 `256`，达到上限时优先淘汰最久未活跃且未加锁的空闲会话，避免多会话/定时任务并发时直接触发 `503`。
