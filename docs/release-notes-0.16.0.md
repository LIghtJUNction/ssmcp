# SSMCP v0.16.0

## 在设备之间复制文件

本版新增根 MCP shell 的 `transfer` 命令。文件已经位于连接的电脑、手机或服务器上时，接收端可以把源设备的下载流转入目标设备的上传流。MCP 只传递任务编号、进度和结果；文件数据通过已有发布连接传输。

```text
transfer /_hosts/light/transfers/video.mp4 /_hosts/phk110/transfers/video.mp4
transfer /_hosts/phk110/transfers/recording.mp4 /_hosts/light/transfers/recording.mp4
transfer status ID
transfer list
transfer resume ID
transfer cancel ID
```

包含空格的路径与覆盖选项使用 JSON：

```text
transfer {"source":"/_hosts/light/transfers/演示 视频.mp4","destination":"/_hosts/phk110/transfers/演示 视频.mp4","overwrite":false}
```

创建命令立即返回后台任务。初始响应丢失后，可以用 `list` 找回任务；网络请求中断后，`resume` 先读取目标端实际保存的偏移，再请求源文件的对应范围。调用方以 `status: "complete"` 判断成功。`offset` 是目标端确认的字节数；`transferred_bytes` 是流读取计数，恢复时可能包含重传字节。

## 保留现有文件保护与授权

目标文件在长度和 SHA-256 校验通过后原子发布。默认拒绝覆盖；显式覆盖也会检查目标是否被其他写入者改动。取消未完成任务会清理临时上传；如果目标已经完成发布，任务报告完成并保留文件。

任务绑定账号和创建它的确切访问凭证。源读取、目标创建或写入、父目录权限、只读挂载、口令锁和 WAG 工作负载策略继续通过原传输接口检查。另一个工作负载或同账号的另一枚令牌不能查询、继续或取消该任务。

## 升级与恢复边界

设备间编排运行在 `ssmcpd` 接收端。支持原 `upload` / `download` 协议的 v0.14.1、v0.15.0 发布客户端可继续使用；现有 URL 上传下载接口保持兼容。文件必须位于明确配置的原生挂载，单文件上限仍为 8 GiB。

任务保存在内存中，绝对有效期为 15 分钟。网关最多保留 1,024 条任务记录，每个账号最多 64 条；容量不足时可提前移除较早的终态记录。接收端重启会丢失任务，发布端重启会使相应传输票失效，需要创建新任务。网络请求中断后的恢复使用原任务与原凭证。

## 验证

`tests/device-transfer.py` 启动两个真实发布端与独立 TLS 接收端，覆盖 17 MiB 双向复制、空文件、中文路径、目标保护、任务隔离、响应丢失以及取消。64 MiB 故障场景在传输途中暂停源发布端，检查暂停状态和恢复后的完整内容。添加 `--meter` 可验证真实 Meter 的 WAG 路径授权、不同凭证隔离和父目录限制。

原有 `tests/file-transfer.py` 同时覆盖 URL 上传下载、偏移恢复、校验失败、并发目标变更和访问权限回归。运行方式、状态字段和恢复条件见[文件传输指南](file-transfer.md)。正式制品与安装器验证结果以本版发布清单和验证记录为准。

本地最终 Rust 验证为 130 项通过、0 项失败、1 项忽略，严格 Clippy 和二进制构建通过。分组命令、运行时序及验证边界见[设备传输验证记录](validation/device-transfer-2026-12-09.json)。本版同时包含句柄级 Windows 文件身份修复；Windows x64、ARM64 的实际运行结果以正式构建记录为准。
