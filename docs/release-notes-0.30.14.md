# SSMCP v0.30.14

## 中文

- Android 流量页面并列显示中继账户用量，以及自开机以来的整机、移动网络、估算非移动网络和 Manager UID 计数（#270）。非移动网络不等于仅 Wi-Fi；这些范围可能重叠，不能直接相加。屏幕预览、文件传输、工具调用、心跳的独立字节归因尚不可用，模块流量仍通过单独入口查看；不改变计费或权限。
- 文件浏览在中继明确协商并确认完整 schema-2 只读布局时展示真实 Linux FHS 根目录（#274），包括 `/home` 与 `/mnt`，支持受授权的浏览和有界 UTF-8 文本预览。旧版、默认关闭或部分支持的中继仍通过明确标注的旧版根目录访问；权限、协议错误不会静默回退，不增加写入或执行能力。
- Android 增加受授权资源通知视图和状态（#262），审批及撤销仍由用户通过同一中继的正常浏览器页面确认。现有设备批准与系统通知选择保持原样，不导出凭证，不声称保存完整历史。
- 上传助手新增可选 `--progress`（#269）：在 stderr 输出有界、脱敏的 JSON 进度，默认 stdout、服务端确认字节数、同票据续传及现有许可规则保持不变。未实现的临时工作区方案不在本次发行范围。
- Android 依据实际连接结果提供中英双语故障说明及下一步（#271），包括身份认证、权限、审批、协议和可用性问题，并验证审批链接过期。诊断不新增探测、请求凭证、自动重试敏感操作或更改设备安全设置。
- 核心/Magisk 0.30.14，Android Manager 0.2.25 (37)，普通应用发布端 0.30.14.1 (19) 同源构建。手机根模块更新仍需正常模块管理器及其激活要求；不强制重启。

本候选的独立发行分支以已审查的 `b3bfa3d784dbf8090c9f0f0c987041d19b0eac0b` 为基线，仅包含上述已批准范围；并行进入主线、尚未完成独立审查的 `wait_event` 功能不包含在此发行分支内。版本以实际签名标签和发行清单固定，主线历史保持原样；Android Manager 更新源只在真实发行物校验后更新。

## English

- Android Traffic & orders distinguishes relay-account usage from Android's since-boot whole-device, mobile, estimated non-mobile, and Manager UID counters (#270). Non-mobile does not mean Wi-Fi only; overlapping measurements must not be added together. Separate byte attribution for screen preview, file transfers, tool calls and heartbeats remains unavailable. Local module usage has a distinct viewer; billing and permissions are unchanged.
- Files shows the real Linux FHS root, including `/home` and `/mnt`, only when the relay explicitly negotiates and confirms full schema-2 read-only support (#274). Authorized navigation and bounded UTF-8 preview are available. Older, feature-off and partial devices retain an explicit legacy root; access or protocol errors do not silently fall back, and no write or execute capability is added.
- Android adds an authorized resource notification view and status (#262). Resource approval and revocation still use the user's first-party browser confirmation on the same relay. Existing device approvals and OS alert opt-in remain intact; no bearer credentials are exported or complete historical retention promised.
- Optional upload-helper `--progress` (#269) emits bounded, redacted JSON on stderr; default stdout, server-confirmed byte counts, same-ticket resume and existing authorization remain unchanged. The prospective temporary-workspace policy is not implemented in this release.
- Android explains actual connection outcomes and next steps in Chinese and English (#271), including authentication, permissions, approvals, protocol and availability, and checks approval-link expiration. Diagnostics do not add probes, request credentials, retry sensitive actions automatically or modify security settings.
- Core/Magisk 0.30.14, Android Manager 0.2.25 (37) and ordinary-app Publisher 0.30.14.1 (19) are built from the same source. Root-module updates continue to require the normal module manager and its activation requirements; no forced device reboot.

This candidate uses an independently reviewed release branch based on `b3bfa3d784dbf8090c9f0f0c987041d19b0eac0b`, containing the approved scope above. The concurrent, unrelated `wait_event` feature on main has not completed independent review and is excluded from this branch. The actual signed tag and release manifest identify the immutable release source; the main branch history is preserved. Manager update metadata changes only after verifying the actual release APK.
