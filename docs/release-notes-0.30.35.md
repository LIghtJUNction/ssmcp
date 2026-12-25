# SSMCP v0.30.35

- **Security**: Use shared constant-time comparisons for LAN account hashes, owner-terminal proof/session headers, Android local control bearer tokens, OAuth audience hashes, and local MCP bearer tokens; enforce fail-closed single-header validation for `Authorization`, `Origin`, and `Host` on the local MCP listener, and apply a 30-second HTTP header read timeout.
- **Stability**: Bound per-address TCP connect attempts (5s) with `TCP_NODELAY` in `receive_file`, cap concurrent local MCP listener connections (128) with transient accept error backoff, bound `wait_event` probe execution to remaining `timeout_ms`, and accept canonical `/_users/<owner>/<device>/<path>` paths in collaboration `probe`.
- **Direct Local MCP & Tunnel**: Include direct local Streamable HTTP MCP listener (`ssmcp serve`) and LZ4 compression on HTTP tunnel channels, plus `TransferTarget` cleanup for zero Clippy warnings.
