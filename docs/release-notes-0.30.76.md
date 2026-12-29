# SSMCP 0.30.76

- **客户端健康空闲隧道快速重连**：当存活超过 `PEER_TIMEOUT`（60 秒）的非冲突空闲隧道断开时，首次重连退避由 2–4 秒降至 100–200 毫秒，缩短 Cloudflare Worker / 原生中继的瞬时可用通道空窗；若重连失败仍按原指数退避。
- **服务端空闲隧道 `START` 帧确认重试**：`ssmcpd` 的 `serve_channel` 在确认 WebSocket `START` 帧真正发送成功后才将通道交给 `send_to_publisher` 与 `native_stream`，遇到已失效/半开空闲隧道时自动切换下一条可用通道，避免请求尚未发出即返回 502。
