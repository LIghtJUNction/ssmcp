# SSMCP 0.25.0 candidate

This tag was not published. See the [v0.25.1 notes](release-notes-0.25.1.md) for the replacement candidate.

## English

- Compatible native relays and publishers prefer authenticated LAN delivery between two devices on the same private IPv4 subnet. If the direct leg fails, the relay continues from the destination's confirmed offset. Check `transport` and `lan_bytes` in the finished receipt.
- A temporary outage before a device receives a preparation request can pause a copy without losing its job ID. An authorization denial or an ambiguous result after dispatch does not silently create another device ticket.
- Native file replacements retain file metadata. Native process output reports truncation while keeping the exit status.
- The setup guides distinguish publisher configuration, receiver configuration, virtual mount paths, and Android's ordinary and root modes. Refer to the Android download row for the independently published manager version.

See [file transfers](file-transfer.md), [configuration paths](configuration.d.md#paths-and-loading-order) and [platform verification](platforms.md).

## 简体中文

- 兼容的原生中继与发布端会优先在同一私有 IPv4 子网内尝试经过认证的直传。直传失败时，从目标已确认的偏移量走中继继续传。完成后查看回执的 `transport` 与 `lan_bytes`。
- 设备收到准备请求之前的暂时故障可以暂停任务并保留原 ID。明确拒绝授权，或下发后回执不明确，都不会悄悄创建新的设备传输票据。
- 原生小文件替换保留原文件元数据；原生进程输出截断时会显式标记，并保留退出状态。
- 入门指南区分发布端配置、接收端配置、虚拟挂载路径和 Android 两种运行模式。Android 管理应用独立发版，下载请以 README 的版本为准。
