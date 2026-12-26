# SSMCP v0.30.47

- Widened relay `PUBLISHER_RECONNECT_GRACE` from 30s to 120s so transient network/proxy/TUN reconnects do not prematurely drop active root sessions with HTTP 404.
- Capped non-conflict publisher reconnect backoff (`retry_delay`) at 15s (2s -> 4s -> 8s -> 15s) while keeping the 120s HTTP 409 conflict backoff unchanged.
- Checked `live(entry)` inside `Sessions::contains()` so expired catalog sessions are not treated as active during routing.
- 将中继 `PUBLISHER_RECONNECT_GRACE` 从 30 秒放宽至 120 秒，并将非冲突重连退避上限从 30 秒降至 15 秒（HTTP 409 仍为 120 秒）；同时在 `Sessions::contains()` 中增加存活检查，减少因瞬时断连或过期会话误判导致的 `MCP session with server terminated`。
