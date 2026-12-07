# SSMCP v0.12.20

## Magisk connection recovery

Complete HTTP requests now keep receiving their response after the caller closes its sending direction. This fixes a reproduced premature cancellation behind `connection closed before message completed`. Incomplete requests still fail, and a fully disconnected request is never replayed automatically.

Established publishers retry lost connections with a bounded delay of 2, 4, 8, 16, and at most 30 seconds per idle channel. A receiver restart or temporary network loss no longer causes continuous two-second retry traffic. The module returns to Connected when a tunnel is available again.

## Module controls and updates

- The Action page recovers after temporary status-fetch failures and preserves unsaved configuration. Status requests time out after five seconds; retry intervals are capped at 15 seconds.
- Check service status stays available during startup and recovery. Expired menu authorization gives a clear instruction to reopen Action.
- Starting without a saved connection shows configuration guidance before launching the publisher.
- Magisk and KernelSU can discover future versions through the new update feed. Install this release ZIP once to enable that feature.

Install `ssmcp-magisk-arm64.zip` over the existing module and reboot. Configuration, OAuth sign-in, and approved server identities are preserved. Reinitialize deliberately erases that state and is unnecessary for ordinary network recovery.

## Validation

Linux validation covers 34 passing Rust unit tests, the controlled Android TLS preflight, Magisk startup and upgrade preservation, JavaScript menu recovery, and the real HTTPS forwarding suite. The receiver-restart test keeps the original publisher alive, verifies that a fresh request succeeds after recovery, and checks that the interrupted request ran exactly once.

## 中文

修复请求发送结束后响应被提前截断的问题；断网后按 2、4、8、16、30 秒逐步重连。管理页短暂失联后自动恢复，保留未保存的配置，启动期间仍可查看状态。未配置连接时会直接提示先完成配置。

覆盖安装本版 Magisk ZIP 并重启即可保留配置、登录和已批准的服务器身份。本版加入模块管理器更新入口，后续可在 Magisk 或 KernelSU 中检查更新。普通断网不需要重新初始化；已经中断的操作不会自动重放。
