# SSMCP 0.30.48

- Switched MCP transport to pure stateless protocol `2026-07-28` (`server/discover` + `_meta` + `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`), removing legacy `initialize` / `Mcp-Session-Id` / `2025-xx` compatibility.
- Scoped cross-call shell state to explicit account-scoped `context` handles (`resume <context>`).
- Migrated all Rust unit tests, downstream mock fixtures, and integration smoke tests to stateless MCP `2026-07-28`.
