# SSMCP v0.20.2

## 多中继与设备登录

- Magisk 启动服务后，各中继独立检查身份和授权。首个中继离线、等待指纹确认或等待登录时，已授权的其他中继可以继续发布。
- 菜单按中继显示在线状态、设备短码、有效期和登录按钮。可以复制、换码或单独重试，切回菜单即可查看进度。短码留在当前菜单会话中。
- 终端和桌面事件带上中继地址。接收端提供匹配短码的同站链接时，打开链接即可核对设备。旧接收端仍可手动输入。
- 已有配置、登录记录及服务器信任保留。每个新中继都需要单独确认身份和授权。修改后台目标后请重启服务。中继故障时从另一个已连接的入口继续操作，进行中的命令不会自动重放。
- 挂载的 shell 支持管道和条件执行。使用前请确认各中继的挂载范围。

## Multiple relays and device sign-in

Magisk starts the publisher independently of each relay's login. A slow or unavailable relay no longer holds up other connections in the Action menu. Each relay has its own status, verification link, copyable short code, expiry and retry action. The CLI and desktop events identify the relay and prefer a validated prefilled link.

Existing settings, trust records and logins are preserved. Authorize each new relay separately and restart the service after changing background targets. Switch to another connected entry point if a relay fails. In-flight commands are never replayed automatically. The mounted shell also supports pipelines and conditional execution.

[Device login](https://github.com/LIghtJUNction/ssmcp/blob/v0.20.2/docs/device-login.md) · [Magisk](https://github.com/LIghtJUNction/ssmcp/blob/v0.20.2/packaging/magisk/README.md)
