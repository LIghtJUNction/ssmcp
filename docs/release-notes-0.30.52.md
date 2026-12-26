# SSMCP 0.30.52

- Pure stateless MCP `2026-07-28` release (no legacy `initialize` / `Mcp-Session-Id` / `2025-xx` compatibility; state carried via explicit account-scoped `context` handles and per-call `agent_id`).
- Used `os.urandom(16).hex()` instead of unimported `secrets.token_hex(16)` in `tests/https-tunnel.py`.
