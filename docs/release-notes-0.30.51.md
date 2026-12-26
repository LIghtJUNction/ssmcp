# SSMCP 0.30.51

- Pure stateless MCP `2026-07-28` release (no legacy `initialize` / `Mcp-Session-Id` / `2025-xx` compatibility; state carried via explicit account-scoped `context` handles and per-call `agent_id`).
- Updated `verify_agent_mail` in `tests/https-tunnel.py` to pass stable `agent_id` values and use `server/discover` instead of removed `ping`.
