# SSMCP 0.30.68

- Restore dual-mode MCP compatibility alongside stateless `2026-07-28`: accept legacy `initialize` / `Mcp-Session-Id` / `2025-xx` (`2025-11-25`, `2025-06-18`, `2025-03-26`) requests on both relay (`/mcp`) and local shell endpoints.
- Allow missing or legacy `MCP-Protocol-Version` headers on non-POST requests (returning `405 Method Not Allowed` with `Allow: POST, DELETE` instead of `400 Bad Request`).
