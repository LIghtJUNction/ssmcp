# SSMCP 0.30.78

- **修复 OAuth token 刷新导致 MCP Session 意外断开（404）**：`ssmcpd` 新增 `AuthClient::{Workload, OAuth}` 与 `x-ssmcp-oauth-client` 响应头解析，将普通人类 OAuth MCP 会话绑定到 `meter` 按 grant 签发的稳定 64 位 hex 客户端 ID，不再绑死在每次刷新都会变化的 `Bearer` 原文哈希上；刷新 token 后 `Mcp-Session-Id`、`resume` 目录上下文与后台传输任务均保持有效，不同 OAuth grant 之间仍严格隔离。
- **测试**：新增 `parses_workload_and_oauth_client_headers` 单元测试；优雅停机排空测试超时放宽至 15s。
